//! Read-only transcript discovery and incremental normalization.
//!
//! Supports Claude Code (`~/.claude/projects/<encoded-cwd>/*.jsonl`), Codex CLI
//! (`$CODEX_HOME/sessions/**/rollout-*.jsonl`), Pi (`~/.pi/agent/sessions/**/*.jsonl`),
//! Antigravity (`~/.gemini/antigravity-cli/brain/*/.system_generated/logs/transcript.jsonl`),
//! and OpenCode v2 (`~/.local/share/opencode/opencode.db`, read-only SQLite via
//! `python3`/`python` with no C cross-compile dependency). This module never
//! writes to agent configuration or session files.

use std::collections::{HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use yard_core::{
    ChatItem, ChatItemKind, ContextUsage, ToolStatus, TranscriptCandidate, TranscriptCursor,
    TranscriptSource, TranscriptTailResult,
};

const MAX_READ_BYTES: usize = 1024 * 1024;
const MAX_FIRST_LINE_BYTES: u64 = 16 * 1024;
const SNIFF_BYTES: u64 = 64 * 1024;
const MAX_PREVIEW_CHARS: usize = 2000;
const MAX_SCAN_FILES: usize = 2000;

fn system_time_ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn now_ms() -> u64 {
    system_time_ms(SystemTime::now())
}

fn env_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            let drive = std::env::var_os("HOMEDRIVE")?;
            let path = std::env::var_os("HOMEPATH")?;
            Some(PathBuf::from(drive).join(path))
        })
}

fn normalize_cwd(cwd: &str) -> String {
    let trimmed = cwd.trim();
    if trimmed.len() > 1 {
        trimmed.trim_end_matches(['/', '\\']).to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn encode_claude_dir_slash(cwd: &str) -> String {
    normalize_cwd(cwd)
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':') { '-' } else { c })
        .collect()
}

fn encode_claude_dir_alnum(cwd: &str) -> String {
    normalize_cwd(cwd)
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn is_jsonl_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"))
}

fn is_codex_rollout_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(".jsonl"))
}

const OPENCODE_DB_PREFIX: &str = "opencode-db://";

fn parse_opencode_virtual_path(path: &str) -> Option<(&str, &str)> {
    let rest = path.strip_prefix(OPENCODE_DB_PREFIX)?;
    let (db_path, session_id) = rest.rsplit_once('#')?;
    if db_path.is_empty() || session_id.is_empty() {
        return None;
    }
    Some((db_path, session_id))
}

fn source_from_path(path: &Path) -> TranscriptSource {
    let full = path.to_string_lossy().replace('\\', "/");
    if full.starts_with(OPENCODE_DB_PREFIX) {
        TranscriptSource::OpenCode
    } else if full.contains("/.claude/") {
        TranscriptSource::Claude
    } else if full.contains("/.codex/") || is_codex_rollout_file(path) {
        TranscriptSource::Codex
    } else if full.contains("/.pi/agent/sessions/") || full.contains("/pi/agent/sessions/") {
        TranscriptSource::Pi
    } else if full.contains("/.gemini/antigravity-cli/brain/")
        || full.contains("/.gemini/antigravity/brain/")
    {
        TranscriptSource::Antigravity
    } else {
        TranscriptSource::Unknown
    }
}

fn upsert_candidate(
    map: &mut HashMap<String, TranscriptCandidate>,
    candidate: TranscriptCandidate,
) {
    match map.get(&candidate.path) {
        Some(existing) if existing.score >= candidate.score => {}
        _ => {
            map.insert(candidate.path.clone(), candidate);
        }
    }
}

fn normalize_hint(hint: &str) -> String {
    let lower = hint.trim().to_ascii_lowercase();
    if lower.contains("codex") {
        "codex".to_owned()
    } else if lower.contains("claude") {
        "claude".to_owned()
    } else if lower.contains("opencode") {
        "opencode".to_owned()
    } else if lower.contains("antigravity") || lower == "agy" || lower.contains("agy ") {
        "antigravity".to_owned()
    } else if lower == "pi" || lower.starts_with("pi ") || lower.contains("pi-coding") {
        "pi".to_owned()
    } else {
        lower
    }
}

fn heuristic_score(
    source: TranscriptSource,
    mtime_ms: Option<u64>,
    start_ts_ms: Option<u64>,
    app_hint: Option<&str>,
    cwd_match: bool,
) -> (i32, String) {
    let mut score = match source {
        TranscriptSource::Claude => 60,
        TranscriptSource::Codex => 50,
        TranscriptSource::Pi => 55,
        TranscriptSource::OpenCode => 58,
        TranscriptSource::Antigravity => 52,
        TranscriptSource::Unknown => 30,
    };
    let mut reasons = Vec::new();
    match source {
        TranscriptSource::Claude => reasons.push("claude project dir".to_owned()),
        TranscriptSource::Codex => reasons.push("codex sessions dir".to_owned()),
        TranscriptSource::Pi => reasons.push("pi sessions dir".to_owned()),
        TranscriptSource::OpenCode => reasons.push("opencode sqlite db".to_owned()),
        TranscriptSource::Antigravity => reasons.push("antigravity brain log".to_owned()),
        TranscriptSource::Unknown => reasons.push("jsonl file".to_owned()),
    }
    if cwd_match {
        score += 25;
        reasons.push("session cwd matches".to_owned());
    }
    if let Some(hint) = app_hint.map(normalize_hint).filter(|h| !h.is_empty()) {
        let matches = matches!(
            (hint.as_str(), source),
            ("claude", TranscriptSource::Claude)
                | ("codex", TranscriptSource::Codex)
                | ("pi", TranscriptSource::Pi)
                | ("opencode", TranscriptSource::OpenCode)
                | ("antigravity", TranscriptSource::Antigravity)
        );
        let known_hint = matches!(
            hint.as_str(),
            "claude" | "codex" | "pi" | "opencode" | "antigravity"
        );
        let conflicts = known_hint && !matches;
        if matches {
            score += 25;
            reasons.push("app hint matches".to_owned());
        } else if conflicts {
            score -= 25;
            reasons.push("app hint differs".to_owned());
        }
    }
    if let Some(start) = start_ts_ms {
        if let Some(mtime) = mtime_ms {
            let delta = mtime.abs_diff(start);
            let (bonus, reason) = if delta <= 60_000 {
                (45, format!("mtime within {}s of start", delta / 1000))
            } else if delta <= 10 * 60_000 {
                (35, format!("mtime within {}m of start", delta / 60_000))
            } else if delta <= 60 * 60_000 {
                (25, format!("mtime within {}m of start", delta / 60_000))
            } else if delta <= 24 * 60 * 60_000 {
                (12, format!("mtime within {}h of start", delta / 3_600_000))
            } else {
                (0, "mtime far from start".to_owned())
            };
            score += bonus;
            reasons.push(reason);
        } else {
            reasons.push("missing mtime".to_owned());
        }
    } else if let Some(mtime) = mtime_ms {
        let age = now_ms().saturating_sub(mtime);
        let (bonus, reason) = if age <= 5 * 60_000 {
            (30, format!("modified {}s ago", age / 1000))
        } else if age <= 60 * 60_000 {
            (20, format!("modified {}m ago", age / 60_000))
        } else if age <= 24 * 60 * 60_000 {
            (10, format!("modified {}h ago", age / 3_600_000))
        } else {
            (0, "older session file".to_owned())
        };
        score += bonus;
        reasons.push(reason);
    }
    (score.max(0), reasons.join("; "))
}

#[cfg(target_os = "linux")]
fn scan_proc_candidates(pid: u32, map: &mut HashMap<String, TranscriptCandidate>) {
    let mut pids = vec![pid];
    let task_dir = PathBuf::from(format!("/proc/{pid}/task"));
    if let Ok(tasks) = fs::read_dir(task_dir) {
        for task in tasks.flatten() {
            let children_file = task.path().join("children");
            let Ok(text) = fs::read_to_string(children_file) else {
                continue;
            };
            for token in text.split_whitespace() {
                if let Ok(child) = token.parse::<u32>()
                    && !pids.contains(&child)
                {
                    pids.push(child);
                }
            }
        }
    }

    for (index, &proc_pid) in pids.iter().enumerate() {
        let fd_dir = PathBuf::from(format!("/proc/{proc_pid}/fd"));
        let Ok(entries) = fs::read_dir(&fd_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(target) = fs::read_link(entry.path()) else {
                continue;
            };
            if !is_jsonl_file(&target) {
                continue;
            }
            if target.to_string_lossy().ends_with(" (deleted)") {
                continue;
            }
            let Ok(meta) = fs::metadata(&target) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mut source = source_from_path(&target);
            if source == TranscriptSource::Unknown {
                source = sniff_source_file(&target);
            }
            let mtime_ms = meta.modified().ok().map(system_time_ms);
            let (score, reason) = if index == 0 {
                (1000, format!("open .jsonl fd on pid {proc_pid}"))
            } else {
                (
                    950,
                    format!("open .jsonl fd on child pid {proc_pid} of {pid}"),
                )
            };
            upsert_candidate(
                map,
                TranscriptCandidate {
                    path: target.to_string_lossy().into_owned(),
                    source,
                    mtime_ms,
                    session_start_ms: None,
                    score,
                    reason,
                    size_bytes: meta.len(),
                },
            );
        }
    }
}

fn collect_codex_rollouts(
    dir: &Path,
    depth: usize,
    out: &mut Vec<PathBuf>,
    budget: &mut usize,
) {
    if depth > 6 || *budget == 0 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *budget == 0 {
            break;
        }
        *budget = budget.saturating_sub(1);
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_codex_rollouts(&path, depth + 1, out, budget);
        } else if (ft.is_file() || ft.is_symlink()) && is_codex_rollout_file(&path) {
            out.push(path);
        }
    }
}

fn trim_ascii(mut bytes: &[u8]) -> &[u8] {
    while let Some((&last, rest)) = bytes.split_last() {
        if matches!(last, b'\n' | b'\r' | b' ' | b'\t') {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((&first, rest)) = bytes.split_first() {
        if matches!(first, b' ' | b'\t' | b'\r') {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn read_first_line_bounded(path: &Path, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file.take(limit));
    let mut line = Vec::new();
    let n = reader.read_until(b'\n', &mut line)?;
    if n == 0 {
        return Ok(None);
    }
    let trimmed = trim_ascii(&line);
    if trimmed.is_empty() {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(trimmed.to_vec()))
}

fn codex_session_cwd_matches(path: &Path, normalized_cwd: &str) -> bool {
    if normalized_cwd.is_empty() {
        return false;
    }
    let Ok(Some(line)) = read_first_line_bounded(path, 64 * 1024) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&line) else {
        return false;
    };
    let cwd = value
        .pointer("/payload/cwd")
        .and_then(Value::as_str)
        .or_else(|| value.get("cwd").and_then(Value::as_str));
    cwd.is_some_and(|c| normalize_cwd(c) == normalized_cwd)
}

#[allow(clippy::too_many_arguments)]
fn match_candidates_from(
    claude_projects: Option<&Path>,
    codex_sessions: Option<&Path>,
    cwd: &str,
    app_hint: Option<&str>,
    pid_hint: Option<u32>,
    start_ts_ms: Option<u64>,
) -> Vec<TranscriptCandidate> {
    let mut map: HashMap<String, TranscriptCandidate> = HashMap::new();

    #[cfg(target_os = "linux")]
    if let Some(pid) = pid_hint {
        scan_proc_candidates(pid, &mut map);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = pid_hint;

    if let Some(projects) = claude_projects {
        let mut encoded_dirs = vec![
            encode_claude_dir_slash(cwd),
            encode_claude_dir_alnum(cwd),
        ];
        encoded_dirs.sort();
        encoded_dirs.dedup();
        for encoded in encoded_dirs {
            let dir = projects.join(encoded);
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if !is_jsonl_file(&path) {
                    continue;
                }
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let mtime_ms = meta.modified().ok().map(system_time_ms);
                let (score, reason) =
                    heuristic_score(TranscriptSource::Claude, mtime_ms, start_ts_ms, app_hint, true);
                upsert_candidate(
                    &mut map,
                    TranscriptCandidate {
                        path: path.to_string_lossy().into_owned(),
                        source: TranscriptSource::Claude,
                        mtime_ms,
                        session_start_ms: None,
                        score,
                        reason,
                        size_bytes: meta.len(),
                    },
                );
            }
        }
    }

    if let Some(sessions) = codex_sessions {
        let normalized_cwd = normalize_cwd(cwd);
        let mut files = Vec::new();
        let mut budget = MAX_SCAN_FILES;
        collect_codex_rollouts(sessions, 0, &mut files, &mut budget);
        for path in files {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mtime_ms = meta.modified().ok().map(system_time_ms);
            let cwd_match = codex_session_cwd_matches(&path, &normalized_cwd);
            let (score, reason) = heuristic_score(
                TranscriptSource::Codex,
                mtime_ms,
                start_ts_ms,
                app_hint,
                cwd_match,
            );
            upsert_candidate(
                &mut map,
                TranscriptCandidate {
                    path: path.to_string_lossy().into_owned(),
                    source: TranscriptSource::Codex,
                    mtime_ms,
                    session_start_ms: None,
                    score,
                    reason,
                    size_bytes: meta.len(),
                },
            );
        }
    }

    let mut out: Vec<_> = map.into_values().collect();
    out.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.mtime_ms.unwrap_or(0).cmp(&a.mtime_ms.unwrap_or(0)))
            .then_with(|| a.path.cmp(&b.path))
    });
    out.truncate(100);
    fill_candidate_session_starts(&mut out);
    out
}

/// Discover read-only transcript candidates for a terminal/agent session.
pub fn match_candidates(
    cwd: &str,
    app_hint: Option<&str>,
    pid_hint: Option<u32>,
    start_ts_ms: Option<u64>,
) -> Vec<TranscriptCandidate> {
    let hint_norm = app_hint.map(normalize_hint).unwrap_or_default();
    // Shells have no agent transcript: skip all filesystem/SQLite scanning.
    let is_shell = matches!(
        hint_norm.as_str(),
        "bash" | "sh" | "zsh" | "fish" | "pwsh" | "pwsh.exe" | "powershell" | "cmd" | "cmd.exe"
    );
    if is_shell {
        return Vec::new();
    }
    let known_hint = matches!(
        hint_norm.as_str(),
        "claude" | "codex" | "pi" | "opencode" | "antigravity"
    );
    let want_all = hint_norm.is_empty() || !known_hint;
    let want_claude = want_all || hint_norm == "claude";
    let want_codex = want_all || hint_norm == "codex";
    let home = env_home();
    let claude_base = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".claude")));
    let codex_home = std::env::var_os("CODEX_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".codex")));
    let pi_home = std::env::var_os("PI_CODING_AGENT_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".pi").join("agent")));
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".local").join("share")));
    let claude_projects = claude_base.map(|b| b.join("projects"));
    let codex_sessions = codex_home.map(|b| b.join("sessions"));
    let pi_sessions = pi_home.map(|b| b.join("sessions"));
    let opencode_db = data_home
        .map(|b| b.join("opencode").join("opencode.db"))
        .filter(|p| p.is_file());
    let agy_roots: Vec<PathBuf> = home
        .as_ref()
        .map(|h| {
            vec![
                h.join(".gemini").join("antigravity-cli").join("brain"),
                h.join(".gemini").join("antigravity").join("brain"),
            ]
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.is_dir())
        .collect();

    let mut out = match_candidates_from(
        if want_claude { claude_projects.as_deref() } else { None },
        if want_codex { codex_sessions.as_deref() } else { None },
        cwd,
        app_hint,
        pid_hint,
        start_ts_ms,
    );
    let mut extra: HashMap<String, TranscriptCandidate> = HashMap::new();
    for item in out {
        extra.insert(item.path.clone(), item);
    }

    if (want_all || hint_norm == "pi")
        && let Some(dir) = pi_sessions.as_deref()
    {
        collect_pi_candidates(dir, cwd, app_hint, start_ts_ms, &mut extra);
    }
    if (want_all || hint_norm == "antigravity") && !agy_roots.is_empty() {
        collect_agy_candidates(&agy_roots, app_hint, start_ts_ms, &mut extra);
    }
    if (want_all || hint_norm == "opencode")
        && let Some(db) = opencode_db.as_deref()
    {
        collect_opencode_candidates(db, cwd, app_hint, pid_hint, start_ts_ms, &mut extra);
    }

    out = extra.into_values().collect();
    out.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.mtime_ms.unwrap_or(0).cmp(&a.mtime_ms.unwrap_or(0)))
            .then_with(|| a.path.cmp(&b.path))
    });
    out.truncate(100);
    fill_candidate_session_starts(&mut out);
    out
}

/// Alias for [`match_candidates`] (reads as `transcript.list_candidates` in docs).
pub fn list_candidates(
    cwd: &str,
    app_hint: Option<&str>,
    pid_hint: Option<u32>,
    start_ts_ms: Option<u64>,
) -> Vec<TranscriptCandidate> {
    match_candidates(cwd, app_hint, pid_hint, start_ts_ms)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn fnv1a_tagged(tag: u8, bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    hash ^= tag as u64;
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn hash_hex(s: &str) -> String {
    format!("{:016x}", fnv1a(s.as_bytes()))
}

fn read_first_line_hash(path: &Path) -> std::io::Result<Option<String>> {
    let Some(line) = read_first_line_bounded(path, MAX_FIRST_LINE_BYTES)? else {
        return Ok(None);
    };
    if line.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!("{:016x}", fnv1a(&line))))
}

/// Best-effort timestamp of a transcript's own first record (the moment the
/// agent conversation started). Used by mobile chat mode to keep multiple
/// sessions in the same working directory isolated from each other.
fn transcript_session_start_ms(path: &Path, source: TranscriptSource) -> Option<u64> {
    if source == TranscriptSource::OpenCode
        || path.to_string_lossy().starts_with(OPENCODE_DB_PREFIX)
    {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file.take(MAX_FIRST_LINE_BYTES));
    let mut line = String::new();
    let mut checked = 0usize;
    while checked < 4 {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        checked += 1;
        if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
            let ts = value
                .get("timestamp")
                .or_else(|| value.get("created_at"))
                .or_else(|| value.get("createdAt"))
                .or_else(|| value.get("time_created"))
                .or_else(|| value.pointer("/payload/timestamp"))
                .or_else(|| value.pointer("/payload/created_at"))
                .or_else(|| value.pointer("/message/timestamp"));
            if let Some(ts) = parse_timestamp_ms(ts) {
                return Some(ts);
            }
        }
    }
    fs::metadata(path)
        .ok()
        .and_then(|m| m.created().ok())
        .map(system_time_ms)
}

fn fill_candidate_session_starts(candidates: &mut [TranscriptCandidate]) {
    // Candidates are score-sorted; the top entries are all the mobile picker
    // can realistically bind, so avoid probing every file on the host.
    const MAX_START_PROBES: usize = 32;
    for candidate in candidates.iter_mut().take(MAX_START_PROBES) {
        if candidate.session_start_ms.is_some()
            || candidate.path.starts_with(OPENCODE_DB_PREFIX)
        {
            continue;
        }
        let path = Path::new(&candidate.path);
        candidate.session_start_ms = transcript_session_start_ms(path, candidate.source);
    }
}

fn file_identity(meta: &fs::Metadata) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(format!("{}:{}", meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        meta.created()
            .ok()
            .map(|t| format!("ctime:{}", system_time_ms(t)))
    }
}

fn sniff_source_file(path: &Path) -> TranscriptSource {
    let Ok(file) = File::open(path) else {
        return source_from_path(path);
    };
    let mut reader = BufReader::new(file.take(SNIFF_BYTES));
    let mut line = Vec::new();
    let mut checked = 0usize;
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = trim_ascii(&line);
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(value) = serde_json::from_slice::<Value>(trimmed)
                    && let Some(source) = detect_record_source(&value)
                {
                    return source;
                }
                checked += 1;
                if checked >= 32 {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    source_from_path(path)
}

fn detect_record_source(value: &Value) -> Option<TranscriptSource> {
    let typ = value.get("type").and_then(Value::as_str).unwrap_or("");
    if typ == "session" && value.get("cwd").is_some() && value.get("version").is_some() {
        return Some(TranscriptSource::Pi);
    }
    if matches!(typ, "model_change" | "thinking_level_change") {
        return Some(TranscriptSource::Pi);
    }
    if typ == "message"
        && matches!(
            value.pointer("/message/role").and_then(Value::as_str),
            Some("toolResult" | "system" | "user" | "assistant")
        )
        && value.get("role").is_none()
    {
        return Some(TranscriptSource::Pi);
    }
    if value.get("step_index").is_some()
        && value.get("source").is_some()
        && matches!(
            typ,
            "USER_INPUT"
                | "PLANNER_RESPONSE"
                | "GENERIC"
                | "ERROR_MESSAGE"
                | "CHECKPOINT"
                | "SYSTEM_MESSAGE"
        )
    {
        return Some(TranscriptSource::Antigravity);
    }
    if matches!(
        typ,
        "session_meta" | "response_item" | "event_msg" | "turn_context"
    ) {
        return Some(TranscriptSource::Codex);
    }
    if typ == "message"
        && value.get("role").is_some()
        && value.get("content").is_some()
    {
        return Some(TranscriptSource::Codex);
    }
    if matches!(
        typ,
        "function_call"
            | "custom_tool_call"
            | "function_call_output"
            | "custom_tool_call_output"
            | "reasoning"
    ) {
        return Some(TranscriptSource::Codex);
    }
    if matches!(typ, "user" | "assistant" | "system") {
        return Some(TranscriptSource::Claude);
    }
    if value.get("payload").is_some() {
        return Some(TranscriptSource::Codex);
    }
    if value
        .pointer("/message/role")
        .and_then(Value::as_str)
        .is_some()
    {
        return Some(TranscriptSource::Claude);
    }
    None
}

struct ItemDraft {
    id: String,
    ts_ms: Option<u64>,
    kind: ChatItemKind,
}

const MAX_DIFF_CHARS: usize = 16_384;

#[derive(Debug, Clone, Default)]
struct ToolMeta {
    name: String,
    summary: String,
    input_preview: Option<String>,
    file_path: Option<String>,
    diff_stats: Option<(u32, u32)>,
    diff: Option<String>,
}

#[derive(Default)]
struct ParseState {
    tools: HashMap<String, ToolMeta>,
    pending_agy_tools: VecDeque<(String, ToolMeta)>,
    recent_codex_text: Vec<u64>,
    latest_usage: Option<ContextUsage>,
    last_model: Option<String>,
}

fn infer_context_window(model: Option<&str>) -> Option<u64> {
    let lower = model?.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    if lower.contains("claude") {
        if lower.contains("[1m]") || lower.ends_with("-1m") || lower.contains(":1m") {
            Some(1_000_000)
        } else {
            Some(200_000)
        }
    } else {
        None
    }
}

fn record_usage(state: &mut ParseState, usage: ContextUsage) {
    if usage.used_tokens > 0 {
        state.latest_usage = Some(usage);
    }
}

fn json_u64(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn extract_claude_usage(value: &Value, ts_ms: Option<u64>) -> Option<ContextUsage> {
    let message = value.get("message")?;
    let usage = message.get("usage")?;
    let used_tokens = json_u64(usage, "input_tokens")
        .saturating_add(json_u64(usage, "cache_creation_input_tokens"))
        .saturating_add(json_u64(usage, "cache_read_input_tokens"))
        .saturating_add(json_u64(usage, "output_tokens"));
    if used_tokens == 0 {
        return None;
    }
    let model = message
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let window_tokens = infer_context_window(model.as_deref());
    Some(ContextUsage {
        used_tokens,
        window_tokens,
        model,
        ts_ms,
    })
}

fn extract_codex_token_count(
    payload: &Value,
    fallback_model: Option<&str>,
    ts_ms: Option<u64>,
) -> Option<ContextUsage> {
    let info = payload.get("info")?;
    let last = info.get("last_token_usage")?;
    let total = json_u64(last, "total_tokens");
    // In Codex/OpenAI usage payloads `cached_input_tokens` is a subset of `input_tokens`.
    let used_tokens = if total > 0 {
        total
    } else {
        json_u64(last, "input_tokens").saturating_add(json_u64(last, "output_tokens"))
    };
    if used_tokens == 0 {
        return None;
    }
    let window_tokens = info
        .get("model_context_window")
        .and_then(Value::as_u64)
        .filter(|&w| w > 0);
    let model = fallback_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(ContextUsage {
        used_tokens,
        window_tokens,
        model,
        ts_ms,
    })
}

fn extract_pi_usage(msg: &Value, ts_ms: Option<u64>) -> Option<ContextUsage> {
    let usage = msg.get("usage")?;
    let total = json_u64(usage, "totalTokens");
    let used_tokens = if total > 0 {
        total
    } else {
        json_u64(usage, "input")
            .saturating_add(json_u64(usage, "cacheRead"))
            .saturating_add(json_u64(usage, "cacheWrite"))
            .saturating_add(json_u64(usage, "output"))
    };
    if used_tokens == 0 {
        return None;
    }
    let model = msg
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let window_tokens = infer_context_window(model.as_deref());
    Some(ContextUsage {
        used_tokens,
        window_tokens,
        model,
        ts_ms,
    })
}

fn extract_opencode_usage(data: &Value, ts_ms: Option<u64>) -> Option<ContextUsage> {
    let tokens = data.get("tokens")?;
    let cache = tokens.get("cache");
    let used_tokens = json_u64(tokens, "input")
        .saturating_add(json_u64(tokens, "output"))
        .saturating_add(json_u64(tokens, "reasoning"))
        .saturating_add(cache.map(|c| json_u64(c, "read")).unwrap_or(0))
        .saturating_add(cache.map(|c| json_u64(c, "write")).unwrap_or(0));
    if used_tokens == 0 {
        return None;
    }
    let model = data
        .get("modelID")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let window_tokens = infer_context_window(model.as_deref());
    Some(ContextUsage {
        used_tokens,
        window_tokens,
        model,
        ts_ms,
    })
}

impl ParseState {
    /// Returns true when this text should be emitted (not a recent duplicate).
    fn is_new_codex_text(&mut self, tag: u8, text: &str) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return true;
        }
        let fingerprint = fnv1a_tagged(tag, trimmed.as_bytes());
        if self
            .recent_codex_text
            .iter()
            .any(|seen| *seen == fingerprint)
        {
            return false;
        }
        self.recent_codex_text.push(fingerprint);
        if self.recent_codex_text.len() > 32 {
            self.recent_codex_text.remove(0);
        }
        true
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars).collect();
    out.push('…');
    out
}

fn first_line_preview(s: &str, max_chars: usize) -> Option<String> {
    s.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| truncate_chars(line, max_chars))
}

fn years_to_days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_iso8601_ms(s: &str) -> Option<u64> {
    let bytes = s.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let year: i64 = s.get(0..4)?.parse().ok()?;
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let month: u32 = s.get(5..7)?.parse().ok()?;
    let day: u32 = s.get(8..10)?.parse().ok()?;
    if !matches!(bytes[10], b'T' | b't' | b' ') {
        return None;
    }
    let hour: u32 = s.get(11..13)?.parse().ok()?;
    if bytes[13] != b':' {
        return None;
    }
    let minute: u32 = s.get(14..16)?.parse().ok()?;
    if bytes[16] != b':' {
        return None;
    }
    let second: u32 = s.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut index = 19usize;
    let mut millis = 0u64;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        let frac = &s[start..index];
        if frac.is_empty() {
            return None;
        }
        let mut value = 0u64;
        let mut digits = 0u32;
        for b in frac.bytes().take(3) {
            value = value * 10 + (b - b'0') as u64;
            digits += 1;
        }
        while digits < 3 {
            value *= 10;
            digits += 1;
        }
        millis = value;
    }
    let mut offset_minutes: i64 = 0;
    if index < bytes.len() {
        match bytes[index] {
            b'Z' | b'z' => {
                index += 1;
            }
            b'+' | b'-' => {
                let sign = if bytes[index] == b'-' { -1 } else { 1 };
                index += 1;
                if index + 2 > bytes.len() {
                    return None;
                }
                let oh: i64 = s.get(index..index + 2)?.parse().ok()?;
                index += 2;
                let minutes: i64 = if index < bytes.len() && bytes[index] == b':' {
                    index += 1;
                    if index + 2 > bytes.len() {
                        return None;
                    }
                    let m = s.get(index..index + 2)?.parse().ok()?;
                    index += 2;
                    m
                } else if index + 2 <= bytes.len() {
                    let m = s.get(index..index + 2)?.parse().ok()?;
                    index += 2;
                    m
                } else {
                    0
                };
                offset_minutes = sign * (oh * 60 + minutes);
            }
            _ => return None,
        }
    }
    if index != bytes.len() {
        return None;
    }
    let days = years_to_days(year, month as i64, day as i64);
    let total_secs =
        days * 86_400 + hour as i64 * 3600 + minute as i64 * 60 + second as i64 - offset_minutes * 60;
    if total_secs < 0 {
        return None;
    }
    Some(total_secs as u64 * 1000 + millis)
}

fn parse_timestamp_ms(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(n) = value.as_u64() {
        return Some(if n >= 100_000_000_000 {
            n
        } else {
            n.saturating_mul(1000)
        });
    }
    if let Some(n) = value.as_i64()
        && n >= 0
    {
        let n = n as u64;
        return Some(if n >= 100_000_000_000 {
            n
        } else {
            n.saturating_mul(1000)
        });
    }
    let s = value.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    parse_iso8601_ms(s)
}

fn content_to_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                match item {
                    Value::String(s) => parts.push(s.clone()),
                    Value::Object(obj) => {
                        let typ = obj.get("type").and_then(Value::as_str).unwrap_or("");
                        if matches!(
                            typ,
                            "text" | "input_text" | "output_text" | "summary_text"
                        ) && let Some(text) = obj.get("text").and_then(Value::as_str)
                        {
                            parts.push(text.to_owned());
                        } else if matches!(typ, "image" | "input_image") {
                            parts.push("[image]".to_owned());
                        } else if let Some(text) = obj.get("text").and_then(Value::as_str) {
                            parts.push(text.to_owned());
                        } else {
                            parts.push(item.to_string());
                        }
                    }
                    other => parts.push(other.to_string()),
                }
            }
            parts.join("\n")
        }
        Value::Object(obj) => {
            if let Some(text) = obj.get("text").and_then(Value::as_str) {
                text.to_owned()
            } else if let Some(output) = obj.get("output").and_then(Value::as_str) {
                output.to_owned()
            } else {
                value.to_string()
            }
        }
        other => other.to_string(),
    }
}

fn describe_attachment(block: &Value, kind: &str) -> String {
    if let Some(url) = block
        .pointer("/source/url")
        .and_then(Value::as_str)
        .or_else(|| block.get("image_url").and_then(Value::as_str))
        .or_else(|| block.get("url").and_then(Value::as_str))
        .or_else(|| block.get("path").and_then(Value::as_str))
    {
        return truncate_chars(url, 500);
    }
    if let Some(media_type) = block
        .pointer("/source/media_type")
        .and_then(Value::as_str)
        .or_else(|| block.get("media_type").and_then(Value::as_str))
    {
        return format!("{kind}:{media_type}");
    }
    kind.to_owned()
}

fn extract_attachments(value: Option<&Value>) -> Vec<String> {
    let Some(Value::Array(items)) = value else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| match item {
            Value::String(s) => truncate_chars(s, 500),
            _ => describe_attachment(item, "image"),
        })
        .collect()
}

fn extract_file_path(value: &Value) -> Option<String> {
    let obj = value.as_object()?;
    for key in [
        "file_path",
        "filePath",
        "path",
        "notebook_path",
        "target_file",
    ] {
        if let Some(path) = obj
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(path.to_owned());
        }
    }
    obj.get("toolUseResult").and_then(extract_file_path)
}

fn diff_stats_from_unified_diff(text: &str) -> Option<(u32, u32)> {
    let mut added = 0u32;
    let mut removed = 0u32;
    for line in text.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added = added.saturating_add(1);
        } else if line.starts_with('-') {
            removed = removed.saturating_add(1);
        }
    }
    (added > 0 || removed > 0).then_some((added, removed))
}

fn diff_stats_from_structured_patch(patch: &Value) -> Option<(u32, u32)> {
    match patch {
        Value::String(text) => diff_stats_from_unified_diff(text),
        Value::Array(hunks) => {
            let mut added = 0u32;
            let mut removed = 0u32;
            let mut saw_lines = false;
            for hunk in hunks {
                let Some(lines) = hunk.get("lines").and_then(Value::as_array) else {
                    continue;
                };
                saw_lines = true;
                for line in lines.iter().filter_map(Value::as_str) {
                    if line.starts_with("+++") || line.starts_with("---") {
                        continue;
                    }
                    if line.starts_with('+') {
                        added = added.saturating_add(1);
                    } else if line.starts_with('-') {
                        removed = removed.saturating_add(1);
                    }
                }
            }
            (saw_lines && (added > 0 || removed > 0)).then_some((added, removed))
        }
        Value::Object(obj) => obj
            .get("lines")
            .and_then(diff_stats_from_structured_patch)
            .or_else(|| {
                obj.get("unified_diff")
                    .and_then(Value::as_str)
                    .and_then(diff_stats_from_unified_diff)
            }),
        _ => None,
    }
}

fn strings_diff_stats(old: Option<&Value>, new: Option<&Value>) -> Option<(u32, u32)> {
    let old = old.and_then(Value::as_str);
    let new = new.and_then(Value::as_str);
    let count = |s: &str| -> u32 {
        if s.is_empty() {
            0
        } else {
            s.lines().count().min(u32::MAX as usize) as u32
        }
    };
    match (old, new) {
        (Some(o), Some(n)) => Some((count(n), count(o))),
        (Some(o), None) => Some((0, count(o))),
        (None, Some(n)) => Some((count(n), 0)),
        _ => None,
    }
}

fn claude_input_diff_stats(name: &str, input: &Value) -> Option<(u32, u32)> {
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        let mut added = 0u32;
        let mut removed = 0u32;
        let mut any = false;
        for edit in edits {
            if let Some((a, r)) =
                strings_diff_stats(edit.get("old_string"), edit.get("new_string"))
            {
                added = added.saturating_add(a);
                removed = removed.saturating_add(r);
                any = true;
            }
        }
        if any {
            return Some((added, removed));
        }
    }
    if let Some(stats) = strings_diff_stats(input.get("old_string"), input.get("new_string")) {
        return Some(stats);
    }
    if let Some(content) = input.get("content").and_then(Value::as_str)
        && name.to_ascii_lowercase().contains("write")
    {
        let lines = if content.is_empty() {
            0
        } else {
            content.lines().count().min(u32::MAX as usize) as u32
        };
        return Some((lines, 0));
    }
    None
}

fn claude_result_diff_stats(result: &Value) -> Option<(u32, u32)> {
    if result.is_null() {
        return None;
    }
    if let Some(stats) = strings_diff_stats(result.get("oldString"), result.get("newString")) {
        return Some(stats);
    }
    if let Some(stats) = result
        .get("structuredPatch")
        .and_then(diff_stats_from_structured_patch)
    {
        return Some(stats);
    }
    if let Some(git_diff) = result.get("gitDiff") {
        if let Some(stats) = git_diff
            .get("patch")
            .and_then(Value::as_str)
            .and_then(diff_stats_from_unified_diff)
        {
            return Some(stats);
        }
        if let Some(stats) = git_diff.as_str().and_then(diff_stats_from_unified_diff) {
            return Some(stats);
        }
    }
    result
        .get("patch")
        .and_then(Value::as_str)
        .and_then(diff_stats_from_unified_diff)
}

fn file_from_patch(patch: &str) -> Option<String> {
    for line in patch.lines() {
        let trimmed = line.trim();
        if let Some(path) = trimmed
            .strip_prefix("*** Add File: ")
            .or_else(|| trimmed.strip_prefix("*** Update File: "))
            .or_else(|| trimmed.strip_prefix("*** Delete File: "))
            .or_else(|| trimmed.strip_prefix("+++ b/"))
        {
            let path = path.trim();
            if !path.is_empty() && path != "/dev/null" {
                return Some(path.to_owned());
            }
        }
    }
    None
}

fn diff_stats_from_patch_text(patch: &str) -> Option<(u32, u32)> {
    let mut added = 0u32;
    let mut removed = 0u32;
    for line in patch.lines() {
        if line.starts_with("***") || line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added = added.saturating_add(1);
        } else if line.starts_with('-') {
            removed = removed.saturating_add(1);
        }
    }
    (added > 0 || removed > 0).then_some((added, removed))
}

fn cap_diff(diff: String) -> Option<String> {
    let trimmed = diff.trim_matches('\n');
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_chars(trimmed, MAX_DIFF_CHARS))
}

/// Builds a compact unified-diff hunk comparing `old` and `new` with up to 2
/// lines of unchanged leading/trailing context.
fn format_replace_diff(old: &str, new: &str) -> Option<String> {
    if old == new {
        return None;
    }
    let old_lines: Vec<&str> = if old.is_empty() { Vec::new() } else { old.lines().collect() };
    let new_lines: Vec<&str> = if new.is_empty() { Vec::new() } else { new.lines().collect() };
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (old_lines.len() - prefix)
        && suffix < (new_lines.len() - prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let ctx_pre = prefix.min(2);
    let ctx_post = suffix.min(2);
    let old_start = prefix - ctx_pre;
    let new_start = prefix - ctx_pre;
    let old_end = old_lines.len() - suffix + ctx_post;
    let new_end = new_lines.len() - suffix + ctx_post;
    let mut out = String::new();
    out.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        old_start + 1,
        old_end - old_start,
        new_start + 1,
        new_end - new_start,
    ));
    for line in &old_lines[old_start..prefix] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[prefix..old_lines.len() - suffix] {
        out.push('-');
        out.push_str(line);
        out.push('\n');
    }
    for line in &new_lines[prefix..new_lines.len() - suffix] {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    for line in &old_lines[old_lines.len() - suffix..old_end] {
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    cap_diff(out)
}

fn format_added_file_diff(content: &str) -> Option<String> {
    if content.is_empty() {
        return None;
    }
    let lines: Vec<&str> = content.lines().collect();
    let mut out = format!("@@ -0,0 +1,{} @@\n", lines.len());
    for line in lines {
        out.push('+');
        out.push_str(line);
        out.push('\n');
    }
    cap_diff(out)
}

fn extract_diff_from_structured_patch(patch: &Value) -> Option<String> {
    match patch {
        Value::String(text) => cap_diff(text.clone()),
        Value::Array(hunks) => {
            let mut out = String::new();
            for hunk in hunks {
                let Some(lines) = hunk.get("lines").and_then(Value::as_array) else {
                    continue;
                };
                let old_s = hunk.get("oldStart").and_then(Value::as_u64).unwrap_or(1);
                let old_l = hunk.get("oldLines").and_then(Value::as_u64).unwrap_or(0);
                let new_s = hunk.get("newStart").and_then(Value::as_u64).unwrap_or(1);
                let new_l = hunk.get("newLines").and_then(Value::as_u64).unwrap_or(0);
                out.push_str(&format!("@@ -{old_s},{old_l} +{new_s},{new_l} @@\n"));
                for line in lines.iter().filter_map(Value::as_str) {
                    out.push_str(line);
                    out.push('\n');
                }
            }
            cap_diff(out)
        }
        Value::Object(obj) => obj
            .get("unified_diff")
            .and_then(Value::as_str)
            .and_then(|s| cap_diff(s.to_owned()))
            .or_else(|| obj.get("lines").and_then(extract_diff_from_structured_patch)),
        _ => None,
    }
}

fn claude_input_diff(name: &str, input: &Value) -> Option<String> {
    if let Some(edits) = input.get("edits").and_then(Value::as_array) {
        let mut chunks = Vec::new();
        for edit in edits {
            if let (Some(o), Some(n)) = (
                edit.get("old_string").and_then(Value::as_str),
                edit.get("new_string").and_then(Value::as_str),
            ) && let Some(d) = format_replace_diff(o, n)
            {
                chunks.push(d);
            }
        }
        if !chunks.is_empty() {
            return cap_diff(chunks.join("\n"));
        }
    }
    if let (Some(o), Some(n)) = (
        input.get("old_string").and_then(Value::as_str),
        input.get("new_string").and_then(Value::as_str),
    ) {
        return format_replace_diff(o, n);
    }
    if name.to_ascii_lowercase().contains("write")
        && let Some(content) = input.get("content").and_then(Value::as_str)
    {
        return format_added_file_diff(content);
    }
    None
}

fn claude_result_diff(result: &Value) -> Option<String> {
    if result.is_null() {
        return None;
    }
    if let Some(diff) = result
        .get("structuredPatch")
        .and_then(extract_diff_from_structured_patch)
    {
        return Some(diff);
    }
    if let Some(git_diff) = result.get("gitDiff") {
        if let Some(diff) = git_diff
            .get("patch")
            .and_then(Value::as_str)
            .and_then(|s| cap_diff(s.to_owned()))
        {
            return Some(diff);
        }
        if let Some(diff) = git_diff.as_str().and_then(|s| cap_diff(s.to_owned())) {
            return Some(diff);
        }
    }
    if let Some(diff) = result
        .get("patch")
        .and_then(Value::as_str)
        .and_then(|s| cap_diff(s.to_owned()))
    {
        return Some(diff);
    }
    if let (Some(o), Some(n)) = (
        result.get("oldString").and_then(Value::as_str),
        result.get("newString").and_then(Value::as_str),
    ) {
        return format_replace_diff(o, n);
    }
    None
}

fn extract_diff_from_change_value(change: &Value) -> Option<String> {
    match change {
        Value::String(text) => cap_diff(text.clone()),
        Value::Object(obj) => {
            for key in ["unified_diff", "diff", "patch"] {
                if let Some(d) = obj
                    .get(key)
                    .and_then(Value::as_str)
                    .and_then(|s| cap_diff(s.to_owned()))
                {
                    return Some(d);
                }
            }
            if let (Some(o), Some(n)) = (
                obj.get("old_string").and_then(Value::as_str),
                obj.get("new_string").and_then(Value::as_str),
            ) {
                return format_replace_diff(o, n);
            }
            if let (Some(o), Some(n)) = (
                obj.get("old_content").and_then(Value::as_str),
                obj.get("new_content").and_then(Value::as_str),
            ) {
                return format_replace_diff(o, n);
            }
            if let Some(added) = obj
                .get("add")
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
            {
                return format_added_file_diff(added);
            }
            if let Some(removed) = obj
                .get("delete")
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
            {
                return format_replace_diff(removed, "");
            }
            for key in ["update", "file", "value"] {
                if let Some(inner) = obj.get(key)
                    && let Some(d) = extract_diff_from_change_value(inner)
                {
                    return Some(d);
                }
            }
            None
        }
        _ => None,
    }
}

fn generic_input_diff(name: &str, args: &Value) -> Option<String> {
    for key in ["patch", "diff", "unified_diff"] {
        if let Some(s) = args.get(key).and_then(Value::as_str)
            && let Some(d) = cap_diff(s.to_owned())
        {
            return Some(d);
        }
    }
    let old = args
        .get("oldString")
        .or_else(|| args.get("old_string"))
        .or_else(|| args.get("oldText"))
        .or_else(|| args.get("Target"))
        .or_else(|| args.get("TargetContent"))
        .and_then(Value::as_str);
    let new = args
        .get("newString")
        .or_else(|| args.get("new_string"))
        .or_else(|| args.get("newText"))
        .or_else(|| args.get("Replacement"))
        .or_else(|| args.get("ReplacementContent"))
        .and_then(Value::as_str);
    if let (Some(o), Some(n)) = (old, new) {
        return format_replace_diff(o, n);
    }
    let lower = name.to_ascii_lowercase();
    if (lower.contains("write") || lower == "edit")
        && let Some(content) = args
            .get("content")
            .or_else(|| args.get("Content"))
            .or_else(|| args.get("CodeContent"))
            .and_then(Value::as_str)
    {
        return format_added_file_diff(content);
    }
    None
}

fn command_to_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(" "),
        other => other.to_string(),
    }
}

fn extract_command_from_input(input: &Value) -> Option<String> {
    if let Some(command) = input.get("command").or_else(|| input.get("cmd")) {
        let text = command_to_string(command);
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    if let Some(command) = input
        .pointer("/action/exec/command")
        .or_else(|| input.pointer("/action/command"))
    {
        let text = command_to_string(command);
        if !text.trim().is_empty() {
            return Some(text);
        }
    }
    if let Some(s) = input.as_str()
        && !s.trim().is_empty()
    {
        return Some(s.to_owned());
    }
    None
}

fn summarize_tool_input(name: &str, input: &Value, file_path: Option<&str>) -> String {
    let lower = name.to_ascii_lowercase();
    if matches!(lower.as_str(), "bash" | "shell" | "exec")
        || lower.contains("exec")
        || lower.contains("shell")
    {
        if let Some(command) = extract_command_from_input(input) {
            return truncate_chars(command.trim(), 200);
        }
    }
    if lower.contains("patch") || lower == "edit" {
        if let Some(patch) = extract_patch_text(input)
            && let Some(path) = file_from_patch(&patch)
        {
            return truncate_chars(&path, 200);
        }
    }
    if lower.contains("grep")
        || lower.contains("glob")
        || lower.contains("search")
        || lower.contains("find")
    {
        let pattern = input
            .get("pattern")
            .and_then(Value::as_str)
            .or_else(|| input.get("query").and_then(Value::as_str));
        let path = input.get("path").and_then(Value::as_str);
        let mut summary = String::new();
        if let Some(pattern) = pattern {
            summary.push_str(pattern);
        }
        if let Some(path) = path {
            if !summary.is_empty() {
                summary.push(' ');
            }
            summary.push_str(path);
        }
        if !summary.is_empty() {
            return truncate_chars(&summary, 200);
        }
    }
    if lower.starts_with("web") {
        if let Some(text) = input
            .get("url")
            .and_then(Value::as_str)
            .or_else(|| input.get("query").and_then(Value::as_str))
        {
            return truncate_chars(text, 200);
        }
    }
    if let Some(description) = input.get("description").and_then(Value::as_str)
        && !description.trim().is_empty()
    {
        return truncate_chars(description.trim(), 200);
    }
    if let Some(path) = file_path {
        return truncate_chars(path, 200);
    }
    if input.is_null() {
        return name.to_owned();
    }
    let compact = match input {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if compact.trim().is_empty() || compact == "{}" {
        name.to_owned()
    } else {
        truncate_chars(compact.trim(), 200)
    }
}

fn extract_patch_text(value: &Value) -> Option<String> {
    let looks_like_patch = |s: &str| {
        s.contains("*** Begin Patch")
            || s.contains("*** Update File:")
            || s.contains("*** Add File:")
            || s.contains("*** Delete File:")
    };
    match value {
        Value::String(s) => looks_like_patch(s).then(|| s.clone()),
        Value::Object(obj) => {
            for key in ["input", "patch", "raw", "content"] {
                if let Some(s) = obj.get(key).and_then(Value::as_str)
                    && looks_like_patch(s)
                {
                    return Some(s.to_owned());
                }
            }
            obj.get("input").and_then(Value::as_str).map(str::to_owned)
        }
        _ => None,
    }
}

fn parse_claude_user(
    value: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let uuid = value.get("uuid").and_then(Value::as_str);
    let message_id = uuid
        .map(|u| format!("claude:user:{u}"))
        .unwrap_or_else(|| format!("claude:user:{seed}"));
    let content = value
        .pointer("/message/content")
        .or_else(|| value.get("content"));
    let mut texts = Vec::new();
    let mut attachments = Vec::new();
    let mut drafts = Vec::new();
    match content {
        Some(Value::String(text)) => texts.push(text.clone()),
        Some(Value::Array(blocks)) => {
            for (index, block) in blocks.iter().enumerate() {
                match block {
                    Value::String(text) => texts.push(text.clone()),
                    Value::Object(_) => {
                        let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
                        match block_type {
                            "text" => {
                                if let Some(text) = block.get("text").and_then(Value::as_str) {
                                    texts.push(text.to_owned());
                                }
                            }
                            "tool_result" => drafts.push(parse_claude_tool_result(
                                block, value, state, seed, index, ts_ms,
                            )),
                            "image" | "document" | "audio" => {
                                attachments.push(describe_attachment(block, block_type));
                            }
                            _ => drafts.push(ItemDraft {
                                id: format!("claude:raw:{seed}:{index}"),
                                ts_ms,
                                kind: ChatItemKind::RawFallback {
                                    text: truncate_chars(&block.to_string(), MAX_PREVIEW_CHARS),
                                },
                            }),
                        }
                    }
                    other => drafts.push(ItemDraft {
                        id: format!("claude:raw:{seed}:{index}"),
                        ts_ms,
                        kind: ChatItemKind::RawFallback {
                            text: truncate_chars(&other.to_string(), MAX_PREVIEW_CHARS),
                        },
                    }),
                }
            }
        }
        Some(other) => {
            let text = content_to_text(other);
            if !text.trim().is_empty() {
                texts.push(text);
            }
        }
        None => {}
    }
    let text = texts.join("\n");
    if !text.trim().is_empty() || !attachments.is_empty() {
        drafts.insert(
            0,
            ItemDraft {
                id: message_id,
                ts_ms,
                kind: ChatItemKind::UserMessage {
                    text: text.trim().to_owned(),
                    attachments,
                },
            },
        );
    }
    drafts
}

fn parse_claude_tool_use(
    block: &Value,
    state: &mut ParseState,
    seed: &str,
    index: usize,
    ts_ms: Option<u64>,
) -> ItemDraft {
    let raw_id = block.get("id").and_then(Value::as_str).unwrap_or("");
    let key = if raw_id.is_empty() {
        format!("{seed}:{index}")
    } else {
        raw_id.to_owned()
    };
    let name = block
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Tool")
        .to_owned();
    let input = block.get("input").cloned().unwrap_or(Value::Null);
    let file_path = extract_file_path(&input);
    let diff_stats = claude_input_diff_stats(&name, &input);
    let diff = claude_input_diff(&name, &input);
    let summary = summarize_tool_input(&name, &input, file_path.as_deref());
    let input_preview = if input.is_null()
        || input
            .as_object()
            .is_some_and(|obj| obj.is_empty())
    {
        None
    } else {
        Some(truncate_chars(&input.to_string(), MAX_PREVIEW_CHARS))
    };
    state.tools.insert(
        key.clone(),
        ToolMeta {
            name: name.clone(),
            summary: summary.clone(),
            input_preview: input_preview.clone(),
            file_path: file_path.clone(),
            diff_stats,
            diff: diff.clone(),
        },
    );
    ItemDraft {
        id: format!("claude:tool:{key}"),
        ts_ms,
        kind: ChatItemKind::ToolCall {
            name,
            summary,
            input_preview,
            output_preview: None,
            status: ToolStatus::Running,
            diff_stats,
            file_path,
            diff,
        },
    }
}

fn parse_claude_tool_result(
    block: &Value,
    record: &Value,
    state: &mut ParseState,
    seed: &str,
    index: usize,
    ts_ms: Option<u64>,
) -> ItemDraft {
    let raw_id = block
        .get("tool_use_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let key = if raw_id.is_empty() {
        format!("{seed}:result:{index}")
    } else {
        raw_id.to_owned()
    };
    let context = state.tools.get(&key).cloned();
    let output = content_to_text(block.get("content").unwrap_or(&Value::Null));
    let is_error = block
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let status = if is_error {
        ToolStatus::Error
    } else {
        ToolStatus::Done
    };
    let tool_result = record.get("toolUseResult");
    let file_path = tool_result
        .and_then(extract_file_path)
        .or_else(|| context.as_ref().and_then(|c| c.file_path.clone()));
    let diff_stats = tool_result
        .and_then(claude_result_diff_stats)
        .or_else(|| context.as_ref().and_then(|c| c.diff_stats));
    let diff = tool_result
        .and_then(claude_result_diff)
        .or_else(|| context.as_ref().and_then(|c| c.diff.clone()));
    let name = context
        .as_ref()
        .map(|c| c.name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Tool".to_owned());
    let summary = context
        .as_ref()
        .map(|c| c.summary.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| file_path.clone())
        .or_else(|| first_line_preview(&output, 120))
        .unwrap_or_else(|| name.clone());
    let input_preview = context.as_ref().and_then(|c| c.input_preview.clone());
    let output_preview = if output.trim().is_empty() {
        None
    } else {
        Some(truncate_chars(output.trim(), MAX_PREVIEW_CHARS))
    };
    ItemDraft {
        id: format!("claude:tool:{key}"),
        ts_ms,
        kind: ChatItemKind::ToolCall {
            name,
            summary,
            input_preview,
            output_preview,
            status,
            diff_stats,
            file_path,
            diff,
        },
    }
}

fn parse_claude_assistant(
    value: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    if let Some(usage) = extract_claude_usage(value, ts_ms) {
        record_usage(state, usage);
    }
    let message = value.get("message");
    let base = message
        .and_then(|m| m.get("id"))
        .and_then(Value::as_str)
        .or_else(|| value.get("uuid").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| seed.to_owned());
    let content = message
        .and_then(|m| m.get("content"))
        .or_else(|| value.get("content"));
    let mut drafts = Vec::new();
    match content {
        Some(Value::String(text)) => {
            if !text.trim().is_empty() {
                drafts.push(ItemDraft {
                    id: format!("claude:msg:{base}:0:text"),
                    ts_ms,
                    kind: ChatItemKind::AssistantText {
                        markdown: text.clone(),
                        streaming: false,
                    },
                });
            }
        }
        Some(Value::Array(blocks)) => {
            for (index, block) in blocks.iter().enumerate() {
                let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
                match block_type {
                    "text" => {
                        let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                        if !text.trim().is_empty() {
                            drafts.push(ItemDraft {
                                id: format!("claude:msg:{base}:{index}:text"),
                                ts_ms,
                                kind: ChatItemKind::AssistantText {
                                    markdown: text.to_owned(),
                                    streaming: false,
                                },
                            });
                        }
                    }
                    "thinking" => {
                        let text = block
                            .get("thinking")
                            .and_then(Value::as_str)
                            .or_else(|| block.get("text").and_then(Value::as_str))
                            .unwrap_or("");
                        if !text.trim().is_empty() {
                            drafts.push(ItemDraft {
                                id: format!("claude:msg:{base}:{index}:thinking"),
                                ts_ms,
                                kind: ChatItemKind::Thought {
                                    text: text.to_owned(),
                                    duration_ms: None,
                                },
                            });
                        }
                    }
                    "tool_use" => drafts.push(parse_claude_tool_use(
                        block, state, seed, index, ts_ms,
                    )),
                    _ => drafts.push(ItemDraft {
                        id: format!("claude:raw:{seed}:{index}"),
                        ts_ms,
                        kind: ChatItemKind::RawFallback {
                            text: truncate_chars(&block.to_string(), MAX_PREVIEW_CHARS),
                        },
                    }),
                }
            }
        }
        Some(other) => {
            let text = content_to_text(other);
            if !text.trim().is_empty() {
                drafts.push(ItemDraft {
                    id: format!("claude:msg:{base}:0:text"),
                    ts_ms,
                    kind: ChatItemKind::AssistantText {
                        markdown: text,
                        streaming: false,
                    },
                });
            }
        }
        None => {}
    }
    drafts
}

fn parse_claude_system(value: &Value, seed: &str, ts_ms: Option<u64>) -> Vec<ItemDraft> {
    let uuid = value.get("uuid").and_then(Value::as_str);
    let id = uuid
        .map(|u| format!("claude:system:{u}"))
        .unwrap_or_else(|| format!("claude:system:{seed}"));
    let text = value
        .get("content")
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Array(_) | Value::Object(_) => Some(content_to_text(v)),
            _ => None,
        })
        .or_else(|| value.get("message").and_then(Value::as_str).map(str::to_owned))
        .or_else(|| value.get("subtype").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or_default();
    if text.trim().is_empty() {
        return Vec::new();
    }
    vec![ItemDraft {
        id,
        ts_ms,
        kind: ChatItemKind::SystemNote {
            text: text.trim().to_owned(),
        },
    }]
}

fn parse_claude_record(
    value: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    match value.get("type").and_then(Value::as_str).unwrap_or("") {
        "user" => parse_claude_user(value, state, seed, ts_ms),
        "assistant" => parse_claude_assistant(value, state, seed, ts_ms),
        "system" => parse_claude_system(value, seed, ts_ms),
        _ => Vec::new(),
    }
}

fn parse_maybe_json_string(value: &Value) -> Value {
    if let Some(s) = value.as_str() {
        let trimmed = s.trim();
        if (trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']'))
        {
            if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                return parsed;
            }
        }
        return Value::String(s.to_owned());
    }
    value.clone()
}

fn normalize_codex_tool_name(raw: &str, input: &Value) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower == "apply_patch" || lower.contains("patch") || extract_patch_text(input).is_some() {
        return "Edit".to_owned();
    }
    if matches!(
        lower.as_str(),
        "shell"
            | "exec"
            | "exec_command"
            | "local_shell"
            | "local_shell_call"
            | "container.exec"
            | "bash"
    ) || lower.contains("shell")
    {
        return "Bash".to_owned();
    }
    if lower.contains("web_search") || lower == "websearch" || lower == "search" {
        return "Search".to_owned();
    }
    if lower.contains("read_file") || lower == "read" {
        return "Read".to_owned();
    }
    if lower.contains("write_file") {
        return "Write".to_owned();
    }
    raw.to_owned()
}

fn codex_reasoning_text(payload: &Value) -> String {
    let mut parts = Vec::new();
    let mut push_value = |value: &Value| {
        match value {
            Value::String(s) => {
                if !s.trim().is_empty() {
                    parts.push(s.clone());
                }
            }
            Value::Array(items) => {
                for item in items {
                    if let Some(s) = item.as_str() {
                        if !s.trim().is_empty() {
                            parts.push(s.to_owned());
                        }
                    } else if let Some(text) = item.get("text").and_then(Value::as_str) {
                        if !text.trim().is_empty() {
                            parts.push(text.to_owned());
                        }
                    }
                }
            }
            Value::Object(obj) => {
                if let Some(text) = obj.get("text").and_then(Value::as_str) {
                    if !text.trim().is_empty() {
                        parts.push(text.to_owned());
                    }
                }
            }
            _ => {}
        }
    };
    if let Some(summary) = payload.get("summary") {
        push_value(summary);
    }
    if let Some(content) = payload.get("content") {
        push_value(content);
    }
    if let Some(text) = payload.get("text") {
        push_value(text);
    }
    parts.join("\n").trim().to_owned()
}

fn parse_codex_message(
    payload: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let role = payload
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("assistant");
    let mut texts = Vec::new();
    let mut attachments = Vec::new();
    let mut unknown_blocks = Vec::new();
    match payload.get("content") {
        Some(Value::String(text)) => texts.push(text.clone()),
        Some(Value::Array(blocks)) => {
            for block in blocks {
                match block {
                    Value::String(text) => texts.push(text.clone()),
                    _ => {
                        let block_type = block.get("type").and_then(Value::as_str).unwrap_or("");
                        match block_type {
                            "input_text" | "output_text" | "text" | "summary_text" => {
                                if let Some(text) = block.get("text").and_then(Value::as_str) {
                                    texts.push(text.to_owned());
                                }
                            }
                            "input_image" | "image" => {
                                attachments.push(describe_attachment(block, block_type));
                            }
                            _ => unknown_blocks.push(block.to_string()),
                        }
                    }
                }
            }
        }
        Some(other) => {
            let text = content_to_text(other);
            if !text.trim().is_empty() {
                texts.push(text);
            }
        }
        None => {}
    }
    let text = texts.join("\n");
    let base_id = payload
        .get("id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| seed.to_owned());
    let mut drafts = Vec::new();
    match role {
        "user" => {
            if (!text.trim().is_empty() || !attachments.is_empty())
                && state.is_new_codex_text(1, &text)
            {
                drafts.push(ItemDraft {
                    id: format!("codex:msg:user:{base_id}"),
                    ts_ms,
                    kind: ChatItemKind::UserMessage {
                        text: text.trim().to_owned(),
                        attachments,
                    },
                });
            }
        }
        "assistant" => {
            if !text.trim().is_empty() && state.is_new_codex_text(2, &text) {
                drafts.push(ItemDraft {
                    id: format!("codex:msg:assistant:{base_id}"),
                    ts_ms,
                    kind: ChatItemKind::AssistantText {
                        markdown: text.trim().to_owned(),
                        streaming: false,
                    },
                });
            }
        }
        "system" | "developer" => {
            if !text.trim().is_empty() {
                drafts.push(ItemDraft {
                    id: format!("codex:sys:{base_id}"),
                    ts_ms,
                    kind: ChatItemKind::SystemNote {
                        text: text.trim().to_owned(),
                    },
                });
            }
        }
        other => {
            if !text.trim().is_empty() {
                drafts.push(ItemDraft {
                    id: format!("codex:msg:{other}:{base_id}"),
                    ts_ms,
                    kind: ChatItemKind::RawFallback {
                        text: truncate_chars(text.trim(), MAX_PREVIEW_CHARS),
                    },
                });
            }
        }
    }
    for (index, raw) in unknown_blocks.into_iter().enumerate() {
        drafts.push(ItemDraft {
            id: format!("codex:raw:{seed}:{index}"),
            ts_ms,
            kind: ChatItemKind::RawFallback {
                text: truncate_chars(&raw, MAX_PREVIEW_CHARS),
            },
        });
    }
    drafts
}

fn summarize_codex_input(name: &str, input: &Value, file_path: Option<&str>) -> String {
    if name == "Bash"
        && let Some(command) = extract_command_from_input(input)
    {
        return truncate_chars(command.trim(), 200);
    }
    if let Some(patch) = extract_patch_text(input)
        && let Some(path) = file_from_patch(&patch)
    {
        return truncate_chars(&path, 200);
    }
    summarize_tool_input(name, input, file_path)
}

fn parse_codex_tool_call(
    payload: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let payload_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
    let raw_name = payload
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(match payload_type {
            "local_shell_call" => "shell",
            "web_search_call" => "web_search",
            _ => "tool",
        });
    let call_id = payload
        .get("call_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            payload
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| seed.to_owned());
    let raw_input = if let Some(args) = payload.get("arguments") {
        parse_maybe_json_string(args)
    } else if let Some(input) = payload.get("input") {
        parse_maybe_json_string(input)
    } else if payload_type == "local_shell_call" {
        payload
            .get("action")
            .cloned()
            .unwrap_or_else(|| payload.clone())
    } else {
        Value::Null
    };
    let name = normalize_codex_tool_name(raw_name, &raw_input);
    let patch_text = extract_patch_text(&raw_input);
    let file_path = patch_text
        .as_deref()
        .and_then(file_from_patch)
        .or_else(|| extract_file_path(&raw_input));
    let diff_stats = patch_text
        .as_deref()
        .and_then(diff_stats_from_patch_text)
        .or_else(|| claude_input_diff_stats(&name, &raw_input));
    let diff = patch_text
        .as_deref()
        .and_then(|s| cap_diff(s.to_owned()))
        .or_else(|| claude_input_diff(&name, &raw_input));
    let summary = if let Some(patch) = patch_text.as_deref() {
        file_from_patch(patch)
            .or_else(|| file_path.clone())
            .unwrap_or_else(|| format!("{} patch lines", patch.lines().count()))
    } else {
        summarize_codex_input(&name, &raw_input, file_path.as_deref())
    };
    let input_preview = if raw_input.is_null() {
        None
    } else {
        Some(truncate_chars(&raw_input.to_string(), MAX_PREVIEW_CHARS))
    };
    state.tools.insert(
        call_id.clone(),
        ToolMeta {
            name: name.clone(),
            summary: summary.clone(),
            input_preview: input_preview.clone(),
            file_path: file_path.clone(),
            diff_stats,
            diff: diff.clone(),
        },
    );
    let status = if payload_type == "web_search_call" {
        ToolStatus::Done
    } else {
        ToolStatus::Running
    };
    vec![ItemDraft {
        id: format!("codex:tool:{call_id}"),
        ts_ms,
        kind: ChatItemKind::ToolCall {
            name,
            summary,
            input_preview,
            output_preview: None,
            status,
            diff_stats,
            file_path,
            diff,
        },
    }]
}

fn codex_output_status(payload: &Value, output: &str) -> ToolStatus {
    if let Some(status) = payload.get("status").and_then(Value::as_str)
        && matches!(
            status.to_ascii_lowercase().as_str(),
            "failed" | "error" | "cancelled" | "canceled" | "declined"
        )
    {
        return ToolStatus::Error;
    }
    if payload.get("success") == Some(&Value::Bool(false)) {
        return ToolStatus::Error;
    }
    if let Some(code) = payload.get("exit_code").and_then(Value::as_i64)
        && code != 0
    {
        return ToolStatus::Error;
    }
    let trimmed = output.trim();
    for marker in ["Process exited with code ", "Exit code: ", "exit code "] {
        if let Some(index) = trimmed.find(marker) {
            let rest = &trimmed[index + marker.len()..];
            let digits: String = rest
                .chars()
                .skip_while(|c| c.is_whitespace())
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(code) = digits.parse::<i64>()
                && code != 0
            {
                return ToolStatus::Error;
            }
        }
    }
    if trimmed.starts_with("Error")
        || trimmed.starts_with("error:")
        || trimmed.contains("Failed to apply patch")
        || trimmed.contains("failed to apply patch")
        || trimmed.contains("apply_patch verification failed")
    {
        return ToolStatus::Error;
    }
    ToolStatus::Done
}

fn infer_tool_name_from_output(output: &str) -> Option<String> {
    if output.contains("Updated the following files:")
        || output.contains("Success. Updated")
        || output.contains("Failed to apply patch")
        || output.contains("apply_patch")
    {
        Some("Edit".to_owned())
    } else {
        None
    }
}

fn file_from_patch_output(output: &str) -> Option<String> {
    let mut after_header = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.contains("Updated the following files") {
            after_header = true;
            continue;
        }
        if !after_header || trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("M ")
            .or_else(|| trimmed.strip_prefix("A "))
            .or_else(|| trimmed.strip_prefix("D "))
        {
            let path = rest.trim();
            if !path.is_empty() {
                return Some(path.to_owned());
            }
        }
        break;
    }
    None
}

fn parse_codex_tool_output(
    payload: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let call_id = payload
        .get("call_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            payload
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| seed.to_owned());
    let raw_output = payload
        .get("output")
        .or_else(|| payload.get("result"))
        .unwrap_or(&Value::Null);
    let output = content_to_text(raw_output);
    let context = state.tools.get(&call_id).cloned();
    let name = context
        .as_ref()
        .map(|c| c.name.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| infer_tool_name_from_output(&output))
        .unwrap_or_else(|| "Tool".to_owned());
    let file_path = context
        .as_ref()
        .and_then(|c| c.file_path.clone())
        .or_else(|| file_from_patch_output(&output));
    let diff_stats = context.as_ref().and_then(|c| c.diff_stats);
    let diff = context.as_ref().and_then(|c| c.diff.clone());
    let status = codex_output_status(payload, &output);
    let summary = context
        .as_ref()
        .map(|c| c.summary.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| file_path.clone())
        .or_else(|| first_line_preview(&output, 120))
        .unwrap_or_else(|| name.clone());
    let input_preview = context.as_ref().and_then(|c| c.input_preview.clone());
    let output_preview = if output.trim().is_empty() {
        None
    } else {
        Some(truncate_chars(output.trim(), MAX_PREVIEW_CHARS))
    };
    vec![ItemDraft {
        id: format!("codex:tool:{call_id}"),
        ts_ms,
        kind: ChatItemKind::ToolCall {
            name,
            summary,
            input_preview,
            output_preview,
            status,
            diff_stats,
            file_path,
            diff,
        },
    }]
}

fn diff_stats_from_change_value(change: &Value) -> Option<(u32, u32)> {
    match change {
        Value::String(text) => diff_stats_from_unified_diff(text),
        Value::Object(obj) => {
            for key in ["unified_diff", "diff", "patch"] {
                if let Some(stats) = obj
                    .get(key)
                    .and_then(Value::as_str)
                    .and_then(diff_stats_from_unified_diff)
                {
                    return Some(stats);
                }
            }
            if let Some(stats) = strings_diff_stats(obj.get("old_string"), obj.get("new_string")) {
                return Some(stats);
            }
            if let Some(stats) = strings_diff_stats(obj.get("old_content"), obj.get("new_content")) {
                return Some(stats);
            }
            if let Some(added) = obj
                .get("add")
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
            {
                let lines = if added.is_empty() {
                    0
                } else {
                    added.lines().count().min(u32::MAX as usize) as u32
                };
                return Some((lines, 0));
            }
            if let Some(removed) = obj
                .get("delete")
                .and_then(|v| v.get("content"))
                .and_then(Value::as_str)
            {
                let lines = if removed.is_empty() {
                    0
                } else {
                    removed.lines().count().min(u32::MAX as usize) as u32
                };
                return Some((0, lines));
            }
            for key in ["update", "file", "value"] {
                if let Some(inner) = obj.get(key)
                    && let Some(stats) = diff_stats_from_change_value(inner)
                {
                    return Some(stats);
                }
            }
            None
        }
        _ => None,
    }
}

fn codex_changes_info(
    changes: Option<&Value>,
) -> (Option<String>, Option<String>, Option<(u32, u32)>, Option<String>) {
    let Some(Value::Object(map)) = changes else {
        return (None, None, None, None);
    };
    if map.is_empty() {
        return (None, None, None, None);
    }
    let mut first_path = None;
    let mut added = 0u32;
    let mut removed = 0u32;
    let mut any_stats = false;
    let mut diff_chunks = Vec::new();
    for (path, change) in map {
        if first_path.is_none() {
            first_path = Some(path.clone());
        }
        if let Some((a, r)) = diff_stats_from_change_value(change) {
            added = added.saturating_add(a);
            removed = removed.saturating_add(r);
            any_stats = true;
        }
        if let Some(d) = extract_diff_from_change_value(change) {
            diff_chunks.push(d);
        }
    }
    let summary = match map.len() {
        1 => first_path.clone(),
        count => Some(format!(
            "{} ({} files)",
            first_path.clone().unwrap_or_default(),
            count
        )),
    };
    let diff = (!diff_chunks.is_empty())
        .then(|| cap_diff(diff_chunks.join("\n")))
        .flatten();
    (
        first_path,
        summary,
        any_stats.then_some((added, removed)),
        diff,
    )
}

fn parse_codex_patch_event(
    payload: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
    is_end: bool,
) -> Vec<ItemDraft> {
    let call_id = payload
        .get("call_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            payload
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| seed.to_owned());
    let changes = payload.get("changes");
    let (first_path, change_summary, change_stats, change_diff) = codex_changes_info(changes);
    let context = state.tools.get(&call_id).cloned();
    let file_path = first_path.or_else(|| context.as_ref().and_then(|c| c.file_path.clone()));
    let summary = change_summary
        .or_else(|| context.as_ref().map(|c| c.summary.clone()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if is_end {
                "patch applied".to_owned()
            } else {
                "patch".to_owned()
            }
        });
    let diff_stats = change_stats.or_else(|| context.as_ref().and_then(|c| c.diff_stats));
    let diff = change_diff.or_else(|| context.as_ref().and_then(|c| c.diff.clone()));
    if !is_end {
        state.tools.insert(
            call_id.clone(),
            ToolMeta {
                name: "Edit".to_owned(),
                summary: summary.clone(),
                input_preview: None,
                file_path: file_path.clone(),
                diff_stats,
                diff: diff.clone(),
            },
        );
        return vec![ItemDraft {
            id: format!("codex:tool:{call_id}"),
            ts_ms,
            kind: ChatItemKind::ToolCall {
                name: "Edit".to_owned(),
                summary,
                input_preview: None,
                output_preview: None,
                status: ToolStatus::Running,
                diff_stats,
                file_path,
                diff,
            },
        }];
    }
    let mut output_parts = Vec::new();
    for key in ["stdout", "stderr"] {
        if let Some(value) = payload.get(key) {
            let text = content_to_text(value);
            if !text.trim().is_empty() {
                output_parts.push(text);
            }
        }
    }
    let output = output_parts.join("\n");
    let status = codex_output_status(payload, &output);
    let input_preview = context.as_ref().and_then(|c| c.input_preview.clone());
    let output_preview = if output.trim().is_empty() {
        None
    } else {
        Some(truncate_chars(output.trim(), MAX_PREVIEW_CHARS))
    };
    vec![ItemDraft {
        id: format!("codex:tool:{call_id}"),
        ts_ms,
        kind: ChatItemKind::ToolCall {
            name: "Edit".to_owned(),
            summary,
            input_preview,
            output_preview,
            status,
            diff_stats,
            file_path,
            diff,
        },
    }]
}

fn parse_codex_event(
    payload: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let payload_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
    match payload_type {
        "user_message" => {
            let text = payload
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| payload.get("text").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_default();
            let attachments = extract_attachments(payload.get("images"));
            if (text.trim().is_empty() && attachments.is_empty())
                || !state.is_new_codex_text(1, &text)
            {
                return Vec::new();
            }
            let base = payload
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:msg:user:{base}"),
                ts_ms,
                kind: ChatItemKind::UserMessage {
                    text: text.trim().to_owned(),
                    attachments,
                },
            }]
        }
        "agent_message" => {
            let text = payload
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| payload.get("text").and_then(Value::as_str))
                .unwrap_or("");
            if text.trim().is_empty() || !state.is_new_codex_text(2, text) {
                return Vec::new();
            }
            let base = payload
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:msg:assistant:{base}"),
                ts_ms,
                kind: ChatItemKind::AssistantText {
                    markdown: text.trim().to_owned(),
                    streaming: false,
                },
            }]
        }
        "agent_reasoning" => {
            let text = payload
                .get("text")
                .and_then(Value::as_str)
                .or_else(|| payload.get("message").and_then(Value::as_str))
                .unwrap_or("");
            if text.trim().is_empty() || !state.is_new_codex_text(3, text) {
                return Vec::new();
            }
            let base = payload
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:reason:{base}"),
                ts_ms,
                kind: ChatItemKind::Thought {
                    text: text.trim().to_owned(),
                    duration_ms: None,
                },
            }]
        }
        "exec_command_begin" => {
            let call_id = payload
                .get("call_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(seed)
                .to_owned();
            let command = payload
                .get("command")
                .map(command_to_string)
                .or_else(|| extract_command_from_input(payload))
                .unwrap_or_default();
            let summary = if command.trim().is_empty() {
                "command".to_owned()
            } else {
                truncate_chars(command.trim(), 200)
            };
            let input_preview = payload
                .get("command")
                .map(|c| truncate_chars(&c.to_string(), MAX_PREVIEW_CHARS));
            state.tools.insert(
                call_id.clone(),
                ToolMeta {
                    name: "Bash".to_owned(),
                    summary: summary.clone(),
                    input_preview: input_preview.clone(),
                    file_path: None,
                    diff_stats: None,
                    diff: None,
                },
            );
            vec![ItemDraft {
                id: format!("codex:tool:{call_id}"),
                ts_ms,
                kind: ChatItemKind::ToolCall {
                    name: "Bash".to_owned(),
                    summary,
                    input_preview,
                    output_preview: None,
                    status: ToolStatus::Running,
                    diff_stats: None,
                    file_path: None,
                    diff: None,
                },
            }]
        }
        "exec_command_end" => {
            let call_id = payload
                .get("call_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(seed)
                .to_owned();
            let mut parts = Vec::new();
            for key in ["stdout", "stderr", "aggregated_output"] {
                if let Some(value) = payload.get(key) {
                    let text = content_to_text(value);
                    if !text.trim().is_empty() {
                        parts.push(text);
                    }
                }
            }
            let output = parts.join("\n");
            let context = state.tools.get(&call_id).cloned();
            let status = codex_output_status(payload, &output);
            let summary = context
                .as_ref()
                .map(|c| c.summary.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "command".to_owned());
            let input_preview = context.as_ref().and_then(|c| c.input_preview.clone());
            let output_preview = if output.trim().is_empty() {
                None
            } else {
                Some(truncate_chars(output.trim(), MAX_PREVIEW_CHARS))
            };
            vec![ItemDraft {
                id: format!("codex:tool:{call_id}"),
                ts_ms,
                kind: ChatItemKind::ToolCall {
                    name: "Bash".to_owned(),
                    summary,
                    input_preview,
                    output_preview,
                    status,
                    diff_stats: None,
                    file_path: None,
                    diff: None,
                },
            }]
        }
        "patch_apply_begin" => parse_codex_patch_event(payload, state, seed, ts_ms, false),
        "patch_apply_end" => parse_codex_patch_event(payload, state, seed, ts_ms, true),
        "error" | "stream_error" => {
            let text = payload
                .get("message")
                .and_then(Value::as_str)
                .or_else(|| payload.get("error").and_then(Value::as_str))
                .unwrap_or("");
            if text.trim().is_empty() {
                return Vec::new();
            }
            let base = payload.get("id").and_then(Value::as_str).unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:sys:{base}"),
                ts_ms,
                kind: ChatItemKind::SystemNote {
                    text: text.trim().to_owned(),
                },
            }]
        }
        "turn_aborted" => {
            let base = payload.get("id").and_then(Value::as_str).unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:sys:{base}"),
                ts_ms,
                kind: ChatItemKind::SystemNote {
                    text: "Turn aborted".to_owned(),
                },
            }]
        }
        "token_count" => {
            if let Some(usage) =
                extract_codex_token_count(payload, state.last_model.as_deref(), ts_ms)
            {
                record_usage(state, usage);
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

fn parse_codex_item(
    payload: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let payload_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
    match payload_type {
        "message" => parse_codex_message(payload, state, seed, ts_ms),
        "reasoning" => {
            let text = codex_reasoning_text(payload);
            if text.is_empty() || !state.is_new_codex_text(3, &text) {
                return Vec::new();
            }
            let base = payload
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or(seed);
            vec![ItemDraft {
                id: format!("codex:reason:{base}"),
                ts_ms,
                kind: ChatItemKind::Thought {
                    text,
                    duration_ms: None,
                },
            }]
        }
        "function_call" | "custom_tool_call" | "local_shell_call" | "web_search_call" => {
            parse_codex_tool_call(payload, state, seed, ts_ms)
        }
        "function_call_output" | "custom_tool_call_output" => {
            parse_codex_tool_output(payload, state, seed, ts_ms)
        }
        _ => {
            if payload.get("role").is_some() && payload.get("content").is_some() {
                parse_codex_message(payload, state, seed, ts_ms)
            } else {
                Vec::new()
            }
        }
    }
}

fn parse_codex_record(
    value: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let record_type = value.get("type").and_then(Value::as_str).unwrap_or("");
    match record_type {
        "session_meta" => Vec::new(),
        "turn_context" => {
            if let Some(model) = value
                .pointer("/payload/model")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                state.last_model = Some(model.to_owned());
            }
            Vec::new()
        }
        "response_item" => {
            let payload = value.get("payload").unwrap_or(value);
            parse_codex_item(payload, state, seed, ts_ms)
        }
        "event_msg" => {
            let payload = value.get("payload").unwrap_or(value);
            parse_codex_event(payload, state, seed, ts_ms)
        }
        _ => {
            if value.get("payload").is_some() {
                Vec::new()
            } else {
                parse_codex_item(value, state, seed, ts_ms)
            }
        }
    }
}

fn parse_line(
    line_bytes: &[u8],
    line_offset: u64,
    path: &str,
    source: &mut TranscriptSource,
    state: &mut ParseState,
) -> Vec<ItemDraft> {
    let seed = format!("{}:{line_offset}", hash_hex(path));
    let value: Value = match serde_json::from_slice(line_bytes) {
        Ok(value) => value,
        Err(_) => {
            let text = String::from_utf8_lossy(line_bytes);
            return vec![ItemDraft {
                id: format!("raw:{seed}"),
                ts_ms: None,
                kind: ChatItemKind::RawFallback {
                    text: truncate_chars(text.trim(), MAX_PREVIEW_CHARS),
                },
            }];
        }
    };
    let record_source = if *source == TranscriptSource::Unknown {
        if let Some(detected) = detect_record_source(&value) {
            *source = detected;
            detected
        } else {
            TranscriptSource::Unknown
        }
    } else {
        *source
    };
    let ts_ms = parse_timestamp_ms(
        value
            .get("timestamp")
            .or_else(|| value.get("created_at")),
    );
    match record_source {
        TranscriptSource::Claude => parse_claude_record(&value, state, &seed, ts_ms),
        TranscriptSource::Codex => parse_codex_record(&value, state, &seed, ts_ms),
        TranscriptSource::Pi => parse_pi_record(&value, state, &seed, ts_ms),
        TranscriptSource::Antigravity => parse_agy_record(&value, state, &seed, ts_ms),
        TranscriptSource::OpenCode | TranscriptSource::Unknown => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Pi (`~/.pi/agent/sessions/--<encoded-cwd>--/*.jsonl`)
// ---------------------------------------------------------------------------

fn encode_pi_dir(cwd: &str) -> String {
    let norm = normalize_cwd(cwd);
    let trimmed = norm.trim_matches(['/', '\\']);
    let body: String = trimmed
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':') { '-' } else { c })
        .collect();
    format!("--{body}--")
}

fn pi_session_cwd_matches(path: &Path, normalized_cwd: &str) -> bool {
    let Ok(Some(line)) = read_first_line_bounded(path, MAX_FIRST_LINE_BYTES) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&line) else {
        return false;
    };
    value
        .get("cwd")
        .and_then(Value::as_str)
        .is_some_and(|c| normalize_cwd(c) == normalized_cwd)
}

fn collect_pi_candidates(
    sessions_root: &Path,
    cwd: &str,
    app_hint: Option<&str>,
    start_ts_ms: Option<u64>,
    map: &mut HashMap<String, TranscriptCandidate>,
) {
    let normalized_cwd = normalize_cwd(cwd);
    let encoded_dir = encode_pi_dir(&normalized_cwd);
    let dirs: Vec<PathBuf> = if sessions_root.join(&encoded_dir).is_dir() {
        vec![sessions_root.join(&encoded_dir)]
    } else {
        fs::read_dir(sessions_root)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect()
    };

    let mut budget = MAX_SCAN_FILES;
    for dir in dirs {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let dir_matches = dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == encoded_dir);
        for entry in entries.flatten() {
            if budget == 0 {
                return;
            }
            budget = budget.saturating_sub(1);
            let path = entry.path();
            if !is_jsonl_file(&path) {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mtime_ms = meta.modified().ok().map(system_time_ms);
            let cwd_match = dir_matches || pi_session_cwd_matches(&path, &normalized_cwd);
            let (score, reason) = heuristic_score(
                TranscriptSource::Pi,
                mtime_ms,
                start_ts_ms,
                app_hint,
                cwd_match,
            );
            upsert_candidate(
                map,
                TranscriptCandidate {
                    path: path.to_string_lossy().into_owned(),
                    source: TranscriptSource::Pi,
                    mtime_ms,
                    session_start_ms: None,
                    score,
                    reason,
                    size_bytes: meta.len(),
                },
            );
        }
    }
}

fn normalize_agent_tool_name(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "bash" | "shell" | "run_command" | "exec" | "exec_command" => "Bash".to_owned(),
        "read" | "read_file" | "view_file" => "Read".to_owned(),
        "edit" | "edit_file" | "replace_file_content" | "apply_patch" => "Edit".to_owned(),
        "write" | "write_file" | "write_to_file" => "Write".to_owned(),
        "grep" | "glob" | "search" | "search_web" | "find_files" => "Search".to_owned(),
        _ if raw.trim().is_empty() => "Tool".to_owned(),
        _ => raw.trim().to_owned(),
    }
}

fn line_delta_stats(old_text: &str, new_text: &str) -> Option<(u32, u32)> {
    let added = new_text.lines().count() as u32;
    let removed = old_text.lines().count() as u32;
    (added > 0 || removed > 0).then_some((added, removed))
}

fn build_generic_tool_meta(raw_name: &str, args: &Value) -> ToolMeta {
    let name = normalize_agent_tool_name(raw_name);
    let file_path = extract_file_path(args);
    let summary = args
        .get("toolSummary")
        .or_else(|| args.get("description"))
        .or_else(|| args.get("command"))
        .or_else(|| args.get("CommandLine"))
        .or_else(|| args.get("pattern"))
        .or_else(|| args.get("query"))
        .and_then(Value::as_str)
        .and_then(|s| first_line_preview(s, 140))
        .or_else(|| file_path.clone())
        .unwrap_or_else(|| name.clone());
    let input_preview = args
        .get("command")
        .or_else(|| args.get("CommandLine"))
        .and_then(Value::as_str)
        .map(|s| truncate_chars(s, MAX_PREVIEW_CHARS))
        .or_else(|| {
            if args.is_object() {
                Some(truncate_chars(&args.to_string(), MAX_PREVIEW_CHARS))
            } else {
                None
            }
        });
    let diff_stats = args
        .get("oldString")
        .or_else(|| args.get("old_string"))
        .or_else(|| args.get("oldText"))
        .or_else(|| args.get("Target"))
        .and_then(Value::as_str)
        .zip(
            args.get("newString")
                .or_else(|| args.get("new_string"))
                .or_else(|| args.get("newText"))
                .or_else(|| args.get("Replacement"))
                .and_then(Value::as_str),
        )
        .and_then(|(old_s, new_s)| line_delta_stats(old_s, new_s))
        .or_else(|| {
            args.get("content")
                .or_else(|| args.get("Content"))
                .and_then(Value::as_str)
                .map(|c| (c.lines().count() as u32, 0))
                .filter(|(a, _)| *a > 0)
        });
    let diff = generic_input_diff(&name, args);
    ToolMeta {
        name,
        summary,
        input_preview,
        file_path,
        diff_stats,
        diff,
    }
}

fn parse_pi_record(
    value: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let typ = value.get("type").and_then(Value::as_str).unwrap_or("");
    if typ != "message" {
        return Vec::new();
    }
    let Some(msg) = value.get("message") else {
        return Vec::new();
    };
    let rec_id = value.get("id").and_then(Value::as_str).unwrap_or(seed);
    let msg_ts = parse_timestamp_ms(msg.get("timestamp")).or(ts_ms);
    let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
    match role {
        "system" => Vec::new(),
        "user" => {
            let text = msg.get("content").map(content_to_text).unwrap_or_default();
            if text.trim().is_empty() {
                return Vec::new();
            }
            vec![ItemDraft {
                id: format!("pi:user:{rec_id}"),
                ts_ms: msg_ts,
                kind: ChatItemKind::UserMessage {
                    text: text.trim().to_owned(),
                    attachments: Vec::new(),
                },
            }]
        }
        "assistant" => {
            if let Some(usage) = extract_pi_usage(msg, msg_ts) {
                record_usage(state, usage);
            }
            let mut drafts = Vec::new();
            if let Some(parts) = msg.get("content").and_then(Value::as_array) {
                for (idx, part) in parts.iter().enumerate() {
                    match part.get("type").and_then(Value::as_str).unwrap_or("") {
                        "thinking" => {
                            let text = part
                                .get("thinking")
                                .or_else(|| part.get("text"))
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim();
                            if !text.is_empty() {
                                drafts.push(ItemDraft {
                                    id: format!("pi:thought:{rec_id}:{idx}"),
                                    ts_ms: msg_ts,
                                    kind: ChatItemKind::Thought {
                                        text: truncate_chars(text, MAX_PREVIEW_CHARS),
                                        duration_ms: None,
                                    },
                                });
                            }
                        }
                        "text" => {
                            let text = part
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .trim();
                            if !text.is_empty() {
                                drafts.push(ItemDraft {
                                    id: format!("pi:msg:{rec_id}:{idx}"),
                                    ts_ms: msg_ts,
                                    kind: ChatItemKind::AssistantText {
                                        markdown: text.to_owned(),
                                        streaming: false,
                                    },
                                });
                            }
                        }
                        "toolCall" => {
                            let call_id = part
                                .get("id")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                                .unwrap_or_else(|| format!("{rec_id}:{idx}"));
                            let raw_name = part
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("Tool");
                            let args = part.get("arguments").unwrap_or(&Value::Null);
                            let meta = build_generic_tool_meta(raw_name, args);
                            state.tools.insert(call_id.clone(), meta.clone());
                            drafts.push(ItemDraft {
                                id: format!("pi:tool:{call_id}"),
                                ts_ms: msg_ts,
                                kind: ChatItemKind::ToolCall {
                                    name: meta.name,
                                    summary: meta.summary,
                                    input_preview: meta.input_preview,
                                    output_preview: None,
                                    status: ToolStatus::Running,
                                    diff_stats: meta.diff_stats,
                                    file_path: meta.file_path,
                                    diff: meta.diff,
                                },
                            });
                        }
                        _ => {}
                    }
                }
            }
            drafts
        }
        "toolResult" => {
            let call_id = msg
                .get("toolCallId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(rec_id);
            let is_err = msg.get("isError").and_then(Value::as_bool).unwrap_or(false);
            let raw_name = msg
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("Tool");
            let cached = state.tools.get(call_id).cloned().unwrap_or_else(|| ToolMeta {
                name: normalize_agent_tool_name(raw_name),
                summary: normalize_agent_tool_name(raw_name),
                ..ToolMeta::default()
            });
            let out_text = msg.get("content").map(content_to_text).unwrap_or_default();
            let output_preview = (!out_text.trim().is_empty())
                .then(|| truncate_chars(out_text.trim(), MAX_PREVIEW_CHARS));
            vec![ItemDraft {
                id: format!("pi:tool:{call_id}"),
                ts_ms: msg_ts,
                kind: ChatItemKind::ToolCall {
                    name: cached.name,
                    summary: cached.summary,
                    input_preview: cached.input_preview,
                    output_preview,
                    status: if is_err {
                        ToolStatus::Error
                    } else {
                        ToolStatus::Done
                    },
                    diff_stats: cached.diff_stats,
                    file_path: cached.file_path,
                    diff: cached.diff,
                },
            }]
        }
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// Antigravity / agy (`~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript.jsonl`)
// ---------------------------------------------------------------------------

fn collect_agy_candidates(
    brain_roots: &[PathBuf],
    app_hint: Option<&str>,
    start_ts_ms: Option<u64>,
    map: &mut HashMap<String, TranscriptCandidate>,
) {
    let mut budget = MAX_SCAN_FILES;
    for root in brain_roots {
        let Ok(entries) = fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            if budget == 0 {
                return;
            }
            budget = budget.saturating_sub(1);
            let path = entry
                .path()
                .join(".system_generated")
                .join("logs")
                .join("transcript.jsonl");
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mtime_ms = meta.modified().ok().map(system_time_ms);
            let (score, reason) = heuristic_score(
                TranscriptSource::Antigravity,
                mtime_ms,
                start_ts_ms,
                app_hint,
                false,
            );
            upsert_candidate(
                map,
                TranscriptCandidate {
                    path: path.to_string_lossy().into_owned(),
                    source: TranscriptSource::Antigravity,
                    mtime_ms,
                    session_start_ms: None,
                    score,
                    reason,
                    size_bytes: meta.len(),
                },
            );
        }
    }
}

fn strip_user_request_tags(raw: &str) -> String {
    let mut text = raw.trim();
    if let Some(after) = text.split_once("<USER_REQUEST>").map(|(_, r)| r) {
        if let Some((inner, _)) = after.split_once("</USER_REQUEST>") {
            text = inner.trim();
        } else {
            text = after.trim();
        }
    } else if let Some((before, _)) = text.split_once("<ADDITIONAL_METADATA>") {
        text = before.trim();
    }
    text.to_owned()
}

fn strip_agy_tool_timestamps(raw: &str) -> &str {
    let mut rest = raw.trim_start();
    loop {
        if let Some(after) = rest
            .strip_prefix("Created At:")
            .or_else(|| rest.strip_prefix("Completed At:"))
        {
            match after.find('\n') {
                Some(nl) => {
                    rest = after[nl + 1..].trim_start();
                    continue;
                }
                None => return "",
            }
        }
        break;
    }
    rest.trim()
}

fn parse_agy_record(
    value: &Value,
    state: &mut ParseState,
    seed: &str,
    ts_ms: Option<u64>,
) -> Vec<ItemDraft> {
    let typ = value.get("type").and_then(Value::as_str).unwrap_or("");
    let step = value
        .get("step_index")
        .and_then(Value::as_u64)
        .map(|s| s.to_string())
        .unwrap_or_else(|| seed.to_owned());
    let status_str = value.get("status").and_then(Value::as_str).unwrap_or("");
    let tool_status = match status_str {
        "ERROR" | "INVALID" => ToolStatus::Error,
        "RUNNING" => ToolStatus::Running,
        _ => ToolStatus::Done,
    };

    match typ {
        "USER_INPUT" => {
            state.pending_agy_tools.clear();
            let raw = value.get("content").and_then(Value::as_str).unwrap_or("");
            let text = strip_user_request_tags(raw);
            if text.is_empty() {
                return Vec::new();
            }
            vec![ItemDraft {
                id: format!("agy:user:{step}"),
                ts_ms,
                kind: ChatItemKind::UserMessage {
                    text,
                    attachments: Vec::new(),
                },
            }]
        }
        "PLANNER_RESPONSE" => {
            let mut drafts = Vec::new();
            if let Some(thinking) = value
                .get("thinking")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                drafts.push(ItemDraft {
                    id: format!("agy:thought:{step}"),
                    ts_ms,
                    kind: ChatItemKind::Thought {
                        text: truncate_chars(thinking, MAX_PREVIEW_CHARS),
                        duration_ms: None,
                    },
                });
            }
            if let Some(content) = value
                .get("content")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                drafts.push(ItemDraft {
                    id: format!("agy:msg:{step}"),
                    ts_ms,
                    kind: ChatItemKind::AssistantText {
                        markdown: content.to_owned(),
                        streaming: false,
                    },
                });
            }
            if let Some(calls) = value.get("tool_calls").and_then(Value::as_array) {
                for (idx, tc) in calls.iter().enumerate() {
                    let raw_name = tc.get("name").and_then(Value::as_str).unwrap_or("Tool");
                    let args = tc.get("args").unwrap_or(&Value::Null);
                    let meta = build_generic_tool_meta(raw_name, args);
                    let id = format!("agy:tool:{step}:{idx}");
                    state.pending_agy_tools.push_back((id.clone(), meta.clone()));
                    drafts.push(ItemDraft {
                        id,
                        ts_ms,
                        kind: ChatItemKind::ToolCall {
                            name: meta.name,
                            summary: meta.summary,
                            input_preview: meta.input_preview,
                            output_preview: None,
                            status: tool_status.clone(),
                            diff_stats: meta.diff_stats,
                            file_path: meta.file_path,
                            diff: meta.diff,
                        },
                    });
                }
            }
            drafts
        }
        "GENERIC" => {
            // In Antigravity logs `GENERIC` records are tool execution results
            // (prefixed with `Created At:` / `Completed At:`), never assistant prose.
            let Some((id, meta)) = state.pending_agy_tools.pop_front() else {
                return Vec::new();
            };
            let raw_content = value.get("content").and_then(Value::as_str).unwrap_or("");
            let cleaned = strip_agy_tool_timestamps(raw_content);
            let output_preview = (!cleaned.is_empty())
                .then(|| truncate_chars(cleaned, MAX_PREVIEW_CHARS));
            let exit_failed = value
                .get("exit_code")
                .and_then(Value::as_i64)
                .is_some_and(|code| code != 0);
            let status = if exit_failed {
                ToolStatus::Error
            } else {
                tool_status
            };
            vec![ItemDraft {
                id,
                ts_ms,
                kind: ChatItemKind::ToolCall {
                    name: meta.name,
                    summary: meta.summary,
                    input_preview: meta.input_preview,
                    output_preview,
                    status,
                    diff_stats: meta.diff_stats,
                    file_path: meta.file_path,
                    diff: meta.diff,
                },
            }]
        }
        "ERROR_MESSAGE" => {
            let err = value
                .get("error")
                .or_else(|| value.get("content"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if err.is_empty() {
                return Vec::new();
            }
            vec![ItemDraft {
                id: format!("agy:err:{step}"),
                ts_ms,
                kind: ChatItemKind::SystemNote {
                    text: truncate_chars(err, MAX_PREVIEW_CHARS),
                },
            }]
        }
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// OpenCode v2 (`~/.local/share/opencode/opencode.db`, read-only SQLite)
// ---------------------------------------------------------------------------

fn run_readonly_sqlite_python(script: &str, args: &[&str]) -> Result<String, String> {
    let mut last_err = String::new();
    for bin in ["python3", "python"] {
        let mut cmd = std::process::Command::new(bin);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.arg("-c").arg(script).args(args);
        match cmd.output() {
            Ok(out) if out.status.success() => {
                return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
            }
            Ok(out) => {
                last_err = format!(
                    "{bin} exited {}: {}",
                    out.status.code().unwrap_or(-1),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            Err(err) => last_err = format!("{bin} launch failed: {err}"),
        }
    }
    Err(format!("opencode sqlite reader unavailable: {last_err}"))
}

#[cfg(target_os = "linux")]
fn scan_opencode_cmdline_sessions(pid: u32) -> Vec<(u32, String)> {
    let mut pids = vec![pid];
    let mut idx = 0usize;
    while idx < pids.len() && pids.len() < 64 {
        let cur = pids[idx];
        idx += 1;
        let task_dir = PathBuf::from(format!("/proc/{cur}/task"));
        if let Ok(tasks) = fs::read_dir(task_dir) {
            for task in tasks.flatten() {
                if let Ok(text) = fs::read_to_string(task.path().join("children")) {
                    for tok in text.split_whitespace() {
                        if let Ok(child) = tok.parse::<u32>()
                            && !pids.contains(&child)
                        {
                            pids.push(child);
                        }
                    }
                }
            }
        }
    }
    let mut found = Vec::new();
    for proc_pid in pids {
        let Ok(bytes) = fs::read(format!("/proc/{proc_pid}/cmdline")) else {
            continue;
        };
        let args: Vec<String> = bytes
            .split(|&b| b == 0)
            .filter(|s| !s.is_empty())
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect();
        let is_opencode = args.iter().any(|a| a.contains("opencode"));
        if !is_opencode {
            continue;
        }
        let mut i = 0usize;
        while i < args.len() {
            if matches!(args[i].as_str(), "-s" | "--session")
                && let Some(sid) = args.get(i + 1)
                && sid.starts_with("ses_")
            {
                found.push((proc_pid, sid.clone()));
                break;
            }
            if let Some(sid) = args[i].strip_prefix("--session=")
                && sid.starts_with("ses_")
            {
                found.push((proc_pid, sid.to_owned()));
                break;
            }
            i += 1;
        }
    }
    found
}

fn collect_opencode_candidates(
    db_path: &Path,
    cwd: &str,
    app_hint: Option<&str>,
    pid_hint: Option<u32>,
    start_ts_ms: Option<u64>,
    map: &mut HashMap<String, TranscriptCandidate>,
) {
    let db_str = db_path.to_string_lossy();
    let db_size = fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);

    #[cfg(target_os = "linux")]
    if let Some(pid) = pid_hint {
        for (found_pid, sid) in scan_opencode_cmdline_sessions(pid) {
            let vpath = format!("{OPENCODE_DB_PREFIX}{db_str}#{sid}");
            upsert_candidate(
                map,
                TranscriptCandidate {
                    path: vpath,
                    source: TranscriptSource::OpenCode,
                    mtime_ms: None,
                    session_start_ms: None,
                    score: 1000,
                    reason: format!("opencode cmdline -s {sid} on pid {found_pid}"),
                    size_bytes: db_size,
                },
            );
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = pid_hint;

    let norm_cwd = normalize_cwd(cwd);
    const LIST_SCRIPT: &str = r#"import sys, sqlite3, json, urllib.parse
db, cwd = sys.argv[1], sys.argv[2]
uri = "file:" + urllib.parse.quote(db, safe="/:\\") + "?mode=ro"
con = sqlite3.connect(uri, uri=True, timeout=2.0)
try:
    rows = con.execute("SELECT id, directory, time_updated, time_created FROM session_v2 WHERE directory = ? ORDER BY time_updated DESC LIMIT 10", (cwd,)).fetchall()
    if not rows:
        rows = con.execute("SELECT id, directory, time_updated, time_created FROM session_v2 ORDER BY time_updated DESC LIMIT 5").fetchall()
    out = [{"id": r[0], "dir": r[1] or "", "ts": r[2], "created": r[3]} for r in rows]
except Exception:
    rows = con.execute("SELECT id, directory, time_updated FROM session_v2 WHERE directory = ? ORDER BY time_updated DESC LIMIT 10", (cwd,)).fetchall()
    if not rows:
        rows = con.execute("SELECT id, directory, time_updated FROM session_v2 ORDER BY time_updated DESC LIMIT 5").fetchall()
    out = [{"id": r[0], "dir": r[1] or "", "ts": r[2]} for r in rows]
print(json.dumps(out))
con.close()"#;

    let Ok(stdout) = run_readonly_sqlite_python(LIST_SCRIPT, &[&db_str, &norm_cwd]) else {
        return;
    };
    let Ok(rows) = serde_json::from_str::<Vec<Value>>(&stdout) else {
        return;
    };
    for row in rows {
        let Some(sid) = row.get("id").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            continue;
        };
        let dir = row.get("dir").and_then(Value::as_str).unwrap_or("");
        let cwd_match = !norm_cwd.is_empty() && normalize_cwd(dir) == norm_cwd;
        let mtime_ms = parse_timestamp_ms(row.get("ts"));
        let session_start_ms = parse_timestamp_ms(row.get("created"));
        let (score, reason) = heuristic_score(
            TranscriptSource::OpenCode,
            mtime_ms,
            start_ts_ms,
            app_hint,
            cwd_match,
        );
        let vpath = format!("{OPENCODE_DB_PREFIX}{db_str}#{sid}");
        upsert_candidate(
            map,
            TranscriptCandidate {
                path: vpath,
                source: TranscriptSource::OpenCode,
                mtime_ms,
                session_start_ms,
                score,
                reason,
                size_bytes: db_size,
            },
        );
    }
}

fn parse_opencode_messages_json(
    session_id: &str,
    rows: &[Value],
    after_seq: u64,
) -> (Vec<ItemDraft>, u64, Option<ContextUsage>) {
    let mut drafts = Vec::new();
    let mut max_seq = after_seq;
    let mut latest_usage = None;

    for row in rows {
        let seq = row.get("seq").and_then(Value::as_u64).unwrap_or(0);
        if seq > max_seq {
            max_seq = seq;
        }
        let msg_id = row
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("msg");
        let msg_type = row.get("type").and_then(Value::as_str).unwrap_or("");
        let ts_ms = parse_timestamp_ms(row.get("ts"));
        let data = row.get("data").unwrap_or(&Value::Null);

        match msg_type {
            "user" => {
                let text = data
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let attachments: Vec<String> = data
                    .get("files")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|f| {
                                f.get("name")
                                    .or_else(|| f.get("path"))
                                    .and_then(Value::as_str)
                                    .or_else(|| f.as_str())
                                    .map(str::to_owned)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if !text.is_empty() || !attachments.is_empty() {
                    drafts.push(ItemDraft {
                        id: format!("oc:{session_id}:user:{msg_id}"),
                        ts_ms,
                        kind: ChatItemKind::UserMessage {
                            text: text.to_owned(),
                            attachments,
                        },
                    });
                }
            }
            "assistant" => {
                if let Some(usage) = extract_opencode_usage(data, ts_ms) {
                    latest_usage = Some(usage);
                }
                if let Some(parts) = row.get("parts").and_then(Value::as_array) {
                    for part in parts {
                        let ordinal = part.get("ordinal").and_then(Value::as_u64).unwrap_or(0);
                        let pdata = part.get("data").unwrap_or(&Value::Null);
                        let ptype = part
                            .get("type")
                            .and_then(Value::as_str)
                            .or_else(|| pdata.get("type").and_then(Value::as_str))
                            .unwrap_or("");
                        match ptype {
                            "reasoning" => {
                                let text = pdata
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim();
                                let duration_ms = pdata
                                    .pointer("/time/created")
                                    .and_then(Value::as_u64)
                                    .zip(pdata.pointer("/time/completed").and_then(Value::as_u64))
                                    .map(|(s, e)| e.saturating_sub(s));
                                if !text.is_empty() {
                                    drafts.push(ItemDraft {
                                        id: format!("oc:{session_id}:thought:{msg_id}:{ordinal}"),
                                        ts_ms,
                                        kind: ChatItemKind::Thought {
                                            text: truncate_chars(text, MAX_PREVIEW_CHARS),
                                            duration_ms,
                                        },
                                    });
                                }
                            }
                            "text" => {
                                let text = pdata
                                    .get("text")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .trim();
                                if !text.is_empty() {
                                    drafts.push(ItemDraft {
                                        id: format!("oc:{session_id}:msg:{msg_id}:{ordinal}"),
                                        ts_ms,
                                        kind: ChatItemKind::AssistantText {
                                            markdown: text.to_owned(),
                                            streaming: false,
                                        },
                                    });
                                }
                            }
                            "tool" => {
                                let raw_name = pdata
                                    .get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("Tool");
                                let call_id = pdata
                                    .get("id")
                                    .or_else(|| part.get("call_id"))
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| format!("{msg_id}:{ordinal}"));
                                let state_obj = pdata.get("state").unwrap_or(&Value::Null);
                                let input_obj = state_obj.get("input").unwrap_or(&Value::Null);
                                let meta = build_generic_tool_meta(raw_name, input_obj);
                                let status = match state_obj
                                    .get("status")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                {
                                    "completed" => ToolStatus::Done,
                                    "error" => ToolStatus::Error,
                                    _ => ToolStatus::Running,
                                };
                                let output_preview = state_obj
                                    .get("content")
                                    .map(content_to_text)
                                    .filter(|s| !s.trim().is_empty())
                                    .or_else(|| {
                                        state_obj
                                            .get("output")
                                            .and_then(Value::as_str)
                                            .filter(|s| !s.trim().is_empty())
                                            .map(str::to_owned)
                                    })
                                    .or_else(|| {
                                        state_obj
                                            .get("error")
                                            .and_then(Value::as_str)
                                            .filter(|s| !s.trim().is_empty())
                                            .map(str::to_owned)
                                    })
                                    .map(|s| truncate_chars(s.trim(), MAX_PREVIEW_CHARS));
                                drafts.push(ItemDraft {
                                    id: format!("oc:{session_id}:tool:{call_id}"),
                                    ts_ms,
                                    kind: ChatItemKind::ToolCall {
                                        name: meta.name,
                                        summary: meta.summary,
                                        input_preview: meta.input_preview,
                                        output_preview,
                                        status,
                                        diff_stats: meta.diff_stats,
                                        file_path: meta.file_path,
                                        diff: meta.diff,
                                    },
                                });
                            }
                            _ => {}
                        }
                    }
                }
            }
            "system" => {
                let text = data
                    .get("text")
                    .or_else(|| data.get("description"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                if !text.is_empty() {
                    drafts.push(ItemDraft {
                        id: format!("oc:{session_id}:sys:{msg_id}"),
                        ts_ms,
                        kind: ChatItemKind::SystemNote {
                            text: truncate_chars(text, MAX_PREVIEW_CHARS),
                        },
                    });
                }
            }
            "compaction" => {
                if let Some(summary) = data
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    drafts.push(ItemDraft {
                        id: format!("oc:{session_id}:compact:{msg_id}"),
                        ts_ms,
                        kind: ChatItemKind::SystemNote {
                            text: format!("上下文已压缩：{}", truncate_chars(summary, 280)),
                        },
                    });
                }
            }
            _ => {}
        }
    }

    (drafts, max_seq, latest_usage)
}

fn tail_opencode_db(
    virtual_path: &str,
    db_path: &str,
    session_id: &str,
    cursor: Option<&TranscriptCursor>,
    max_items: usize,
) -> Result<TranscriptTailResult, String> {
    if !Path::new(db_path).is_file() {
        return Err(format!("opencode db not found: `{db_path}`"));
    }
    let mut cur = match cursor {
        Some(existing) if existing.path == virtual_path || existing.path.is_empty() => {
            TranscriptCursor {
                path: virtual_path.to_owned(),
                ..existing.clone()
            }
        }
        _ => TranscriptCursor::new(virtual_path),
    };
    let after_seq = cur.offset;
    let limit = max_items.clamp(1, 500);

    const TAIL_SCRIPT: &str = r#"import sys, sqlite3, json, urllib.parse
db, sid, after_seq, limit = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
uri = "file:" + urllib.parse.quote(db, safe="/:\\") + "?mode=ro"
con = sqlite3.connect(uri, uri=True, timeout=2.0)
if after_seq == 0:
    msgs = con.execute("SELECT id, type, seq, time_created, data FROM (SELECT id, type, seq, time_created, data FROM session_message WHERE session_id = ? ORDER BY seq DESC LIMIT ?) ORDER BY seq ASC", (sid, limit)).fetchall()
else:
    msgs = con.execute("SELECT id, type, seq, time_created, data FROM session_message WHERE session_id = ? AND seq > ? ORDER BY seq ASC LIMIT ?", (sid, after_seq, limit)).fetchall()
out = []
for mid, mtype, seq, ts, raw in msgs:
    data = json.loads(raw) if raw else {}
    parts = []
    if mtype == "assistant":
        for pord, ptype, cid, praw in con.execute("SELECT ordinal, type, call_id, data FROM session_part WHERE message_id = ? ORDER BY ordinal ASC", (mid,)).fetchall():
            parts.append({"ordinal": pord, "type": ptype, "call_id": cid, "data": json.loads(praw) if praw else {}})
    out.append({"id": mid, "type": mtype, "seq": seq, "ts": ts, "data": data, "parts": parts})
print(json.dumps(out, ensure_ascii=False))
con.close()"#;

    let stdout = run_readonly_sqlite_python(
        TAIL_SCRIPT,
        &[db_path, session_id, &after_seq.to_string(), &limit.to_string()],
    )?;
    let rows: Vec<Value> = serde_json::from_str(&stdout)
        .map_err(|e| format!("opencode sqlite output parse failed: {e}"))?;
    let (drafts, new_offset, context_usage) =
        parse_opencode_messages_json(session_id, &rows, after_seq);

    let mut items = Vec::with_capacity(drafts.len());
    for draft in drafts {
        if cur.next_seq == 0 {
            cur.next_seq = 1;
        }
        items.push(ChatItem {
            id: draft.id,
            seq: cur.next_seq,
            ts_ms: draft.ts_ms,
            kind: draft.kind,
        });
        cur.next_seq += 1;
    }
    cur.offset = new_offset;
    cur.path = virtual_path.to_owned();

    Ok(TranscriptTailResult {
        items,
        cursor: cur,
        truncated_reset: false,
        source: TranscriptSource::OpenCode,
        context_usage,
    })
}

/// Incrementally read new complete JSONL lines from `path` after `cursor`.
///
/// Only complete lines (terminated by `\n`) are consumed; a trailing partial
/// line stays unread for the next call. At most one bounded read chunk is read
/// per call.
pub fn tail_events(
    path: &str,
    cursor: Option<&TranscriptCursor>,
    max_items: usize,
) -> Result<TranscriptTailResult, String> {
    if let Some((db_path, session_id)) = parse_opencode_virtual_path(path) {
        return tail_opencode_db(path, db_path, session_id, cursor, max_items);
    }
    let file_path = Path::new(path);
    let meta = fs::metadata(file_path)
        .map_err(|e| format!("transcript metadata `{path}` failed: {e}"))?;
    if !meta.is_file() {
        return Err(format!("transcript path is not a file: `{path}`"));
    }
    let file_len = meta.len();
    let file_id = file_identity(&meta);
    let first_line_hash = read_first_line_hash(file_path)
        .map_err(|e| format!("transcript first line `{path}` failed: {e}"))?;
    let mut source = sniff_source_file(file_path);
    let mut cur = match cursor {
        Some(existing) if existing.path == path || existing.path.is_empty() => TranscriptCursor {
            path: path.to_owned(),
            ..existing.clone()
        },
        _ => TranscriptCursor::new(path),
    };

    let mut truncated_reset = false;
    let mut reset = false;
    if cur.offset > 0 {
        if file_len < cur.offset {
            reset = true;
        }
        if let (Some(old), Some(new)) = (cur.inode_or_id.as_deref(), file_id.as_deref())
            && old != new
        {
            reset = true;
        }
        if let (Some(old), Some(new)) =
            (cur.first_line_hash.as_deref(), first_line_hash.as_deref())
            && old != new
        {
            reset = true;
        }
    }
    if reset {
        cur.offset = 0;
        cur.next_seq = 0;
        truncated_reset = true;
    }
    cur.path = path.to_owned();
    cur.inode_or_id = file_id;
    cur.first_line_hash = first_line_hash;
    if cur.offset > file_len {
        cur.offset = file_len;
    }

    let remaining = file_len.saturating_sub(cur.offset);
    let read_cap = remaining.min(MAX_READ_BYTES as u64) as usize;
    let mut buffer = vec![0u8; read_cap];
    let mut filled = 0usize;
    if read_cap > 0 {
        let mut file =
            File::open(file_path).map_err(|e| format!("transcript open `{path}` failed: {e}"))?;
        file.seek(SeekFrom::Start(cur.offset))
            .map_err(|e| format!("transcript seek `{path}` failed: {e}"))?;
        while filled < read_cap {
            match file.read(&mut buffer[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) => return Err(format!("transcript read `{path}` failed: {e}")),
            }
        }
    }
    buffer.truncate(filled);

    let limit = max_items.max(1);
    let mut items = Vec::new();
    let mut state = ParseState::default();
    let mut consumed = 0usize;
    let mut line_start = 0usize;
    while line_start < buffer.len() {
        let Some(relative_newline) = buffer[line_start..].iter().position(|&b| b == b'\n') else {
            break;
        };
        let line_end = line_start + relative_newline + 1;
        let line_offset = cur.offset + consumed as u64;
        let trimmed = trim_ascii(&buffer[line_start..line_start + relative_newline]);
        if !trimmed.is_empty() {
            let drafts = parse_line(trimmed, line_offset, path, &mut source, &mut state);
            for draft in drafts {
                if cur.next_seq == 0 {
                    cur.next_seq = 1;
                }
                items.push(ChatItem {
                    id: draft.id,
                    seq: cur.next_seq,
                    ts_ms: draft.ts_ms,
                    kind: draft.kind,
                });
                cur.next_seq += 1;
            }
        }
        consumed = line_end;
        line_start = line_end;
        if items.len() >= limit {
            break;
        }
    }
    cur.offset = cur.offset.saturating_add(consumed as u64);

    Ok(TranscriptTailResult {
        items,
        cursor: cur,
        truncated_reset,
        source,
        context_usage: state.latest_usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "neo-yard-transcript-{tag}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        fn path_for(&self, relative: &str) -> PathBuf {
            let path = self.path.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create parent dir");
            }
            path
        }

        fn write(&self, relative: &str, content: &str) -> PathBuf {
            let path = self.path_for(relative);
            fs::write(&path, content).expect("write temp file");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn append(path: &Path, content: &str) {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(path)
            .expect("open append");
        file.write_all(content.as_bytes()).expect("append");
    }

    fn tail(path: &Path, cursor: Option<&TranscriptCursor>, max_items: usize) -> TranscriptTailResult {
        tail_events(&path.to_string_lossy(), cursor, max_items).expect("tail_events")
    }

    #[test]
    fn claude_streaming_tool_blocks_and_unknown_fallback() {
        let tmp = TempDir::new("claude");
        let lines = [
            json!({
                "type": "user",
                "uuid": "u1",
                "timestamp": "2026-12-30T10:00:00.000Z",
                "sessionId": "s1",
                "message": { "role": "user", "content": "Fix the bug" }
            })
            .to_string(),
            json!({
                "type": "assistant",
                "uuid": "a1",
                "timestamp": "2026-12-30T10:00:01.500Z",
                "message": {
                    "id": "msg_1",
                    "role": "assistant",
                    "content": [
                        { "type": "thinking", "thinking": "Let me check the file" },
                        { "type": "text", "text": "I will edit it." },
                        {
                            "type": "tool_use",
                            "id": "toolu_1",
                            "name": "Edit",
                            "input": {
                                "file_path": "src/main.rs",
                                "old_string": "a\nb",
                                "new_string": "a\nc\nd"
                            }
                        }
                    ]
                }
            })
            .to_string(),
            json!({
                "type": "user",
                "uuid": "u2",
                "timestamp": "2026-12-30T10:00:02.000Z",
                "message": {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "toolu_1",
                            "content": "Updated",
                            "is_error": false
                        }
                    ]
                },
                "toolUseResult": {
                    "filePath": "src/main.rs",
                    "structuredPatch": [
                        { "lines": [" ctx", "-old", "+new1", "+new2"] }
                    ]
                }
            })
            .to_string(),
            json!({
                "type": "assistant",
                "uuid": "a2",
                "timestamp": "2026-12-30T10:00:03.000Z",
                "message": {
                    "id": "msg_2",
                    "role": "assistant",
                    "content": [{ "type": "mystery_block", "foo": 1 }]
                }
            })
            .to_string(),
            json!({
                "type": "system",
                "uuid": "sys1",
                "timestamp": "2026-12-30T10:00:04.000Z",
                "content": "Conversation compacted"
            })
            .to_string(),
        ];
        let path = tmp.write("claude-session.jsonl", &(lines.join("\n") + "\n"));

        let result = tail(&path, None, 200);
        assert_eq!(result.source, TranscriptSource::Claude);
        assert!(!result.truncated_reset);
        assert_eq!(result.items.len(), 7);
        for (index, item) in result.items.iter().enumerate() {
            assert_eq!(item.seq, index as u64 + 1);
            assert!(item.ts_ms.is_some());
        }
        assert_eq!(
            result.items[0].kind,
            ChatItemKind::UserMessage {
                text: "Fix the bug".into(),
                attachments: vec![],
            }
        );
        assert!(matches!(
            &result.items[1].kind,
            ChatItemKind::Thought { text, .. } if text == "Let me check the file"
        ));
        assert!(matches!(
            &result.items[2].kind,
            ChatItemKind::AssistantText { markdown, streaming: false } if markdown == "I will edit it."
        ));
        match &result.items[3].kind {
            ChatItemKind::ToolCall {
                name,
                summary,
                status,
                diff_stats,
                file_path,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(summary, "src/main.rs");
                assert_eq!(*status, ToolStatus::Running);
                assert_eq!(*diff_stats, Some((3, 2)));
                assert_eq!(file_path.as_deref(), Some("src/main.rs"));
            }
            other => panic!("unexpected item 3: {other:?}"),
        }
        let tool_use_id = result.items[3].id.clone();
        match &result.items[4].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                output_preview,
                diff_stats,
                file_path,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(*status, ToolStatus::Done);
                assert_eq!(output_preview.as_deref(), Some("Updated"));
                assert_eq!(*diff_stats, Some((2, 1)));
                assert_eq!(file_path.as_deref(), Some("src/main.rs"));
            }
            other => panic!("unexpected item 4: {other:?}"),
        }
        assert_eq!(result.items[4].id, tool_use_id);
        assert!(matches!(
            &result.items[5].kind,
            ChatItemKind::RawFallback { text } if text.contains("mystery_block")
        ));
        assert!(matches!(
            &result.items[6].kind,
            ChatItemKind::SystemNote { text } if text == "Conversation compacted"
        ));
        assert_eq!(result.cursor.offset, fs::metadata(&path).unwrap().len());
        assert_eq!(result.cursor.next_seq, 8);
        assert!(result.cursor.first_line_hash.is_some());

        let again = tail(&path, Some(&result.cursor), 200);
        assert!(again.items.is_empty());
        assert!(!again.truncated_reset);
        assert_eq!(again.cursor.offset, result.cursor.offset);
        assert_eq!(again.cursor.next_seq, 8);
    }

    #[test]
    fn codex_rollout_messages_tools_and_patch() {
        let tmp = TempDir::new("codex");
        let lines = [
            json!({
                "timestamp": "2026-12-30T11:00:00.000Z",
                "type": "session_meta",
                "payload": { "id": "sess1", "cwd": "/repo", "originator": "codex_cli_rs" }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:01.000Z",
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": "Add a patch" }]
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:01.100Z",
                "type": "event_msg",
                "payload": { "type": "user_message", "message": "Add a patch", "images": [] }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:02.000Z",
                "type": "response_item",
                "payload": {
                    "type": "reasoning",
                    "summary": [{ "type": "summary_text", "text": "Need to update file" }]
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:03.000Z",
                "type": "response_item",
                "payload": {
                    "type": "custom_tool_call",
                    "name": "apply_patch",
                    "call_id": "call_patch_1",
                    "input": "*** Begin Patch\n*** Update File: src/lib.rs\n@@\n-old\n+new\n+extra\n*** End Patch\n"
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:04.000Z",
                "type": "response_item",
                "payload": {
                    "type": "custom_tool_call_output",
                    "call_id": "call_patch_1",
                    "output": "Success. Updated the following files:\nM src/lib.rs\n"
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:05.000Z",
                "type": "response_item",
                "payload": {
                    "type": "function_call",
                    "name": "shell",
                    "call_id": "call_shell_1",
                    "arguments": "{\"command\":[\"bash\",\"-lc\",\"cargo test\"]}"
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:06.000Z",
                "type": "response_item",
                "payload": {
                    "type": "function_call_output",
                    "call_id": "call_shell_1",
                    "output": "Process exited with code 0\nOutput:\nok"
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:07.000Z",
                "type": "event_msg",
                "payload": {
                    "type": "patch_apply_begin",
                    "call_id": "call_patch_2",
                    "changes": {
                        "/repo/src/a.rs": {
                            "update": {
                                "unified_diff": "@@ -1 +1 @@\n-old\n+new\n"
                            }
                        }
                    }
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:08.000Z",
                "type": "event_msg",
                "payload": {
                    "type": "patch_apply_end",
                    "call_id": "call_patch_2",
                    "success": true,
                    "stdout": "Done",
                    "changes": {
                        "/repo/src/a.rs": {
                            "update": {
                                "unified_diff": "@@ -1 +1 @@\n-old\n+new\n"
                            }
                        }
                    }
                }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:09.000Z",
                "type": "event_msg",
                "payload": { "type": "agent_message", "message": "Done." }
            })
            .to_string(),
            json!({
                "timestamp": "2026-12-30T11:00:09.100Z",
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": "Done." }]
                }
            })
            .to_string(),
        ];
        let path = tmp.write(
            "sessions/2026/12/30/rollout-2026-12-30T11-00-00-abc.jsonl",
            &(lines.join("\n") + "\n"),
        );

        let result = tail(&path, None, 200);
        assert_eq!(result.source, TranscriptSource::Codex);
        assert_eq!(result.items.len(), 9);
        assert_eq!(
            result.items[0].kind,
            ChatItemKind::UserMessage {
                text: "Add a patch".into(),
                attachments: vec![],
            }
        );
        assert!(matches!(
            &result.items[1].kind,
            ChatItemKind::Thought { text, .. } if text == "Need to update file"
        ));
        let patch_call_id = result.items[2].id.clone();
        match &result.items[2].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                file_path,
                diff_stats,
                diff,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(*status, ToolStatus::Running);
                assert_eq!(file_path.as_deref(), Some("src/lib.rs"));
                assert_eq!(*diff_stats, Some((2, 1)));
                assert!(diff.as_deref().is_some_and(|d| d.contains("+") && d.contains("-")));
            }
            other => panic!("unexpected patch call: {other:?}"),
        }
        match &result.items[3].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                output_preview,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(*status, ToolStatus::Done);
                assert!(output_preview.as_deref().unwrap().contains("Success"));
            }
            other => panic!("unexpected patch output: {other:?}"),
        }
        assert_eq!(result.items[3].id, patch_call_id);
        match &result.items[4].kind {
            ChatItemKind::ToolCall {
                name,
                summary,
                status,
                ..
            } => {
                assert_eq!(name, "Bash");
                assert!(summary.contains("cargo test"));
                assert_eq!(*status, ToolStatus::Running);
            }
            other => panic!("unexpected shell call: {other:?}"),
        }
        match &result.items[5].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                output_preview,
                ..
            } => {
                assert_eq!(name, "Bash");
                assert_eq!(*status, ToolStatus::Done);
                assert!(output_preview.as_deref().unwrap().contains("exited with code 0"));
            }
            other => panic!("unexpected shell output: {other:?}"),
        }
        match &result.items[6].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                file_path,
                diff_stats,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(*status, ToolStatus::Running);
                assert_eq!(file_path.as_deref(), Some("/repo/src/a.rs"));
                assert_eq!(*diff_stats, Some((1, 1)));
            }
            other => panic!("unexpected event patch begin: {other:?}"),
        }
        match &result.items[7].kind {
            ChatItemKind::ToolCall {
                name,
                status,
                output_preview,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(*status, ToolStatus::Done);
                assert_eq!(output_preview.as_deref(), Some("Done"));
            }
            other => panic!("unexpected event patch end: {other:?}"),
        }
        assert_eq!(
            result.items[8].kind,
            ChatItemKind::AssistantText {
                markdown: "Done.".into(),
                streaming: false,
            }
        );
    }

    #[test]
    fn half_line_buffering_and_incremental_offsets() {
        let tmp = TempDir::new("incremental");
        let first = json!({
            "type": "user",
            "uuid": "u1",
            "message": { "role": "user", "content": "hi" }
        })
        .to_string();
        let second = json!({
            "type": "assistant",
            "uuid": "a1",
            "message": {
                "id": "m1",
                "role": "assistant",
                "content": [{ "type": "text", "text": "hello" }]
            }
        })
        .to_string();
        let split = second.len() / 2;
        let path = tmp.write(
            "stream.jsonl",
            &format!("{first}\n{}", &second[..split]),
        );

        let first_result = tail(&path, None, 100);
        assert_eq!(first_result.items.len(), 1);
        assert_eq!(first_result.cursor.offset as usize, first.len() + 1);
        assert_eq!(first_result.cursor.next_seq, 2);

        append(&path, &format!("{}\n", &second[split..]));
        let second_result = tail(&path, Some(&first_result.cursor), 100);
        assert_eq!(second_result.items.len(), 1);
        assert_eq!(second_result.items[0].seq, 2);
        assert_eq!(second_result.items[0].id, "claude:msg:m1:0:text");
        assert_eq!(
            second_result.cursor.offset,
            fs::metadata(&path).unwrap().len()
        );

        let third = json!({
            "type": "system",
            "uuid": "sys1",
            "content": "note"
        })
        .to_string();
        let fourth = json!({
            "type": "user",
            "uuid": "u2",
            "message": { "role": "user", "content": "next" }
        })
        .to_string();
        append(&path, &format!("{third}\n{fourth}\n"));

        let limited = tail(&path, Some(&second_result.cursor), 1);
        assert_eq!(limited.items.len(), 1);
        assert!(matches!(&limited.items[0].kind, ChatItemKind::SystemNote { .. }));
        assert_eq!(limited.items[0].seq, 3);
        assert_eq!(limited.cursor.next_seq, 4);

        let rest = tail(&path, Some(&limited.cursor), 100);
        assert_eq!(rest.items.len(), 1);
        assert_eq!(rest.items[0].seq, 4);
        assert!(matches!(
            &rest.items[0].kind,
            ChatItemKind::UserMessage { text, .. } if text == "next"
        ));
    }

    #[test]
    fn truncation_and_first_line_change_signal_reset() {
        let tmp = TempDir::new("rotate");
        let line_a = json!({
            "type": "user",
            "uuid": "a",
            "message": { "role": "user", "content": "alpha" }
        })
        .to_string();
        let line_b = json!({
            "type": "assistant",
            "uuid": "b",
            "message": { "id": "b1", "role": "assistant", "content": [{ "type": "text", "text": "beta" }] }
        })
        .to_string();
        let path = tmp.write("rotate.jsonl", &format!("{line_a}\n{line_b}\n"));
        let first = tail(&path, None, 100);
        assert_eq!(first.items.len(), 2);
        assert_eq!(first.cursor.next_seq, 3);

        // Truncate to a shorter file with a different first line.
        let line_c = json!({
            "type": "user",
            "uuid": "c",
            "message": { "role": "user", "content": "gamma" }
        })
        .to_string();
        fs::write(&path, format!("{line_c}\n")).expect("overwrite shorter");
        let reset = tail(&path, Some(&first.cursor), 100);
        assert!(reset.truncated_reset);
        assert_eq!(reset.items.len(), 1);
        assert_eq!(reset.items[0].seq, 1);
        assert_eq!(
            reset.items[0].kind,
            ChatItemKind::UserMessage {
                text: "gamma".into(),
                attachments: vec![],
            }
        );

        // Same file length but different first line must also reset via hash.
        let line_d = json!({
            "type": "user",
            "uuid": "d",
            "message": { "role": "user", "content": "delta" }
        })
        .to_string();
        fs::write(&path, format!("{line_d}\n")).expect("overwrite same length");
        let hash_reset = tail(&path, Some(&reset.cursor), 100);
        assert!(hash_reset.truncated_reset);
        assert_eq!(hash_reset.items.len(), 1);
        assert!(matches!(
            &hash_reset.items[0].kind,
            ChatItemKind::UserMessage { text, .. } if text == "delta"
        ));
    }

    #[test]
    fn unknown_block_and_malformed_line_fall_back_to_raw() {
        let tmp = TempDir::new("fallback");
        let unknown = json!({
            "type": "assistant",
            "uuid": "u1",
            "message": {
                "id": "m1",
                "role": "assistant",
                "content": [{ "type": "future_block", "payload": { "x": 1 } }]
            }
        })
        .to_string();
        let path = tmp.write("fallback.jsonl", &format!("{unknown}\n{{not json\n"));
        let result = tail(&path, None, 100);
        assert_eq!(result.source, TranscriptSource::Claude);
        assert_eq!(result.items.len(), 2);
        assert!(matches!(
            &result.items[0].kind,
            ChatItemKind::RawFallback { text } if text.contains("future_block")
        ));
        assert!(matches!(
            &result.items[1].kind,
            ChatItemKind::RawFallback { text } if text.contains("not json")
        ));
    }

    fn set_mtime(path: &Path, ms: u64) {
        let time = UNIX_EPOCH + Duration::from_millis(ms);
        let file = fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open for mtime");
        file.set_modified(time).expect("set mtime");
    }

    #[test]
    fn candidate_matching_scores_and_sorts_candidates() {
        let tmp = TempDir::new("candidates");
        let cwd = "/home/alice/my_app";
        let encoded = encode_claude_dir_alnum(cwd);
        assert_eq!(encoded, "-home-alice-my-app");
        let claude_path = tmp.write(
            &format!(".claude/projects/{encoded}/session.jsonl"),
            "{}\n",
        );
        let codex_path = tmp.write(
            ".codex/sessions/2026/12/30/rollout-2026-12-30T11-00-00-abc.jsonl",
            &format!(
                "{}\n",
                json!({
                    "type": "session_meta",
                    "payload": { "cwd": cwd }
                })
            ),
        );
        let start_ms = 1_800_000_000_000u64;
        set_mtime(&claude_path, start_ms + 5_000);
        set_mtime(&codex_path, start_ms - 10 * 24 * 60 * 60 * 1000);

        let claude_projects = tmp.path.join(".claude").join("projects");
        let codex_sessions = tmp.path.join(".codex").join("sessions");
        let candidates = match_candidates_from(
            Some(&claude_projects),
            Some(&codex_sessions),
            cwd,
            Some("claude-code"),
            None,
            Some(start_ms),
        );
        assert_eq!(candidates.len(), 2);
        assert_eq!(
            candidates[0].path.replace('\\', "/"),
            claude_path.to_string_lossy().replace('\\', "/")
        );
        assert_eq!(candidates[0].source, TranscriptSource::Claude);
        assert_eq!(candidates[0].size_bytes, fs::metadata(&claude_path).unwrap().len());
        assert!(candidates[0].score > candidates[1].score);
        assert!(candidates[0].reason.contains("app hint matches"));
        assert!(candidates[0].reason.contains("mtime within 5s of start"));
        assert_eq!(candidates[1].source, TranscriptSource::Codex);
        assert!(candidates[1].reason.contains("session cwd matches"));
        assert!(candidates[1].reason.contains("app hint differs"));
    }

    #[test]
    fn match_candidates_skips_known_shell_hints() {
        for hint in ["bash", "zsh", "fish", "pwsh", "powershell", "cmd"] {
            let candidates = match_candidates("/home/u/repo", Some(hint), None, None);
            assert!(
                candidates.is_empty(),
                "shell hint {hint} must not scan transcript dirs"
            );
        }
    }

    #[test]
    fn candidate_matching_exposes_transcript_session_start_timestamp() {
        let tmp = TempDir::new("session-start");
        let cwd = "/home/alice/my_app";
        let encoded = encode_claude_dir_alnum(cwd);
        let lines = [
            json!({"type": "summary", "summary": "older summary"}).to_string(),
            json!({
                "type": "user",
                "cwd": cwd,
                "sessionId": "s1",
                "timestamp": "2026-12-30T10:00:00.000Z",
                "message": {"role": "user", "content": "hello"}
            })
            .to_string(),
        ]
        .join("\n")
            + "\n";
        let claude_path = tmp.write(
            &format!(".claude/projects/{encoded}/session.jsonl"),
            &lines,
        );
        // mtime is unrelated to the conversation start; matching must use the
        // first timestamped record so same-cwd sessions stay isolated.
        set_mtime(&claude_path, 1_900_000_000_000);
        let candidates = match_candidates_from(
            Some(&tmp.path.join(".claude").join("projects")),
            None,
            cwd,
            Some("claude-code"),
            None,
            Some(1_800_000_000_000),
        );
        assert_eq!(candidates.len(), 1);
        let expected = parse_iso8601_ms("2026-12-30T10:00:00.000Z").unwrap();
        assert_eq!(candidates[0].session_start_ms, Some(expected));
        assert_ne!(candidates[0].mtime_ms, Some(expected));
    }

    #[test]
    fn pi_transcript_parses_user_thinking_tool_and_result() {
        let tmp = TempDir::new("pi");
        let cwd = "/home/demo";
        let encoded = encode_pi_dir(cwd);
        assert_eq!(encoded, "--home-demo--");
        let lines = [
            json!({"type":"session","version":1,"id":"s1","timestamp":"2026-12-30T10:00:00Z","cwd":cwd}).to_string(),
            json!({"type":"model_change","id":"m0","provider":"magpie","modelId":"group/dsf4.1"}).to_string(),
            json!({"type":"message","id":"sys1","message":{"role":"system","content":"big prompt"}}).to_string(),
            json!({"type":"message","id":"u1","message":{"role":"user","content":[{"type":"text","text":"fix bug"}],"timestamp":1798645200000u64}}).to_string(),
            json!({"type":"message","id":"a1","message":{"role":"assistant","content":[
                {"type":"thinking","thinking":"inspecting code"},
                {"type":"text","text":"Checking file."},
                {"type":"toolCall","id":"c1","name":"edit","arguments":{"path":"src/lib.rs","oldText":"a\n","newText":"b\nc\n"}}
            ],"timestamp":1798645201000u64}}).to_string(),
            json!({"type":"message","id":"tr1","message":{"role":"toolResult","toolCallId":"c1","toolName":"edit","isError":false,"content":[{"type":"text","text":"updated ok"}],"timestamp":1798645202000u64}}).to_string(),
        ]
        .join("\n")
            + "\n";
        let path = tmp.write(&format!(".pi/agent/sessions/{encoded}/ses.jsonl"), &lines);
        let res = tail(&path, None, 100);
        assert_eq!(res.source, TranscriptSource::Pi);
        assert_eq!(res.items.len(), 5);
        assert!(matches!(&res.items[0].kind, ChatItemKind::UserMessage { text, .. } if text == "fix bug"));
        assert!(matches!(&res.items[1].kind, ChatItemKind::Thought { text, .. } if text == "inspecting code"));
        assert!(matches!(&res.items[2].kind, ChatItemKind::AssistantText { markdown, .. } if markdown == "Checking file."));
        assert!(matches!(&res.items[3].kind, ChatItemKind::ToolCall { name, status: ToolStatus::Running, diff_stats: Some((2, 1)), file_path: Some(fp), diff: Some(d), .. } if name == "Edit" && fp == "src/lib.rs" && d.contains("+") && d.contains("-")));
        assert!(matches!(&res.items[4].kind, ChatItemKind::ToolCall { name, status: ToolStatus::Done, output_preview: Some(out), .. } if name == "Edit" && out == "updated ok"));
        assert_eq!(res.items[3].id, res.items[4].id);

        let mut map = HashMap::new();
        collect_pi_candidates(&tmp.path.join(".pi/agent/sessions"), cwd, Some("pi"), None, &mut map);
        assert_eq!(map.len(), 1);
        let cand = map.values().next().unwrap();
        assert_eq!(cand.source, TranscriptSource::Pi);
        assert!(cand.reason.contains("session cwd matches"));
        assert!(cand.reason.contains("app hint matches"));
    }

    #[test]
    fn agy_transcript_strips_tags_and_parses_planner_tools() {
        let tmp = TempDir::new("agy");
        let lines = [
            json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","created_at":"2026-12-30T10:00:00Z","content":"<USER_REQUEST>\nhello agy\n</USER_REQUEST>\n<ADDITIONAL_METADATA>meta</ADDITIONAL_METADATA>"}).to_string(),
            json!({"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-12-30T10:00:05Z","thinking":"plan step","content":"Running check.","tool_calls":[{"name":"update_steps","args":{"steps":[]}},{"name":"run_command","args":{"CommandLine":"cargo test","toolSummary":"Run tests"}}]}).to_string(),
            json!({"step_index":2,"source":"MODEL","type":"GENERIC","status":"DONE","created_at":"2026-12-30T10:00:06Z","content":"Created At: 2027-01-01T15:12:41+08:00\nCompleted At: 2027-01-01T15:12:42+08:00\nOK"}).to_string(),
            json!({"step_index":3,"source":"MODEL","type":"GENERIC","status":"DONE","exit_code":1,"created_at":"2026-12-30T10:00:06Z","content":"Created At: 2027-01-01T15:12:42+08:00\nCompleted At: 2027-01-01T15:12:43+08:00\nCommand exited with code 1."}).to_string(),
            json!({"step_index":4,"source":"MODEL","type":"GENERIC","status":"DONE","created_at":"2026-12-30T10:00:06Z","content":"Created At: 2027-01-01T15:12:44+08:00\nCompleted At: 2027-01-01T15:12:45+08:00\norphan"}).to_string(),
            json!({"step_index":5,"source":"SYSTEM","type":"CHECKPOINT","status":"DONE","created_at":"2026-12-30T10:00:06Z"}).to_string(),
            json!({"step_index":6,"source":"SYSTEM","type":"ERROR_MESSAGE","status":"DONE","created_at":"2026-12-30T10:00:07Z","error":"quota low"}).to_string(),
        ]
        .join("\n")
            + "\n";
        let path = tmp.write(
            ".gemini/antigravity-cli/brain/abc/.system_generated/logs/transcript.jsonl",
            &lines,
        );
        let res = tail(&path, None, 100);
        assert_eq!(res.source, TranscriptSource::Antigravity);
        assert_eq!(res.items.len(), 8);
        assert!(matches!(&res.items[0].kind, ChatItemKind::UserMessage { text, .. } if text == "hello agy"));
        assert!(matches!(&res.items[1].kind, ChatItemKind::Thought { text, .. } if text == "plan step"));
        assert!(matches!(&res.items[2].kind, ChatItemKind::AssistantText { markdown, .. } if markdown == "Running check."));
        assert!(matches!(&res.items[3].kind, ChatItemKind::ToolCall { name, .. } if name == "update_steps"));
        assert!(matches!(&res.items[4].kind, ChatItemKind::ToolCall { name, summary, status: ToolStatus::Done, .. } if name == "Bash" && summary == "Run tests"));
        // GENERIC tool outputs attach to the matching tool call IDs with timestamps stripped; orphan is dropped.
        assert_eq!(res.items[5].id, res.items[3].id);
        assert!(matches!(&res.items[5].kind, ChatItemKind::ToolCall { output_preview, status: ToolStatus::Done, .. } if output_preview.as_deref() == Some("OK")));
        assert_eq!(res.items[6].id, res.items[4].id);
        assert!(matches!(&res.items[6].kind, ChatItemKind::ToolCall { output_preview, status: ToolStatus::Error, .. } if output_preview.as_deref() == Some("Command exited with code 1.")));
        assert!(matches!(&res.items[7].kind, ChatItemKind::SystemNote { text } if text == "quota low"));

        let mut map = HashMap::new();
        collect_agy_candidates(
            &[tmp.path.join(".gemini/antigravity-cli/brain")],
            Some("agy"),
            None,
            &mut map,
        );
        assert_eq!(map.len(), 1);
        let cand = map.values().next().unwrap();
        assert_eq!(cand.source, TranscriptSource::Antigravity);
        assert!(cand.reason.contains("app hint matches"));
    }

    #[test]
    fn opencode_messages_json_parses_user_reasoning_text_and_tools() {
        let rows = vec![
            json!({"id":"m1","type":"user","seq":4,"ts":1798645200000u64,"data":{"text":"check status","files":[{"name":"a.rs"}]}}),
            json!({"id":"m2","type":"assistant","seq":5,"ts":1798645201000u64,"data":{},"parts":[
                {"ordinal":0,"type":"reasoning","call_id":null,"data":{"type":"reasoning","text":"checking","time":{"created":100,"completed":350}}},
                {"ordinal":1,"type":"text","call_id":null,"data":{"type":"text","text":"All green."}},
                {"ordinal":2,"type":"tool","call_id":"call_1","data":{"type":"tool","id":"call_1","name":"bash","state":{"status":"completed","input":{"command":"ls -la"},"content":[{"type":"text","text":"ok\n"}]}}}
            ]}),
            json!({"id":"m3","type":"idle","seq":6,"ts":1798645202000u64,"data":{"outcome":"completed"}}),
        ];
        let (drafts, max_seq, usage) = parse_opencode_messages_json("ses_123", &rows, 0);
        assert_eq!(max_seq, 6);
        assert_eq!(drafts.len(), 4);
        assert!(usage.is_none());
        assert!(matches!(&drafts[0].kind, ChatItemKind::UserMessage { text, attachments } if text == "check status" && attachments == &vec!["a.rs".to_owned()]));
        assert!(matches!(&drafts[1].kind, ChatItemKind::Thought { text, duration_ms: Some(250) } if text == "checking"));
        assert!(matches!(&drafts[2].kind, ChatItemKind::AssistantText { markdown, .. } if markdown == "All green."));
        assert!(matches!(&drafts[3].kind, ChatItemKind::ToolCall { name, summary, output_preview: Some(out), status: ToolStatus::Done, .. } if name == "Bash" && summary == "ls -la" && out == "ok"));
    }

    #[test]
    fn context_usage_extracted_for_claude_codex_pi_and_opencode() {
        let dir = TempDir::new("context-usage");

        // Claude Code: input + cache_creation + cache_read + output, inferred 200k window.
        let claude = dir.write(
            "claude.jsonl",
            &format!(
                "{}\n{}\n",
                json!({
                    "type": "assistant",
                    "timestamp": "2026-12-31T10:00:00Z",
                    "message": {
                        "id": "m1",
                        "model": "claude-sonnet-4-5-20250929",
                        "usage": {
                            "input_tokens": 2000,
                            "cache_creation_input_tokens": 12000,
                            "cache_read_input_tokens": 68000,
                            "output_tokens": 2000
                        },
                        "content": [{ "type": "text", "text": "Hi" }]
                    }
                }),
                // Trailing record without usage must not erase latest_usage.
                json!({
                    "type": "user",
                    "message": { "role": "user", "content": "next" }
                })
            ),
        );
        let res = tail(&claude, None, 50);
        let usage = res.context_usage.expect("claude usage");
        assert_eq!(usage.used_tokens, 84_000);
        assert_eq!(usage.window_tokens, Some(200_000));
        assert_eq!(usage.percent(), Some(42));
        assert_eq!(usage.model.as_deref(), Some("claude-sonnet-4-5-20250929"));

        // Codex CLI: turn_context supplies model, token_count supplies last_token_usage + window.
        let codex = dir.write(
            "rollout-ctx.jsonl",
            &format!(
                "{}\n{}\n",
                json!({
                    "type": "turn_context",
                    "payload": { "model": "gpt-5.4" }
                }),
                json!({
                    "type": "event_msg",
                    "timestamp": "2026-12-31T10:01:00Z",
                    "payload": {
                        "type": "token_count",
                        "info": {
                            "last_token_usage": {
                                "input_tokens": 48000,
                                "cached_input_tokens": 40000,
                                "output_tokens": 2000,
                                "total_tokens": 50000
                            },
                            "model_context_window": 200000
                        }
                    }
                })
            ),
        );
        let res = tail(&codex, None, 50);
        let usage = res.context_usage.expect("codex usage");
        assert_eq!(usage.used_tokens, 50_000);
        assert_eq!(usage.window_tokens, Some(200_000));
        assert_eq!(usage.percent(), Some(25));
        assert_eq!(usage.model.as_deref(), Some("gpt-5.4"));

        // Pi: totalTokens + unknown window => percent() is None.
        let pi = dir.write(
            "pi.jsonl",
            &format!(
                "{}\n",
                json!({
                    "type": "message",
                    "id": "p1",
                    "message": {
                        "role": "assistant",
                        "model": "openai/gpt-4o",
                        "usage": {
                            "input": 1000,
                            "cacheRead": 5000,
                            "cacheWrite": 0,
                            "output": 500,
                            "totalTokens": 6500
                        },
                        "content": [{ "type": "text", "text": "ok" }]
                    }
                })
            ),
        );
        let res = tail(&pi, None, 50);
        let usage = res.context_usage.expect("pi usage");
        assert_eq!(usage.used_tokens, 6_500);
        assert_eq!(usage.window_tokens, None);
        assert_eq!(usage.percent(), None);

        // OpenCode: assistant row data.tokens + modelID.
        let rows = vec![json!({
            "id": "m_oc",
            "type": "assistant",
            "seq": 1,
            "ts": 1798645201000u64,
            "data": {
                "modelID": "claude-sonnet-4-5",
                "tokens": {
                    "input": 10000,
                    "output": 1000,
                    "reasoning": 500,
                    "cache": { "read": 48500, "write": 0 }
                }
            },
            "parts": []
        })];
        let (_, _, usage) = parse_opencode_messages_json("ses_oc", &rows, 0);
        let usage = usage.expect("opencode usage");
        assert_eq!(usage.used_tokens, 60_000);
        assert_eq!(usage.window_tokens, Some(200_000));
        assert_eq!(usage.percent(), Some(30));
    }
}
