//! Direct, zero-serialization integration with `yard-mobile-core`.
//!
//! The persistent core lives under `nsh_core::data_dir()` with the device key
//! at `<data_dir>/keys/id_ed25519`, hosts at `<data_dir>/hosts.json` and TOFU
//! records at `<data_dir>/known_hosts.json`. When that fails (for example a
//! host without a writable data directory) the app falls back to the core's
//! in-memory stores so the UI keeps working.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use yard_mobile_core::{HostConfig, MobileCore};

use crate::models::{
    AgentSession, AgentStatus, ChatItem, Machine, TermLine, TermTone, ToolStatus,
};

#[derive(Clone)]
pub struct CoreHandle {
    pub core: Option<Arc<MobileCore>>,
    pub persistent: bool,
    pub key_path: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub init_error: Option<String>,
}

impl CoreHandle {
    pub fn core(&self) -> Option<Arc<MobileCore>> {
        self.core.clone()
    }

    /// Human-readable storage status for the Add Host sheet.
    pub fn storage_label(&self) -> String {
        if self.core.is_none() {
            return "核心不可用（预览密钥）".to_owned();
        }
        if self.persistent {
            match &self.key_path {
                Some(path) => format!("已持久化 · {}", path.display()),
                None => "已持久化".to_owned(),
            }
        } else {
            "内存回退（仅本次运行）".to_owned()
        }
    }
}

/// Open the persistent core for `dir` (key at `keys/id_ed25519`).
pub fn open_core_at(dir: &Path) -> Result<MobileCore, String> {
    MobileCore::open(dir)
}

fn fallback(dir: Option<PathBuf>, error: String) -> CoreHandle {
    match MobileCore::in_memory() {
        Ok(core) => CoreHandle {
            core: Some(Arc::new(core)),
            persistent: false,
            key_path: None,
            data_dir: dir,
            init_error: Some(error),
        },
        Err(second) => CoreHandle {
            core: None,
            persistent: false,
            key_path: None,
            data_dir: dir,
            init_error: Some(format!("{error}; in-memory fallback failed: {second}")),
        },
    }
}

/// Initialize the core from `nsh_core::data_dir()` with an in-memory fallback.
pub fn init_core() -> CoreHandle {
    let Some(dir) = nsh_core::data_dir() else {
        return fallback(
            None,
            "nsh_core::data_dir() returned None".to_owned(),
        );
    };
    match MobileCore::open(&dir) {
        Ok(core) => CoreHandle {
            core: Some(Arc::new(core)),
            persistent: true,
            key_path: Some(dir.join("keys").join("id_ed25519")),
            data_dir: Some(dir),
            init_error: None,
        },
        Err(err) => fallback(Some(dir), format!("failed to open mobile core: {err}")),
    }
}

static GLOBAL_CORE: OnceLock<CoreHandle> = OnceLock::new();

/// The process-wide core, lazily initialized from the app data directory.
pub fn handle() -> &'static CoreHandle {
    GLOBAL_CORE.get_or_init(init_core)
}

pub fn core() -> Option<Arc<MobileCore>> {
    handle().core()
}

/// Convert a persisted `HostConfig` into the UI `Machine` model. Persisted
/// hosts are shown as saved/offline until a real SSH connection is made.
pub fn host_to_machine(cfg: &HostConfig) -> Machine {
    let name = if cfg.name.trim().is_empty() {
        cfg.host.clone()
    } else {
        cfg.name.clone()
    };
    Machine {
        id: cfg.id.clone(),
        name,
        host: cfg.host.clone(),
        port: cfg.port,
        user: cfg.user.clone(),
        online: false,
        hc_version: if cfg.hc_version.is_empty() {
            "—".into()
        } else {
            cfg.hc_version.clone()
        },
        hc_outdated: false,
        hc_updating: false,
        agent_version: if cfg.agent_version.is_empty() {
            "—".into()
        } else {
            cfg.agent_version.clone()
        },
        active_agents: 0,
        latency_ms: None,
        last_error: Some("尚未连接 · TOFU 首次连接时记录指纹".into()),
        last_seen: if cfg.last_seen.is_empty() {
            "已保存".into()
        } else {
            cfg.last_seen.clone()
        },
        fingerprint: if cfg.fingerprint.is_empty() {
            "待首次连接记录".into()
        } else {
            cfg.fingerprint.clone()
        },
        saved: true,
        connecting: false,
        tofu_mismatch: None,
    }
}

/// Build the Machines list strictly from persisted core hosts.
pub fn machines_with_core(core: Option<&MobileCore>) -> Vec<Machine> {
    let mut out = Vec::new();
    if let Some(core) = core {
        for cfg in core.hosts_list() {
            out.push(host_to_machine(&cfg));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Live terminal.list -> AgentSession mapping
// ---------------------------------------------------------------------------

pub fn map_status_word(word: Option<&str>) -> AgentStatus {
    match word
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "blocked" | "waiting" | "approval" | "needs_input" => AgentStatus::Blocked,
        "working" | "running" | "busy" => AgentStatus::Working,
        "done" | "finished" | "complete" | "completed" => AgentStatus::Done,
        "error" | "failed" => AgentStatus::Error,
        _ => AgentStatus::Idle,
    }
}

/// Extract a 2-letter project badge from a cwd's directory name.
///
/// Multi-segment names use the initials of the first two tokens (`neo-yard`
/// -> `NY`, `api-gateway` -> `AG`); single tokens use the first two letters
/// (`mobile` -> `MO`).
pub fn project_badge_from_cwd(cwd: &str) -> String {
    let trimmed = cwd.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed == "~" {
        return "HM".to_owned();
    }
    let segment = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .trim_start_matches(['~', '.']);
    if segment.is_empty() {
        return "HM".to_owned();
    }
    let tokens: Vec<&str> = segment
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect();
    let mut chars: Vec<char> = if tokens.len() >= 2 {
        tokens
            .iter()
            .filter_map(|token| token.chars().find(|c| c.is_alphanumeric()))
            .collect()
    } else {
        segment
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect()
    };
    chars.truncate(2);
    let mut badge: String = chars.into_iter().flat_map(char::to_uppercase).collect();
    match badge.chars().count() {
        0 => "SH".to_owned(),
        1 => {
            badge.push('X');
            badge
        }
        _ => badge,
    }
}

pub fn badge_color_for_badge(badge: &str) -> &'static str {
    const COLORS: [&str; 6] = [
        "#4d9bff", "#34c772", "#a78bfa", "#ff9f43", "#22d3ee", "#f472b6",
    ];
    let sum = badge
        .bytes()
        .fold(0u32, |acc, byte| acc.wrapping_add(u32::from(byte)));
    COLORS[(sum as usize) % COLORS.len()]
}

pub(crate) fn format_epoch_age(ms: Option<u64>) -> String {
    let Some(ms) = ms else {
        return "now".to_owned();
    };
    let age_s = crate::models::now_epoch_ms().saturating_sub(ms) / 1000;
    if age_s < 60 {
        "now".to_owned()
    } else if age_s < 3600 {
        format!("{}m", age_s / 60)
    } else if age_s < 86_400 {
        format!("{}h", age_s / 3600)
    } else {
        format!("{}d", age_s / 86_400)
    }
}

/// Stable session id for a live remote terminal.
pub fn live_session_id(host_id: &str, address: &str) -> String {
    format!("live:{host_id}:{address}")
}

/// Whether a live core terminal belongs in the mobile session list.
///
/// Delegates to [`yard_core::tab_sync::terminal_is_tab_visible`] so desktop
/// and mobile share the exact same port-tunnel filter, `neo-yard.tab` open/close
/// state, `herdr.space` parked rule, and legacy fallbacks.
pub fn terminal_is_visible(record: &serde_json::Value) -> bool {
    yard_core::tab_sync::terminal_is_tab_visible(record)
}

fn normalize_cmd_bin(raw: &str) -> String {
    let base = raw
        .trim()
        .trim_matches(['"', '\''])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw.trim());
    let lower = base.to_ascii_lowercase();
    lower
        .strip_suffix(".exe")
        .or_else(|| lower.strip_suffix(".cmd"))
        .or_else(|| lower.strip_suffix(".bat"))
        .unwrap_or(&lower)
        .to_owned()
}

fn is_interpreter_bin(bin: &str) -> bool {
    matches!(
        bin,
        "node"
            | "bun"
            | "bunx"
            | "deno"
            | "python"
            | "python3"
            | "npx"
            | "pnpm"
            | "yarn"
            | "uv"
            | "uvx"
            | "ruby"
            | "bundle"
            | "env"
            | "sudo"
            | "nice"
            | "time"
            | "watch"
            | "nodemon"
    )
}

fn match_known_agent_token(raw: &str) -> Option<String> {
    let norm = normalize_cmd_bin(raw);
    if norm.is_empty() {
        return None;
    }
    for agent in yard_core::programs::startable_agents() {
        if normalize_cmd_bin(&agent.key) == norm
            || agent
                .run
                .first()
                .is_some_and(|cmd| normalize_cmd_bin(cmd) == norm)
            || agent
                .aliases
                .iter()
                .any(|alias| normalize_cmd_bin(alias) == norm)
        {
            return Some(agent.key);
        }
    }
    None
}

fn infer_agent_from_argv(args: &[String]) -> Option<String> {
    // Unwrap `yard_core::programs::remote_launch_posix_argv`:
    // `["sh", "-c", "<script>", "sh", "<cmd>", ...]`.
    let slice = if args.len() >= 5
        && normalize_cmd_bin(&args[0]) == "sh"
        && args[1].trim() == "-c"
        && normalize_cmd_bin(&args[3]) == "sh"
    {
        &args[4..]
    } else {
        args
    };
    for arg in slice {
        let trimmed = arg.trim();
        if trimmed.is_empty() || trimmed.starts_with('-') {
            continue;
        }
        let norm = normalize_cmd_bin(trimmed);
        if norm.is_empty() || is_interpreter_bin(&norm) {
            continue;
        }
        if let Some(agent_key) = match_known_agent_token(trimmed) {
            return Some(agent_key);
        }
        break;
    }
    None
}

fn infer_app_hint_from_record(record: &serde_json::Value) -> Option<String> {
    if let Some(explicit) = yard_hc::status_str(record, "app")
        .or_else(|| record.pointer("/report/app").and_then(|v| v.as_str()))
        .or_else(|| record["app"].as_str())
        .or_else(|| record["program"].as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Some(explicit.to_owned());
    }
    if let Some(fg_name) = record
        .pointer("/foreground/name")
        .and_then(|v| v.as_str())
        .and_then(match_known_agent_token)
    {
        return Some(fg_name);
    }
    if let Some(fg_argv) = record.pointer("/foreground/argv").and_then(|v| v.as_array()) {
        let args: Vec<String> = fg_argv
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        if let Some(agent_key) = infer_agent_from_argv(&args) {
            return Some(agent_key);
        }
    }
    if let Some(argv) = record.get("argv").and_then(|v| v.as_array()) {
        let args: Vec<String> = argv
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        if let Some(agent_key) = infer_agent_from_argv(&args) {
            return Some(agent_key);
        }
    }
    None
}

/// Convert one `hc terminal.list` terminal record into a live `AgentSession`.
pub fn map_hc_terminal_record(
    host_id: &str,
    machine_name: &str,
    record: &serde_json::Value,
) -> Option<AgentSession> {
    use yard_hc::{
        agent_since, is_pinned_label, seen_turn, status_progress, status_str, status_word,
    };

    let address = record["address"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())?
        .to_owned();
    let state = record["state"].as_str().unwrap_or("live");
    if matches!(state, "finished" | "exited" | "dead") {
        return None;
    }
    if !terminal_is_visible(record) {
        return None;
    }

    let cwd = record
        .pointer("/foreground/cwd")
        .and_then(|v| v.as_str())
        .or_else(|| record["cwd"].as_str())
        .or_else(|| record.pointer("/status/cwd").and_then(|v| v.as_str()))
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    let app_hint = infer_app_hint_from_record(record);

    let word = status_word(&record["status"])
        .or_else(|| record["status"].as_str())
        .or_else(|| record.pointer("/report/state").and_then(|v| v.as_str()))
        .map(str::to_owned);
    let status = map_status_word(word.as_deref());

    let project_cwd = yard_core::tab_sync::record_project_cwd(record);
    let project_name =
        yard_core::tab_sync::label_str(record, yard_core::tab_sync::PROJECT_NAME_LABEL)
            .map(str::to_owned);
    let project_code =
        yard_core::tab_sync::label_str(record, yard_core::tab_sync::PROJECT_CODE_LABEL)
            .map(str::to_owned);
    let project_accent =
        yard_core::tab_sync::label_str(record, yard_core::tab_sync::PROJECT_ACCENT_LABEL)
            .map(str::to_owned);
    let custom_tab_title =
        yard_core::tab_sync::label_str(record, yard_core::tab_sync::TAB_TITLE_LABEL)
            .map(str::to_owned);

    let title_raw = status_str(record, "title")
        .or_else(|| record["title"].as_str().map(str::trim).filter(|s| !s.is_empty()))
        .or_else(|| record["name"].as_str().map(str::trim).filter(|s| !s.is_empty()))
        .or_else(|| {
            cwd.rsplit(['/', '\\'])
                .find(|segment| !segment.is_empty() && *segment != "~")
        })
        .unwrap_or(address.as_str())
        .trim()
        .to_owned();
    let title = if let Some(custom) = custom_tab_title.as_deref() {
        custom.to_owned()
    } else {
        match app_hint.as_deref() {
            Some(app) if !title_raw.is_empty() && !app.eq_ignore_ascii_case(&title_raw) => {
                format!("{app} · {title_raw}")
            }
            Some(app) => app.to_owned(),
            None => title_raw.clone(),
        }
    };

    let msg = status_str(record, "msg").map(str::to_owned);
    let blocked_prompt = if status == AgentStatus::Blocked {
        Some(msg.clone().unwrap_or_else(|| "等待确认".to_owned()))
    } else {
        None
    };
    let summary = msg.unwrap_or_else(|| match status {
        AgentStatus::Blocked => "等待确认".to_owned(),
        AgentStatus::Working => "运行中".to_owned(),
        AgentStatus::Done => "已完成".to_owned(),
        AgentStatus::Error => "出错".to_owned(),
        AgentStatus::Idle => {
            if title_raw.is_empty() {
                "空闲".to_owned()
            } else {
                title_raw.clone()
            }
        }
    });

    let seen = seen_turn(record).unwrap_or(0);
    let turn = record["turn"]
        .as_u64()
        .unwrap_or(seen)
        .max(seen)
        .min(u64::from(u32::MAX)) as u32;
    let seen_turn_value = seen.min(u64::from(u32::MAX)) as u32;
    let pinned = is_pinned_label(record);
    let progress = status_progress(record).map(|value| f32::from(value) / 100.0);
    let pid_hint = record["pid"]
        .as_u64()
        .or_else(|| record.pointer("/foreground/pid").and_then(|v| v.as_u64()))
        .map(|pid| pid.min(u64::from(u32::MAX)) as u32);
    let badge = if let Some(code) = project_code {
        code
    } else if let Some(pcwd) = project_cwd.as_deref() {
        project_badge_from_cwd(pcwd)
    } else if cwd.is_empty() {
        project_badge_from_cwd(&title_raw)
    } else {
        project_badge_from_cwd(&cwd)
    };
    let badge_color = project_accent
        .as_deref()
        .and_then(yard_core::tab_sync::accent_to_hex)
        .unwrap_or_else(|| badge_color_for_badge(&badge))
        .to_owned();
    let last_activity_ms = [
        record["status_ms"].as_u64(),
        record["created_ms"].as_u64(),
        record["finished_ms"].as_u64(),
        agent_since(record),
    ]
    .into_iter()
    .flatten()
    .filter(|&ms| ms > 0)
    .max()
    .unwrap_or_else(crate::models::now_epoch_ms);
    let updated_at = format_epoch_age(Some(last_activity_ms));
    let active = yard_core::tab_sync::active_stamp(record);
    let is_synced_tab =
        yard_core::tab_sync::label_raw(record, yard_core::tab_sync::TAB_LABEL)
            .map(str::trim)
            == Some(yard_core::tab_sync::TAB_OPEN);

    Some(AgentSession {
        id: live_session_id(host_id, &address),
        project_badge: badge,
        badge_color,
        title,
        machine_name: machine_name.to_owned(),
        cwd,
        project_cwd,
        project_name,
        project_accent,
        custom_tab_title,
        status,
        summary,
        updated_at,
        last_activity_ms,
        created_at_ms: record["created_ms"].as_u64().unwrap_or(0),
        pinned,
        progress,
        blocked_prompt,
        chat: Vec::new(),
        terminal: vec![TermLine {
            text: format!("已连接远端终端 {address}"),
            tone: TermTone::Muted,
        }],
        turn,
        seen_turn: seen_turn_value,
        active_seq: active.as_ref().map(|stamp| stamp.seq).unwrap_or(0),
        active_client: active.map(|stamp| stamp.client).unwrap_or_default(),
        is_synced_tab,
        machine_id: Some(host_id.to_owned()),
        terminal_address: Some(address),
        is_live: true,
        transcript_path: None,
        transcript_cursor: None,
        transcript_started_ms: None,
        app_hint,
        pid_hint,
        transcript_checked: false,
        transcript_status: crate::models::TranscriptStatus::Pending,
        context_usage: None,
        stale: false,
        cache_hydrated: true,
    })
}

/// Map a `terminal.list` reply (`{ "terminals": [...] }`) into live sessions.
pub fn map_hc_terminal_list(
    host_id: &str,
    machine_name: &str,
    list: &serde_json::Value,
) -> Vec<AgentSession> {
    list["terminals"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|record| map_hc_terminal_record(host_id, machine_name, record))
        .collect()
}

/// Merge freshly fetched live sessions for `host_id` into the existing agent
/// list: real sessions stay at the front, demo sessions are preserved, and
/// transcript cursors / chat history of still-present sessions survive.
pub fn merge_live_sessions(
    existing: Vec<AgentSession>,
    host_id: &str,
    machine_name: &str,
    incoming: Vec<AgentSession>,
) -> Vec<AgentSession> {
    let mut old_for_host: HashMap<String, AgentSession> = HashMap::new();
    let mut kept_others: Vec<AgentSession> = Vec::with_capacity(existing.len());
    for agent in existing {
        if agent.is_live && agent.machine_id.as_deref() == Some(host_id) {
            old_for_host.insert(agent.id.clone(), agent);
        } else {
            kept_others.push(agent);
        }
    }

    let mut out = Vec::with_capacity(incoming.len() + kept_others.len());
    for mut fresh in incoming {
        if let Some(old) = old_for_host.remove(&fresh.id) {
            fresh.chat = old.chat;
            fresh.terminal = old.terminal;
            fresh.transcript_path = old.transcript_path;
            fresh.transcript_cursor = old.transcript_cursor;
            fresh.transcript_started_ms = old.transcript_started_ms;
            fresh.transcript_checked = old.transcript_checked;
            fresh.transcript_status = if fresh.transcript_path.is_some() {
                crate::models::TranscriptStatus::Found
            } else if matches!(
                old.transcript_status,
                crate::models::TranscriptStatus::TransportLost(_)
            ) {
                // The host reconnected and the session is present again; a
                // stale transport error must not keep it stuck on
                // "正在重连…" when there is no transcript path to rebind.
                crate::models::TranscriptStatus::Pending
            } else {
                old.transcript_status
            };
            fresh.context_usage = old.context_usage;
            fresh.cache_hydrated = old.cache_hydrated;
            if fresh.app_hint.is_none() {
                fresh.app_hint = old.app_hint;
            }
            if fresh.created_at_ms == 0 {
                fresh.created_at_ms = old.created_at_ms;
            }
        }
        fresh.machine_name = machine_name.to_owned();
        fresh.stale = false;
        out.push(fresh);
    }

    out.extend(kept_others);
    out
}

// ---------------------------------------------------------------------------
// Transcript / terminal fallback conversion
// ---------------------------------------------------------------------------

fn format_transcript_time(ts_ms: Option<u64>) -> String {
    let Some(ms) = ts_ms else {
        return String::new();
    };
    use chrono::TimeZone;
    let Ok(ms_i64) = i64::try_from(ms) else {
        return String::new();
    };
    chrono::Local
        .timestamp_millis_opt(ms_i64)
        .single()
        .map(|dt| dt.format("%H:%M").to_string())
        .unwrap_or_default()
}

fn format_duration_ms(duration_ms: Option<u64>) -> String {
    match duration_ms {
        Some(ms) if ms < 1000 => format!("{ms}ms"),
        Some(ms) => format!("{:.1}s", ms as f64 / 1000.0),
        None => String::new(),
    }
}

fn map_tool_status(status: yard_core::ToolStatus) -> ToolStatus {
    match status {
        yard_core::ToolStatus::Running => ToolStatus::Running,
        yard_core::ToolStatus::Done => ToolStatus::Done,
        yard_core::ToolStatus::Error => ToolStatus::Error,
    }
}

fn looks_like_raw_json_payload(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with('{') || trimmed.starts_with('[')
}

/// Convert a normalized `yard_core::ChatItem` into a UI `ChatItem`.
pub fn convert_transcript_item(item: yard_core::ChatItem) -> ChatItem {
    let id = if item.id.trim().is_empty() {
        format!("live-{}", item.seq)
    } else {
        item.id
    };
    let time = format_transcript_time(item.ts_ms);
    match item.kind {
        yard_core::ChatItemKind::UserMessage { text, attachments } => {
            let mut text = text;
            if !attachments.is_empty() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!("[附件] {}", attachments.join(", ")));
            }
            ChatItem::User { id, text, time }
        }
        yard_core::ChatItemKind::AssistantText { markdown, .. } => {
            ChatItem::Assistant { id, text: markdown }
        }
        yard_core::ChatItemKind::Thought { text, duration_ms } => ChatItem::Thought {
            id,
            text,
            duration: format_duration_ms(duration_ms),
        },
        yard_core::ChatItemKind::ToolCall {
            name,
            summary,
            input_preview,
            output_preview,
            status,
            diff_stats,
            file_path,
            diff,
        } => {
            let summary = if summary.trim().is_empty() {
                input_preview
                    .clone()
                    .unwrap_or_else(|| "工具调用".to_owned())
            } else {
                summary
            };
            // Prefer clean tool output (never mix raw LLM JSON arguments into
            // the Output tab when a structured diff or output already exists).
            let output = match (output_preview, input_preview, diff.as_ref()) {
                (Some(out), _, _) => Some(out),
                (None, Some(input), None) if !looks_like_raw_json_payload(&input) => Some(input),
                (None, _, _) => None,
            };
            ChatItem::Tool {
                id,
                name: if name.trim().is_empty() {
                    "Tool".to_owned()
                } else {
                    name
                },
                summary,
                output,
                status: map_tool_status(status),
                diff_stats,
                file_id: file_path,
                diff,
            }
        }
        yard_core::ChatItemKind::SystemNote { text } => ChatItem::SystemNote { id, text },
        yard_core::ChatItemKind::RawFallback { text } => ChatItem::RawFallback { id, text },
    }
}

/// Convert a transcript batch (borrowing) and infer missing thinking durations.
pub fn convert_transcript_items(items: &[yard_core::ChatItem]) -> Vec<ChatItem> {
    let mut out: Vec<ChatItem> = Vec::with_capacity(items.len());
    for (idx, raw) in items.iter().enumerate() {
        let mut converted = convert_transcript_item(raw.clone());
        if let ChatItem::Thought { duration, .. } = &mut converted {
            if duration.is_empty() {
                let next_ts = items.get(idx + 1).and_then(|next| next.ts_ms);
                if let (Some(ts), Some(next_ts)) = (raw.ts_ms, next_ts) {
                    if next_ts > ts {
                        *duration = format_duration_ms(Some(next_ts - ts));
                    }
                }
            }
        }
        out.push(converted);
    }
    out
}

/// Owning variant of [`convert_transcript_items`] avoiding per-item clones on
/// the hot streaming watch path.
pub fn convert_transcript_items_owned(items: Vec<yard_core::ChatItem>) -> Vec<ChatItem> {
    let next_timestamps: Vec<Option<u64>> = (0..items.len())
        .map(|idx| items.get(idx + 1).and_then(|next| next.ts_ms))
        .collect();
    let mut out: Vec<ChatItem> = Vec::with_capacity(items.len());
    for (raw, next_ts) in items.into_iter().zip(next_timestamps) {
        let raw_ts = raw.ts_ms;
        let mut converted = convert_transcript_item(raw);
        if let ChatItem::Thought { duration, .. } = &mut converted
            && duration.is_empty()
            && let (Some(ts), Some(next_ts)) = (raw_ts, next_ts)
            && next_ts > ts
        {
            *duration = format_duration_ms(Some(next_ts - ts));
        }
        out.push(converted);
    }
    out
}

/// Convert plain `terminal.read` text into displayable terminal lines.
pub fn terminal_lines_from_text(text: &str) -> Vec<TermLine> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let raw: Vec<&str> = normalized.lines().map(str::trim_end).collect();
    // Skip leading blank rows common on full-screen TUIs (`opencode`, `pi`,
    // `agy`) running in tall headless buffers, and collapse large blank gaps.
    let first_non_empty = raw.iter().position(|line| !line.is_empty());
    let Some(first) = first_non_empty else {
        return Vec::new();
    };
    let last = raw
        .iter()
        .rposition(|line| !line.is_empty())
        .unwrap_or(first);
    let mut compact: Vec<&str> = Vec::with_capacity(last - first + 1);
    let mut blank_run = 0usize;
    for &line in &raw[first..=last] {
        if line.is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                compact.push(line);
            }
        } else {
            blank_run = 0;
            compact.push(line);
        }
    }
    let start = compact.len().saturating_sub(400);
    let visible = &compact[start..];
    // Full-screen TUIs running in a tall headless buffer (for example
    // OpenCode in a 200-column screen) center their UI with a wide common
    // left margin. Strip that shared margin (only when it is large enough to
    // be a TUI frame) so the phone viewport starts on the actual content
    // instead of showing a blank left band.
    let common_indent = visible
        .iter()
        .filter(|line| !line.is_empty())
        .map(|line| line.len() - line.trim_start_matches([' ', '\t']).len())
        .min()
        .unwrap_or(0);
    let dedent = common_indent >= 8;
    visible
        .iter()
        .map(|&trimmed| {
            let text = if dedent && trimmed.len() >= common_indent {
                &trimmed[common_indent..]
            } else {
                trimmed
            };
            let tone = classify_terminal_line(text);
            TermLine {
                text: text.to_owned(),
                tone,
            }
        })
        .collect()
}

fn classify_terminal_line(line: &str) -> TermTone {
    let trimmed = line.trim_start();
    if trimmed.is_empty() {
        TermTone::Default
    } else if trimmed.starts_with('●') {
        TermTone::Blue
    } else if trimmed.starts_with("$ ") || trimmed.starts_with("PS ") {
        TermTone::Green
    } else if trimmed.starts_with('✓') {
        TermTone::Cyan
    } else if trimmed.starts_with('?')
        || trimmed.contains("[y/n]")
        || trimmed.contains("Allow:")
    {
        TermTone::Amber
    } else if trimmed.starts_with('✗')
        || trimmed.to_ascii_lowercase().contains("error")
        || trimmed.starts_with("失败")
    {
        TermTone::Red
    } else {
        TermTone::Default
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use yard_mobile_core::parse_ssh_target;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "yard-mobile-app-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn ssh_target_parsing_matches_core_rules() {
        let parsed = parse_ssh_target("alice@example.com:2222").expect("parse");
        assert_eq!(parsed.host, "example.com");
        assert_eq!(parsed.port, 2222);
        assert_eq!(parsed.user.as_deref(), Some("alice"));
        let parsed = parse_ssh_target("root@100.64.0.2").expect("parse");
        assert_eq!(parsed.host, "100.64.0.2");
        assert_eq!(parsed.port, 22);
        assert_eq!(parsed.user.as_deref(), Some("root"));
        assert!(parse_ssh_target("host:abc").is_err());
        assert!(parse_ssh_target("").is_err());
    }

    #[test]
    fn persistent_core_generates_key_at_keys_dir_and_reloads_with_hosts() {
        let dir = temp_dir("persist");
        let first_public;
        let first_fp;
        let saved_host;
        {
            let core = open_core_at(&dir).expect("open core");
            assert!(dir.join("keys").join("id_ed25519").is_file());
            assert!(!dir.join("device_ed25519").exists());

            let info = core.key_info();
            assert!(info.public_key.starts_with("ssh-ed25519 "));
            assert!(info.fingerprint.starts_with("SHA256:"));
            assert_eq!(info.comment, "yard@android");
            first_public = info.public_key;
            first_fp = info.fingerprint;

            let mut cfg = HostConfig::new("", "VPS", "vps.example.com", 2222, "alice");
            cfg.hc_version = "0.1.23".into();
            saved_host = core.hosts_add(cfg).expect("add host");
            assert_eq!(saved_host.id, "vps");
            assert!(dir.join("hosts.json").is_file());
        }

        {
            let core = open_core_at(&dir).expect("reopen core");
            let info = core.key_info();
            assert_eq!(info.public_key, first_public);
            assert_eq!(info.fingerprint, first_fp);

            let list = core.hosts_list();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].id, "vps");
            assert_eq!(list[0].port, 2222);
            assert_eq!(list[0].user, "alice");

            let machines = machines_with_core(Some(&core));
            assert_eq!(machines.len(), 1);
            assert_eq!(machines[0].id, "vps");
            assert!(machines[0].saved);
            assert!(!machines[0].online);
        }

        {
            let core = open_core_at(&dir).expect("reopen for remove");
            assert!(core.hosts_remove("vps").expect("remove"));
            assert!(!core.hosts_remove("vps").expect("remove missing"));
            let regen = core.regenerate_key(None).expect("regenerate");
            assert_ne!(regen.public_key, first_public);
            assert_ne!(regen.fingerprint, first_fp);
        }

        {
            let core = open_core_at(&dir).expect("reopen after regenerate");
            assert!(core.hosts_list().is_empty());
            assert!(core
                .key_info()
                .public_key
                .starts_with("ssh-ed25519 "));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn in_memory_fallback_core_supports_key_and_host_crud() {
        let core = MobileCore::in_memory().expect("in-memory core");
        let first = core.key_info();
        let regen = core.regenerate_key(Some("yard@test")).expect("regen");
        assert_ne!(first.fingerprint, regen.fingerprint);
        assert!(regen.public_key.ends_with(" yard@test"));

        let added = core
            .hosts_add(HostConfig::new("", "Box", "box.example.com", 22, "root"))
            .expect("add");
        assert_eq!(added.id, "box");
        assert_eq!(core.hosts_list().len(), 1);
        assert!(core.hosts_remove("box").expect("remove"));
        assert!(core.hosts_list().is_empty());
    }

    #[test]
    fn machines_without_core_is_empty() {
        let machines = machines_with_core(None);
        assert!(machines.is_empty());
    }

    #[test]
    fn hc_terminal_list_maps_to_live_agent_sessions() {
        let list = serde_json::json!({
            "terminals": [
                {
                    "address": "t1",
                    "state": "live",
                    "cwd": "/home/u/neo-yard",
                    "pid": 4242,
                    "turn": 5,
                    "labels": {
                        "herdr.pinned": "1",
                        "herdr.seen": "4",
                        "neo-yard.active": "12:desktop",
                        "neo-yard.tab": "1"
                    },
                    "status": {
                        "state": "blocked",
                        "app": "claude-code",
                        "title": "Fix login",
                        "msg": "Allow git push origin main",
                        "progress": 65
                    },
                    "status_ms": 1_700_000_000_000u64
                },
                {
                    "address": "t2",
                    "state": "live",
                    "cwd": "/srv/api-gateway/",
                    "labels": { "herdr.pinned": "", "herdr.seen": "" },
                    "status": "working"
                },
                {
                    "address": "t3",
                    "state": "finished",
                    "cwd": "/tmp/done",
                    "status": { "state": "done" }
                }
            ]
        });
        let sessions = map_hc_terminal_list("vps", "VPS", &list);
        assert_eq!(sessions.len(), 2);

        let first = &sessions[0];
        assert!(first.is_live);
        assert_eq!(first.machine_id.as_deref(), Some("vps"));
        assert_eq!(first.terminal_address.as_deref(), Some("t1"));
        assert_eq!(first.id, "live:vps:t1");
        assert_eq!(first.status, AgentStatus::Blocked);
        assert!(first.pinned);
        assert_eq!(first.seen_turn, 4);
        assert_eq!(first.turn, 5);
        assert_eq!(first.active_seq, 12);
        assert_eq!(first.active_client, "desktop");
        assert!(first.is_synced_tab);
        assert_eq!(first.project_badge, "NY");
        assert_eq!(first.blocked_prompt.as_deref(), Some("Allow git push origin main"));
        assert_eq!(first.progress, Some(0.65));
        assert_eq!(first.pid_hint, Some(4242));
        assert_eq!(first.app_hint.as_deref(), Some("claude-code"));
        assert_eq!(first.machine_name, "VPS");
        assert!(first.title.contains("claude-code"));
        assert!(!first.transcript_checked);

        let second = &sessions[1];
        assert_eq!(second.status, AgentStatus::Working);
        assert!(!second.pinned);
        assert_eq!(second.seen_turn, 0);
        assert_eq!(second.active_seq, 0);
        assert!(second.active_client.is_empty());
        assert!(!second.is_synced_tab);
        assert_eq!(second.project_badge, "AG");
        assert!(second.blocked_prompt.is_none());

        assert_eq!(project_badge_from_cwd("~/neo-yard"), "NY");
        assert_eq!(project_badge_from_cwd("~/mobile"), "MO");
        assert_eq!(project_badge_from_cwd(""), "HM");
    }

    #[test]
    fn closed_and_parked_terminals_are_filtered_out() {
        let list = serde_json::json!({
            "terminals": [
                { "address": "t1", "state": "live", "keep": false, "labels": { "herdr.space": "", "herdr.tab": "" } },
                { "address": "t2", "state": "live", "keep": false, "labels": { "neo-yard.session": "sess-1", "title": "sess-1" } },
                { "address": "t3", "state": "live", "keep": true, "labels": { "neo-yard.session": "sess-1", "title": "sess-1" }, "created_ms": 1_700_000_000_000u64 },
                { "address": "t4", "state": "live", "keep": false, "labels": { "neo-yard.source": "mobile" } },
                { "address": "t5", "state": "live", "keep": false, "labels": { "herdr.space": "sp1", "herdr.tab": "tb1" } },
                { "address": "t6", "state": "live", "keep": false, "labels": {} },
                { "address": "t7", "state": "finished", "keep": true, "labels": { "herdr.space": "sp1" } }
            ]
        });
        let sessions = map_hc_terminal_list("vps", "VPS", &list);
        let addresses: Vec<&str> = sessions
            .iter()
            .filter_map(|s| s.terminal_address.as_deref())
            .collect();
        assert_eq!(addresses, vec!["t3", "t4", "t5"]);
        let t3 = sessions
            .iter()
            .find(|s| s.terminal_address.as_deref() == Some("t3"))
            .unwrap();
        assert_eq!(t3.last_activity_ms, 1_700_000_000_000);
    }

    #[test]
    fn thought_duration_falls_back_to_next_timestamp_and_hides_when_unknown() {
        use yard_core::{ChatItem as CoreItem, ChatItemKind};
        let items = vec![
            CoreItem {
                id: "t1".to_owned(),
                seq: 1,
                ts_ms: Some(1_000),
                kind: ChatItemKind::Thought {
                    text: "thinking".to_owned(),
                    duration_ms: None,
                },
            },
            CoreItem {
                id: "a1".to_owned(),
                seq: 2,
                ts_ms: Some(2_500),
                kind: ChatItemKind::AssistantText {
                    markdown: "done".to_owned(),
                    streaming: false,
                },
            },
        ];
        let converted = convert_transcript_items(&items);
        assert!(matches!(&converted[0], ChatItem::Thought { duration, .. } if duration == "1.5s"));

        let unknown = convert_transcript_item(CoreItem {
            id: "t2".to_owned(),
            seq: 3,
            ts_ms: None,
            kind: ChatItemKind::Thought {
                text: "thinking".to_owned(),
                duration_ms: None,
            },
        });
        assert!(matches!(unknown, ChatItem::Thought { duration, .. } if duration.is_empty()));
    }

    #[test]
    fn transcript_time_uses_local_timezone() {
        use chrono::TimeZone;
        let naive = chrono::Local::now()
            .date_naive()
            .and_hms_opt(13, 20, 0)
            .expect("valid local time");
        if let Some(dt) = chrono::Local.from_local_datetime(&naive).single() {
            assert_eq!(
                format_transcript_time(Some(dt.timestamp_millis() as u64)),
                "13:20"
            );
        }
    }

    #[test]
    fn transcript_items_convert_for_every_kind() {
        use yard_core::{ChatItem as CoreItem, ChatItemKind, ToolStatus as CoreToolStatus};

        let ts_ms = 19 * 3_600_000 + 19 * 60_000;
        let expected_time = format_transcript_time(Some(ts_ms));
        let base = |id: &str, seq: u64, kind: ChatItemKind| CoreItem {
            id: id.to_owned(),
            seq,
            ts_ms: Some(ts_ms),
            kind,
        };

        let user = convert_transcript_item(base(
            "u1",
            1,
            ChatItemKind::UserMessage {
                text: "hello".into(),
                attachments: vec!["shot.png".into()],
            },
        ));
        match user {
            ChatItem::User { id, text, time } => {
                assert_eq!(id, "u1");
                assert!(text.contains("hello"));
                assert!(text.contains("shot.png"));
                assert_eq!(time, expected_time);
            }
            other => panic!("unexpected user mapping: {other:?}"),
        }

        let assistant = convert_transcript_item(base(
            "a1",
            2,
            ChatItemKind::AssistantText {
                markdown: "done".into(),
                streaming: false,
            },
        ));
        assert!(matches!(assistant, ChatItem::Assistant { ref text, .. } if text == "done"));

        let thought = convert_transcript_item(base(
            "t1",
            3,
            ChatItemKind::Thought {
                text: "thinking".into(),
                duration_ms: Some(1_200),
            },
        ));
        match thought {
            ChatItem::Thought { text, duration, .. } => {
                assert_eq!(text, "thinking");
                assert_eq!(duration, "1.2s");
            }
            other => panic!("unexpected thought mapping: {other:?}"),
        }

        let tool = convert_transcript_item(base(
            "tool1",
            4,
            ChatItemKind::ToolCall {
                name: "Edit".into(),
                summary: "src/lib.rs".into(),
                input_preview: Some("+1 -0".into()),
                output_preview: Some("updated".into()),
                status: CoreToolStatus::Done,
                diff_stats: Some((1, 0)),
                file_path: Some("src/lib.rs".into()),
                diff: Some("@@ -1,1 +1,2 @@\n+line".into()),
            },
        ));
        match tool {
            ChatItem::Tool {
                name,
                summary,
                status,
                diff_stats,
                file_id,
                diff,
                ..
            } => {
                assert_eq!(name, "Edit");
                assert_eq!(summary, "src/lib.rs");
                assert_eq!(status, ToolStatus::Done);
                assert_eq!(diff_stats, Some((1, 0)));
                assert_eq!(file_id.as_deref(), Some("src/lib.rs"));
                assert!(diff.as_deref().is_some_and(|d| d.contains("+line")));
            }
            other => panic!("unexpected tool mapping: {other:?}"),
        }

        let system = convert_transcript_item(base(
            "s1",
            5,
            ChatItemKind::SystemNote {
                text: "session resumed".into(),
            },
        ));
        assert!(
            matches!(system, ChatItem::SystemNote { ref text, .. } if text == "session resumed")
        );

        let raw = convert_transcript_item(CoreItem {
            id: String::new(),
            seq: 6,
            ts_ms: None,
            kind: ChatItemKind::RawFallback {
                text: "unknown block".into(),
            },
        });
        assert!(matches!(raw, ChatItem::RawFallback { ref id, .. } if id == "live-6"));
    }

    #[test]
    fn merge_live_sessions_places_live_first_and_preserves_state() {
        let mut existing = crate::models::initial_agents();
        let list = serde_json::json!({
            "terminals": [{
                "address": "t1",
                "state": "live",
                "cwd": "/home/u/neo-yard",
                "status": { "state": "working", "app": "claude", "title": "Fix" },
                "labels": { "herdr.seen": "2" }
            }]
        });
        let mut incoming = map_hc_terminal_list("vps", "VPS", &list);
        // Seed existing live session state (chat + cursor) that must survive sync.
        let mut old_live = incoming[0].clone();
        old_live.chat.push(ChatItem::Assistant {
            id: "a1".into(),
            text: "cached".into(),
        });
        old_live.transcript_path = Some("/tmp/session.jsonl".into());
        old_live.transcript_cursor = Some(yard_core::TranscriptCursor::new("/tmp/session.jsonl"));
        old_live.transcript_checked = true;
        existing.push(old_live);
        incoming[0].status = AgentStatus::Blocked;

        let merged = merge_live_sessions(existing, "vps", "VPS", incoming);
        assert!(merged[0].is_live);
        assert_eq!(merged[0].status, AgentStatus::Blocked);
        assert_eq!(merged[0].chat.len(), 1);
        assert_eq!(merged[0].transcript_path.as_deref(), Some("/tmp/session.jsonl"));
        assert!(merged[0].transcript_cursor.is_some());
        assert!(merged.iter().skip(1).all(|agent| !agent.is_live));

        let sorted = crate::models::sort_agent_sessions(merged);
        assert!(sorted[0].is_live);
    }

    #[test]
    fn terminal_lines_from_text_trims_leading_and_trailing_blanks_and_collapses_gaps() {
        let raw = "\n\n\n   \n\n● working\n\n\n\n$ ls\n  \n\n";
        let lines = terminal_lines_from_text(raw);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, vec!["● working", "", "$ ls"]);
        assert_eq!(lines[0].tone, TermTone::Blue);
        assert_eq!(lines[2].tone, TermTone::Green);

        assert!(terminal_lines_from_text("\n   \r\n\t\n").is_empty());

        // Centered wide TUI frames drop their shared left margin; a small
        // intentional indentation (below 8 columns) is preserved.
        let centered = "\n          Search models\n          Big Pickle\n\n          Build · dsf4.1\n";
        let centered_lines = terminal_lines_from_text(centered);
        let texts: Vec<&str> = centered_lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, vec!["Search models", "Big Pickle", "", "Build · dsf4.1"]);
        let indented = "  one\n    two\n";
        let indented_lines = terminal_lines_from_text(indented);
        assert_eq!(indented_lines[0].text, "  one");
        assert_eq!(indented_lines[1].text, "    two");
    }

    #[test]
    fn empty_title_with_app_hint_falls_back_without_trailing_middot() {
        let list = serde_json::json!({
            "terminals": [
                {
                    "address": "t15",
                    "state": "live",
                    "cwd": "/home",
                    "title": "",
                    "name": "   ",
                    "status": {
                        "state": "idle",
                        "app": "antigravity",
                        "title": ""
                    }
                },
                {
                    "address": "t16",
                    "state": "live",
                    "cwd": "",
                    "title": "   ",
                    "status": {
                        "state": "idle",
                        "app": "antigravity"
                    }
                }
            ]
        });
        let sessions = map_hc_terminal_list("gw", "server-vm", &list);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].title, "antigravity · home");
        assert!(!sessions[0].title.ends_with(" · "));
        assert_eq!(sessions[1].title, "antigravity · t16");
        assert!(!sessions[1].title.ends_with(" · "));
    }

    #[test]
    fn synced_labels_override_cwd_badge_accent_title_and_filter_ports_or_closed() {
        let list = serde_json::json!({
            "terminals": [
                {
                    "address": "t1",
                    "state": "live",
                    "keep": true,
                    "cwd": "/home/u/neo-yard/mobile",
                    "labels": {
                        "neo-yard.tab": "1",
                        "neo-yard.project_cwd": r"D:\Coding\neo-yard\",
                        "neo-yard.project_name": "neo-yard",
                        "neo-yard.project_code": "NY",
                        "neo-yard.project_accent": "violet",
                        "neo-yard.tab_title": "主控终端"
                    }
                },
                {
                    "address": "t2",
                    "state": "live",
                    "keep": true,
                    "labels": { "neo-yard.tab": "0", "neo-yard.source": "mobile" }
                },
                {
                    "address": "t3",
                    "state": "live",
                    "keep": true,
                    "labels": { "neo-yard.port": "rule-1" }
                }
            ]
        });
        let sessions = map_hc_terminal_list("pc", "PC", &list);
        assert_eq!(sessions.len(), 1);
        let s = &sessions[0];
        assert_eq!(s.project_cwd.as_deref(), Some("D:/Coding/neo-yard"));
        assert_eq!(s.project_name.as_deref(), Some("neo-yard"));
        assert_eq!(s.project_badge, "NY");
        assert_eq!(s.badge_color, "#a78bfa");
        assert_eq!(s.custom_tab_title.as_deref(), Some("主控终端"));
        assert_eq!(s.title, "主控终端");
    }

    #[test]
    fn app_hint_is_inferred_from_argv_and_foreground_and_preserved_across_merges() {
        let wrapped_claude = yard_core::programs::remote_launch_posix_argv(&["claude".into()]);
        let list = serde_json::json!({
            "terminals": [
                {
                    "address": "t1",
                    "state": "live",
                    "cwd": "/home/u/app",
                    "created_ms": 1_700_000_100_000u64,
                    "argv": wrapped_claude,
                    "labels": { "neo-yard.tab": "1", "neo-yard.source": "mobile" }
                },
                {
                    "address": "t2",
                    "state": "live",
                    "cwd": "/home/u/app",
                    "created_ms": 1_700_000_200_000u64,
                    "argv": ["codex", "--no-daemon"],
                    "labels": { "neo-yard.tab": "1", "neo-yard.source": "mobile" }
                },
                {
                    "address": "t3",
                    "state": "live",
                    "cwd": "/home/u/app",
                    "created_ms": 1_700_000_300_000u64,
                    "foreground": {
                        "pid": 99,
                        "name": "node",
                        "argv": ["node", "/usr/local/bin/pi"],
                        "cwd": "/home/u/app"
                    },
                    "labels": { "neo-yard.tab": "1", "neo-yard.source": "mobile" }
                },
                {
                    "address": "t4",
                    "state": "live",
                    "cwd": "/home/u/app",
                    "created_ms": 1_700_000_400_000u64,
                    "argv": [],
                    "foreground": {
                        "pid": 100,
                        "name": "zsh",
                        "argv": ["-zsh"],
                        "cwd": "/home/u/app"
                    },
                    "labels": { "neo-yard.tab": "1", "neo-yard.source": "mobile" }
                }
            ]
        });
        let sessions = map_hc_terminal_list("vps", "VPS", &list);
        assert_eq!(sessions.len(), 4);
        assert_eq!(sessions[0].app_hint.as_deref(), Some("claude"));
        assert_eq!(sessions[1].app_hint.as_deref(), Some("codex"));
        assert_eq!(sessions[2].app_hint.as_deref(), Some("pi"));
        assert!(sessions[3].app_hint.is_none());

        // When a subsequent terminal.list event omits argv/status, merge keeps
        // the previously known app_hint and created_at_ms instead of wiping them.
        let bare = serde_json::json!({
            "terminals": [{
                "address": "t1",
                "state": "live",
                "cwd": "/home/u/app",
                "labels": { "neo-yard.tab": "1", "neo-yard.source": "mobile" }
            }]
        });
        let incoming = map_hc_terminal_list("vps", "VPS", &bare);
        assert!(incoming[0].app_hint.is_none());
        let merged = merge_live_sessions(sessions, "vps", "VPS", incoming);
        assert_eq!(merged[0].app_hint.as_deref(), Some("claude"));
        assert_eq!(merged[0].created_at_ms, 1_700_000_100_000);
    }
}
