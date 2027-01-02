//! Shared transcript discovery, scoring and source sniffing.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use serde_json::Value;
use yard_core::{TranscriptCandidate, TranscriptSource};

use super::adapters::claude::ClaudeAdapter;
use super::adapters::codex::CodexAdapter;
use super::adapters::opencode::OPENCODE_DB_PREFIX;
use super::adapters::opencode::OpenCodeAdapter;
use super::adapters::pi::PiAdapter;
use super::adapters::{self, detect_record_source, source_from_path};
use super::shared::*;
use super::types::{CandidateMap, DiscoveryCtx, JsonlAdapter};

pub(crate) fn upsert_candidate(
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

pub(crate) fn normalize_hint(hint: &str) -> String {
    let trimmed = hint.trim();
    // Extract the executable path/token (handling quoted paths and Windows
    // paths containing spaces like `C:\Program Files\PowerShell\7\pwsh.exe`),
    // then strip directory prefixes and Windows executable extensions.
    let exe_tok = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or(rest)
    } else {
        let bytes = trimmed.as_bytes();
        let is_win_path = (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'\\' | b'/'))
            || trimmed.starts_with(r"\\");
        if is_win_path {
            let lower_all = trimmed.to_ascii_lowercase();
            let ext_end = [".exe", ".cmd", ".bat"].iter().find_map(|ext| {
                let mut search_from = 0;
                while let Some(pos) = lower_all[search_from..].find(ext) {
                    let end = search_from + pos + ext.len();
                    if end == trimmed.len()
                        || trimmed.as_bytes()[end].is_ascii_whitespace()
                    {
                        return Some(end);
                    }
                    search_from = end;
                }
                None
            });
            match ext_end {
                Some(end) => &trimmed[..end],
                None => trimmed,
            }
        } else {
            trimmed.split_whitespace().next().unwrap_or("")
        }
    };
    let base = exe_tok
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(exe_tok)
        .to_ascii_lowercase();
    let stem = base
        .strip_suffix(".exe")
        .or_else(|| base.strip_suffix(".cmd"))
        .or_else(|| base.strip_suffix(".bat"))
        .unwrap_or(&base);
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("codex") {
        "codex".to_owned()
    } else if lower.contains("claude") {
        "claude".to_owned()
    } else if lower.contains("opencode") {
        "opencode".to_owned()
    } else if lower.contains("antigravity") || stem == "agy" || lower.contains("agy ") {
        "antigravity".to_owned()
    } else if stem == "pi" || lower.starts_with("pi ") || lower.contains("pi-coding") {
        "pi".to_owned()
    } else {
        stem.to_owned()
    }
}

pub(crate) fn heuristic_score(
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
            let (bonus, reason) = if mtime >= start {
                // Active session modified after terminal started: never score
                // lower than a session that stopped before terminal start.
                let elapsed = mtime - start;
                if elapsed <= 60_000 {
                    (45, format!("mtime within {}s of start", elapsed / 1000))
                } else if elapsed <= 60 * 60_000 {
                    (40, format!("active {}m after start", elapsed / 60_000))
                } else if elapsed <= 24 * 60 * 60_000 {
                    (35, format!("active {}h after start", elapsed / 3_600_000))
                } else {
                    (25, "active after start".to_owned())
                }
            } else {
                let before = start - mtime;
                if before <= 10_000 {
                    (30, format!("mtime {}s before start", before / 1000))
                } else if before <= 60_000 {
                    (15, format!("mtime {}s before start", before / 1000))
                } else {
                    (0, "mtime predates terminal start".to_owned())
                }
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
pub(crate) fn scan_proc_candidates(pid: u32, map: &mut HashMap<String, TranscriptCandidate>) {
    // BFS up to 64 descendant processes so `shell -> wrapper -> agent` trees
    // are discovered just like OpenCode's process-tree walk.
    let mut pids = vec![pid];
    let mut cursor = 0usize;
    while cursor < pids.len() && pids.len() < 64 {
        let cur_pid = pids[cursor];
        cursor += 1;
        let task_dir = PathBuf::from(format!("/proc/{cur_pid}/task"));
        if let Ok(tasks) = fs::read_dir(task_dir) {
            for task in tasks.flatten() {
                let children_file = task.path().join("children");
                let Ok(text) = fs::read_to_string(children_file) else {
                    continue;
                };
                for token in text.split_whitespace() {
                    if let Ok(child) = token.parse::<u32>()
                        && !pids.contains(&child)
                        && pids.len() < 64
                    {
                        pids.push(child);
                    }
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
            if target.to_string_lossy().ends_with(" (deleted)") {
                continue;
            }
            if !is_jsonl_file(&target) {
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
            // Never let an unrelated open `.jsonl` log/fixture file hijack
            // discovery with a 1000-point score.
            if source == TranscriptSource::Unknown {
                continue;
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

/// Best-effort timestamp of a transcript's own first record (the moment the
/// agent conversation started). Used by mobile chat mode to keep multiple
/// sessions in the same working directory isolated from each other.
pub(crate) fn transcript_session_start_ms(path: &Path, source: TranscriptSource) -> Option<u64> {
    const START_SCAN_BYTES: u64 = 256 * 1024;
    const MAX_START_LINES: usize = 16;

    if source == TranscriptSource::OpenCode
        || path.to_string_lossy().starts_with(OPENCODE_DB_PREFIX)
    {
        return None;
    }
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file.take(START_SCAN_BYTES));
    let mut buf = Vec::new();
    let mut checked = 0usize;
    while checked < MAX_START_LINES {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let trimmed = trim_ascii(&buf);
        if trimmed.is_empty() {
            continue;
        }
        checked += 1;
        if let Ok(value) = serde_json::from_slice::<Value>(trimmed) {
            let ts = value
                .get("timestamp")
                .or_else(|| value.get("created_at"))
                .or_else(|| value.get("createdAt"))
                .or_else(|| value.get("time_created"))
                .or_else(|| value.pointer("/payload/timestamp"))
                .or_else(|| value.pointer("/payload/created_at"))
                .or_else(|| value.pointer("/message/timestamp"))
                .or_else(|| value.pointer("/message/created_at"))
                .or_else(|| value.pointer("/snapshot/timestamp"));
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

pub(crate) fn fill_candidate_session_starts(candidates: &mut [TranscriptCandidate]) {
    // Candidates are score-sorted; the top entries are all the mobile picker
    // can realistically bind, so avoid probing every file on the host.
    const MAX_START_PROBES: usize = 32;
    for candidate in candidates.iter_mut().take(MAX_START_PROBES) {
        if candidate.session_start_ms.is_some() || candidate.path.starts_with(OPENCODE_DB_PREFIX) {
            continue;
        }
        let path = Path::new(&candidate.path);
        candidate.session_start_ms = transcript_session_start_ms(path, candidate.source);
    }
}

pub(crate) fn sniff_source_file(path: &Path) -> TranscriptSource {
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

#[allow(clippy::too_many_arguments)]
fn match_candidates_from_inner(
    claude_projects: Option<&Path>,
    codex_sessions: Option<&Path>,
    cwd: &str,
    app_hint: Option<&str>,
    pid_hint: Option<u32>,
    start_ts_ms: Option<u64>,
    fill_starts: bool,
) -> Vec<TranscriptCandidate> {
    let mut map: CandidateMap = HashMap::new();

    #[cfg(target_os = "linux")]
    if let Some(pid) = pid_hint {
        scan_proc_candidates(pid, &mut map);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = pid_hint;

    let ctx = DiscoveryCtx {
        cwd,
        app_hint,
        pid_hint,
        start_ts_ms,
        claude_projects,
        codex_sessions,
        pi_sessions: None,
        agy_roots: &[],
        opencode_db: None,
    };
    if claude_projects.is_some() {
        ClaudeAdapter.collect_candidates(&ctx, &mut map);
    }
    if codex_sessions.is_some() {
        CodexAdapter.collect_candidates(&ctx, &mut map);
    }

    let mut out: Vec<_> = map.into_values().collect();
    out.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.mtime_ms.unwrap_or(0).cmp(&a.mtime_ms.unwrap_or(0)))
            .then_with(|| a.path.cmp(&b.path))
    });
    out.truncate(100);
    if fill_starts {
        fill_candidate_session_starts(&mut out);
    }
    out
}

#[cfg(test)]
pub(crate) fn match_candidates_from(
    claude_projects: Option<&Path>,
    codex_sessions: Option<&Path>,
    cwd: &str,
    app_hint: Option<&str>,
    pid_hint: Option<u32>,
    start_ts_ms: Option<u64>,
) -> Vec<TranscriptCandidate> {
    match_candidates_from_inner(
        claude_projects,
        codex_sessions,
        cwd,
        app_hint,
        pid_hint,
        start_ts_ms,
        true,
    )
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

    let mut out = match_candidates_from_inner(
        if want_claude {
            claude_projects.as_deref()
        } else {
            None
        },
        if want_codex {
            codex_sessions.as_deref()
        } else {
            None
        },
        cwd,
        app_hint,
        pid_hint,
        start_ts_ms,
        false,
    );
    let mut extra: CandidateMap = HashMap::new();
    for item in out {
        extra.insert(item.path.clone(), item);
    }
    let ctx = DiscoveryCtx {
        cwd,
        app_hint,
        pid_hint,
        start_ts_ms,
        claude_projects: None,
        codex_sessions: None,
        pi_sessions: pi_sessions.as_deref(),
        agy_roots: &agy_roots,
        opencode_db: opencode_db.as_deref(),
    };
    if want_all || hint_norm == "pi" {
        PiAdapter.collect_candidates(&ctx, &mut extra);
    }
    if want_all || hint_norm == "antigravity" {
        adapters::agy::AgyAdapter.collect_candidates(&ctx, &mut extra);
    }
    if want_all || hint_norm == "opencode" {
        OpenCodeAdapter.collect_candidates(&ctx, &mut extra);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::adapters::claude::encode_claude_dir_alnum;
    use crate::transcript::shared::parse_iso8601_ms;
    use crate::transcript::test_support::*;
    use serde_json::json;
    use yard_core::TranscriptSource;

    #[test]
    fn candidate_matching_scores_and_sorts_candidates() {
        let tmp = TempDir::new("candidates");
        let cwd = "/home/alice/my_app";
        let encoded = encode_claude_dir_alnum(cwd);
        assert_eq!(encoded, "-home-alice-my-app");
        let claude_path = tmp.write(&format!(".claude/projects/{encoded}/session.jsonl"), "{}\n");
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
        assert_eq!(
            candidates[0].size_bytes,
            fs::metadata(&claude_path).unwrap().len()
        );
        assert!(candidates[0].score > candidates[1].score);
        assert!(candidates[0].reason.contains("app hint matches"));
        assert!(candidates[0].reason.contains("mtime within 5s of start"));
        assert_eq!(candidates[1].source, TranscriptSource::Codex);
        assert!(candidates[1].reason.contains("session cwd matches"));
        assert!(candidates[1].reason.contains("app hint differs"));
    }

    #[test]
    fn match_candidates_skips_known_shell_hints() {
        for hint in [
            "bash",
            "zsh",
            "fish",
            "pwsh",
            "powershell",
            "cmd",
            r"C:\Program Files\PowerShell\7\pwsh.exe",
            "/bin/zsh",
        ] {
            let candidates = match_candidates("/home/u/repo", Some(hint), None, None);
            assert!(
                candidates.is_empty(),
                "shell hint {hint} must not scan transcript dirs"
            );
        }
    }

    #[test]
    fn heuristic_score_prefers_long_running_active_session_over_pre_start_session() {
        let start = 1_800_000_000_000u64;
        // Session active 2 hours after terminal start must beat a session that stopped 5s before start.
        let (active_score, _) = heuristic_score(
            TranscriptSource::Claude,
            Some(start + 2 * 60 * 60 * 1000),
            Some(start),
            Some(r"C:\Users\me\AppData\Roaming\npm\claude.cmd"),
            true,
        );
        let (ended_score, _) = heuristic_score(
            TranscriptSource::Claude,
            Some(start - 5_000),
            Some(start),
            Some("claude"),
            true,
        );
        assert!(
            active_score > ended_score,
            "active={active_score} should beat ended={ended_score}"
        );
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
        let claude_path = tmp.write(&format!(".claude/projects/{encoded}/session.jsonl"), &lines);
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
    fn transcript_session_start_ms_reads_nested_snapshot_and_large_first_lines() {
        let tmp = TempDir::new("session-start-large");
        let snapshot_path = tmp.write(
            "claude-snapshot.jsonl",
            &format!(
                "{}\n",
                json!({
                    "type": "file-history-snapshot",
                    "snapshot": {
                        "blob": "x".repeat(24 * 1024),
                        "timestamp": "2026-12-30T10:05:00.000Z"
                    }
                })
            ),
        );
        let expected = parse_iso8601_ms("2026-12-30T10:05:00.000Z").unwrap();
        assert_eq!(
            transcript_session_start_ms(&snapshot_path, TranscriptSource::Claude),
            Some(expected)
        );
    }
}
