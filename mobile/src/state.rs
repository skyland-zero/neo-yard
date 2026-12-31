//! Central reactive state and actions (1:1 port of `mobile/src/state/store.ts`
//! with direct `yard-mobile-core` integration).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nsh_core::platform::{HttpCache, HttpRequest};
use nsh_core::{LayoutAnimation, LayoutTransition};
use nsh_core::prelude::*;
use yard_core::{TranscriptCandidate, TranscriptCursor, TranscriptTailResult};
use yard_mobile_core::{HostConfig, MobileCore, parse_ssh_target};

use crate::core as core_io;
use crate::models::*;
use crate::theme::{Palette, get_palette, motion_enabled, spring_for};

const MIRROR_CHANNEL_MANIFEST_URL: &str = "https://dl.skyland.bond/latest.json";

/// Fast probe (4 s cap) against the Cloudflare Worker mirror so Android uses the
/// `mirror` channel when healthy and falls back cleanly to GitHub Releases if the
/// domain expires, times out, or has not published `latest-mirror.json` yet.
async fn mirror_channel_ready() -> bool {
    let req = HttpRequest::new("HEAD", MIRROR_CHANNEL_MANIFEST_URL).cache(HttpCache::NoStore);
    let mut probe = pin!(nsh_core::element::fetch(req));
    let mut timeout = pin!(timer(Duration::from_secs(4)));
    std::future::poll_fn(|cx| {
        if let Poll::Ready(res) = probe.as_mut().poll(cx) {
            return Poll::Ready(res.is_ok_and(|r| r.ok()));
        }
        if timeout.as_mut().poll(cx).is_ready() {
            return Poll::Ready(false);
        }
        Poll::Pending
    })
    .await
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Counts {
    pub all: usize,
    pub blocked: usize,
    pub done: usize,
    pub working: usize,
    pub online_machines: usize,
    pub offline_machines: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CoreStatus {
    pub core_available: bool,
    pub persistent: bool,
    pub key_path: Option<String>,
    pub storage_label: String,
    pub init_error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolDetailTab {
    Diff,
    Output,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolDetailItem {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub output: String,
    pub status: ToolStatus,
    pub diff_stats: Option<(u32, u32)>,
    pub file_id: Option<String>,
    pub tab: ToolDetailTab,
}

#[derive(Clone)]
pub struct AppState {
    pub active_tab: Signal<MobileTab>,
    pub last_main_tab: Signal<MainTab>,
    pub panel_mode: Signal<PanelMode>,
    pub code_mode: Signal<CodeMode>,
    pub inbox_filter: Signal<InboxFilter>,
    pub inbox_visible_limit: Signal<usize>,
    pub inbox_more_open: Signal<bool>,
    pub inbox_more_limit: Signal<usize>,

    pub machines: Signal<Vec<Machine>>,
    pub agents: Signal<Vec<AgentSession>>,
    pub active_agent_id: Signal<String>,

    pub changed_files: Signal<Vec<ChangedFile>>,
    pub active_diff_file_id: Signal<String>,
    pub expanded_thoughts: Signal<HashSet<String>>,
    pub expanded_tools: Signal<HashSet<String>>,

    pub theme_pref: Signal<ThemePref>,
    pub interface_style: Signal<InterfaceStyle>,
    pub bg_style: Signal<BgStyle>,
    pub glass_blur_px: Signal<f32>,
    pub glass_opacity: Signal<f32>,
    pub motion_mode: Signal<MotionMode>,
    pub claude_hooks_enabled: Signal<bool>,
    pub term_font_size: Signal<f32>,

    pub device_pub_key: Signal<String>,
    pub device_fingerprint: Signal<String>,
    /// Secondary confirmation before replacing the device SSH identity key.
    pub regen_key_confirm_open: Signal<bool>,
    pub add_host_open: Signal<bool>,
    pub new_session_open: Signal<bool>,
    pub new_session_host_id: Signal<String>,
    pub detected_agents_by_host:
        Signal<HashMap<String, Vec<yard_core::programs::DetectedAgent>>>,
    pub agents_probing_host: Signal<Option<String>>,
    pub agents_probe_error_by_host: Signal<HashMap<String, String>>,
    pub templates_by_host: Signal<HashMap<String, Vec<(String, String)>>>,
    pub settings_open: Signal<bool>,
    /// Bottom sheet for non-invasive Agent CLI model switching.
    pub model_switch_open: Signal<bool>,
    /// Bottom sheet for context usage inspection, compaction and CLI slash commands.
    pub context_sheet_open: Signal<bool>,
    /// Cached selectable model list for the active session's Agent CLI.
    pub model_list: Signal<ModelListState>,
    pub update_checking: Signal<bool>,
    pub commit_open: Signal<bool>,
    pub drawer_open: Signal<bool>,
    pub detail_drawer_open: Signal<bool>,
    pub detail_drawer_item: Signal<Option<ToolDetailItem>>,
    pub toast_msg: Signal<Option<String>>,

    pub ctrl_latched: Signal<bool>,
    pub alt_latched: Signal<bool>,
    pub compose_draft: Signal<String>,

    pub is_dark: Memo<bool>,
    pub palette: Memo<Palette>,
    pub glass_on: Memo<bool>,
    pub active_agent: Memo<Option<AgentSession>>,
    pub active_diff_file: Memo<Option<ChangedFile>>,
    pub counts: Memo<Counts>,

    pub core_status: CoreStatus,
    /// True when running inside a live NSH engine (timers/spawn are usable).
    pub runtime_available: bool,
    pub toast_gen: Rc<Cell<u64>>,
    pub seq: Rc<Cell<u64>>,
    /// Live agent ids with an in-flight background transcript/terminal refresh.
    pub live_inflight: Rc<RefCell<HashSet<String>>>,
    /// Generation counter used to stop stale live polling loops.
    pub live_poll_gen: Rc<Cell<u64>>,
    /// Last transcript-match retry time per session (throttles re-matching
    /// while a new session's `.jsonl` file is not created yet).
    pub live_match_retry: Rc<RefCell<HashMap<String, Instant>>>,
    /// Generation counter that discards stale model-list fetch results.
    pub model_list_gen: Rc<Cell<u64>>,
    /// Session whose chat items have already been rendered/animated.
    pub chat_anim_agent: Rc<RefCell<String>>,
    /// Chat item ids already shown for `chat_anim_agent`; only new ids animate.
    pub chat_anim_seen: Rc<RefCell<HashSet<String>>>,
    /// Root reactive owner so async tasks started from transient buttons,
    /// cards, or drawers are not cancelled when that child unmounts.
    pub app_owner: Owner,
}

/// Parse `expected <fp>, got <fp>` from a TOFU host-key mismatch error string.
pub fn parse_tofu_mismatch(err: &str) -> Option<(String, String)> {
    let lower = err.to_ascii_lowercase();
    if !(lower.contains("mismatch") || (lower.contains("expected") && lower.contains("got"))) {
        return None;
    }
    fn token_after(err: &str, label: &str) -> Option<String> {
        let lower = err.to_ascii_lowercase();
        let mut search_from = 0usize;
        while let Some(found) = lower[search_from..].find(label) {
            let index = search_from + found;
            let before_ok = index == 0
                || lower[..index]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_ascii_alphanumeric());
            let after_label = index + label.len();
            if before_ok {
                let rest = err[after_label..].trim_start_matches(|c: char| {
                    c == ':' || c == '=' || c == ' ' || c == '\t'
                });
                let rest = rest
                    .strip_prefix('"')
                    .or_else(|| rest.strip_prefix('\''))
                    .unwrap_or(rest);
                if !rest.is_empty() {
                    let end = rest
                        .find(|c: char| {
                            c == ','
                                || c == ';'
                                || c == ')'
                                || c == '，'
                                || c == '；'
                                || c.is_whitespace()
                        })
                        .unwrap_or(rest.len());
                    let token = rest[..end]
                        .trim_matches(|c: char| c == '"' || c == '\'' || c == '`')
                        .trim();
                    if !token.is_empty() {
                        return Some(token.to_owned());
                    }
                }
            }
            search_from = index + label.len();
            if search_from >= lower.len() {
                break;
            }
        }
        None
    }
    let expected = token_after(err, "expected");
    let actual = token_after(err, "got").or_else(|| token_after(err, "actual"));
    match (&expected, &actual) {
        (Some(expected), Some(actual)) => Some((expected.clone(), actual.clone())),
        _ if lower.contains("mismatch") => Some((
            expected.unwrap_or_else(|| "未知".to_owned()),
            actual.unwrap_or_else(|| "未知".to_owned()),
        )),
        _ => None,
    }
}

/// Map a UI key + Ctrl/Alt latches to `keys.json` syntax used by `hc terminal.keys`.
pub fn hc_key_name(key: &str, ctrl_latched: bool, alt_latched: bool) -> String {
    let mut ctrl = ctrl_latched;
    let mut alt = alt_latched;
    let mut base = key.trim().to_owned();
    loop {
        let lower = base.to_ascii_lowercase();
        if lower.starts_with("ctrl+") {
            ctrl = true;
            base = base[5..].to_owned();
        } else if lower.starts_with("alt+") {
            alt = true;
            base = base[4..].to_owned();
        } else {
            break;
        }
    }
    let base_norm = match base.as_str() {
        "^C" | "^c" => {
            ctrl = true;
            "c".to_owned()
        }
        "Esc" | "esc" | "escape" | "Escape" => "escape".to_owned(),
        "Tab" | "tab" => "tab".to_owned(),
        "Enter" | "enter" | "Return" => "enter".to_owned(),
        "Backspace" | "backspace" => "backspace".to_owned(),
        "↑" | "Up" | "up" | "ArrowUp" => "up".to_owned(),
        "↓" | "Down" | "down" | "ArrowDown" => "down".to_owned(),
        "←" | "Left" | "left" | "ArrowLeft" => "left".to_owned(),
        "→" | "Right" | "right" | "ArrowRight" => "right".to_owned(),
        other => other.to_ascii_lowercase(),
    };
    let mut out = String::new();
    if ctrl {
        out.push_str("ctrl+");
    }
    if alt {
        out.push_str("alt+");
    }
    out.push_str(&base_norm);
    out
}

/// Return `(host_id, terminal_address)` only for real live sessions.
pub fn live_target(session: &AgentSession) -> Option<(String, String)> {
    if !session.is_live {
        return None;
    }
    let host_id = session
        .machine_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    let address = session
        .terminal_address
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())?;
    Some((host_id.to_owned(), address.to_owned()))
}

fn clean_tool_version(raw: Option<&str>, prefixes: &[&str]) -> String {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return String::new();
    };
    let mut line = raw.lines().next().unwrap_or(raw).trim();
    for prefix in prefixes {
        if let Some(rest) = line.strip_prefix(prefix) {
            line = rest.trim();
            break;
        }
    }
    if let Some(rest) = line.strip_prefix('v').or_else(|| line.strip_prefix('V'))
        && rest.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        line = rest;
    }
    line.to_owned()
}

enum ConnectResult {
    Connected {
        latency_ms: u32,
        fingerprint: String,
        hc_version: String,
        agent_version: String,
        probe_error: Option<String>,
        sessions: Vec<AgentSession>,
        sync_error: Option<String>,
    },
    TofuMismatch {
        expected: String,
        actual: String,
    },
    Failed(String),
}

#[derive(Clone)]
struct LiveRefreshRequest {
    agent_id: String,
    host_id: String,
    address: String,
    cwd: String,
    app_hint: Option<String>,
    pid_hint: Option<u32>,
    transcript_path: Option<String>,
    transcript_cursor: Option<TranscriptCursor>,
    transcript_checked: bool,
    allow_match: bool,
    read_terminal: bool,
}

struct LiveRefreshResult {
    agent_id: String,
    transcript_path: Option<String>,
    tail: Option<TranscriptTailResult>,
    transcript_failed: bool,
    terminal_text: Option<String>,
    terminal_err: Option<String>,
}

fn pick_transcript_candidate<'a>(
    candidates: &'a [TranscriptCandidate],
    app_hint: Option<&str>,
) -> Option<&'a TranscriptCandidate> {
    use yard_core::TranscriptSource;
    let hint = app_hint.unwrap_or("").trim().to_ascii_lowercase();
    let cwd_scoped = hint.starts_with("claude")
        || hint.starts_with("codex")
        || hint == "pi"
        || hint.starts_with("pi ")
        || hint.starts_with("opencode");
    let strong = |candidate: &TranscriptCandidate| {
        candidate.reason.contains("session cwd matches")
            || candidate.reason.contains("open .jsonl fd")
            || matches!(
                candidate.source,
                TranscriptSource::Antigravity | TranscriptSource::Unknown
            )
    };
    let mut best_strong: Option<&TranscriptCandidate> = None;
    let mut best_any: Option<&TranscriptCandidate> = None;
    for candidate in candidates {
        if candidate.path.trim().is_empty() {
            continue;
        }
        if best_any.is_none_or(|current| candidate.score > current.score) {
            best_any = Some(candidate);
        }
        if strong(candidate)
            && best_strong.is_none_or(|current| candidate.score > current.score)
        {
            best_strong = Some(candidate);
        }
    }
    // For cwd-scoped agents, never attach another directory's conversation
    // just because its file is recent: a new session shows the syncing hint
    // until its own transcript file exists.
    if best_strong.is_some() {
        best_strong
    } else if cwd_scoped {
        None
    } else {
        best_any
    }
}

/// Merge a transcript tail into a session's chat list. Returns
/// `(session_changed, chat_changed)`.
fn merge_transcript_items(
    chat: &mut Vec<ChatItem>,
    converted: Vec<ChatItem>,
    truncated_reset: bool,
) -> (bool, bool) {
    if truncated_reset {
        if *chat == converted {
            return (false, false);
        }
        *chat = converted;
        return (true, true);
    }
    let mut changed = false;
    let mut chat_changed = false;
    for mut item in converted {
        let id = item.id().to_owned();
        if let Some(pos) = chat.iter().position(|existing| existing.id() == id) {
            // An incremental tool result arrives without the original call's
            // arguments, so its summary falls back to the tool name. Keep the
            // richer summary already shown on the card.
            if let ChatItem::Tool {
                name, summary, ..
            } = &mut item
                && summary == name
                && let Some(ChatItem::Tool {
                    name: old_name,
                    summary: old_summary,
                    ..
                }) = chat.get(pos)
                && old_summary != old_name
            {
                *summary = old_summary.clone();
            }
            if chat[pos] != item {
                chat[pos] = item;
                changed = true;
                chat_changed = true;
            }
            continue;
        }
        // A message sent from this device is shown optimistically with a
        // local `u-*` id before the transcript tail echoes it. Merge the
        // echoed user message into that bubble instead of duplicating it.
        if let ChatItem::User { text, .. } = &item {
            let optimistic = chat.iter().position(|existing| {
                existing.id().starts_with("u-")
                    && matches!(existing, ChatItem::User { text: t, .. } if t == text)
            });
            if let Some(pos) = optimistic {
                if let ChatItem::User {
                    time: existing_time,
                    ..
                } = &mut chat[pos]
                    && let ChatItem::User { time, .. } = &item
                    && existing_time != time
                {
                    *existing_time = time.clone();
                    changed = true;
                    chat_changed = true;
                }
                continue;
            }
        }
        chat.push(item);
        changed = true;
        chat_changed = true;
    }
    (changed, chat_changed)
}

fn sync_sessions_blocking(
    core: &MobileCore,
    host_id: &str,
    machine_name: &str,
) -> Result<Vec<AgentSession>, String> {
    let client = core.hc_client_for(Some(host_id))?;
    let list = client.list()?;
    Ok(core_io::map_hc_terminal_list(host_id, machine_name, &list))
}

fn connect_worker(core: Arc<MobileCore>, host_id: &str, machine_name: &str) -> ConnectResult {
    let Some(cfg) = core.hosts().get(host_id) else {
        return ConnectResult::Failed(format!("主机 `{host_id}` 配置不存在"));
    };
    let _ = core.disconnect_host(Some(host_id));
    let started = Instant::now();
    let info = match core.connect_host(&cfg) {
        Ok(info) => info,
        Err(err) => {
            if let Some((expected, actual)) = parse_tofu_mismatch(&err) {
                return ConnectResult::TofuMismatch { expected, actual };
            }
            return ConnectResult::Failed(err);
        }
    };
    let latency_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;

    let (hc_version, agent_version, probe_error) = match core.probe_host(Some(host_id)) {
        Ok(probe) => (
            clean_tool_version(probe.hc.version.as_deref(), &["hc "]),
            clean_tool_version(
                probe.yard_agent.version.as_deref(),
                &["yard-agent ", "yard_agent "],
            ),
            None,
        ),
        Err(err) => (String::new(), String::new(), Some(err)),
    };

    if let Some(mut stored) = core.hosts().get(host_id) {
        if !info.fingerprint.is_empty() {
            stored.fingerprint = info.fingerprint.clone();
        }
        if !hc_version.is_empty() {
            stored.hc_version = hc_version.clone();
        }
        if !agent_version.is_empty() {
            stored.agent_version = agent_version.clone();
        }
        stored.last_seen = "刚刚".to_owned();
        let _ = core.hosts().update(stored);
    }

    match sync_sessions_blocking(&core, host_id, machine_name) {
        Ok(sessions) => ConnectResult::Connected {
            latency_ms,
            fingerprint: info.fingerprint,
            hc_version,
            agent_version,
            probe_error,
            sessions,
            sync_error: None,
        },
        Err(err) => ConnectResult::Connected {
            latency_ms,
            fingerprint: info.fingerprint,
            hc_version,
            agent_version,
            probe_error,
            sessions: Vec::new(),
            sync_error: Some(err),
        },
    }
}

fn live_refresh_worker(core: Arc<MobileCore>, request: LiveRefreshRequest) -> LiveRefreshResult {
    let mut result = LiveRefreshResult {
        agent_id: request.agent_id.clone(),
        transcript_path: None,
        tail: None,
        transcript_failed: false,
        terminal_text: None,
        terminal_err: None,
    };

    // In Terminal mode read terminal text first (takes ~6ms via `hc connect`)
    // so the Terminal view never stalls behind `yard-agent` transcript
    // matching. Chat mode skips this round-trip on first open: it only falls
    // back to terminal text when transcript matching/tailing fails.
    if request.read_terminal {
        match core.hc_client_for(Some(&request.host_id)) {
            Ok(client) => match client.read_text(&request.address) {
                Ok(text) => result.terminal_text = Some(text),
                Err(err) => result.terminal_err = Some(err),
            },
            Err(err) => result.terminal_err = Some(err),
        }
    }

    let try_tail = |path: &str, cursor: Option<&TranscriptCursor>| {
        core.transcript_tail(Some(&request.host_id), path, cursor, Some(200))
    };

    if let Some(path) = request
        .transcript_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
    {
        match try_tail(&path, request.transcript_cursor.as_ref()) {
            Ok(tail) => {
                result.transcript_path = Some(path);
                result.tail = Some(tail);
            }
            Err(_) => {
                result.transcript_failed = true;
            }
        }
    } else if request.allow_match || !request.transcript_checked {
        match core.transcript_match(
            Some(&request.host_id),
            &request.cwd,
            request.app_hint.as_deref(),
            request.pid_hint,
            None,
        ) {
            Ok(candidates) => {
                if let Some(candidate) =
                    pick_transcript_candidate(&candidates, request.app_hint.as_deref())
                {
                    let path = candidate.path.clone();
                    match try_tail(&path, None) {
                        Ok(tail) => {
                            result.transcript_path = Some(path);
                            result.tail = Some(tail);
                        }
                        Err(_) => {
                            result.transcript_failed = true;
                        }
                    }
                } else {
                    result.transcript_failed = true;
                }
            }
            Err(_) => {
                result.transcript_failed = true;
            }
        }
    } else {
        result.transcript_failed = true;
    }

    if result.terminal_text.is_none()
        && result.terminal_err.is_none()
        && result.tail.is_none()
    {
        if let Ok(client) = core.hc_client_for(Some(&request.host_id)) {
            if let Ok(text) = client.read_text(&request.address) {
                result.terminal_text = Some(text);
            }
        }
    }
    result
}

impl AppState {
    pub fn new() -> Self {
        let handle = core_io::handle();
        let core = handle.core();
        let (pubkey, fingerprint) = match &core {
            Some(core) => {
                let info = core.key_info();
                (info.public_key, info.fingerprint)
            }
            None => (
                String::new(),
                "核心不可用".to_owned(),
            ),
        };
        let status = CoreStatus {
            core_available: core.is_some(),
            persistent: handle.persistent,
            key_path: handle.key_path.as_ref().map(|p| p.display().to_string()),
            storage_label: handle.storage_label(),
            init_error: handle.init_error.clone(),
        };
        Self::build(
            core.as_deref(),
            status,
            pubkey,
            fingerprint,
            nsh_core::element::try_os().is_some(),
        )
    }

    #[cfg(test)]
    pub fn test_new() -> Self {
        let status = CoreStatus {
            core_available: false,
            persistent: false,
            key_path: None,
            storage_label: "内存回退（测试）".into(),
            init_error: None,
        };
        let state = Self::build(
            None,
            status,
            INITIAL_PUBKEY.to_owned(),
            "SHA256:test".to_owned(),
            false,
        );
        // Unit tests exercise state transitions against preview fixtures;
        // production `AppState::new()` starts completely empty with no mock data.
        let agents = initial_agents();
        let active_agent = agents.first().map(|a| a.id.clone()).unwrap_or_default();
        let files = initial_changed_files();
        let active_file = files.first().map(|f| f.id.clone()).unwrap_or_default();
        state.machines.set(initial_machines());
        state.agents.set(agents);
        state.active_agent_id.set(active_agent);
        state.changed_files.set(files);
        state.active_diff_file_id.set(active_file);
        state
    }

    fn build(
        core: Option<&MobileCore>,
        core_status: CoreStatus,
        pubkey: String,
        fingerprint: String,
        runtime_available: bool,
    ) -> Self {
        let theme_pref = signal(ThemePref::Light);
        let interface_style = signal(InterfaceStyle::Glass);
        let is_dark = computed(move || match theme_pref.get() {
            ThemePref::Dark => true,
            ThemePref::Light => false,
            ThemePref::System => dark(),
        });
        let palette = computed(move || get_palette(is_dark.get()));
        let glass_on = computed(move || interface_style.get() == InterfaceStyle::Glass);

        let machines = signal(core_io::machines_with_core(core));
        let agents: Signal<Vec<AgentSession>> = signal(Vec::new());
        let active_agent_id = signal(String::new());

        let active_agent = computed(move || {
            let id = active_agent_id.get();
            let list = agents.get();
            list.iter()
                .find(|a| a.id == id)
                .cloned()
                .or_else(|| list.first().cloned())
        });
        let changed_files: Signal<Vec<ChangedFile>> = signal(Vec::new());
        let active_diff_file_id = signal(String::new());
        let active_diff_file = computed(move || {
            let id = active_diff_file_id.get();
            let list = changed_files.get();
            list.iter()
                .find(|f| f.id == id)
                .cloned()
                .or_else(|| list.first().cloned())
        });
        let counts = computed(move || {
            let list = agents.get();
            let machines = machines.get();
            Counts {
                all: list.len(),
                blocked: list
                    .iter()
                    .filter(|a| matches!(a.status, AgentStatus::Blocked | AgentStatus::Error))
                    .count(),
                done: list.iter().filter(|a| a.status == AgentStatus::Done).count(),
                working: list
                    .iter()
                    .filter(|a| a.status == AgentStatus::Working)
                    .count(),
                online_machines: machines.iter().filter(|m| m.online).count(),
                offline_machines: machines.iter().filter(|m| !m.online).count(),
            }
        });

        Self {
            active_tab: signal(MobileTab::Inbox),
            last_main_tab: signal(MainTab::Inbox),
            panel_mode: signal(PanelMode::Chat),
            code_mode: signal(CodeMode::Diff),
            inbox_filter: signal(InboxFilter::All),
            inbox_visible_limit: signal(SESSION_PAGE_SIZE),
            inbox_more_open: signal(false),
            inbox_more_limit: signal(SESSION_PAGE_SIZE),
            machines,
            agents,
            active_agent_id,
            changed_files,
            active_diff_file_id,
            expanded_thoughts: signal(HashSet::new()),
            expanded_tools: signal(HashSet::new()),
            theme_pref,
            interface_style,
            bg_style: signal(BgStyle::Native),
            glass_blur_px: signal(26.0),
            glass_opacity: signal(68.0),
            motion_mode: signal(MotionMode::Fluid),
            claude_hooks_enabled: signal(false),
            term_font_size: signal(12.0),
            device_pub_key: signal(pubkey),
            device_fingerprint: signal(fingerprint),
            regen_key_confirm_open: signal(false),
            add_host_open: signal(false),
            new_session_open: signal(false),
            new_session_host_id: signal(String::new()),
            detected_agents_by_host: signal(HashMap::new()),
            agents_probing_host: signal(None),
            agents_probe_error_by_host: signal(HashMap::new()),
            templates_by_host: signal(HashMap::new()),
            settings_open: signal(false),
            model_switch_open: signal(false),
            context_sheet_open: signal(false),
            model_list: signal(ModelListState::default()),
            update_checking: signal(false),
            commit_open: signal(false),
            drawer_open: signal(false),
            detail_drawer_open: signal(false),
            detail_drawer_item: signal(None),
            toast_msg: signal(None),
            ctrl_latched: signal(false),
            alt_latched: signal(false),
            compose_draft: signal(String::new()),
            is_dark,
            palette,
            glass_on,
            active_agent,
            active_diff_file,
            counts,
            core_status,
            runtime_available,
            toast_gen: Rc::new(Cell::new(0)),
            seq: Rc::new(Cell::new(0)),
            live_inflight: Rc::new(RefCell::new(HashSet::new())),
            live_poll_gen: Rc::new(Cell::new(0)),
            live_match_retry: Rc::new(RefCell::new(HashMap::new())),
            model_list_gen: Rc::new(Cell::new(0)),
            chat_anim_agent: Rc::new(RefCell::new(String::new())),
            chat_anim_seen: Rc::new(RefCell::new(HashSet::new())),
            app_owner: Owner::current(),
        }
    }

    pub fn next_seq(&self) -> u64 {
        let n = self.seq.get().wrapping_add(1);
        self.seq.set(n);
        n
    }

    pub fn set_inbox_filter(&self, filter: InboxFilter) {
        if self.inbox_filter.get_untracked() == filter {
            return;
        }
        self.inbox_filter.set(filter);
        self.inbox_visible_limit.set(SESSION_PAGE_SIZE);
        self.inbox_more_open.set(false);
        self.inbox_more_limit.set(SESSION_PAGE_SIZE);
    }

    pub fn show_more_inbox(&self) {
        self.inbox_visible_limit
            .update(|limit| *limit = limit.saturating_add(SESSION_PAGE_SIZE));
    }

    pub fn toggle_inbox_more(&self) {
        self.inbox_more_open.update(|open| *open = !*open);
    }

    pub fn show_more_archived(&self) {
        self.inbox_more_limit
            .update(|limit| *limit = limit.saturating_add(SESSION_PAGE_SIZE));
    }

    /// Spawn a future under the root `app_owner` so unmounting the triggering
    /// button, list row, or drawer does not cancel in-flight SSH/RPC work.
    fn spawn_app<F>(&self, future: F)
    where
        F: std::future::Future<Output = ()> + 'static,
    {
        self.app_owner.run(move || {
            let _ = spawn(future);
        });
    }

    /// Run blocking work off the UI thread and apply the result back on the
    /// engine thread. In headless unit tests the work runs inline.
    fn run_background<T, F, A>(&self, work: F, apply: A)
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
        A: FnOnce(&AppState, T) + 'static,
    {
        if !self.runtime_available {
            let value = work();
            apply(self, value);
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            match blocking(work).await {
                Ok(value) => apply(&st, value),
                Err(err) => st.show_toast(format!("后台任务失败：{err}")),
            }
        });
    }

    fn remove_live_sessions_for_host(&self, host_id: &str) {
        self.agents.update(|list| {
            list.retain(|a| !(a.is_live && a.machine_id.as_deref() == Some(host_id)));
        });
    }

    fn apply_connect_result(&self, host_id: &str, machine_name: &str, result: ConnectResult) {
        if !self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host_id)
        {
            self.remove_live_sessions_for_host(host_id);
            return;
        }
        match result {
            ConnectResult::Connected {
                latency_ms,
                fingerprint,
                hc_version,
                agent_version,
                probe_error,
                sessions,
                sync_error,
            } => {
                let count = sessions.len() as u32;
                let warning = sync_error.clone().or_else(|| probe_error.clone());
                self.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_id {
                            m.connecting = false;
                            m.online = true;
                            m.tofu_mismatch = None;
                            m.latency_ms = Some(latency_ms);
                            m.last_error = warning.clone();
                            m.last_seen = "在线".to_owned();
                            if !fingerprint.is_empty() {
                                m.fingerprint = fingerprint.clone();
                            }
                            if !hc_version.is_empty() {
                                m.hc_version = hc_version.clone();
                            }
                            if !agent_version.is_empty() {
                                m.agent_version = agent_version.clone();
                            }
                            m.active_agents = count;
                        }
                    }
                });
                self.agents.update(|list| {
                    let existing = std::mem::take(list);
                    *list = core_io::merge_live_sessions(existing, host_id, machine_name, sessions);
                });
                if let Some(err) = sync_error {
                    self.show_toast(format!(
                        "已连接 {machine_name}，但同步会话失败：{err}"
                    ));
                } else if let Some(err) = probe_error {
                    self.show_toast(format!(
                        "已连接 {machine_name}，但探测远端工具失败：{err}"
                    ));
                } else {
                    self.show_toast(format!(
                        "已连接 {machine_name} · {count} 个会话 · {latency_ms}ms"
                    ));
                }
            }
            ConnectResult::TofuMismatch { expected, actual } => {
                self.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_id {
                            m.connecting = false;
                            m.online = false;
                            m.latency_ms = None;
                            m.active_agents = 0;
                            m.last_error = Some("主机指纹已变更，连接被拒绝".to_owned());
                            m.tofu_mismatch = Some((expected.clone(), actual.clone()));
                        }
                    }
                });
                self.remove_live_sessions_for_host(host_id);
                self.show_toast(format!(
                    "主机指纹已变更，请在主机卡片上重置指纹（{expected} → {actual}）"
                ));
            }
            ConnectResult::Failed(err) => {
                self.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_id {
                            m.connecting = false;
                            m.online = false;
                            m.latency_ms = None;
                            m.active_agents = 0;
                            m.tofu_mismatch = None;
                            m.last_error = Some(err.clone());
                        }
                    }
                });
                self.remove_live_sessions_for_host(host_id);
                self.show_toast(format!("连接 {machine_name} 失败：{err}"));
            }
        }
    }

    fn apply_live_refresh(&self, result: LiveRefreshResult) {
        let Some(original) = self
            .agents
            .get_untracked()
            .into_iter()
            .find(|a| a.id == result.agent_id)
        else {
            return;
        };
        if !original.is_live {
            return;
        }
        let mut agent = original;
        let mut changed = false;
        let mut chat_changed = false;

        if let Some(path) = &result.transcript_path {
            if agent.transcript_path.as_deref() != Some(path.as_str()) {
                agent.transcript_path = Some(path.clone());
                changed = true;
            }
            if !agent.transcript_checked {
                agent.transcript_checked = true;
                changed = true;
            }
            if let Some(tail) = &result.tail {
                let converted: Vec<ChatItem> = tail
                    .items
                    .iter()
                    .cloned()
                    .map(core_io::convert_transcript_item)
                    .collect();
                let (chat_diff, chat_mutated) =
                    merge_transcript_items(&mut agent.chat, converted, tail.truncated_reset);
                changed |= chat_diff;
                chat_changed |= chat_mutated;
                if agent.transcript_cursor.as_ref() != Some(&tail.cursor) {
                    agent.transcript_cursor = Some(tail.cursor.clone());
                    changed = true;
                }
                if tail.truncated_reset && tail.context_usage.is_none() && agent.context_usage.is_some() {
                    agent.context_usage = None;
                    changed = true;
                } else if let Some(usage) = &tail.context_usage
                    && agent.context_usage.as_ref() != Some(usage)
                {
                    agent.context_usage = Some(usage.clone());
                    changed = true;
                }
            }
        } else if result.transcript_failed
            && (agent.transcript_path.is_some()
                || agent.transcript_cursor.is_some()
                || agent.context_usage.is_some()
                || !agent.transcript_checked)
        {
            agent.transcript_path = None;
            agent.transcript_cursor = None;
            agent.context_usage = None;
            agent.transcript_checked = true;
            changed = true;
        }

        if let Some(text) = &result.terminal_text {
            let lines = core_io::terminal_lines_from_text(text);
            if !lines.is_empty() && agent.terminal != lines {
                agent.terminal = lines;
                changed = true;
            }
        } else if let Some(err) = &result.terminal_err {
            let only_placeholder = agent.terminal.len() == 1
                && agent.terminal[0].text.starts_with("已连接远端终端 ");
            if only_placeholder {
                let next = vec![TermLine {
                    text: format!("读取远端终端失败：{err}"),
                    tone: TermTone::Red,
                }];
                if agent.terminal != next {
                    agent.terminal = next;
                    changed = true;
                }
            }
        }

        // Skip the signal update entirely when nothing changed: polling the
        // same snapshot must not rebuild the whole AgentPanel/chat every tick.
        if !changed {
            return;
        }
        if chat_changed && motion_enabled(self.motion_mode.get_untracked()) {
            let mode = self.motion_mode.get_untracked();
            animate_layout(LayoutAnimation {
                create: None,
                update: Some(LayoutTransition::spring(spring_for(mode, "gentle"))),
                delete: None,
            });
        }
        let id = agent.id.clone();
        self.agents.update(|list| {
            if let Some(slot) = list.iter_mut().find(|a| a.id == id) {
                *slot = agent;
            }
        });
    }

    /// Background refresh for one live session: transcript tail (or match on
    /// first open) with `terminal.read` fallback.
    pub fn refresh_live_agent(&self, agent_id: &str, allow_match: bool) {
        let Some(agent) = self
            .agents
            .get_untracked()
            .into_iter()
            .find(|a| a.id == agent_id)
        else {
            return;
        };
        let Some((host_id, address)) = live_target(&agent) else {
            return;
        };
        let Some(core) = core_io::core() else {
            return;
        };
        if !self
            .live_inflight
            .borrow_mut()
            .insert(agent_id.to_owned())
        {
            return;
        }
        // A new agent session may not have written its `.jsonl` file when the
        // first match runs. Retry matching occasionally (and on the next poll
        // after a failure) so a newly created session picks up its transcript.
        let mut allow_match = allow_match;
        if !allow_match && agent.transcript_path.is_none() && agent.transcript_checked {
            let now = Instant::now();
            let mut retries = self.live_match_retry.borrow_mut();
            let due = retries
                .get(agent_id)
                .is_none_or(|last| now.duration_since(*last) >= Duration::from_secs(4));
            if due {
                retries.insert(agent_id.to_owned(), now);
                allow_match = true;
            }
        }
        let request = LiveRefreshRequest {
            agent_id: agent_id.to_owned(),
            host_id,
            address,
            cwd: agent.cwd.clone(),
            app_hint: agent.app_hint.clone(),
            pid_hint: agent.pid_hint,
            transcript_path: agent.transcript_path.clone(),
            transcript_cursor: agent.transcript_cursor.clone(),
            transcript_checked: agent.transcript_checked,
            allow_match,
            read_terminal: self.panel_mode.get_untracked() == PanelMode::Terminal,
        };
        let apply_id = agent_id.to_owned();
        if !self.runtime_available {
            let result = live_refresh_worker(core, request);
            self.live_inflight.borrow_mut().remove(&apply_id);
            self.apply_live_refresh(result);
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            let result = blocking(move || live_refresh_worker(core, request)).await;
            st.live_inflight.borrow_mut().remove(&apply_id);
            match result {
                Ok(result) => st.apply_live_refresh(result),
                Err(err) => st.show_toast(format!("刷新远端会话异常：{err}")),
            }
        });
    }

    fn start_live_poll(&self, agent_id: &str) {
        let generation = self.live_poll_gen.get().wrapping_add(1);
        self.live_poll_gen.set(generation);
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        let id = agent_id.to_owned();
        self.spawn_app(async move {
            loop {
                // Chat mode polls faster so assistant turns/tool cards appear
                // promptly; Terminal mode can relax slightly.
                let delay_ms = if st.panel_mode.get_untracked() == PanelMode::Chat {
                    700
                } else {
                    1200
                };
                timer(Duration::from_millis(delay_ms)).await;
                if st.live_poll_gen.get() != generation {
                    break;
                }
                if st.active_tab.get_untracked() != MobileTab::Agent {
                    break;
                }
                if st.active_agent_id.get_untracked() != id {
                    break;
                }
                let still_live = st
                    .agents
                    .get_untracked()
                    .iter()
                    .any(|a| a.id == id && a.is_live);
                if !still_live {
                    break;
                }
                st.refresh_live_agent(&id, false);
            }
        });
    }

    fn stop_live_poll(&self) {
        let generation = self.live_poll_gen.get().wrapping_add(1);
        self.live_poll_gen.set(generation);
    }

    pub fn show_toast(&self, msg: impl Into<String>) {
        self.toast_msg.set(Some(msg.into()));
        let generation = self.toast_gen.get().wrapping_add(1);
        self.toast_gen.set(generation);
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(2200)).await;
            if st.toast_gen.get() == generation {
                st.toast_msg.set(None);
            }
        });
    }

    pub fn apply_theme_pref(&self, pref: ThemePref) {
        self.theme_pref.set(pref);
        set_color_scheme(match pref {
            ThemePref::Dark => Appearance::Dark,
            ThemePref::Light => Appearance::Light,
            ThemePref::System => Appearance::System,
        });
    }

    pub fn open_agent(&self, id: &str, mode: PanelMode) {
        let cur = self.active_tab.get_untracked();
        if let Some(main) = MainTab::from_mobile(cur) {
            self.last_main_tab.set(main);
        }
        self.active_agent_id.set(id.to_owned());
        self.panel_mode.set(mode);
        *self.chat_anim_agent.borrow_mut() = id.to_owned();
        self.chat_anim_seen.borrow_mut().clear();
        self.active_tab.set(MobileTab::Agent);
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == id {
                    a.seen_turn = a.turn;
                    if a.status == AgentStatus::Done {
                        a.status = AgentStatus::Idle;
                    }
                }
            }
        });
        let is_live = self
            .agents
            .get_untracked()
            .iter()
            .find(|a| a.id == id)
            .is_some_and(|a| a.is_live);
        if is_live {
            self.refresh_live_agent(id, true);
            self.start_live_poll(id);
        } else {
            self.stop_live_poll();
        }
    }

    pub fn exit_agent(&self) {
        if self.runtime_available {
            dismiss_keyboard();
        }
        self.stop_live_poll();
        self.active_tab.set(self.last_main_tab.get_untracked().to_mobile());
    }

    pub fn switch_main_tab(&self, tab: MainTab) {
        if self.runtime_available {
            dismiss_keyboard();
        }
        self.stop_live_poll();
        self.last_main_tab.set(tab);
        self.active_tab.set(tab.to_mobile());
    }

    pub fn set_panel_mode(&self, mode: PanelMode) {
        if self.panel_mode.get_untracked() == mode {
            return;
        }
        let motion = self.motion_mode.get_untracked();
        if motion_enabled(motion) {
            let tr = LayoutTransition::spring(spring_for(motion, "snappy"));
            animate_layout(LayoutAnimation {
                create: None,
                update: Some(tr),
                delete: None,
            });
        }
        self.panel_mode.set(mode);
        if mode == PanelMode::Terminal
            && let Some(agent) = self.active_agent.get_untracked()
            && agent.is_live
        {
            self.refresh_live_agent(&agent.id, false);
        }
    }

    pub fn toggle_pin_agent(&self, id: &str) {
        let Some(agent) = self
            .agents
            .get_untracked()
            .into_iter()
            .find(|a| a.id == id)
        else {
            return;
        };
        let new_pinned = !agent.pinned;
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == id {
                    a.pinned = new_pinned;
                }
            }
        });
        let Some((host_id, address)) = live_target(&agent) else {
            return;
        };
        let Some(core) = core_io::core() else {
            self.show_toast(if new_pinned { "已置顶" } else { "已取消置顶" });
            return;
        };
        let id_owned = id.to_owned();
        let label_value = if new_pinned { "1" } else { "" };
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_id))?;
            client.set_label(&address, "herdr.pinned", label_value)?;
            Ok(())
        };
        let toast_text = if new_pinned {
            "已置顶（herdr.pinned）"
        } else {
            "已取消置顶（herdr.pinned）"
        };
        self.run_background(work, move |st, result| match result {
            Ok(()) => st.show_toast(toast_text),
            Err(err) => {
                st.agents.update(|list| {
                    for a in list.iter_mut() {
                        if a.id == id_owned {
                            a.pinned = !new_pinned;
                        }
                    }
                });
                st.show_toast(format!("同步置顶失败：{err}"));
            }
        });
    }

    pub fn mark_agent_unread(&self, id: &str) {
        let Some(agent) = self
            .agents
            .get_untracked()
            .into_iter()
            .find(|a| a.id == id)
        else {
            return;
        };
        let previous_status = agent.status;
        let previous_seen = agent.seen_turn;
        let seen_value = agent.turn.saturating_sub(1);
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == id {
                    a.status = AgentStatus::Done;
                    a.seen_turn = a.turn.saturating_sub(1);
                }
            }
        });
        let Some((host_id, address)) = live_target(&agent) else {
            self.show_toast("已标记为未读（herdr.seen）");
            return;
        };
        let Some(core) = core_io::core() else {
            self.show_toast("已标记为未读（herdr.seen）");
            return;
        };
        let id_owned = id.to_owned();
        let seen_label = seen_value.to_string();
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_id))?;
            client.set_label(&address, "herdr.seen", &seen_label)?;
            Ok(())
        };
        self.run_background(work, move |st, result| match result {
            Ok(()) => st.show_toast("已标记为未读（herdr.seen）"),
            Err(err) => {
                st.agents.update(|list| {
                    for a in list.iter_mut() {
                        if a.id == id_owned {
                            a.status = previous_status;
                            a.seen_turn = previous_seen;
                        }
                    }
                });
                st.show_toast(format!("同步已读失败：{err}"));
            }
        });
    }

    pub fn toggle_thought(&self, id: &str) {
        let id = id.to_owned();
        self.expanded_thoughts.update(|set| {
            if !set.remove(&id) {
                set.insert(id);
            }
        });
    }

    pub fn toggle_tool(&self, id: &str) {
        let id = id.to_owned();
        self.expanded_tools.update(|set| {
            if !set.remove(&id) {
                set.insert(id);
            }
        });
    }

    pub fn open_diff_file(&self, file_id: &str) {
        self.detail_drawer_open.set(false);
        self.active_diff_file_id.set(file_id.to_owned());
        self.code_mode.set(CodeMode::Diff);
        self.active_tab.set(MobileTab::Code);
    }

    /// Open a tool call (`Edit` / `Bash` / `Read` / ...) inside the right-side
    /// session detail drawer without leaving the conversation page.
    pub fn open_detail_tool(
        &self,
        id: String,
        name: String,
        summary: String,
        output: String,
        status: ToolStatus,
        diff_stats: Option<(u32, u32)>,
        file_id: Option<String>,
        prefer_diff: bool,
    ) {
        let has_file = file_id.as_ref().is_some_and(|fid| {
            self.changed_files
                .get_untracked()
                .iter()
                .any(|f| f.id == *fid)
        });
        let tab = if has_file && prefer_diff {
            ToolDetailTab::Diff
        } else {
            ToolDetailTab::Output
        };
        if has_file && let Some(ref fid) = file_id {
            self.active_diff_file_id.set(fid.clone());
        }
        self.detail_drawer_item.set(Some(ToolDetailItem {
            id,
            name,
            summary,
            output,
            status,
            diff_stats,
            file_id: if has_file { file_id } else { None },
            tab,
        }));
        self.detail_drawer_open.set(true);
    }

    pub fn set_detail_tab(&self, tab: ToolDetailTab) {
        self.detail_drawer_item.update(|opt| {
            if let Some(item) = opt {
                item.tab = tab;
            }
        });
    }

    pub fn close_detail_drawer(&self) {
        self.detail_drawer_open.set(false);
    }

    pub fn open_context_sheet(&self) {
        self.context_sheet_open.set(true);
    }

    /// Open the model sheet and start loading the active CLI's model catalog
    /// (cached per session; a failed load retries on the next open).
    pub fn open_model_switch(&self) {
        self.context_sheet_open.set(false);
        self.model_switch_open.set(true);
        self.load_model_list(false);
    }

    /// Force a fresh read-only model catalog query for the active CLI.
    pub fn refresh_model_list(&self) {
        self.load_model_list(true);
    }

    fn load_model_list(&self, force: bool) {
        let Some(agent) = self.active_agent.get_untracked() else {
            self.model_list.set(ModelListState::default());
            return;
        };
        if !agent.is_live {
            self.model_list.set(ModelListState::default());
            return;
        }
        let Some(kind) = AgentCliKind::from_hint(agent.app_hint.as_deref()) else {
            self.model_list.set(ModelListState::default());
            return;
        };

        let existing = self.model_list.get_untracked();
        let same_session = existing.agent_id == agent.id && existing.kind == Some(kind);
        // Claude Code has no documented list command: its picker is the source
        // of truth, and these official aliases are static shortcuts.
        let Some(command) = kind.models_command() else {
            if force
                || !same_session
                || !existing.loaded
                || existing.models.is_empty()
            {
                self.model_list.set(ModelListState {
                    agent_id: agent.id.clone(),
                    kind: Some(kind),
                    loading: false,
                    loaded: true,
                    models: claude_alias_models(),
                    error: None,
                });
            }
            return;
        };

        if !force
            && same_session
            && (existing.loading || (existing.loaded && existing.error.is_none()))
        {
            return;
        }

        let generation = self.model_list_gen.get().wrapping_add(1);
        self.model_list_gen.set(generation);
        let agent_id = agent.id.clone();
        let keep_models = if same_session {
            existing.models
        } else {
            Vec::new()
        };
        self.model_list.set(ModelListState {
            agent_id: agent_id.clone(),
            kind: Some(kind),
            loading: true,
            loaded: false,
            models: keep_models,
            error: None,
        });

        let Some(core) = core_io::core() else {
            self.model_list.set(ModelListState {
                agent_id,
                kind: Some(kind),
                loading: false,
                loaded: true,
                models: Vec::new(),
                error: Some("核心不可用，无法读取模型列表".to_owned()),
            });
            return;
        };
        let Some((host_id, _address)) = live_target(&agent) else {
            self.model_list.set(ModelListState {
                agent_id,
                kind: Some(kind),
                loading: false,
                loaded: true,
                models: Vec::new(),
                error: Some("当前会话未连接到远端终端".to_owned()),
            });
            return;
        };

        let argv: Vec<String> = command.iter().map(|part| (*part).to_owned()).collect();
        let command_label = command.join(" ");
        let argv_for_work = argv.clone();
        let core_for_work = core;
        let host_for_work = host_id;
        let agent_for_apply = agent_id;
        let work = move || -> Result<Vec<AgentModelOption>, String> {
            let output = core_for_work.capture_agent_cli(Some(&host_for_work), &argv_for_work)?;
            let models = parse_agent_models(kind, &output);
            if models.is_empty() {
                Err(format!("{command_label} 未返回可用模型"))
            } else {
                Ok(models)
            }
        };
        self.run_background(work, move |st, result| {
            if st.model_list_gen.get() != generation {
                return;
            }
            match result {
                Ok(models) => {
                    let mode = st.motion_mode.get_untracked();
                    if motion_enabled(mode) {
                        animate_layout(LayoutAnimation {
                            create: None,
                            update: Some(LayoutTransition::spring(spring_for(mode, "gentle"))),
                            delete: None,
                        });
                    }
                    st.model_list.set(ModelListState {
                        agent_id: agent_for_apply,
                        kind: Some(kind),
                        loading: false,
                        loaded: true,
                        models,
                        error: None,
                    });
                }
                Err(err) => {
                    st.model_list.set(ModelListState {
                        agent_id: agent_for_apply,
                        kind: Some(kind),
                        loading: false,
                        loaded: true,
                        models: Vec::new(),
                        error: Some(err),
                    });
                }
            }
        });
    }

    /// Send an official Agent CLI slash command (for example `/model` or
    /// `/models`) to the active live terminal via `terminal.send`.
    ///
    /// Deliberately non-invasive: only slash commands are accepted, and no
    /// agent config, transcript, or chat state is modified. Switches to the
    /// Terminal pane immediately so pickers/confirmations are visible.
    pub fn send_cli_slash_command(&self, command: &str) -> bool {
        self.send_cli_slash_command_opts(command, true)
    }

    /// Same as [`Self::send_cli_slash_command`], optionally staying in Chat
    /// mode (for background actions such as `/compact` or `/clear`).
    pub fn send_cli_slash_command_opts(&self, command: &str, reveal_terminal: bool) -> bool {
        let command = command.trim();
        if !command.starts_with('/') || command.chars().any(|c| c.is_control()) {
            return false;
        }
        let Some(target) = self.active_agent.get_untracked() else {
            self.show_toast("当前没有活动会话");
            return false;
        };
        let Some((host_id, address)) = live_target(&target) else {
            self.show_toast("当前会话未连接到远端终端");
            return false;
        };
        let Some(core) = core_io::core() else {
            self.show_toast("核心不可用，无法发送 CLI 命令");
            return false;
        };
        let command_owned = command.to_owned();
        let command_for_work = command_owned.clone();
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_id))?;
            client.send(&address, &command_for_work)?;
            Ok(())
        };
        self.model_switch_open.set(false);
        self.context_sheet_open.set(false);
        if reveal_terminal {
            self.set_panel_mode(PanelMode::Terminal);
            self.show_toast(format!("已发送 CLI 命令：{command_owned}"));
        } else {
            self.show_toast(format!("已发送 {command_owned}，可切到终端查看进度"));
        }
        self.run_background(work, move |st, result| {
            if let Err(err) = result {
                st.show_toast(format!("发送 CLI 命令失败：{err}"));
            }
        });
        true
    }

    pub fn send_message(&self, text: &str) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mins = (now / 60) % 1440;
        let hh = mins / 60;
        let mm = mins % 60;
        let n = self.next_seq();
        let msg_id = format!("u-{n}");
        let reply_id = format!("r-{}", n + 1);
        let target_id = target.id.clone();
        let trimmed_owned = trimmed.to_owned();
        let time = format!("{hh:02}:{mm:02}");
        let previous_status = target.status;
        let previous_summary = target.summary.clone();
        let previous_updated = target.updated_at.clone();
        let previous_activity = target.last_activity_ms;

        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == target_id {
                    a.status = AgentStatus::Working;
                    a.summary = "正在处理你的指令…".into();
                    a.updated_at = "now".into();
                    a.last_activity_ms = now_epoch_ms();
                    a.chat.push(ChatItem::User {
                        id: msg_id.clone(),
                        text: trimmed_owned.clone(),
                        time: time.clone(),
                    });
                    a.terminal.push(TermLine {
                        text: format!("> {trimmed_owned}"),
                        tone: TermTone::Blue,
                    });
                }
            }
        });
        self.compose_draft.set(String::new());

        if let Some((host_id, address)) = live_target(&target) {
            let Some(core) = core_io::core() else {
                self.agents.update(|list| {
                    for a in list.iter_mut() {
                        if a.id == target_id {
                            a.status = previous_status;
                            a.summary = previous_summary.clone();
                            a.updated_at = previous_updated.clone();
                            a.last_activity_ms = previous_activity;
                        }
                    }
                });
                self.show_toast("核心不可用，无法发送到远端会话");
                return;
            };
            let text_to_send = trimmed_owned.clone();
            let id_for_apply = target_id.clone();
            let work = move || -> Result<(), String> {
                let client = core.hc_client_for(Some(&host_id))?;
                client.send(&address, &text_to_send)?;
                Ok(())
            };
            self.run_background(work, move |st, result| match result {
                Ok(()) => {
                    st.agents.update(|list| {
                        for a in list.iter_mut() {
                            if a.id == id_for_apply {
                                a.summary = "已发送，等待 Agent 响应…".into();
                                a.updated_at = "now".into();
                                a.last_activity_ms = now_epoch_ms();
                            }
                        }
                    });
                    st.refresh_live_agent(&id_for_apply, false);
                }
                Err(err) => {
                    let err_note_id = format!("err-{n}");
                    st.agents.update(|list| {
                        for a in list.iter_mut() {
                            if a.id == id_for_apply {
                                a.status = previous_status;
                                a.summary = previous_summary.clone();
                                a.updated_at = previous_updated.clone();
                                a.last_activity_ms = previous_activity;
                                a.chat.push(ChatItem::SystemNote {
                                    id: err_note_id.clone(),
                                    text: format!("发送失败：{err}"),
                                });
                            }
                        }
                    });
                    st.show_toast(format!("发送失败：{err}"));
                }
            });
            return;
        }

        // Non-live session guard (production only creates live hc sessions).
        if !self.runtime_available {
            return;
        }
        let _ = (target_id, reply_id);
        self.show_toast("当前会话未连接到远端主机");
        return;
    }

    pub fn respond_approval(&self, allow: bool) {
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        let previous_status = target.status;
        let previous_summary = target.summary.clone();
        let previous_updated = target.updated_at.clone();
        let previous_activity = target.last_activity_ms;
        let previous_prompt = target.blocked_prompt.clone();
        let target_id = target.id.clone();

        if let Some((host_id, address)) = live_target(&target) {
            self.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == target_id {
                        a.status = if allow {
                            AgentStatus::Working
                        } else {
                            AgentStatus::Idle
                        };
                        a.blocked_prompt = None;
                        a.summary = if allow {
                            "已允许执行，正在继续…".into()
                        } else {
                            "已拒绝操作".into()
                        };
                        a.updated_at = "now".into();
                        a.last_activity_ms = now_epoch_ms();
                    }
                }
            });
            let Some(core) = core_io::core() else {
                self.agents.update(|list| {
                    for a in list.iter_mut() {
                        if a.id == target_id {
                            a.status = previous_status;
                            a.summary = previous_summary.clone();
                            a.updated_at = previous_updated.clone();
                            a.last_activity_ms = previous_activity;
                            a.blocked_prompt = previous_prompt.clone();
                        }
                    }
                });
                self.show_toast("核心不可用，无法发送审批");
                return;
            };
            let id_for_apply = target_id.clone();
            let work = move || -> Result<(), String> {
                let client = core.hc_client_for(Some(&host_id))?;
                client.keys_then_enter(&address, if allow { "y" } else { "n" })?;
                Ok(())
            };
            self.run_background(work, move |st, result| match result {
                Ok(()) => {
                    st.show_toast(if allow {
                        "已发送允许 (y)"
                    } else {
                        "已发送拒绝 (n)"
                    });
                    st.refresh_live_agent(&id_for_apply, false);
                }
                Err(err) => {
                    st.agents.update(|list| {
                        for a in list.iter_mut() {
                            if a.id == id_for_apply {
                                a.status = previous_status;
                                a.summary = previous_summary.clone();
                                a.updated_at = previous_updated.clone();
                                a.last_activity_ms = previous_activity;
                                a.blocked_prompt = previous_prompt.clone();
                            }
                        }
                    });
                    st.show_toast(format!("发送审批失败：{err}"));
                }
            });
            return;
        }

        // Demo preview session: preserved mock interaction.
        let n = self.next_seq();
        let text = if allow {
            "已通过 hc terminal.keys 发送 `y` + Enter，正在执行 `git push origin main`…".to_owned()
        } else {
            "已通过 hc terminal.keys 发送 `n` + Enter，已取消操作。".to_owned()
        };
        let term_text = if allow {
            "y -> git push origin main ... ok".to_owned()
        } else {
            "n -> cancelled".to_owned()
        };
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == target_id {
                    a.status = if allow {
                        AgentStatus::Working
                    } else {
                        AgentStatus::Idle
                    };
                    a.blocked_prompt = None;
                    a.summary = if allow {
                        "已允许执行，正在继续…".into()
                    } else {
                        "已拒绝操作".into()
                    };
                    a.updated_at = "now".into();
                    a.last_activity_ms = now_epoch_ms();
                    a.chat.push(ChatItem::Assistant {
                        id: format!("ap-{n}"),
                        text: text.clone(),
                    });
                    a.terminal.push(TermLine {
                        text: term_text.clone(),
                        tone: if allow { TermTone::Green } else { TermTone::Amber },
                    });
                }
            }
        });
        self.show_toast(if allow {
            "已发送允许 (y)"
        } else {
            "已发送拒绝 (n)"
        });
    }

    pub fn send_special_key(&self, key: &str) {
        if key == "Ctrl" {
            self.ctrl_latched.update(|v| *v = !*v);
            return;
        }
        if key == "Alt" {
            self.alt_latched.update(|v| *v = !*v);
            return;
        }
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        let ctrl = self.ctrl_latched.get_untracked();
        let alt = self.alt_latched.get_untracked();
        let combo = format!(
            "{}{}{key}",
            if ctrl { "Ctrl+" } else { "" },
            if alt { "Alt+" } else { "" }
        );
        self.ctrl_latched.set(false);
        self.alt_latched.set(false);
        let target_id = target.id.clone();

        if let Some((host_id, address)) = live_target(&target) {
            if key == "粘贴" {
                self.show_toast("请使用输入框粘贴文本后发送");
                return;
            }
            let hc_key = hc_key_name(key, ctrl, alt);
            let interrupt = hc_key == "ctrl+c" || key == "^C";
            let Some(core) = core_io::core() else {
                self.show_toast("核心不可用，无法发送按键");
                return;
            };
            let work = move || -> Result<(), String> {
                let client = core.hc_client_for(Some(&host_id))?;
                if interrupt {
                    match client.interrupt(&address) {
                        Ok(_) => Ok(()),
                        Err(err) => client
                            .keys_name(&address, "ctrl+c")
                            .map(|_| ())
                            .map_err(|fallback| {
                                format!("{err}; 兜底 ctrl+c 失败：{fallback}")
                            }),
                    }
                } else {
                    client.keys_name(&address, &hc_key).map(|_| ())
                }
            };
            self.run_background(work, move |st, result| match result {
                Ok(()) => st.show_toast(format!("已发送按键 {combo}")),
                Err(err) => st.show_toast(format!("发送按键失败：{err}")),
            });
            return;
        }

        // Demo preview session: preserved mock interaction.
        let text = format!("[key] {combo}");
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == target_id {
                    a.terminal.push(TermLine {
                        text: text.clone(),
                        tone: TermTone::Cyan,
                    });
                }
            }
        });
        self.show_toast(format!("已发送按键 {combo}"));
    }

    pub fn copy_pub_key(&self) {
        let key = self.device_pub_key.get_untracked();
        let _ = set_clipboard_text(key);
        self.show_toast("已复制本机 Ed25519 公钥");
    }

    pub fn request_regenerate_pub_key(&self) {
        self.regen_key_confirm_open.set(true);
    }

    pub fn confirm_regenerate_pub_key(&self) {
        self.regen_key_confirm_open.set(false);
        self.regenerate_pub_key();
    }

    pub fn regenerate_pub_key(&self) {
        if let Some(core) = core_io::core() {
            match core.regenerate_key(None) {
                Ok(info) => {
                    self.device_pub_key.set(info.public_key);
                    self.device_fingerprint.set(info.fingerprint);
                    self.show_toast("已重新生成 Ed25519 密钥对");
                }
                Err(err) => self.show_toast(format!("生成密钥失败：{err}")),
            }
        } else {
            self.show_toast("核心不可用：无法重新生成密钥");
        }
    }

    pub fn refresh_machines(&self) {
        let core = core_io::core();
        let old: HashMap<String, Machine> = self
            .machines
            .get_untracked()
            .into_iter()
            .map(|m| (m.id.clone(), m))
            .collect();
        let mut fresh = core_io::machines_with_core(core.as_deref());
        for m in &mut fresh {
            if m.saved
                && let Some(prev) = old.get(&m.id)
                && prev.saved
            {
                *m = prev.clone();
            }
        }
        self.machines.set(fresh);
    }

    pub fn add_host(&self, host: &str, port: u16, user: &str, alias: &str) -> bool {
        let clean_host = host.trim();
        if clean_host.is_empty() {
            self.show_toast("请输入 SSH 地址");
            return false;
        }
        let name = if alias.trim().is_empty() {
            if clean_host.parse::<std::net::IpAddr>().is_ok() {
                clean_host.to_owned()
            } else {
                clean_host
                    .split('.')
                    .next()
                    .unwrap_or(clean_host)
                    .trim()
                    .to_owned()
            }
        } else {
            alias.trim().to_owned()
        };
        let port = if port == 0 { 22 } else { port };
        let user = if user.trim().is_empty() {
            "root".to_owned()
        } else {
            user.trim().to_owned()
        };

        if self.core_status.core_available {
            if let Some(core) = core_io::core() {
                let cfg = HostConfig::new("", name.clone(), clean_host, port, user);
                match core.hosts_add(cfg) {
                    Ok(saved) => {
                        self.refresh_machines();
                        self.add_host_open.set(false);
                        let suffix = if self.core_status.persistent {
                            ""
                        } else {
                            " · 内存回退"
                        };
                        let saved_name = if saved.name.is_empty() {
                            saved.host.clone()
                        } else {
                            saved.name.clone()
                        };
                        let saved_id = saved.id.clone();
                        self.show_toast(format!("正在连接 {saved_name}{suffix}…"));
                        self.connect_and_sync_host(&saved_id);
                        return true;
                    }
                    Err(err) => {
                        self.show_toast(format!("添加主机失败：{err}"));
                        return false;
                    }
                }
            }
        }

        // Local preview fallback when the native core is unavailable.
        let n = self.next_seq();
        let id = format!("m-{n}");
        self.machines.update(|list| {
            list.insert(
                0,
                Machine {
                    id,
                    name: name.clone(),
                    host: clean_host.to_owned(),
                    port,
                    user,
                    online: true,
                    hc_version: "0.1.23".into(),
                    hc_outdated: false,
                    hc_updating: false,
                    agent_version: "v3".into(),
                    active_agents: 0,
                    latency_ms: Some(19),
                    last_error: None,
                    last_seen: "在线".into(),
                    fingerprint: "SHA256:t0fU8nEwH0sT3kEy2vEr1fI4eD9pA6x".into(),
                    saved: true,
                    connecting: false,
                    tofu_mismatch: None,
                },
            );
        });
        self.add_host_open.set(false);
        self.show_toast(format!("已添加主机 {name}（本地预览）"));
        true
    }

    pub fn delete_host(&self, id: &str) {
        let name = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id)
            .map(|m| m.name)
            .unwrap_or_else(|| id.to_owned());
        let saved = self
            .machines
            .get_untracked()
            .iter()
            .find(|m| m.id == id)
            .is_some_and(|m| m.saved);
        if saved && self.core_status.core_available {
            if let Some(core) = core_io::core() {
                let id_owned = id.to_owned();
                let name_for_apply = name.clone();
                let work = move || -> Result<bool, String> {
                    let _ = core.disconnect_host(Some(&id_owned));
                    core.hosts_remove(&id_owned)
                };
                let id_for_apply = id.to_owned();
                self.run_background(work, move |st, result| match result {
                    Ok(_) => {
                        st.remove_live_sessions_for_host(&id_for_apply);
                        st.refresh_machines();
                        st.show_toast(format!("已删除主机 {name_for_apply}"));
                    }
                    Err(err) => {
                        st.show_toast(format!("删除主机失败：{err}"));
                    }
                });
                return;
            }
        }
        self.machines.update(|list| list.retain(|m| m.id != id));
        self.remove_live_sessions_for_host(id);
        self.show_toast(format!("已移除主机 {name}"));
    }

    pub fn check_for_update(&self) {
        if self.update_checking.get_untracked() {
            return;
        }
        self.update_checking.set(true);
        let st = self.clone();
        self.spawn_app(async move {
            let options = if mirror_channel_ready().await {
                nsh_core::runtime::UpdatePromptOptions::default().channel("mirror")
            } else {
                nsh_core::runtime::UpdatePromptOptions::default()
            };
            nsh_core::runtime::prompt_for_update(options).await;
            st.update_checking.set(false);
        });
    }

    pub fn update_machine_hc(&self, id: &str) {
        let id = id.to_owned();
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == id {
                    m.hc_updating = true;
                }
            }
        });
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(850)).await;
            st.machines.update(|list| {
                for m in list.iter_mut() {
                    if m.id == id {
                        m.hc_updating = false;
                        m.hc_version = "0.1.23".into();
                        m.hc_outdated = false;
                    }
                }
            });
            st.show_toast("远程 hc 已更新至 v0.1.23（会话保持运行）");
        });
    }

    /// Real background SSH connect -> probe -> `terminal.list` sync flow.
    pub fn connect_and_sync_host(&self, host_id: &str) {
        let host_id = host_id.trim();
        if host_id.is_empty() {
            return;
        }
        if self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host_id && m.connecting)
        {
            self.show_toast("正在连接中…");
            return;
        }
        let Some(core) = core_io::core() else {
            self.show_toast("核心不可用，无法发起 SSH 连接");
            return;
        };
        let Some(cfg) = core.hosts().get(host_id) else {
            self.show_toast(format!("主机 `{host_id}` 配置不存在"));
            return;
        };
        let machine_name = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id)
            .map(|m| m.name)
            .unwrap_or_else(|| {
                if cfg.name.is_empty() {
                    cfg.host.clone()
                } else {
                    cfg.name.clone()
                }
            });
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == host_id {
                    m.connecting = true;
                    m.last_error = None;
                    m.tofu_mismatch = None;
                }
            }
        });
        self.show_toast(format!("正在连接 {machine_name}…"));

        let host_id_owned = host_id.to_owned();
        let name_for_work = machine_name.clone();
        let host_for_work = host_id_owned.clone();
        let work = move || connect_worker(core, &host_for_work, &name_for_work);
        let host_for_apply = host_id_owned;
        let name_for_apply = machine_name;
        self.run_background(work, move |st, result| {
            st.apply_connect_result(&host_for_apply, &name_for_apply, result);
        });
    }

    pub fn reconnect_machine(&self, id: &str) {
        let machine = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id);
        let Some(machine) = machine else {
            return;
        };
        if machine.saved {
            self.connect_and_sync_host(id);
            return;
        }
        self.show_toast("请先添加并保存 SSH 主机");
    }

    pub fn disconnect_machine(&self, id: &str) {
        let Some(machine) = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id)
        else {
            return;
        };
        if !machine.saved {
            return;
        }
        let name = machine.name.clone();
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == id {
                    m.online = false;
                    m.connecting = false;
                    m.active_agents = 0;
                    m.latency_ms = None;
                    m.last_error = Some("已手动断开连接".to_owned());
                    m.last_seen = "已断开".to_owned();
                }
            }
        });
        self.remove_live_sessions_for_host(id);
        self.show_toast(format!("已断开 {name}"));
        if let Some(core) = core_io::core() {
            let id_owned = id.to_owned();
            self.run_background(
                move || {
                    let _ = core.disconnect_host(Some(&id_owned));
                },
                |_st, _| {},
            );
        }
    }

    /// Forget the stored TOFU fingerprint for a saved host and allow reconnecting.
    pub fn reset_machine_fingerprint(&self, id: &str) {
        let Some(machine) = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id)
        else {
            return;
        };
        let Some(core) = core_io::core() else {
            self.show_toast("核心不可用，无法重置主机指纹");
            return;
        };
        let host = machine.host.clone();
        let port = machine.port;
        let id_owned = id.to_owned();
        let work = move || -> Result<bool, String> {
            let removed = core.tofu_reset(&host, port)?;
            if let Some(mut cfg) = core.hosts().get(&id_owned) {
                cfg.fingerprint.clear();
                let _ = core.hosts().update(cfg);
            }
            Ok(removed)
        };
        let id_for_apply = id.to_owned();
        let name_for_apply = machine.name.clone();
        self.run_background(work, move |st, result| match result {
            Ok(_) => {
                st.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == id_for_apply {
                            m.tofu_mismatch = None;
                            m.last_error = Some("已重置主机指纹，点击「连接」重新验证".to_owned());
                            m.fingerprint = "待重新验证".to_owned();
                        }
                    }
                });
                st.show_toast(format!("已重置 {name_for_apply} 的主机指纹，请重新连接"));
            }
            Err(err) => {
                st.show_toast(format!("重置主机指纹失败：{err}"));
            }
        });
    }

    /// Run once per app process: after the first frame, auto-connect all saved
    /// hosts and start the background session refresh loop. Guarded so repeated
    /// component renders never spawn duplicate loops.
    pub fn bootstrap_startup(&self) {
        static STARTED: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);
        if STARTED.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(120)).await;
            st.auto_connect_saved_hosts();
            st.start_live_session_sync();
        });
    }

    /// Auto-connect every persisted host on startup so its live `herdr-core`
    /// sessions (including terminals opened from the desktop app) are restored
    /// without requiring a manual tap. Already-online or in-flight hosts are
    /// skipped, so this is safe to call repeatedly.
    pub fn auto_connect_saved_hosts(&self) {
        if !self.core_status.core_available {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        let hosts = core.hosts_list();
        if hosts.is_empty() {
            return;
        }
        let machines = self.machines.get_untracked();
        for cfg in hosts {
            let id = cfg.id.trim();
            if id.is_empty() {
                continue;
            }
            if machines
                .iter()
                .any(|m| m.id == id && (m.online || m.connecting))
            {
                continue;
            }
            self.connect_and_sync_host(id);
        }
    }

    /// Keep online hosts' session lists fresh in the background so terminals
    /// opened from the desktop app appear in the Inbox without manual refresh.
    pub fn start_live_session_sync(&self) {
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            loop {
                timer(Duration::from_secs(10)).await;
                let ids: Vec<String> = st
                    .machines
                    .get_untracked()
                    .into_iter()
                    .filter(|m| m.saved && m.online && !m.connecting)
                    .map(|m| m.id)
                    .collect();
                for id in ids {
                    st.sync_host_sessions_impl(&id, false);
                }
            }
        });
    }

    /// Manual refresh entry: resync sessions for all connected real hosts.
    pub fn refresh_live_hosts(&self) {
        let ids: Vec<String> = self
            .machines
            .get_untracked()
            .into_iter()
            .filter(|m| m.saved && m.online && !m.connecting)
            .map(|m| m.id)
            .collect();
        if ids.is_empty() {
            self.show_toast("没有已连接的真实主机");
            return;
        }
        let count = ids.len();
        for id in ids {
            self.sync_host_sessions(&id);
        }
        self.show_toast(format!("正在刷新 {count} 台主机的会话…"));
    }

    /// Background `terminal.list` sync for one connected host.
    pub fn sync_host_sessions(&self, host_id: &str) {
        self.sync_host_sessions_impl(host_id, true);
    }

    fn sync_host_sessions_impl(&self, host_id: &str, announce: bool) {
        let Some(core) = core_io::core() else {
            if announce {
                self.show_toast("核心不可用，无法同步会话");
            }
            return;
        };
        let machine_name = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id)
            .map(|m| m.name)
            .unwrap_or_else(|| host_id.to_owned());
        let host_owned = host_id.to_owned();
        let name_for_work = machine_name.clone();
        let host_for_work = host_owned.clone();
        let work = move || sync_sessions_blocking(&core, &host_for_work, &name_for_work);
        let host_for_apply = host_owned;
        let name_for_apply = machine_name;
        self.run_background(work, move |st, result| match result {
            Ok(sessions) => {
                let count = sessions.len() as u32;
                st.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_for_apply {
                            m.online = true;
                            m.active_agents = count;
                            m.last_error = None;
                            m.last_seen = "在线".to_owned();
                        }
                    }
                });
                st.agents.update(|list| {
                    let existing = std::mem::take(list);
                    *list = core_io::merge_live_sessions(
                        existing,
                        &host_for_apply,
                        &name_for_apply,
                        sessions,
                    );
                });
                if announce {
                    st.show_toast(format!(
                        "已刷新 {name_for_apply} · {count} 个会话"
                    ));
                }
            }
            Err(err) => {
                let disconnected = err.contains("no active SSH connection")
                    || err.contains("connection is closed")
                    || err.contains("connection closed");
                st.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_for_apply {
                            m.last_error = Some(err.clone());
                            if disconnected {
                                m.online = false;
                                m.latency_ms = None;
                                m.active_agents = 0;
                            }
                        }
                    }
                });
                if disconnected {
                    st.remove_live_sessions_for_host(&host_for_apply);
                    if announce {
                        st.show_toast(format!(
                            "主机 {name_for_apply} 连接已断开：{err}"
                        ));
                    }
                } else if announce {
                    st.show_toast(format!("同步 {name_for_apply} 失败：{err}"));
                }
            }
        });
    }

    /// Connected persisted hosts eligible for creating new remote sessions.
    pub fn online_real_machines(&self) -> Vec<Machine> {
        self.machines
            .get_untracked()
            .into_iter()
            .filter(|m| m.saved && m.online && !m.connecting)
            .collect()
    }

    /// Unique non-empty working directories observed on live sessions for `host_id`.
    pub fn recent_cwds_for_host(&self, host_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        for a in self.agents.get_untracked() {
            if a.is_live && a.machine_id.as_deref() == Some(host_id) {
                let cwd = a.cwd.trim();
                if !cwd.is_empty() && !out.iter().any(|existing: &String| existing == cwd) {
                    out.push(cwd.to_owned());
                }
            }
        }
        out
    }

    /// Open the New Session sheet preselecting `host_id`, or the active/first
    /// online real host. When no real host is online, guide the user to Add Host.
    pub fn open_new_session(&self, host_id: Option<&str>) {
        let online = self.online_real_machines();
        if online.is_empty() {
            self.add_host_open.set(true);
            self.show_toast("请先添加并连接一台 SSH 主机");
            return;
        }
        let chosen = host_id
            .and_then(|id| online.iter().find(|m| m.id == id))
            .or_else(|| {
                self.active_agent
                    .get_untracked()
                    .and_then(|a| a.machine_id)
                    .and_then(|mid| online.iter().find(|m| m.id == mid))
            })
            .or_else(|| {
                let prev = self.new_session_host_id.get_untracked();
                online.iter().find(|m| m.id == prev)
            })
            .unwrap_or(&online[0])
            .id
            .clone();
        self.select_new_session_host(&chosen);
        self.new_session_open.set(true);
    }

    pub fn select_new_session_host(&self, host_id: &str) {
        self.new_session_host_id.set(host_id.to_owned());
        self.probe_host_agents(host_id);
        self.fetch_host_templates(host_id);
    }

    /// Background probe for installed Agent CLIs (`claude`, `codex`, `pi`,
    /// `opencode`, `agy`, ...) on `host_id`.
    pub fn probe_host_agents(&self, host_id: &str) {
        let Some(core) = core_io::core() else {
            return;
        };
        if self.agents_probing_host.get_untracked().as_deref() == Some(host_id) {
            return;
        }
        self.agents_probing_host.set(Some(host_id.to_owned()));
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let work = move || core.probe_agents(Some(&host_work));
        self.run_background(work, move |st, res| {
            if st.agents_probing_host.get_untracked().as_deref() == Some(host_apply.as_str()) {
                st.agents_probing_host.set(None);
            }
            match res {
                Ok(list) => {
                    st.detected_agents_by_host.update(|map| {
                        map.insert(host_apply.clone(), list);
                    });
                    st.agents_probe_error_by_host.update(|map| {
                        map.remove(&host_apply);
                    });
                }
                Err(err) => {
                    st.agents_probe_error_by_host.update(|map| {
                        map.insert(host_apply, err);
                    });
                }
            }
        });
    }

    /// Fetch `hc` `templates.list` for `host_id`.
    pub fn fetch_host_templates(&self, host_id: &str) {
        let Some(core) = core_io::core() else {
            return;
        };
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let work = move || core.list_templates(Some(&host_work));
        self.run_background(work, move |st, res| {
            if let Ok(value) = res {
                let items: Vec<(String, String)> = value
                    .get("templates")
                    .and_then(serde_json::Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| {
                                let name = item.get("name")?.as_str()?.trim();
                                if name.is_empty() {
                                    return None;
                                }
                                let desc = item
                                    .get("description")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or_default()
                                    .trim()
                                    .to_owned();
                                Some((name.to_owned(), desc))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                st.templates_by_host.update(|map| {
                    map.insert(host_apply, items);
                });
            }
        });
    }

    /// Create a remote terminal, agent CLI or `hc` template session via `hc terminal.run`.
    #[allow(clippy::too_many_arguments)]
    pub fn create_remote_session(
        &self,
        host_id: &str,
        argv: Vec<String>,
        line: Option<String>,
        cwd: Option<String>,
        name: Option<String>,
        keep: bool,
        display_label: &str,
        open_terminal: bool,
        is_template: bool,
    ) {
        let Some(core) = core_io::core() else {
            self.show_toast("核心不可用，无法创建远端会话");
            return;
        };
        let machine = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id && m.saved && m.online);
        let Some(machine) = machine else {
            self.show_toast("目标主机已离线，请先重连");
            return;
        };
        let machine_name = machine.name.clone();
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let label_owned = display_label.to_owned();
        let is_shell = open_terminal;
        let raw_argv = argv;
        let cwd_spec = cwd.clone().filter(|s| !s.trim().is_empty());
        let name_spec = name.filter(|s| !s.trim().is_empty());
        let argv_for_apply = raw_argv.clone();

        self.show_toast(format!("正在在 {machine_name} 启动 {label_owned}…"));
        let work = move || {
            let is_win = core.is_windows_host(Some(&host_work));
            let launch_argv = if !raw_argv.is_empty()
                && line.is_none()
                && !is_shell
                && !is_template
                && !is_win
            {
                yard_core::programs::remote_launch_posix_argv(&raw_argv)
            } else {
                raw_argv
            };
            let spec = yard_hc::TerminalRunSpec {
                argv: launch_argv,
                line,
                cwd: cwd_spec,
                labels: serde_json::json!({ "neo-yard.source": "mobile" }),
                on: None,
                size: Some((88, 34)),
                keep,
                display: None,
                name: name_spec,
                no_parent: true,
            };
            core.create_terminal(Some(&host_work), &spec)
        };
        self.run_background(work, move |st, result| match result {
            Ok(run_val) => {
                let address = run_val
                    .get("address")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned();
                if address.is_empty() {
                    st.show_toast("远端返回空终端地址，请刷新会话重试");
                    return;
                }
                let resolved_cwd = run_val
                    .get("cwd")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .or(cwd)
                    .unwrap_or_default();
                let list_stub = serde_json::json!({ "terminals": [run_val] });
                let mut created =
                    core_io::map_hc_terminal_list(&host_apply, &machine_name, &list_stub);
                let session_id = if let Some(first) = created.pop() {
                    let mut s = first;
                    if !label_owned.is_empty() && s.title.trim().is_empty() {
                        s.title = label_owned.clone();
                    }
                    if !is_shell && s.app_hint.is_none() && !argv_for_apply.is_empty() {
                        s.app_hint = Some(argv_for_apply[0].clone());
                    }
                    if !resolved_cwd.is_empty() && s.cwd.is_empty() {
                        s.cwd = resolved_cwd.clone();
                    }
                    // Allow transcript_match polling to keep retrying as the
                    // freshly spawned agent writes its first .jsonl turn.
                    s.transcript_checked = false;
                    let sid = s.id.clone();
                    st.agents.update(|list| {
                        list.retain(|existing| existing.id != sid);
                        list.insert(0, s);
                    });
                    sid
                } else {
                    let sid = format!("{host_apply}:{address}");
                    st.sync_host_sessions(&host_apply);
                    sid
                };
                st.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_apply {
                            m.active_agents = m.active_agents.saturating_add(1);
                        }
                    }
                });
                st.new_session_open.set(false);
                st.open_agent(
                    &session_id,
                    if is_shell {
                        PanelMode::Terminal
                    } else {
                        PanelMode::Chat
                    },
                );
                st.show_toast(format!("已在 {machine_name} 启动 {label_owned}"));
            }
            Err(err) => {
                st.show_toast(format_create_session_error(&err));
            }
        });
    }

    pub fn toggle_stage_file(&self, id: &str) {
        let id = id.to_owned();
        self.changed_files.update(|list| {
            for f in list.iter_mut() {
                if f.id == id {
                    f.staged = !f.staged;
                }
            }
        });
        let staged = self
            .changed_files
            .get_untracked()
            .into_iter()
            .find(|f| f.id == id);
        if let Some(f) = staged {
            if f.staged {
                self.show_toast(format!("已暂存 {}", f.name));
            } else {
                self.show_toast(format!("已取消暂存 {}", f.name));
            }
        }
    }

    pub fn discard_file(&self, id: &str) {
        let Some(f) = self
            .changed_files
            .get_untracked()
            .into_iter()
            .find(|x| x.id == id)
        else {
            return;
        };
        self.changed_files.update(|list| list.retain(|x| x.id != id));
        let next = self.changed_files.get_untracked().first().cloned();
        if let Some(next) = next {
            self.active_diff_file_id.set(next.id);
        }
        self.show_toast(format!("已丢弃 {} 的改动", f.name));
    }

    pub fn commit_staged(&self, message: &str) -> bool {
        let msg = message.trim();
        if msg.is_empty() {
            self.show_toast("请输入提交说明");
            return false;
        }
        let files = self.changed_files.get_untracked();
        let staged_count = files.iter().filter(|f| f.staged).count();
        let count = if staged_count == 0 {
            files.len()
        } else {
            staged_count
        };
        self.changed_files.update(|list| list.retain(|f| !f.staged));
        let next = self.changed_files.get_untracked().first().cloned();
        self.active_diff_file_id
            .set(next.map(|f| f.id).unwrap_or_default());
        self.commit_open.set(false);
        self.show_toast(format!("已提交 {count} 个文件：{msg}"));
        true
    }
}

/// Whether a raw SSH target contains an explicit `:port` (so a bare host/user
/// does not overwrite a port the user typed by hand).
pub fn target_has_explicit_port(raw: &str) -> bool {
    let s = raw.trim();
    let after_at = s.rsplit_once('@').map(|(_, rest)| rest).unwrap_or(s);
    if after_at.starts_with('[') {
        after_at
            .find(']')
            .is_some_and(|i| after_at[i + 1..].starts_with(':'))
    } else {
        after_at.matches(':').count() == 1
    }
}

/// Handle typing / pasting `user@host:port` in the Add Host address field.
pub fn apply_ssh_target_input(
    address: &Signal<String>,
    port: &Signal<String>,
    username: &Signal<String>,
    value: &str,
) {
    let trimmed = value.trim();
    let looks_like_target = value.contains('@')
        || trimmed
            .rsplit_once(':')
            .is_some_and(|(_, p)| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    if !looks_like_target {
        address.set(value.to_owned());
        return;
    }
    match parse_ssh_target(value) {
        Ok(parsed) => {
            address.set(parsed.host);
            if let Some(user) = parsed.user {
                username.set(user);
            }
            if target_has_explicit_port(value) {
                port.set(parsed.port.to_string());
            }
        }
        Err(_) => address.set(value.to_owned()),
    }
}

/// Turn `hc terminal.run` RPC errors into concise Chinese messages.
pub fn format_create_session_error(err: &str) -> String {
    let lower = err.to_ascii_lowercase();
    if lower.contains("spawn_failed") {
        format!("启动失败：远端未找到命令或无执行权限（{err}）")
    } else if lower.contains("name_taken") {
        "会话名称已被占用，请换一个名称".to_owned()
    } else if lower.contains("not_found") {
        format!("目录或模板不存在（{err}）")
    } else if lower.contains("invalid_params") {
        format!("参数不合法（会话名限 1–32 位 a-z 0-9 - _ .）：{err}")
    } else {
        format!("新建会话失败：{err}")
    }
}

/// Format the public key shown in the Machines banner.
pub fn short_pubkey(key: &str) -> String {
    let prefix: String = key.chars().take(20).collect();
    let comment = key.split_whitespace().nth(2).unwrap_or("yard@android");
    format!("{prefix}… {comment}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::element::{Runtime, create_root};

    /// Runs `f` with a live reactive root (NSH signals require one).
    fn with_state<R>(f: impl FnOnce(AppState) -> R) -> R {
        let rt = Runtime::default();
        let _entered = rt.enter();
        let (_owner, state) = create_root(AppState::test_new);
        f(state)
    }

    #[test]
    fn open_agent_exit_and_last_main_tab_transitions() {
        with_state(|s| {
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Inbox);
            s.switch_main_tab(MainTab::Code);
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Code);
            assert_eq!(s.last_main_tab.get_untracked(), MainTab::Code);

            s.open_agent("a2", PanelMode::Terminal);
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Agent);
            assert_eq!(s.active_agent_id.get_untracked(), "a2");
            assert_eq!(s.panel_mode.get_untracked(), PanelMode::Terminal);
            // Opening a done agent marks it seen and idle.
            let a2 = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == "a2")
                .unwrap();
            assert_eq!(a2.status, AgentStatus::Idle);
            assert_eq!(a2.seen_turn, a2.turn);

            s.exit_agent();
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Code);
            assert_eq!(s.last_main_tab.get_untracked(), MainTab::Code);
        });
    }

    #[test]
    fn drawer_approval_and_filter_state_transitions() {
        with_state(|s| {
            s.open_agent("a1", PanelMode::Chat);
            assert_eq!(
                s.active_agent
                    .get_untracked()
                    .and_then(|a| a.blocked_prompt)
                    .as_deref(),
                Some("执行 git push origin main？")
            );
            s.respond_approval(false);
            let agent = s.active_agent.get_untracked().unwrap();
            assert_eq!(agent.status, AgentStatus::Idle);
            assert!(agent.blocked_prompt.is_none());
            assert_eq!(agent.summary, "已拒绝操作");

            s.drawer_open.set(true);
            assert!(s.drawer_open.get_untracked());
            s.inbox_filter.set(InboxFilter::Done);
            assert_eq!(s.inbox_filter.get_untracked(), InboxFilter::Done);
        });
    }

    #[test]
    fn tool_detail_drawer_stays_in_agent_tab() {
        with_state(|s| {
            s.open_agent("a1", PanelMode::Chat);
            s.open_detail_tool(
                "tool-1".into(),
                "Edit".into(),
                "src/native/hc_updater.rs".into(),
                "updated".into(),
                ToolStatus::Done,
                Some((12, 3)),
                Some("hc_updater".into()),
                true,
            );
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Agent);
            assert!(s.detail_drawer_open.get_untracked());
            assert_eq!(
                s.detail_drawer_item.get_untracked().unwrap().tab,
                ToolDetailTab::Diff
            );
            s.set_detail_tab(ToolDetailTab::Output);
            assert_eq!(
                s.detail_drawer_item.get_untracked().unwrap().tab,
                ToolDetailTab::Output
            );

            s.open_detail_tool(
                "tool-2".into(),
                "Bash".into(),
                "cargo test".into(),
                "ok".into(),
                ToolStatus::Done,
                None,
                None,
                false,
            );
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Agent);
            assert_eq!(
                s.detail_drawer_item.get_untracked().unwrap().tab,
                ToolDetailTab::Output
            );
            s.close_detail_drawer();
            assert!(!s.detail_drawer_open.get_untracked());
        });
    }

    #[test]
    fn diff_stage_discard_and_commit_transitions() {
        with_state(|s| {
            assert_eq!(s.active_diff_file.get_untracked().unwrap().id, "hc_updater");
            s.toggle_stage_file("hc_updater");
            let f = s
                .changed_files
                .get_untracked()
                .into_iter()
                .find(|f| f.id == "hc_updater")
                .unwrap();
            assert!(f.staged);

            s.discard_file("overlays");
            assert!(!s
                .changed_files
                .get_untracked()
                .iter()
                .any(|f| f.id == "overlays"));

            assert!(!s.commit_staged("   "));
            assert!(s.commit_staged("feat(mobile): test"));
            assert!(!s.commit_open.get_untracked());
            // Staged files were removed; if all were removed the initial set resets.
            assert!(!s.changed_files.get_untracked().is_empty());
        });
    }

    #[test]
    fn ssh_target_input_parsing_updates_fields() {
        let rt = Runtime::default();
        let _entered = rt.enter();
        let (_owner, (address, port, username)) = create_root(|| {
            (
                signal("vps.example.com".to_owned()),
                signal("22".to_owned()),
                signal("root".to_owned()),
            )
        });
        apply_ssh_target_input(&address, &port, &username, "alice@example.com:2222");
        assert_eq!(address.get_untracked(), "example.com");
        assert_eq!(port.get_untracked(), "2222");
        assert_eq!(username.get_untracked(), "alice");

        let port2 = signal("2200".to_owned());
        apply_ssh_target_input(&address, &port2, &username, "bob@host.example");
        assert_eq!(address.get_untracked(), "host.example");
        assert_eq!(username.get_untracked(), "bob");
        assert_eq!(port2.get_untracked(), "2200");

        apply_ssh_target_input(&address, &port2, &username, "plain.example.com");
        assert_eq!(address.get_untracked(), "plain.example.com");
        assert_eq!(port2.get_untracked(), "2200");
    }

    #[test]
    fn short_pubkey_truncates_and_keeps_comment() {
        let short = short_pubkey(INITIAL_PUBKEY);
        assert!(short.ends_with(" yard@android"));
        assert!(short.starts_with("ssh-ed25519 AAAAC3Nz"));
        assert_eq!(short.chars().filter(|c| *c == '…').count(), 1);
    }

    #[test]
    fn counts_reflect_agents_and_machines() {
        with_state(|s| {
            let c = s.counts.get_untracked();
            assert_eq!(c.all, 5);
            assert_eq!(c.blocked, 1);
            assert_eq!(c.done, 1);
            assert_eq!(c.working, 2);
            assert_eq!(c.online_machines, 2);
            assert_eq!(c.offline_machines, 1);
        });
    }

    #[test]
    fn inbox_sessions_sort_by_activity_and_archive_after_seven_days() {
        let now = now_epoch_ms();
        let mut agents = initial_agents();
        agents[0].last_activity_ms = now.saturating_sub(60 * 60 * 1000);
        agents[1].last_activity_ms = now.saturating_sub(8 * 24 * 60 * 60 * 1000);
        agents[2].last_activity_ms = now;
        agents[3].last_activity_ms = now.saturating_sub(SESSION_ARCHIVE_AFTER_MS);
        agents[4].last_activity_ms = now.saturating_sub(30 * 24 * 60 * 60 * 1000);
        let (active, archived) = split_sessions_active_archived(agents, now);
        let active_ids: Vec<&str> = active.iter().map(|a| a.id.as_str()).collect();
        let archived_ids: Vec<&str> = archived.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(active_ids, vec!["a3", "a1", "a4"]);
        assert_eq!(archived_ids, vec!["a2", "a5"]);

        with_state(|s| {
            s.show_more_inbox();
            assert_eq!(
                s.inbox_visible_limit.get_untracked(),
                SESSION_PAGE_SIZE * 2
            );
            s.toggle_inbox_more();
            assert!(s.inbox_more_open.get_untracked());
            s.show_more_archived();
            assert_eq!(s.inbox_more_limit.get_untracked(), SESSION_PAGE_SIZE * 2);
            s.set_inbox_filter(InboxFilter::Done);
            assert_eq!(
                s.inbox_visible_limit.get_untracked(),
                SESSION_PAGE_SIZE
            );
            assert!(!s.inbox_more_open.get_untracked());
            assert_eq!(s.inbox_more_limit.get_untracked(), SESSION_PAGE_SIZE);
        });
    }

    #[test]
    fn production_build_starts_empty_without_mock_data() {
        let rt = Runtime::default();
        let _entered = rt.enter();
        let (_owner, s) = create_root(|| {
            let status = CoreStatus {
                core_available: false,
                persistent: false,
                key_path: None,
                storage_label: "test".into(),
                init_error: None,
            };
            AppState::build(
                None,
                status,
                INITIAL_PUBKEY.to_owned(),
                "SHA256:test".to_owned(),
                false,
            )
        });
        assert!(s.machines.get_untracked().is_empty());
        assert!(s.agents.get_untracked().is_empty());
        assert!(s.changed_files.get_untracked().is_empty());
        let c = s.counts.get_untracked();
        assert_eq!(c.all, 0);
        assert_eq!(c.online_machines, 0);
        assert_eq!(c.offline_machines, 0);
    }

    #[test]
    fn cli_slash_command_rejects_non_slash_and_control_input() {
        with_state(|s| {
            assert!(!s.send_cli_slash_command(""));
            assert!(!s.send_cli_slash_command("hello"));
            assert!(!s.send_cli_slash_command("/model\nrm -rf /"));
            assert!(!s.send_cli_slash_command("/model\r"));
            assert!(!s.send_cli_slash_command_opts("/compact\nrm", false));
            assert!(!s.model_switch_open.get_untracked());
            assert!(!s.context_sheet_open.get_untracked());
        });
    }

    #[test]
    fn live_agent_refresh_updates_preserves_and_resets_context_usage() {
        use yard_core::{ContextUsage, TranscriptSource};

        with_state(|s| {
            s.motion_mode.set(MotionMode::Off);
            let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
            agent.is_live = true;
            agent.machine_id = Some("vps".into());
            agent.terminal_address = Some("t1".into());
            agent.app_hint = Some("claude".into());
            let id = agent.id.clone();
            s.agents.set(vec![agent]);

            let usage = ContextUsage {
                used_tokens: 84_000,
                window_tokens: Some(200_000),
                model: Some("claude-sonnet-4-5".into()),
                ts_ms: Some(1_000),
            };
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: id.clone(),
                transcript_path: Some("/tmp/s.jsonl".into()),
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: false,
                    source: TranscriptSource::Claude,
                    context_usage: Some(usage.clone()),
                }),
                transcript_failed: false,
                terminal_text: None,
                terminal_err: None,
            });
            assert_eq!(
                s.agents.get_untracked()[0].context_usage.as_ref(),
                Some(&usage)
            );

            // Incremental poll without a new usage line keeps the last reading.
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: id.clone(),
                transcript_path: Some("/tmp/s.jsonl".into()),
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: false,
                    source: TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failed: false,
                terminal_text: None,
                terminal_err: None,
            });
            assert_eq!(
                s.agents.get_untracked()[0].context_usage.as_ref(),
                Some(&usage)
            );

            // Truncated/rotated log clears stale context usage.
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: id.clone(),
                transcript_path: Some("/tmp/s.jsonl".into()),
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: true,
                    source: TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failed: false,
                terminal_text: None,
                terminal_err: None,
            });
            assert!(s.agents.get_untracked()[0].context_usage.is_none());

            // Switching from context sheet to model sheet closes context sheet.
            s.open_context_sheet();
            assert!(s.context_sheet_open.get_untracked());
            s.open_model_switch();
            assert!(!s.context_sheet_open.get_untracked());
            assert!(s.model_switch_open.get_untracked());
        });
    }

    #[test]
    fn model_switch_loads_claude_aliases_and_reports_pi_without_core() {
        with_state(|s| {
            let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
            agent.is_live = true;
            agent.machine_id = Some("gatewayvm".into());
            agent.terminal_address = Some("t1".into());
            agent.app_hint = Some("claude".into());
            let id = agent.id.clone();
            s.agents.set(vec![agent]);
            s.active_agent_id.set(id);

            s.open_model_switch();
            assert!(s.model_switch_open.get_untracked());
            let state = s.model_list.get_untracked();
            assert_eq!(state.kind, Some(AgentCliKind::Claude));
            assert!(state.loaded && !state.loading && state.error.is_none());
            assert!(state.models.iter().any(|m| m.id == "sonnet"));
            assert!(state.models.iter().any(|m| m.id == "opus"));

            // Without a real core, Pi must show an inline error instead of mock models.
            let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
            agent.app_hint = Some("pi".into());
            s.agents.set(vec![agent]);
            s.open_model_switch();
            let state = s.model_list.get_untracked();
            assert_eq!(state.kind, Some(AgentCliKind::Pi));
            assert!(state.loaded && !state.loading);
            assert!(state.models.is_empty());
            assert!(state.error.as_deref().is_some_and(|err| !err.is_empty()));
        });
    }

    #[test]
    fn transcript_candidate_prefers_cwd_match_and_rejects_unrelated_pi_sessions() {
        use yard_core::{TranscriptCandidate, TranscriptSource};
        let wrong = TranscriptCandidate {
            path: "/root/.pi/agent/sessions/--tmp-a--/new.jsonl".into(),
            source: TranscriptSource::Pi,
            mtime_ms: Some(2),
            score: 110,
            reason: "pi sessions dir; app hint matches; modified 5s ago".into(),
            size_bytes: 10,
        };
        let own = TranscriptCandidate {
            path: "/root/.pi/agent/sessions/--tmp-b--/old.jsonl".into(),
            source: TranscriptSource::Pi,
            mtime_ms: Some(1),
            score: 105,
            reason: "pi sessions dir; session cwd matches; app hint matches; older session file".into(),
            size_bytes: 10,
        };
        assert_eq!(
            pick_transcript_candidate(&[wrong.clone(), own.clone()], Some("pi"))
                .map(|c| c.path.as_str()),
            Some(own.path.as_str())
        );
        // A new session with no file of its own must not borrow another
        // directory's recent transcript.
        assert!(pick_transcript_candidate(&[wrong.clone()], Some("pi")).is_none());
        // Non-cwd-scoped sources (antigravity) still fall back normally.
        let agy = TranscriptCandidate {
            source: TranscriptSource::Antigravity,
            ..wrong
        };
        assert_eq!(
            pick_transcript_candidate(&[agy.clone()], Some("antigravity"))
                .map(|c| c.path.as_str()),
            Some(agy.path.as_str())
        );
    }

    #[test]
    fn transcript_tail_merges_optimistic_user_and_avoids_noop_updates() {
        let mut chat = vec![ChatItem::User {
            id: "u-7".into(),
            text: "hello".into(),
            time: "13:19".into(),
        }];
        let echoed = vec![
            ChatItem::User {
                id: "pi:user:abc".into(),
                text: "hello".into(),
                time: "13:20".into(),
            },
            ChatItem::Assistant {
                id: "pi:msg:abc:0".into(),
                text: "hi".into(),
            },
        ];
        let (changed, chat_changed) = merge_transcript_items(&mut chat, echoed.clone(), false);
        assert!(changed && chat_changed);
        assert_eq!(chat.len(), 2);
        assert!(matches!(
            &chat[0],
            ChatItem::User { id, time, .. } if id == "u-7" && time == "13:20"
        ));
        // The same tail again is a no-op (polling must not rebuild the chat).
        let (changed, chat_changed) = merge_transcript_items(&mut chat, echoed, false);
        assert!(!changed && !chat_changed);
        // An existing item updating in place counts as a chat change.
        let updated = vec![ChatItem::Assistant {
            id: "pi:msg:abc:0".into(),
            text: "hi there".into(),
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut chat, updated, false);
        assert!(changed && chat_changed);
        assert!(matches!(&chat[1], ChatItem::Assistant { text, .. } if text == "hi there"));
        // A tool result update keeps the richer tool-call summary.
        let mut tools = vec![ChatItem::Tool {
            id: "pi:tool:1".into(),
            name: "Bash".into(),
            summary: "echo done".into(),
            output: Some("echo done".into()),
            status: ToolStatus::Running,
            diff_stats: None,
            file_id: None,
        }];
        let result = vec![ChatItem::Tool {
            id: "pi:tool:1".into(),
            name: "Bash".into(),
            summary: "Bash".into(),
            output: Some("done".into()),
            status: ToolStatus::Done,
            diff_stats: None,
            file_id: None,
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut tools, result, false);
        assert!(changed && chat_changed);
        assert!(matches!(
            &tools[0],
            ChatItem::Tool { summary, status, .. }
                if summary == "echo done" && *status == ToolStatus::Done
        ));
        // Truncated resets replace the whole list once.
        let reset = vec![ChatItem::User {
            id: "pi:user:new".into(),
            text: "fresh".into(),
            time: "13:21".into(),
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut chat, reset.clone(), true);
        assert!(changed && chat_changed);
        assert_eq!(chat, reset);
        let (changed, chat_changed) = merge_transcript_items(&mut chat, reset, true);
        assert!(!changed && !chat_changed);
    }

    #[test]
    fn tofu_mismatch_error_text_parses_expected_and_actual() {
        let err = "SSH handshake with example.com:22 failed: SSH host key mismatch for example.com:22: expected SHA256:old, got SHA256:new; connection rejected (reset TOFU trust explicitly to accept a new key)";
        assert_eq!(
            parse_tofu_mismatch(err),
            Some(("SHA256:old".to_owned(), "SHA256:new".to_owned()))
        );
        let colon = "host key mismatch (expected: SHA256:aaa actual: SHA256:bbb)";
        assert_eq!(
            parse_tofu_mismatch(colon),
            Some(("SHA256:aaa".to_owned(), "SHA256:bbb".to_owned()))
        );
        assert_eq!(parse_tofu_mismatch("connection refused"), None);
        assert_eq!(parse_tofu_mismatch("SSH handshake timed out"), None);
    }

    #[test]
    fn regenerate_pub_key_requires_confirmation() {
        with_state(|s| {
            let before = s.device_pub_key.get_untracked();
            s.request_regenerate_pub_key();
            assert!(s.regen_key_confirm_open.get_untracked());
            assert_eq!(s.device_pub_key.get_untracked(), before);

            s.confirm_regenerate_pub_key();
            assert!(!s.regen_key_confirm_open.get_untracked());
        });
    }

    #[test]
    fn special_keys_map_to_hc_keys_json_syntax() {
        assert_eq!(hc_key_name("Esc", false, false), "escape");
        assert_eq!(hc_key_name("Tab", false, false), "tab");
        assert_eq!(hc_key_name("↑", false, false), "up");
        assert_eq!(hc_key_name("↓", false, false), "down");
        assert_eq!(hc_key_name("←", false, false), "left");
        assert_eq!(hc_key_name("→", false, false), "right");
        assert_eq!(hc_key_name("^C", false, false), "ctrl+c");
        assert_eq!(hc_key_name("c", true, false), "ctrl+c");
        assert_eq!(hc_key_name("Tab", true, false), "ctrl+tab");
        assert_eq!(hc_key_name("Esc", false, true), "alt+escape");
        assert_eq!(hc_key_name("↑", true, true), "ctrl+alt+up");
        assert_eq!(hc_key_name("Ctrl+Alt+↓", false, false), "ctrl+alt+down");
    }

    #[test]
    fn demo_sessions_never_plan_live_core_calls() {
        with_state(|s| {
            let demo_agents = s.agents.get_untracked();
            assert!(demo_agents.iter().all(|agent| !agent.is_live));
            assert!(demo_agents.iter().all(|agent| live_target(agent).is_none()));

            // Demo interactions keep the original mock path and do not touch live state.
            s.open_agent("a1", PanelMode::Chat);
            s.send_message("hello");
            s.respond_approval(false);
            s.send_special_key("Esc");
            s.toggle_pin_agent("a2");
            s.mark_agent_unread("a4");
            let agents = s.agents.get_untracked();
            assert!(agents.iter().all(|agent| !agent.is_live));
            assert!(agents
                .iter()
                .all(|agent| agent.machine_id.is_none() && agent.terminal_address.is_none()));
            let a1 = agents.iter().find(|a| a.id == "a1").unwrap();
            assert!(a1.chat.iter().any(
                |item| matches!(item, ChatItem::User { text, .. } if text == "hello")
            ));
            let a2 = agents.iter().find(|a| a.id == "a2").unwrap();
            assert!(!a2.pinned);
            let a4 = agents.iter().find(|a| a.id == "a4").unwrap();
            assert_eq!(a4.status, AgentStatus::Done);
        });

        // Live sessions do plan real core calls with the host/address pair.
        let list = serde_json::json!({
            "terminals": [{
                "address": "t1",
                "state": "live",
                "cwd": "/home/u/neo-yard",
                "status": { "state": "working" }
            }]
        });
        let live = core_io::map_hc_terminal_list("vps", "VPS", &list);
        assert_eq!(
            live_target(&live[0]),
            Some(("vps".to_owned(), "t1".to_owned()))
        );
    }
}
