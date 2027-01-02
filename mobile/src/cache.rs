//! Last-known-good session cache persisted under the app data directory.
//!
//! Layout:
//!
//! ```text
//! <data_dir>/cache/index.json                 small metadata index
//! <data_dir>/cache/sessions/<key>.json        chat + terminal blob per session
//! ```
//!
//! The index (machines + lightweight session metadata) is small and read
//! synchronously on startup. Chat and terminal content live in per-session
//! files that are written only when that session changes and loaded lazily
//! when the session is opened.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::models::{
    AgentSession, ChatItem, Machine, TermLine, TranscriptStatus, sort_agent_sessions,
};

pub const CACHE_VERSION: u32 = 4;
pub const MAX_CACHED_CHAT_ITEMS: usize = 200;
pub const MAX_CACHED_TERMINAL_LINES: usize = 400;
pub const MAX_CACHED_SESSIONS: usize = 120;
pub const MAX_SESSION_CHAT_BYTES: usize = 256 * 1024;
pub const MAX_SESSION_TERMINAL_BYTES: usize = 64 * 1024;
pub const MAX_INDEX_BYTES: usize = 256 * 1024;

const MAX_CHAT_FIELD_CHARS: usize = 16_000;
const MAX_TOOL_OUTPUT_CHARS: usize = 8_000;
const MAX_TERMINAL_LINE_CHARS: usize = 2_000;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CachedIndex {
    #[serde(default)]
    pub saved_at_ms: u64,
    #[serde(default)]
    pub machines: Vec<Machine>,
    #[serde(default)]
    pub sessions: Vec<AgentSession>,
}

#[derive(Debug, Serialize, Deserialize)]
struct IndexFile {
    version: u32,
    #[serde(default)]
    saved_at_ms: u64,
    #[serde(default)]
    machines: Vec<Machine>,
    #[serde(default)]
    sessions: Vec<AgentSession>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionBlob {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub transcript_path: Option<String>,
    #[serde(default)]
    pub transcript_cursor: Option<yard_core::TranscriptCursor>,
    #[serde(default)]
    pub chat: Vec<ChatItem>,
    #[serde(default)]
    pub terminal: Vec<TermLine>,
}

#[derive(Debug, Serialize, Deserialize)]
struct SessionBlobFile {
    version: u32,
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    transcript_path: Option<String>,
    #[serde(default)]
    transcript_cursor: Option<yard_core::TranscriptCursor>,
    #[serde(default)]
    chat: Vec<ChatItem>,
    #[serde(default)]
    terminal: Vec<TermLine>,
}

pub fn cache_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("cache")
}

pub fn index_path(data_dir: &Path) -> PathBuf {
    cache_dir(data_dir).join("index.json")
}

pub fn sessions_dir(data_dir: &Path) -> PathBuf {
    cache_dir(data_dir).join("sessions")
}

/// Stable filesystem-safe key for a session id (hex-encoded for normal ids,
/// 128-bit FNV hash for very long ids).
pub fn session_key(session_id: &str) -> String {
    if session_id.is_empty() {
        return "empty".to_owned();
    }
    if session_id.len() <= 96 {
        let mut out = String::with_capacity(session_id.len() * 2);
        for byte in session_id.as_bytes() {
            use std::fmt::Write as _;
            let _ = write!(out, "{byte:02x}");
        }
        return out;
    }
    format!(
        "x-{:016x}{:016x}",
        fnv1a(session_id.as_bytes(), 0xcbf2_9ce4_8422_2325),
        fnv1a(session_id.as_bytes(), 0x8422_2325_cbf2_9ce4)
    )
}

fn fnv1a(bytes: &[u8], seed: u64) -> u64 {
    let mut hash = seed;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn session_blob_path(data_dir: &Path, session_id: &str) -> PathBuf {
    sessions_dir(data_dir).join(format!("{}.json", session_key(session_id)))
}

/// Load the cached index if present and compatible, marking every restored
/// session stale/read-only and clearing its lazy-loaded chat/terminal.
pub fn load_index(data_dir: &Path) -> Option<CachedIndex> {
    let text = std::fs::read_to_string(index_path(data_dir)).ok()?;
    let file: IndexFile = serde_json::from_str(&text).ok()?;
    if file.version != CACHE_VERSION {
        return None;
    }
    let mut sessions = file.sessions;
    for agent in &mut sessions {
        agent.stale = true;
        agent.cache_hydrated = false;
        agent.chat.clear();
        agent.terminal.clear();
        agent.transcript_status = if agent.transcript_path.is_some() {
            TranscriptStatus::Found
        } else {
            TranscriptStatus::Pending
        };
        agent.transcript_checked = agent.transcript_checked || agent.transcript_path.is_some();
    }
    sessions = sort_agent_sessions(sessions);
    sessions.truncate(MAX_CACHED_SESSIONS);

    let mut machines = file.machines;
    for machine in &mut machines {
        machine.online = false;
        machine.connecting = false;
        machine.latency_ms = None;
        machine.active_agents = 0;
        machine.tofu_mismatch = None;
        machine.last_seen = if file.saved_at_ms > 0 {
            format!(
                "上次同步 · {}",
                crate::core::format_epoch_age(Some(file.saved_at_ms))
            )
        } else {
            "上次同步".to_owned()
        };
        machine.last_error = Some("离线 · 显示上次缓存".to_owned());
    }
    Some(CachedIndex {
        saved_at_ms: file.saved_at_ms,
        machines,
        sessions,
    })
}

/// Persist the small metadata index. Chat/terminal content is stripped so the
/// index stays tiny and can be read synchronously on startup.
pub fn save_index(
    data_dir: &Path,
    machines: &[Machine],
    sessions: &[AgentSession],
) -> Result<(), String> {
    let mut cached_machines: Vec<Machine> = machines
        .iter()
        .filter(|machine| machine.saved)
        .cloned()
        .collect();
    for machine in &mut cached_machines {
        machine.connecting = false;
        machine.tofu_mismatch = None;
    }
    let mut cached_sessions: Vec<AgentSession> = sessions
        .iter()
        .filter(|agent| agent.is_live && agent.machine_id.is_some())
        .map(AgentSession::metadata_clone)
        .collect();
    cached_sessions = sort_agent_sessions(cached_sessions);
    cached_sessions.truncate(MAX_CACHED_SESSIONS);

    let mut data = loop {
        let file = IndexFile {
            version: CACHE_VERSION,
            saved_at_ms: crate::models::now_epoch_ms(),
            machines: cached_machines.clone(),
            sessions: cached_sessions.clone(),
        };
        let data = serde_json::to_vec(&file)
            .map_err(|err| format!("failed to serialize cache index: {err}"))?;
        if data.len() <= MAX_INDEX_BYTES || cached_sessions.len() <= 1 {
            break data;
        }
        let drop_n = (cached_sessions.len() / 4).max(1);
        let keep = cached_sessions.len().saturating_sub(drop_n);
        cached_sessions.truncate(keep.max(1));
    };
    data.push(b'\n');
    write_atomic(&index_path(data_dir), &data)
}

/// Load one session's chat + terminal blob. Missing/corrupt files return None
/// so a single bad blob never affects the index or other sessions.
pub fn load_session_blob(data_dir: &Path, session_id: &str) -> Option<SessionBlob> {
    let text = std::fs::read_to_string(session_blob_path(data_dir, session_id)).ok()?;
    let file: SessionBlobFile = serde_json::from_str(&text).ok()?;
    if file.version != CACHE_VERSION {
        return None;
    }
    if !file.session_id.is_empty() && file.session_id != session_id {
        return None;
    }
    Some(SessionBlob {
        session_id: session_id.to_owned(),
        transcript_path: file.transcript_path,
        transcript_cursor: file.transcript_cursor,
        chat: file.chat,
        terminal: file.terminal,
    })
}

/// Persist one session's chat + terminal blob with count/byte bounds and the
/// exact transcript path/cursor that produced `chat` (preventing index/blob
/// cursor split-brain across restarts).
pub fn save_session_blob(data_dir: &Path, session: &AgentSession) -> Result<(), String> {
    if !session.is_live || session.machine_id.is_none() {
        return Ok(());
    }
    let mut chat = session.chat.clone();
    let mut terminal = session.terminal.clone();
    fit_chat(&mut chat);
    fit_terminal(&mut terminal);
    let file = SessionBlobFile {
        version: CACHE_VERSION,
        session_id: session.id.clone(),
        transcript_path: session.transcript_path.clone(),
        transcript_cursor: session.transcript_cursor.clone(),
        chat,
        terminal,
    };
    let mut data = serde_json::to_vec(&file)
        .map_err(|err| format!("failed to serialize session blob: {err}"))?;
    data.push(b'\n');
    write_atomic(&session_blob_path(data_dir, &session.id), &data)
}

pub fn remove_session_blobs(data_dir: &Path, session_ids: &[String]) {
    for id in session_ids {
        let _ = std::fs::remove_file(session_blob_path(data_dir, id));
    }
}

/// Remove session files not referenced by the index and the legacy single-file
/// cache from older builds.
pub fn cleanup_orphans(data_dir: &Path, keep_ids: &HashSet<String>) {
    let _ = std::fs::remove_file(data_dir.join("session_cache.json"));
    let keep_keys: HashSet<String> = keep_ids.iter().map(|id| session_key(id)).collect();
    let Ok(entries) = std::fs::read_dir(sessions_dir(data_dir)) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if !keep_keys.contains(stem) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create cache dir: {err}"))?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, data).map_err(|err| format!("failed to write cache file: {err}"))?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(first) => {
            let _ = std::fs::remove_file(path);
            match std::fs::rename(&tmp, path) {
                Ok(()) => Ok(()),
                Err(second) => {
                    let _ = std::fs::remove_file(&tmp);
                    Err(format!(
                        "failed to replace cache file: {first}; retry: {second}"
                    ))
                }
            }
        }
    }
}

fn truncate_chars_in_place(text: &mut String, max_chars: usize) {
    if let Some((idx, _)) = text.char_indices().nth(max_chars) {
        text.truncate(idx);
        text.push('…');
    }
}

fn cap_chat_item(item: &mut ChatItem) {
    match item {
        ChatItem::User { text, .. }
        | ChatItem::Thought { text, .. }
        | ChatItem::Assistant { text, .. }
        | ChatItem::SystemNote { text, .. }
        | ChatItem::RawFallback { text, .. } => {
            truncate_chars_in_place(text, MAX_CHAT_FIELD_CHARS);
        }
        ChatItem::Tool {
            name,
            summary,
            output,
            diff,
            ..
        } => {
            truncate_chars_in_place(name, 256);
            truncate_chars_in_place(summary, 1_000);
            if let Some(output) = output {
                truncate_chars_in_place(output, MAX_TOOL_OUTPUT_CHARS);
            }
            if let Some(diff) = diff {
                truncate_chars_in_place(diff, MAX_TOOL_OUTPUT_CHARS * 4);
            }
        }
    }
}

struct ByteCounter(usize);

impl std::io::Write for ByteCounter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(buf.len());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn json_len<T: Serialize>(value: &T) -> usize {
    let mut counter = ByteCounter(0);
    if serde_json::to_writer(&mut counter, value).is_ok() {
        counter.0
    } else {
        usize::MAX
    }
}

fn fit_chat(chat: &mut Vec<ChatItem>) {
    if chat.len() > MAX_CACHED_CHAT_ITEMS {
        let keep_from = chat.len() - MAX_CACHED_CHAT_ITEMS;
        chat.drain(..keep_from);
    }
    for item in chat.iter_mut() {
        cap_chat_item(item);
    }
    while json_len(chat) > MAX_SESSION_CHAT_BYTES && chat.len() > 1 {
        let drop_n = (chat.len() / 4).max(1).min(chat.len() - 1);
        chat.drain(..drop_n);
    }
}

fn fit_terminal(terminal: &mut Vec<TermLine>) {
    if terminal.len() > MAX_CACHED_TERMINAL_LINES {
        let keep_from = terminal.len() - MAX_CACHED_TERMINAL_LINES;
        terminal.drain(..keep_from);
    }
    for line in terminal.iter_mut() {
        truncate_chars_in_place(&mut line.text, MAX_TERMINAL_LINE_CHARS);
    }
    while json_len(terminal) > MAX_SESSION_TERMINAL_BYTES && terminal.len() > 1 {
        let drop_n = (terminal.len() / 4).max(1).min(terminal.len() - 1);
        terminal.drain(..drop_n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{TermTone, initial_agents, initial_machines};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "yard-mobile-cache-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn index_roundtrip_excludes_chat_and_marks_sessions_stale() {
        let dir = temp_dir("index");
        let mut machines = initial_machines();
        machines[0].saved = true;
        machines[0].last_seen = "在线".into();
        let mut agents = initial_agents();
        let live_id;
        {
            let live = agents.first_mut().expect("demo agent");
            live_id = live.id.clone();
            live.is_live = true;
            live.machine_id = Some("devbox".into());
            live.terminal_address = Some("t1".into());
            live.transcript_path = Some("/tmp/s.jsonl".into());
            live.transcript_checked = true;
            live.cache_hydrated = true;
        }

        save_index(&dir, &machines, &agents).expect("save index");
        let raw = std::fs::read_to_string(index_path(&dir)).expect("read index");
        assert!(!raw.contains("\"chat\""));
        assert!(!raw.contains("\"terminal\""));
        let loaded = load_index(&dir).expect("load index");
        assert_eq!(loaded.machines.len(), 1);
        assert!(loaded.machines.iter().all(|m| !m.online && !m.connecting));
        assert!(loaded.machines[0].last_seen.contains("上次同步"));
        let restored = loaded
            .sessions
            .iter()
            .find(|a| a.id == live_id)
            .expect("restored session");
        assert!(restored.stale);
        assert!(!restored.cache_hydrated);
        assert!(restored.chat.is_empty());
        assert!(restored.terminal.is_empty());
        assert!(restored.transcript_status.is_found());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_blob_roundtrip_trims_count_and_bytes_and_isolates_corruption() {
        let dir = temp_dir("blob");
        let mut agent = initial_agents().into_iter().next().unwrap();
        agent.id = "live:vps:t1".into();
        agent.is_live = true;
        agent.machine_id = Some("vps".into());
        agent.terminal_address = Some("t1".into());
        agent.chat = (0..(MAX_CACHED_CHAT_ITEMS + 25))
            .map(|i| ChatItem::Tool {
                id: format!("m{i}"),
                name: "Bash".into(),
                summary: "cmd".into(),
                output: Some("x".repeat(MAX_TOOL_OUTPUT_CHARS * 30)),
                status: crate::models::ToolStatus::Done,
                diff_stats: None,
                file_id: None,
                diff: None,
            })
            .collect();
        agent.terminal = (0..(MAX_CACHED_TERMINAL_LINES + 10))
            .map(|i| TermLine {
                text: format!("{i} {}", "y".repeat(MAX_TERMINAL_LINE_CHARS * 2)),
                tone: TermTone::Default,
            })
            .collect();

        save_session_blob(&dir, &agent).expect("save blob");
        let bytes = std::fs::metadata(session_blob_path(&dir, &agent.id))
            .expect("blob metadata")
            .len() as usize;
        assert!(bytes <= MAX_SESSION_CHAT_BYTES + MAX_SESSION_TERMINAL_BYTES + 4096);
        assert!(!session_key(&agent.id).contains([':', '/', '\\']));

        let blob = load_session_blob(&dir, &agent.id).expect("load blob");
        assert_eq!(blob.session_id, agent.id);
        assert!(blob.chat.len() <= MAX_CACHED_CHAT_ITEMS);
        assert!(blob.terminal.len() <= MAX_CACHED_TERMINAL_LINES);
        for item in &blob.chat {
            if let ChatItem::Tool { output, .. } = item {
                assert!(output.as_ref().unwrap().chars().count() <= MAX_TOOL_OUTPUT_CHARS + 1);
            }
        }
        for line in &blob.terminal {
            assert!(line.text.chars().count() <= MAX_TERMINAL_LINE_CHARS + 1);
        }

        // A corrupt blob only loses that session's chat/terminal.
        std::fs::write(session_blob_path(&dir, &agent.id), b"{not json").expect("corrupt blob");
        assert!(load_session_blob(&dir, &agent.id).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_orphans_keeps_referenced_blobs_and_removes_legacy_cache() {
        let dir = temp_dir("cleanup");
        let mut agent = initial_agents().into_iter().next().unwrap();
        agent.id = "live:vps:t1".into();
        agent.is_live = true;
        agent.machine_id = Some("vps".into());
        save_session_blob(&dir, &agent).expect("save blob");
        let keep_id = agent.id.clone();
        let orphan_path = session_blob_path(&dir, "live:vps:gone");
        std::fs::write(&orphan_path, b"{}").expect("write orphan");
        let legacy = dir.join("session_cache.json");
        std::fs::write(&legacy, b"{}").expect("write legacy");

        let keep: HashSet<String> = [keep_id.clone()].into_iter().collect();
        cleanup_orphans(&dir, &keep);
        assert!(session_blob_path(&dir, &keep_id).is_file());
        assert!(!orphan_path.exists());
        assert!(!legacy.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_cache_version_or_missing_index_is_ignored() {
        let dir = temp_dir("invalid");
        assert!(load_index(&dir).is_none());
        std::fs::create_dir_all(cache_dir(&dir)).expect("mkdir");
        std::fs::write(
            index_path(&dir),
            r#"{"version":1,"machines":[],"sessions":[]}"#,
        )
        .expect("write");
        assert!(load_index(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
