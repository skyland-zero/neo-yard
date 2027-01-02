//! Central reactive state and actions (1:1 port of `mobile/src/state/store.ts`
//! with direct `yard-mobile-core` integration).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nsh_core::platform::{Lifecycle, NetworkKind};
use nsh_core::{LayoutAnimation, LayoutTransition};
use nsh_core::prelude::*;
use yard_core::{
    TranscriptCandidate, TranscriptCursor, TranscriptTailResult, TranscriptWatchEvent,
};
use yard_mobile_core::{
    EventStreamState, HostConfig, MobileCore, MobileEventSession, MobileTerminalSession,
    MobileTranscriptWatch, TerminalStreamState, backoff_delay_jittered, is_connection_lost_error,
    is_ssh_transport_lost_error, is_timeout_error, parse_ssh_target,
};

use crate::cache;
use crate::core as core_io;
use crate::models::*;
use crate::theme::{Palette, get_palette, motion_enabled, spring_for};
/// A host must stay online this long before a reconnect backoff counter resets.
const STABLE_ONLINE_WINDOW: Duration = Duration::from_secs(5);
/// Soft channel/stream retries keep escalating their delay only up to this
/// exponent (base 500ms -> 8s) instead of tearing down a live SSH session.
const SOFT_RETRY_ATTEMPT_CAP: u32 = 4;
/// Extra liveness probe retries after a foreground/network timeout.
const REVALIDATE_RETRY_LIMIT: u32 = 2;
/// Network route-change debounce windows.
const NETWORK_ROUTE_DEBOUNCE_MS: u64 = 800;
const NETWORK_RESTORE_DEBOUNCE_MS: u64 = 300;
/// Upper bound on in-memory chat items for a live session. Older items remain
/// available in the transcript file, but keeping the phone list bounded avoids
/// O(n^2) merges/re-renders on very long sessions.
const MAX_LIVE_CHAT_ITEMS: usize = 400;
/// Minimum interval between automatic CLI model-catalog probes used to resolve
/// a missing context-window percentage.
const MODEL_WINDOW_RETRY_MS: u64 = 60_000;

fn model_catalog_key(host_id: &str, kind: AgentCliKind) -> String {
    format!("{host_id}\u{1f}{kind:?}")
}

/// Deterministic per-host seed so retries from different hosts do not lockstep.
fn host_seed(host_id: &str) -> u64 {
    host_id.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// Fallback display name derived from a host address (`vps.example.com` -> `vps`).
fn default_host_name(host: &str) -> String {
    let host = host.trim();
    if host.is_empty() {
        return String::new();
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        host.to_owned()
    } else {
        host.split('.').next().unwrap_or(host).trim().to_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Counts {
    pub all: usize,
    pub blocked: usize,
    pub done: usize,
    pub working: usize,
    pub archived: usize,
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
    pub diff: Option<String>,
    pub tab: ToolDetailTab,
}

/// Shared active-session synchronization state (desktop / mobile / herdr-app).
#[derive(Default)]
pub struct ActiveSyncState {
    /// Local write waiting for the herdr-core label event echo.
    pub pending: Option<(String, yard_core::tab_sync::ActiveStamp, Instant)>,
    /// Last remote active stamp we already reconciled.
    pub last_remote: Option<(String, yard_core::tab_sync::ActiveStamp)>,
    /// True while `open_agent` is being driven by a remote active change.
    pub suppress_publish: bool,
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
    /// Shared active-session sync state across clients.
    pub active_sync: Rc<RefCell<ActiveSyncState>>,

    pub changed_files: Signal<Vec<ChangedFile>>,
    pub active_diff_file_id: Signal<String>,
    /// Explicit per-thought open overrides; otherwise the session display
    /// mode decides whether a thought is expanded by default.
    pub thought_overrides: Signal<HashMap<String, bool>>,
    /// Temporarily expanded step groups in Minimal display mode.
    pub minimal_expanded_groups: Signal<HashSet<String>>,

    pub theme_pref: Signal<ThemePref>,
    pub interface_style: Signal<InterfaceStyle>,
    pub bg_style: Signal<BgStyle>,
    pub locale_pref: Signal<LocalePref>,
    pub glass_blur_px: Signal<f32>,
    pub glass_opacity: Signal<f32>,
    pub motion_mode: Signal<MotionMode>,
    /// Working-state indicator style (弧线 / 三点 / 呼吸).
    pub agent_anim: Signal<AgentAnim>,
    /// Default send behavior while an agent is working (引导 / 排队).
    pub compose_send_mode: Signal<ComposeSendMode>,
    /// Session transcript display density (极简 / 适中 / 详细).
    pub session_display_mode: Signal<SessionDisplayMode>,
    /// Render Assistant Markdown content (off = raw Markdown source).
    pub render_markdown: Signal<bool>,
    /// Locally queued follow-up prompts keyed by agent/session id.
    pub queued_prompts: Signal<HashMap<String, Vec<QueuedPrompt>>>,
    /// Last automatic queue dispatch instant per agent (guards against stale
    /// Done snapshots dispatching multiple queued prompts in one turn).
    pub queue_dispatch_at: Rc<RefCell<HashMap<String, Instant>>>,
    /// Reactive mirror of `app_lifecycle == Active` used to pause perpetual
    /// status animations while the app is backgrounded.
    pub app_active: Signal<bool>,
    pub claude_hooks_enabled: Signal<bool>,
    pub term_font_size: Signal<f32>,

    pub device_pub_key: Signal<String>,
    pub device_fingerprint: Signal<String>,
    /// Secondary confirmation before replacing the device SSH identity key.
    pub regen_key_confirm_open: Signal<bool>,
    pub add_host_open: Signal<bool>,
    pub rename_host_open: Signal<bool>,
    pub rename_host_id: Signal<String>,
    pub rename_host_name: Signal<String>,
    pub rename_host_host: Signal<String>,
    pub rename_host_port: Signal<String>,
    pub rename_host_user: Signal<String>,
    pub tab_action_open: Signal<bool>,
    pub tab_action_agent_id: Signal<String>,
    pub tab_action_title: Signal<String>,
    pub new_session_open: Signal<bool>,
    pub new_session_host_id: Signal<String>,
    pub new_session_cwd: Signal<String>,
    pub new_session_project: Signal<Option<yard_core::tab_sync::TabProjectMeta>>,
    /// Live measured height of the floating Chat bottom dock (excluding outer
    /// `pb(10.0)` and keyboard lift), used to keep transcript rows and the
    /// empty-state card clear of the glass composer.
    pub agent_dock_h: Signal<f32>,
    /// Debounced keyboard lift height used by terminal PTY resize and the
    /// terminal compose sheet so IME animation frames never churn resize RPCs.
    pub settled_keyboard_lift: Signal<f32>,
    /// Incremented whenever the active chat view should scroll to the newest message (e.g. on send).
    pub chat_scroll_to_end_seq: Signal<u64>,
    /// Whether the New Session sheet is showing its remote directory picker.
    pub new_session_dir_picker_open: Signal<bool>,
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
    /// Per-host+kind parsed model catalogs (used to resolve context windows).
    pub model_catalogs: Rc<RefCell<HashMap<String, Vec<AgentModelOption>>>>,
    /// Last automatic model-catalog probe per host+model (throttle).
    pub model_window_attempts: Rc<RefCell<HashMap<String, Instant>>>,
    pub update_state: Signal<UpdateState>,
    pub update_sheet_open: Signal<bool>,
    pub machine_action_open: Signal<bool>,
    pub machine_action_id: Signal<String>,
    pub update_pending: Rc<RefCell<Option<crate::updater::PendingUpdate>>>,
    pub update_cancel: Rc<RefCell<Option<Arc<AtomicBool>>>>,
    pub update_download_gen: Rc<Cell<u64>>,
    pub skipped_update_version: Signal<Option<String>>,
    pub last_update_check_ts: Signal<Option<i64>>,
    pub commit_open: Signal<bool>,
    pub drawer_open: Signal<bool>,
    pub detail_drawer_open: Signal<bool>,
    pub detail_drawer_item: Signal<Option<ToolDetailItem>>,
    pub toast_msg: Signal<Option<String>>,

    pub ctrl_latched: Signal<bool>,
    pub alt_latched: Signal<bool>,
    /// Per-session Chat compose drafts keyed by session id.
    pub compose_drafts: Signal<HashMap<String, String>>,

    /// Active live-terminal attachment (Terminal mode only).
    pub terminal_status: Signal<TerminalStatus>,
    /// Bumped by the feed pump whenever unread terminal output is waiting.
    pub terminal_feed_seq: Signal<u64>,
    /// Bumped whenever the emulator must be reset (new attachment / detach).
    pub terminal_reset_seq: Signal<u64>,
    /// Bumped when the terminal view should take keyboard focus (compose closed).
    pub terminal_focus_seq: Signal<u64>,
    /// Bumped when the terminal's hidden input should be emptied without
    /// sending its text (after accepting a slash-command suggestion).
    pub terminal_clear_input_seq: Signal<u64>,
    /// Shadow copy of the current terminal input line (for inline slash
    /// command suggestions). Reset on Enter / session changes.
    pub terminal_line_draft: Signal<String>,
    /// Secondary compose sheet for long terminal replies.
    pub terminal_compose_open: Signal<bool>,
    /// Per-session terminal compose drafts keyed by session id.
    pub terminal_compose_drafts: Signal<HashMap<String, String>>,
    /// Current `MobileTerminalSession` handle (non-reactive; feed pump + UI read it).
    pub terminal_session: Rc<RefCell<Option<Arc<MobileTerminalSession>>>>,
    /// `(host_id, terminal_address)` of the current attachment.
    pub terminal_target: Rc<RefCell<Option<(String, String)>>>,
    /// Generation to discard in-flight attaches and stop stale feed pumps.
    pub terminal_attach_gen: Rc<Cell<u64>>,
    pub terminal_feed_gen: Rc<Cell<u64>>,
    /// Last grid size reported by `nsh-base::Terminal::on_resize`.
    pub terminal_size: Rc<Cell<(u16, u16)>>,
    /// Whether the attach currently in flight for `terminal_failed_key`.
    pub terminal_attach_inflight: Rc<Cell<bool>>,
    /// A target that failed to attach; automatic retries wait until
    /// `terminal_retry_at` / the next host recovery instead of retrying hot.
    pub terminal_failed_key: Rc<RefCell<Option<String>>>,
    pub terminal_retry_at: Rc<RefCell<Option<Instant>>>,
    pub terminal_retry_attempts: Rc<Cell<u32>>,
    /// Last display facts sent to the attached core (theme/font change sync).
    pub terminal_facts_sent: Rc<RefCell<Option<String>>>,
    /// Coalesces repeated attach/detach sync requests from effects.
    pub terminal_sync_pending: Rc<Cell<bool>>,
    /// Tracks DEC mode 2004 from output so key-bar paste can bracket safely.
    pub terminal_paste_mode: Rc<RefCell<BracketedPasteTracker>>,
    /// Clear the VT screen right before the next replayed snapshot after a
    /// silent reattach, so the old screen stays visible until new bytes arrive.
    pub terminal_clear_pending: Rc<Cell<bool>>,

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
    /// Live agent ids with an in-flight background transcript/terminal refresh,
    /// keyed by `(host_epoch, request_token)` so a reconnect on a newer epoch
    /// never gets blocked by an older dead-socket RPC still waiting to time out.
    pub live_inflight: Rc<RefCell<HashMap<String, (u64, u64)>>>,
    /// Monotonic token generator for `live_inflight`.
    pub live_inflight_seq: Rc<Cell<u64>>,
    /// Live agent ids currently fetching post-reconnect / post-resume chat
    /// deltas so the status capsule transitions smoothly from `Reconnecting` to
    /// `SyncingChat` until the first fresh tail arrives.
    pub syncing_chat_agents: Signal<HashSet<String>>,
    /// Per-agent generation counter guarding `syncing_chat_agents` safety timeouts.
    pub syncing_chat_gen: Rc<RefCell<HashMap<String, u64>>>,
    /// Generation counter used to stop stale live polling loops.
    pub live_poll_gen: Rc<Cell<u64>>,
    /// Active `yard-agent --watch` streaming handle (when supported).
    pub transcript_watch_handle: Rc<RefCell<Option<std::sync::Arc<MobileTranscriptWatch>>>>,
    /// Generation counter used to stop stale watch loops.
    pub transcript_watch_gen: Rc<Cell<u64>>,
    /// Generation of an in-flight watch-channel open (guards against poll
    /// ticks repeatedly replacing the pending watch before it attaches).
    pub transcript_watch_opening: Rc<RefCell<Option<u64>>>,
    /// Last terminal activity timestamp for which a transcript re-match ran.
    pub transcript_activity_seen: Rc<RefCell<HashMap<String, u64>>>,
    /// Per-host cached `transcript_watch` capability probe.
    pub transcript_watch_supported: Rc<RefCell<HashMap<String, bool>>>,
    /// Earliest retry instant after a watch channel failure (scoped per session
    /// so a broken session on Host A never delays watch startup on Host B).
    pub transcript_watch_retry_at: Rc<RefCell<HashMap<String, Instant>>>,
    /// Last transcript-match retry time per session (throttles re-matching
    /// while a new session's `.jsonl` file is not created yet).
    pub live_match_retry: Rc<RefCell<HashMap<String, Instant>>>,
    /// Consecutive transcript-match retries per session (exponential backoff).
    pub live_match_attempts: Rc<RefCell<HashMap<String, u32>>>,
    /// Consecutive transcript tail read failures per session. Transient
    /// failures keep the last good transcript instead of flashing an error.
    pub transcript_read_failures: Rc<RefCell<HashMap<String, u32>>>,
    /// Generation counter that discards stale model-list fetch results.
    pub model_list_gen: Rc<Cell<u64>>,
    /// Session whose chat items have already been rendered/animated.
    pub chat_anim_agent: Rc<RefCell<String>>,
    /// Chat item ids already shown for `chat_anim_agent`; only new ids animate.
    pub chat_anim_seen: Rc<RefCell<HashSet<String>>>,
    /// Root reactive owner so async tasks started from transient buttons,
    /// cards, or drawers are not cancelled when that child unmounts.
    pub app_owner: Owner,
    /// App data directory used for the last-known-good session cache.
    pub data_dir: Option<PathBuf>,
    /// Hosts the supervisor must not auto-reconnect (manual disconnect or a
    /// permanent connect failure such as TOFU mismatch / auth rejection).
    pub auto_paused: Rc<RefCell<HashSet<String>>>,
    /// Consecutive auto-reconnect attempts per host (exponential backoff).
    pub connect_attempts: Rc<RefCell<HashMap<String, u32>>>,
    /// Earliest next auto-reconnect time per host.
    pub retry_at: Rc<RefCell<HashMap<String, Instant>>>,
    /// Hosts with an in-flight scheduled session sync.
    pub sync_inflight: Rc<RefCell<HashSet<String>>>,
    /// Last session sync start per host (supervisor cadence).
    pub last_sync: Rc<RefCell<HashMap<String, Instant>>>,
    /// Consecutive channel-level session sync failures per host (backoff).
    pub sync_fail_attempts: Rc<RefCell<HashMap<String, u32>>>,
    /// Sessions whose chat/terminal blob changed and need a per-session flush.
    pub dirty_sessions: Rc<RefCell<HashSet<String>>>,
    /// Set when the lightweight metadata index needs a flush.
    pub cache_index_dirty: Rc<Cell<bool>>,
    /// Session ids with an in-flight lazy cache blob load.
    pub hydrating_sessions: Rc<RefCell<HashSet<String>>>,
    /// Last cache flush instant.
    pub cache_last_save: Rc<RefCell<Instant>>,
    /// Per-host connection epoch: bumps on every reconnect/disconnect/delete
    /// intent so late results from an older connection are discarded.
    pub host_epochs: Rc<RefCell<HashMap<String, u64>>>,
    /// Ambient app lifecycle/network snapshot updated by the root effect.
    pub app_lifecycle: Rc<Cell<Lifecycle>>,
    pub network_online: Rc<Cell<bool>>,
    pub network_kind: Rc<Cell<NetworkKind>>,
    pub last_wake_count: Rc<Cell<u32>>,
    /// Per-host `events.subscribe` attach guard and last applied version.
    pub events_attach_inflight: Rc<RefCell<HashSet<String>>>,
    pub event_retry_at: Rc<RefCell<HashMap<String, Instant>>>,
    pub event_attach_attempts: Rc<RefCell<HashMap<String, u32>>>,
    pub event_versions: Rc<RefCell<HashMap<String, u64>>>,
    pub event_loss_handled: Rc<RefCell<HashMap<String, u64>>>,
    /// When each host last became online (used for stable-online backoff reset).
    pub online_since: Rc<RefCell<HashMap<String, Instant>>>,
    /// Hosts with an in-flight liveness probe (foreground/route revalidation).
    pub liveness_inflight: Rc<RefCell<HashSet<String>>>,
    /// Network route-change debounce generation + pending target kind.
    pub network_route_gen: Rc<Cell<u64>>,
    pub pending_network_route: Rc<Cell<Option<NetworkKind>>>,
    /// Per-AppState startup guard (survives AppState recreation in-process).
    pub bootstrap_started: Rc<Cell<bool>>,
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

fn is_permanent_connect_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("host key mismatch")
        || lower.contains("publickey authentication rejected")
        || lower.contains("authentication rejected")
        || lower.contains("permission denied (publickey")
}

/// Tracks DEC private mode 2004 (bracketed paste) from terminal output.
#[derive(Debug, Default)]
pub struct BracketedPasteTracker {
    tail: Vec<u8>,
    pub enabled: bool,
}

impl BracketedPasteTracker {
    const ON: &'static [u8] = b"\x1b[?2004h";
    const OFF: &'static [u8] = b"\x1b[?2004l";

    pub fn reset(&mut self) {
        self.tail.clear();
        self.enabled = false;
    }

    /// Feed a chunk of program output; sequences split across chunks work
    /// because the last bytes of the previous chunk are kept.
    pub fn feed(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut combined = std::mem::take(&mut self.tail);
        combined.extend_from_slice(bytes);
        let mut latest: Option<(usize, bool)> = None;
        let on = Self::ON;
        let off = Self::OFF;
        for index in 0..combined.len() {
            if combined[index..].starts_with(on) {
                latest = Some((index, true));
            } else if combined[index..].starts_with(off) {
                latest = Some((index, false));
            }
        }
        if let Some((_, enabled)) = latest {
            self.enabled = enabled;
        }
        let keep = on.len().saturating_sub(1);
        let cut = combined.len().saturating_sub(keep);
        self.tail = combined[cut..].to_vec();
    }
}

/// Update the shadow terminal input line from user-typed bytes so inline
/// slash-command suggestions can track `/prefix` without touching the VT
/// emulator. Escape sequences invalidate the line (cursor movement, arrows,
/// bracketed paste), as do Enter and control keys.
fn advance_terminal_line_draft(draft: &mut String, input: &str) {
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => {
                match chars.next() {
                    Some('[') => {
                        for c in chars.by_ref() {
                            if ('@'..='~').contains(&c) {
                                break;
                            }
                        }
                    }
                    Some('O') => {
                        chars.next();
                    }
                    _ => {}
                }
                draft.clear();
            }
            '\r' | '\n' | '\x03' | '\x15' => draft.clear(),
            '\x7f' | '\x08' => {
                draft.pop();
            }
            c if c.is_control() => {}
            c => {
                if draft.chars().count() < 256 {
                    draft.push(c);
                }
            }
        }
    }
}

/// Apply pending Ctrl/Alt latches to raw terminal input bytes.
///
/// ASCII control characters map the way a terminal expects (`Ctrl+C` → 0x03,
/// `Ctrl+?` → 0x7f); Alt prefixes the sequence with ESC. Non-ASCII input is
/// forwarded unchanged (still with Alt's ESC prefix when latched).
pub fn apply_terminal_latches(data: &[u8], ctrl: bool, alt: bool) -> Vec<u8> {
    if !ctrl && !alt {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len() + 1);
    let mut rest = data;
    let mut ctrl_byte = None;
    if ctrl
        && let Some((&first, tail)) = rest.split_first()
    {
        let control = if first.is_ascii_lowercase() || (b'@'..=b'_').contains(&first) {
            Some(first.to_ascii_uppercase() & 0x1f)
        } else if first == b'?' {
            Some(0x7f)
        } else {
            None
        };
        if let Some(byte) = control {
            ctrl_byte = Some(byte);
            rest = tail;
        }
    }
    if alt {
        out.push(0x1b);
    }
    if let Some(byte) = ctrl_byte {
        out.push(byte);
    }
    out.extend_from_slice(rest);
    out
}

fn terminal_session_key(host_id: &str, address: &str) -> String {
    format!("{host_id}\0{address}")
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

#[derive(Clone)]
struct ActiveChatPrefetch {
    agent_id: String,
    transcript_path: String,
    transcript_cursor: Option<TranscriptCursor>,
    transcript_started_ms: Option<u64>,
}

enum ConnectResult {
    Connected {
        latency_ms: u32,
        fingerprint: String,
        connection_id: u64,
        sessions: Vec<AgentSession>,
        sync_error: Option<String>,
        prefetched_chat: Option<LiveRefreshResult>,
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
    host_epoch: u64,
    cwd: String,
    app_hint: Option<String>,
    pid_hint: Option<u32>,
    start_ts_ms: Option<u64>,
    activity_ts_ms: Option<u64>,
    transcript_path: Option<String>,
    transcript_cursor: Option<TranscriptCursor>,
    transcript_started_ms: Option<u64>,
    /// Transcript paths already owned by other live sessions on the same host.
    claimed_paths: HashSet<String>,
    allow_match: bool,
    /// When `transcript_path` is already known and terminal activity advanced,
    /// run `transcript_tail` first and only fall back to `transcript_match` if
    /// the tail returned no new items (e.g. after `/new` rotated files).
    recheck_match_if_empty: bool,
}

#[derive(Debug, Clone)]
enum TranscriptFailure {
    Transport(String),
    Unavailable(String),
    NoMatch,
    ReadFailed(String),
}

struct LiveRefreshResult {
    agent_id: String,
    host_id: String,
    host_epoch: u64,
    transcript_path: Option<String>,
    transcript_started_ms: Option<u64>,
    tail: Option<TranscriptTailResult>,
    transcript_failure: Option<TranscriptFailure>,
    terminal_text: Option<String>,
    terminal_err: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostFailureKind {
    /// The SSH transport itself is closed or stopped answering pings.
    Transport,
    /// SSH is alive; only an hc/agent/event/terminal channel failed.
    Channel,
}

/// Classify a host RPC/channel error from a background thread. When the error
/// is channel-level or a timeout, a direct SSH keepalive ping distinguishes a
/// dead/half-open socket from a healthy SSH session with a stuck hc channel.
fn classify_host_failure(core: &MobileCore, host_id: &str, err: &str) -> HostFailureKind {
    if is_ssh_transport_lost_error(err) || !core.is_host_connected(host_id) {
        return HostFailureKind::Transport;
    }
    if core
        .ping_host_transport(host_id, Duration::from_secs(3))
        .is_err()
    {
        return HostFailureKind::Transport;
    }
    HostFailureKind::Channel
}

/// Normalize an `app`/program hint the same way `yard-backend` does so the
/// mobile picker and the remote matcher agree on agent families.
pub(crate) fn normalize_agent_hint(hint: Option<&str>) -> String {
    let lower = hint.unwrap_or("").trim().to_ascii_lowercase();
    if lower.contains("codex") {
        "codex".to_owned()
    } else if lower.contains("claude") {
        "claude".to_owned()
    } else if lower.contains("opencode") {
        "opencode".to_owned()
    } else if lower.contains("antigravity") || lower == "agy" || lower.contains("agy ") {
        "antigravity".to_owned()
    } else if lower == "pi"
        || lower == "pi.exe"
        || lower.starts_with("pi ")
        || lower.contains("pi-coding")
    {
        "pi".to_owned()
    } else {
        lower
    }
}

fn is_stale_transcript_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("transcript metadata")
        || lower.contains("not a file")
        || lower.contains("no such file")
        || lower.contains("cannot find")
        || lower.contains("does not exist")
}

/// Backend/transport failures while fetching a transcript (dead `yard-agent`
/// pipe, attach cooldown, SSH channel timeout, ...) are transient and must not
/// be counted as file read failures that surface the retry error strip.
/// Genuine transcript file/DB errors are returned by `yard-agent` itself.
fn is_transient_transcript_error(err: &str) -> bool {
    let trimmed = err.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    // Errors produced by `yard-agent` itself while reading the transcript file
    // or OpenCode DB are real read failures even if the path happens to
    // contain words like "yard-agent" or "connection closed".
    if lower.starts_with("transcript ") || lower.starts_with("opencode ") {
        return false;
    }
    if lower.contains("protocol mismatch") {
        return false;
    }
    if is_connection_lost_error(err) || is_timeout_error(err) {
        return true;
    }
    lower.starts_with("yard-agent")
        || lower.starts_with("bad yard-agent")
        || lower.contains("failed to start yard-agent")
        || lower.contains("ssh session channel")
        || lower.contains("failed to exec remote command")
        || lower.contains("opening ssh channel")
        || lower.contains("agent io lock poisoned")
        || lower.contains("backend attach lock")
        || lower.contains("unexpected response to transcript")
}

fn transcript_candidate_is_definitive(candidate: &TranscriptCandidate) -> bool {
    let reason = candidate.reason.to_ascii_lowercase();
    // An open `.jsonl` file descriptor on the process (or an explicit
    // `opencode -s` session id) identifies the transcript even for a resumed
    // session whose file predates this terminal.
    reason.contains("open .jsonl fd") || reason.contains("opencode cmdline -s")
}

fn transcript_candidate_is_strong(candidate: &TranscriptCandidate) -> bool {
    use yard_core::TranscriptSource;
    let reason = candidate.reason.to_ascii_lowercase();
    reason.contains("session cwd matches")
        || transcript_candidate_is_definitive(candidate)
        || matches!(
            candidate.source,
            TranscriptSource::Antigravity | TranscriptSource::Unknown
        )
}

/// Parse a UTC transcript start timestamp embedded in common agent transcript
/// filenames (e.g. Pi: `2026-12-09T14-31-27-661Z_...jsonl`). Filenames without
/// an explicit `Z` suffix (such as Codex local-time rollouts) are skipped so
/// non-UTC timezones never shift an older file hours into the future.
fn parse_transcript_path_start_ms(path: &str) -> Option<u64> {
    let base = path.rsplit(['/', '\\']).next()?;
    let bytes = base.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    for start in 0..=bytes.len() - 20 {
        let Some(slice) = base.get(start..start + 19) else {
            continue;
        };
        let b = slice.as_bytes();
        if b[4] != b'-'
            || b[7] != b'-'
            || !matches!(b[10], b'T' | b't')
            || !matches!(b[13], b'-' | b':')
            || !matches!(b[16], b'-' | b':')
        {
            continue;
        }
        let num = |range: std::ops::Range<usize>| -> Option<u32> {
            let text = slice.get(range)?;
            if !text.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            text.parse::<u32>().ok()
        };
        let Some(year) = num(0..4) else { continue };
        let Some(month) = num(5..7) else { continue };
        let Some(day) = num(8..10) else { continue };
        let Some(hour) = num(11..13) else { continue };
        let Some(minute) = num(14..16) else { continue };
        let Some(second) = num(17..19) else { continue };
        let mut millis = 0u32;
        let mut rest = start + 19;
        if bytes
            .get(rest)
            .is_some_and(|&c| c == b'.' || c == b'-' || c == b'_')
        {
            let frac = base.get(rest + 1..rest + 4)?;
            if frac.bytes().all(|c| c.is_ascii_digit()) {
                millis = frac.parse::<u32>().ok()?;
                rest += 4;
            }
        }
        // Require an explicit UTC `Z`/`z` suffix so local-time filenames are
        // never treated as UTC.
        if !bytes.get(rest).is_some_and(|&c| matches!(c, b'Z' | b'z')) {
            continue;
        }
        if bytes
            .get(rest + 1)
            .is_some_and(|&c| c.is_ascii_alphanumeric())
        {
            continue;
        }
        let date = chrono::NaiveDate::from_ymd_opt(year as i32, month, day)?;
        let dt = date.and_hms_milli_opt(hour, minute, second, millis)?;
        return Some(dt.and_utc().timestamp_millis().max(0) as u64);
    }
    None
}

fn transcript_candidate_start_ms(candidate: &TranscriptCandidate) -> Option<u64> {
    candidate
        .session_start_ms
        .or_else(|| parse_transcript_path_start_ms(&candidate.path))
}

fn transcript_candidate_distance(
    candidate: &TranscriptCandidate,
    start_ts_ms: Option<u64>,
) -> Option<u64> {
    let start = start_ts_ms.filter(|&s| s > 0)?;
    let candidate_start = transcript_candidate_start_ms(candidate)?;
    Some(candidate_start.abs_diff(start))
}

/// How far a candidate's file mtime is from the terminal's last observed
/// activity. The active transcript of a live terminal is the file being
/// written around that time; a stale same-cwd session file is days off.
fn transcript_candidate_activity_distance(
    candidate: &TranscriptCandidate,
    activity_ts_ms: Option<u64>,
) -> Option<u64> {
    let activity = activity_ts_ms.filter(|&s| s > 0)?;
    let mtime = candidate.mtime_ms?;
    Some(mtime.abs_diff(activity))
}

/// Small backward tolerance between `hc` terminal `created_ms` and the
/// transcript's first record / file timestamp on the same host (covers 1s
/// filesystem mtime granularity without letting a new session borrow a prior
/// conversation from minutes earlier).
const TRANSCRIPT_PRE_START_TOLERANCE_MS: u64 = 5_000;
/// A candidate whose file has not been written for this long before the
/// terminal's last activity cannot be the transcript currently driving it.
const TRANSCRIPT_ACTIVITY_STALE_MS: u64 = 15 * 60_000;
/// Within this window of the terminal's last activity a candidate counts as
/// freshly written (used to allow switching from an old `/new`-replaced file).
const TRANSCRIPT_ACTIVITY_MATCH_MS: u64 = 5 * 60_000;
/// A candidate whose start is within this distance of the terminal creation
/// time is trusted as the initial transcript binding.
const TRANSCRIPT_START_TRUST_MS: u64 = 10 * 60_000;

fn transcript_candidate_activity_bucket(
    candidate: &TranscriptCandidate,
    activity_ts_ms: Option<u64>,
) -> u8 {
    match transcript_candidate_activity_distance(candidate, activity_ts_ms) {
        Some(ms) if ms <= TRANSCRIPT_ACTIVITY_MATCH_MS => 0,
        Some(ms) if ms <= 60 * 60_000 => 1,
        Some(_) => 2,
        None => 3,
    }
}

fn pick_transcript_candidate<'a>(
    candidates: &'a [TranscriptCandidate],
    app_hint: Option<&str>,
    start_ts_ms: Option<u64>,
    activity_ts_ms: Option<u64>,
    claimed_paths: &HashSet<String>,
) -> Option<&'a TranscriptCandidate> {
    use yard_core::TranscriptSource;

    let hint = normalize_agent_hint(app_hint);
    let cwd_scoped = matches!(
        hint.as_str(),
        "claude" | "codex" | "pi" | "opencode"
    );
    let too_old_for_session = |candidate: &TranscriptCandidate| -> bool {
        if transcript_candidate_is_definitive(candidate) {
            return false;
        }
        // Prefer the transcript's own first-record timestamp (or a UTC
        // filename timestamp when an older yard-agent omits it): an older
        // active session keeps rewriting its file, so a recent mtime alone
        // would let a brand-new session in the same cwd borrow its chat.
        // Apply to every non-definitive source (including Antigravity and
        // sessions whose `app_hint` has not settled yet) so a newly created
        // session never inherits an earlier conversation.
        let reference_ms = transcript_candidate_start_ms(candidate).or(candidate.mtime_ms);
        match (start_ts_ms, reference_ms) {
            (Some(start), Some(ts)) if start > 0 => {
                ts.saturating_add(TRANSCRIPT_PRE_START_TOLERANCE_MS) < start
            }
            _ => false,
        }
    };
    let stale_for_activity = |candidate: &TranscriptCandidate| -> bool {
        if transcript_candidate_is_definitive(candidate) {
            return false;
        }
        match (
            activity_ts_ms.filter(|&a| a > 0),
            candidate.mtime_ms,
        ) {
            (Some(activity), Some(mtime)) => {
                mtime.saturating_add(TRANSCRIPT_ACTIVITY_STALE_MS) < activity
            }
            _ => false,
        }
    };
    let mut best_definitive: Option<&TranscriptCandidate> = None;
    let mut best_strong: Option<&TranscriptCandidate> = None;
    let mut best_any: Option<&TranscriptCandidate> = None;
    for candidate in candidates {
        let path = candidate.path.trim();
        if path.is_empty() || claimed_paths.contains(path) {
            continue;
        }
        if transcript_candidate_is_definitive(candidate) {
            if best_definitive.is_none_or(|current| candidate.score > current.score) {
                best_definitive = Some(candidate);
            }
            continue;
        }
        if too_old_for_session(candidate) || stale_for_activity(candidate) {
            continue;
        }
        let candidate_cwd_scoped = matches!(
            candidate.source,
            TranscriptSource::Claude
                | TranscriptSource::Codex
                | TranscriptSource::Pi
                | TranscriptSource::OpenCode
        );
        if !candidate_cwd_scoped && best_any.is_none_or(|current| candidate.score > current.score)
        {
            best_any = Some(candidate);
        }
        if !transcript_candidate_is_strong(candidate) {
            continue;
        }
        let better = match best_strong {
            None => true,
            Some(current) => {
                let (new_bucket, cur_bucket) = (
                    transcript_candidate_activity_bucket(candidate, activity_ts_ms),
                    transcript_candidate_activity_bucket(current, activity_ts_ms),
                );
                if new_bucket != cur_bucket {
                    new_bucket < cur_bucket
                } else if new_bucket <= 1 {
                    // Fresh file: closest to the terminal's last activity wins,
                    // then the closest session start.
                    match (
                        transcript_candidate_activity_distance(candidate, activity_ts_ms),
                        transcript_candidate_activity_distance(current, activity_ts_ms),
                    ) {
                        (Some(a), Some(b)) if a != b => a < b,
                        _ => match (
                            transcript_candidate_distance(candidate, start_ts_ms),
                            transcript_candidate_distance(current, start_ts_ms),
                        ) {
                            (Some(a), Some(b)) => {
                                a < b || (a == b && candidate.score > current.score)
                            }
                            (Some(_), None) => true,
                            (None, Some(_)) => false,
                            (None, None) => candidate.score > current.score,
                        },
                    }
                } else {
                    // Stale/no activity metadata: fall back to start proximity.
                    match (
                        transcript_candidate_distance(candidate, start_ts_ms),
                        transcript_candidate_distance(current, start_ts_ms),
                    ) {
                        (Some(a), Some(b)) => a < b || (a == b && candidate.score > current.score),
                        (Some(_), None) => true,
                        (None, Some(_)) => false,
                        (None, None) => {
                            candidate.score > current.score
                                || (candidate.score == current.score
                                    && candidate.mtime_ms.unwrap_or(0)
                                        > current.mtime_ms.unwrap_or(0))
                        }
                    }
                }
            }
        };
        if better {
            best_strong = Some(candidate);
        }
    }
    // Never attach another directory's cwd-scoped conversation, a transcript
    // already claimed by another session, or any conversation created before
    // this terminal existed: a new session shows the waiting hint until its
    // own transcript file exists.
    if best_definitive.is_some() {
        best_definitive
    } else if best_strong.is_some() {
        best_strong
    } else if cwd_scoped {
        None
    } else {
        best_any
    }
}

/// Merge a transcript tail into a session's chat list. Returns
/// `(session_changed, chat_changed)`.
///
/// - On `truncated_reset`: preserves un-echoed local optimistic `u-*` user
///   bubbles and `err-*` system notes (reconciling any `u-*` already echoed in
///   `converted` by promoting its ID to the transcript ID).
/// - On incremental tool result updates: preserves richer call-side metadata
///   (`name`, `summary`, `diff_stats`, `file_id`, `diff`, `output`) whenever a
///   stateless/reconnected server emitted fallback fields.
/// - On optimistic `u-*` echo: promotes `u-*` to the real transcript ID so a
///   later identical message (e.g. `"ok"` / `"继续"`) is never silently dropped.
fn merge_transcript_items(
    chat: &mut Vec<ChatItem>,
    converted: Vec<ChatItem>,
    truncated_reset: bool,
) -> (bool, bool) {
    if truncated_reset {
        // Keep local optimistic `u-*` and `err-*` items that are not yet
        // echoed in the reset snapshot so sending right around a >2MB reconnect
        // never wipes the user's bubble.
        let mut local_tail: Vec<ChatItem> = chat
            .iter()
            .filter(|item| {
                let id = item.id();
                id.starts_with("u-") || id.starts_with("err-")
            })
            .cloned()
            .collect();
        let mut next = converted;
        // Reconcile any local `u-*` already echoed by `next` (removing matched
        // local copies so they don't duplicate).
        for item in &next {
            if let ChatItem::User { text, .. } = item
                && let Some(pos) = local_tail.iter().position(|local| {
                    local.id().starts_with("u-")
                        && matches!(local, ChatItem::User { text: t, .. } if t == text)
                })
            {
                local_tail.remove(pos);
            }
        }
        next.extend(local_tail);
        if *chat == next {
            return (false, false);
        }
        *chat = next;
        return (true, true);
    }
    let mut changed = false;
    let mut chat_changed = false;
    for mut item in converted {
        let id = item.id().to_owned();
        if let Some(pos) = chat.iter().position(|existing| existing.id() == id) {
            // An incremental tool result from a stateless/reconnected backend
            // arrives without the original call's arguments (`name: "Tool"`,
            // fallback summary, or missing `diff_stats`/`file_id`/`diff`).
            // Preserve the richer call-side metadata already captured.
            if let ChatItem::Tool {
                name,
                summary,
                output,
                diff_stats,
                file_id,
                diff,
                ..
            } = &mut item
                && let Some(ChatItem::Tool {
                    name: old_name,
                    summary: old_summary,
                    output: old_output,
                    diff_stats: old_diff_stats,
                    file_id: old_file_id,
                    diff: old_diff,
                    ..
                }) = chat.get(pos)
            {
                let incoming_generic_tool = name == "Tool" && old_name != "Tool";
                if incoming_generic_tool {
                    *name = old_name.clone();
                }
                if (incoming_generic_tool || summary == name)
                    && !old_summary.trim().is_empty()
                    && old_summary != old_name
                {
                    *summary = old_summary.clone();
                }
                if diff_stats.is_none() && old_diff_stats.is_some() {
                    *diff_stats = *old_diff_stats;
                }
                if file_id.is_none() && old_file_id.is_some() {
                    *file_id = old_file_id.clone();
                }
                if diff.is_none() && old_diff.is_some() {
                    *diff = old_diff.clone();
                }
                if output.is_none() && old_output.is_some() {
                    *output = old_output.clone();
                }
            }
            if chat[pos] != item {
                chat[pos] = item;
                changed = true;
                chat_changed = true;
            }
            continue;
        }
        // A message sent from this device is shown optimistically with a
        // local `u-*` id before the transcript tail echoes it. Promote its id
        // to the real transcript id on echo so sending identical text again in
        // a later turn is never swallowed as a duplicate of turn 1.
        if let ChatItem::User { text, .. } = &item {
            let optimistic = chat.iter().position(|existing| {
                existing.id().starts_with("u-")
                    && matches!(existing, ChatItem::User { text: t, .. } if t == text)
            });
            if let Some(pos) = optimistic {
                if chat[pos] != item {
                    chat[pos] = item;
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

/// Keep the in-memory chat bounded so very long sessions do not make every
/// merge/render O(total history).
fn trim_live_chat(chat: &mut Vec<ChatItem>) -> bool {
    if chat.len() <= MAX_LIVE_CHAT_ITEMS {
        return false;
    }
    let keep_from = chat.len() - MAX_LIVE_CHAT_ITEMS;
    chat.drain(..keep_from);
    true
}

/// Whether a tail cursor should replace the stored one. A stale poll response
/// from a slower RPC must not move the cursor backwards while the streaming
/// watch has already advanced past it — even when the slow RPC carried
/// `truncated_reset = true` for the exact same unchanged file.
fn cursor_accepts(
    old: Option<&TranscriptCursor>,
    new: &TranscriptCursor,
    reset: bool,
) -> bool {
    let Some(old) = old else {
        return true;
    };
    if old.path != new.path {
        return true;
    }
    if reset {
        let same_unchanged_file = old.first_line_hash.is_some()
            && old.first_line_hash == new.first_line_hash
            && old.inode_or_id == new.inode_or_id;
        return !same_unchanged_file || new.offset >= old.offset;
    }
    new.offset > old.offset || (new.offset == old.offset && new.next_seq >= old.next_seq)
}

/// Whether `new` usage is at least as recent as `old` (by transcript timestamp).
fn usage_not_older(
    old: Option<&yard_core::ContextUsage>,
    new: &yard_core::ContextUsage,
) -> bool {
    match (old.and_then(|usage| usage.ts_ms), new.ts_ms) {
        (Some(old_ts), Some(new_ts)) => new_ts >= old_ts,
        _ => true,
    }
}

/// Merge a lazily loaded cache blob's older chat with items already in memory
/// (for example newer live transcript tail or an optimistic local message).
/// Cached items keep their original order; newer in-memory versions win when
/// ids collide; genuinely new in-memory items are appended.
fn merge_cached_chat(cached: Vec<ChatItem>, current: &[ChatItem]) -> Vec<ChatItem> {
    let mut current_by_id: HashMap<&str, &ChatItem> = current
        .iter()
        .map(|item| (item.id(), item))
        .collect();
    let mut seen: HashSet<String> = HashSet::with_capacity(cached.len() + current.len());
    let mut out = Vec::with_capacity(cached.len() + current.len());
    for item in cached {
        let id = item.id().to_owned();
        if let Some(fresh) = current_by_id.remove(id.as_str()) {
            out.push(fresh.clone());
        } else {
            out.push(item);
        }
        seen.insert(id);
    }
    for item in current {
        if !seen.contains(item.id()) {
            out.push(item.clone());
        }
    }
    out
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

fn connect_worker(
    core: Arc<MobileCore>,
    host_id: &str,
    machine_name: &str,
    host_epoch: u64,
    force_fresh: bool,
    active_prefetch: Option<ActiveChatPrefetch>,
) -> ConnectResult {
    let Some(cfg) = core.hosts().get(host_id) else {
        return ConnectResult::Failed(format!("主机 `{host_id}` 配置不存在"));
    };
    if force_fresh {
        let _ = core.disconnect_host(Some(host_id));
    } else if core.is_host_connected(host_id) {
        // Reuse the live SSH session whenever it still answers; if only the
        // hc channel is stuck/closed, rebuild that channel on the same SSH
        // connection instead of dropping every stream and reconnecting SSH.
        let alive = core.has_open_hc_client(host_id)
            && core
                .hc_call(
                    Some(host_id),
                    "server.status",
                    serde_json::json!({}),
                    Some(Duration::from_secs(4)),
                )
                .is_ok();
        if !alive {
            let ssh_alive = core.is_host_connected(host_id)
                && core
                    .ping_host_transport(host_id, Duration::from_secs(3))
                    .is_ok();
            if ssh_alive {
                core.reset_hc_client(host_id);
            } else {
                let _ = core.disconnect_host(Some(host_id));
            }
        }
    }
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

    if let Some(mut stored) = core.hosts().get(host_id) {
        if !info.fingerprint.is_empty() {
            stored.fingerprint = info.fingerprint.clone();
        }
        stored.last_seen = "刚刚".to_owned();
        let _ = core.hosts().update(stored);
    }

    // Critical path is SSH auth -> hc terminal.list, run in parallel with an
    // opportunistic `transcript_tail` prefetch for the currently visible chat
    // session (uses a separate `yard-agent` channel) so fresh replies land on
    // the exact frame reconnection finishes.
    let (sync_res, prefetched_chat) = std::thread::scope(|scope| {
        let prefetch_handle = active_prefetch.map(|prefetch| {
            let core_tail = Arc::clone(&core);
            scope.spawn(move || {
                match core_tail.transcript_tail(
                    Some(host_id),
                    &prefetch.transcript_path,
                    prefetch.transcript_cursor.as_ref(),
                    Some(200),
                ) {
                    Ok(tail) => Some(LiveRefreshResult {
                        agent_id: prefetch.agent_id,
                        host_id: host_id.to_owned(),
                        host_epoch,
                        transcript_path: Some(prefetch.transcript_path),
                        transcript_started_ms: prefetch.transcript_started_ms,
                        tail: Some(tail),
                        transcript_failure: None,
                        terminal_text: None,
                        terminal_err: None,
                    }),
                    Err(_) => None,
                }
            })
        });
        let sync_res = sync_sessions_blocking(&core, host_id, machine_name);
        let prefetched = prefetch_handle.and_then(|h| h.join().ok().flatten());
        (sync_res, prefetched)
    });

    match sync_res {
        Ok(sessions) => ConnectResult::Connected {
            latency_ms,
            fingerprint: info.fingerprint,
            connection_id: info.connection_id,
            sessions,
            sync_error: None,
            prefetched_chat,
        },
        Err(err) => ConnectResult::Connected {
            latency_ms,
            fingerprint: info.fingerprint,
            connection_id: info.connection_id,
            sessions: Vec::new(),
            sync_error: Some(err),
            prefetched_chat: None,
        },
    }
}

fn live_refresh_worker(core: Arc<MobileCore>, request: LiveRefreshRequest) -> LiveRefreshResult {
    let mut result = LiveRefreshResult {
        agent_id: request.agent_id.clone(),
        host_id: request.host_id.clone(),
        host_epoch: request.host_epoch,
        transcript_path: None,
        transcript_started_ms: None,
        tail: None,
        transcript_failure: None,
        terminal_text: None,
        terminal_err: None,
    };

    let try_tail = |path: &str, cursor: Option<&TranscriptCursor>| {
        core.transcript_tail(Some(&request.host_id), path, cursor, Some(200))
    };
    let hint_norm = normalize_agent_hint(request.app_hint.as_deref());
    let is_shell = matches!(
        hint_norm.as_str(),
        "bash" | "sh" | "zsh" | "fish" | "pwsh" | "pwsh.exe" | "powershell" | "cmd" | "cmd.exe"
    );

    let existing_path = request
        .transcript_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned);
    // On first open (or for legacy cache entries without a verified session
    // start) re-run matching so a cached path can never keep another
    // session's conversation bound to this one.
    let need_match = existing_path.is_none() || request.allow_match;
    let mut chosen_path: Option<String> = existing_path.clone();
    let mut chosen_started_ms = request.transcript_started_ms;
    if need_match && is_shell {
        if existing_path.is_none() {
            result.transcript_failure = Some(TranscriptFailure::NoMatch);
        }
    } else if need_match {
        match core.transcript_match(
            Some(&request.host_id),
            &request.cwd,
            request.app_hint.as_deref(),
            request.pid_hint,
            request.start_ts_ms,
        ) {
            Ok(candidates) => {
                if let Some(candidate) = pick_transcript_candidate(
                    &candidates,
                    request.app_hint.as_deref(),
                    request.start_ts_ms,
                    request.activity_ts_ms,
                    &request.claimed_paths,
                ) {
                    let cand_path = candidate.path.trim().to_owned();
                    let same_as_existing = existing_path
                        .as_deref()
                        .is_some_and(|old| old == cand_path.as_str());
                    // Allow switching away from an old transcript file (for
                    // example after `/new` inside the same terminal) when the
                    // new candidate matches the terminal's latest activity or
                    // its start timestamp is close to terminal creation.
                    let trustworthy_switch = transcript_candidate_is_definitive(candidate)
                        || transcript_candidate_distance(candidate, request.start_ts_ms)
                            .is_some_and(|distance| distance <= TRANSCRIPT_START_TRUST_MS)
                        || transcript_candidate_activity_distance(
                            candidate,
                            request.activity_ts_ms,
                        )
                        .is_some_and(|distance| distance <= TRANSCRIPT_ACTIVITY_MATCH_MS);
                    if existing_path.is_none() || same_as_existing || trustworthy_switch {
                        chosen_path = Some(cand_path);
                        chosen_started_ms = candidate
                            .session_start_ms
                            .or_else(|| transcript_candidate_start_ms(candidate));
                    }
                } else if existing_path.is_none() {
                    result.transcript_failure = Some(TranscriptFailure::NoMatch);
                }
            }
            Err(err) => {
                if existing_path.is_none() {
                    result.transcript_failure = Some(if is_transient_transcript_error(&err) {
                        TranscriptFailure::Transport(err)
                    } else {
                        TranscriptFailure::Unavailable(err)
                    });
                }
            }
        }
    }
    if let Some(path) = chosen_path {
        let cursor = if existing_path.as_deref() == Some(path.as_str()) {
            request.transcript_cursor.as_ref()
        } else {
            None
        };
        match try_tail(&path, cursor) {
            Ok(tail) => {
                // Tail-first fast path: if we skipped pre-matching on a known
                // path and the tail returned nothing even though terminal
                // activity advanced, check once whether the agent switched to a
                // newer transcript file (for example after `/new`).
                let mut switched = false;
                if existing_path.as_deref() == Some(path.as_str())
                    && !need_match
                    && !is_shell
                    && request.recheck_match_if_empty
                    && tail.items.is_empty()
                    && !tail.truncated_reset
                    && let Ok(candidates) = core.transcript_match(
                        Some(&request.host_id),
                        &request.cwd,
                        request.app_hint.as_deref(),
                        request.pid_hint,
                        request.start_ts_ms,
                    )
                    && let Some(candidate) = pick_transcript_candidate(
                        &candidates,
                        request.app_hint.as_deref(),
                        request.start_ts_ms,
                        request.activity_ts_ms,
                        &request.claimed_paths,
                    )
                {
                    let cand_path = candidate.path.trim().to_owned();
                    let trustworthy_switch = transcript_candidate_is_definitive(candidate)
                        || transcript_candidate_distance(candidate, request.start_ts_ms)
                            .is_some_and(|distance| distance <= TRANSCRIPT_START_TRUST_MS)
                        || transcript_candidate_activity_distance(
                            candidate,
                            request.activity_ts_ms,
                        )
                        .is_some_and(|distance| distance <= TRANSCRIPT_ACTIVITY_MATCH_MS);
                    if cand_path != path
                        && trustworthy_switch
                        && let Ok(new_tail) = try_tail(&cand_path, None)
                    {
                        result.transcript_path = Some(cand_path);
                        result.transcript_started_ms = candidate
                            .session_start_ms
                            .or_else(|| transcript_candidate_start_ms(candidate));
                        result.tail = Some(new_tail);
                        switched = true;
                    }
                }
                if !switched {
                    result.transcript_path = Some(path);
                    result.transcript_started_ms = chosen_started_ms;
                    result.tail = Some(tail);
                }
            }
            Err(err) => {
                let mut recovered = false;
                // A cached/old binding can point at a rotated or deleted
                // transcript. Re-match once instead of surfacing a permanent
                // read error for the same dead path.
                if existing_path.as_deref() == Some(path.as_str())
                    && !is_transient_transcript_error(&err)
                    && let Ok(candidates) = core.transcript_match(
                        Some(&request.host_id),
                        &request.cwd,
                        request.app_hint.as_deref(),
                        request.pid_hint,
                        request.start_ts_ms,
                    )
                    && let Some(candidate) = pick_transcript_candidate(
                        &candidates,
                        request.app_hint.as_deref(),
                        request.start_ts_ms,
                        request.activity_ts_ms,
                        &request.claimed_paths,
                    )
                {
                    let cand_path = candidate.path.trim().to_owned();
                    if cand_path != path
                        && let Ok(tail) = try_tail(&cand_path, None)
                    {
                        result.transcript_path = Some(cand_path);
                        result.transcript_started_ms = candidate
                            .session_start_ms
                            .or_else(|| transcript_candidate_start_ms(candidate));
                        result.tail = Some(tail);
                        recovered = true;
                    }
                }
                if !recovered {
                    result.transcript_failure = Some(if is_transient_transcript_error(&err) {
                        TranscriptFailure::Transport(err)
                    } else if existing_path.is_none() && is_stale_transcript_error(&err) {
                        // The freshly matched candidate vanished before the
                        // tail read; retry matching instead of flashing an
                        // error on a brand-new session.
                        TranscriptFailure::NoMatch
                    } else {
                        TranscriptFailure::ReadFailed(err)
                    });
                }
            }
        }
    }

    result
}

/// Hides the software keyboard when it is up and an engine exists to ask.
fn dismiss_ime_if_visible() {
    if nsh_core::element::try_os().is_some() && keyboard_height().0 > 0.0 {
        dismiss_keyboard();
    }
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
            handle.data_dir.clone(),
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
            None,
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
        data_dir: Option<PathBuf>,
    ) -> Self {
        let persisted = data_dir
            .as_deref()
            .map(crate::settings::load)
            .unwrap_or_default();
        let theme_pref = signal(persisted.theme_pref);
        let locale_pref_init = persisted.locale_pref;
        let skipped_update_init = persisted.skipped_update_version;
        let last_update_check_init = persisted.last_update_check_ts;
        let motion_mode_init = persisted.motion_mode;
        let agent_anim_init = persisted.agent_anim;
        let compose_send_mode_init = persisted.compose_send_mode;
        let session_display_mode_init = persisted.session_display_mode;
        let render_markdown_init = persisted.render_markdown;
        let claude_hooks_init = persisted.claude_hooks_enabled;
        let interface_style = signal(persisted.interface_style);
        let bg_style_init = persisted.bg_style;
        let glass_blur_init = persisted.glass_blur_px.clamp(8.0, 44.0);
        let glass_opacity_init = persisted.glass_opacity.clamp(25.0, 95.0);
        let is_dark = computed(move || match theme_pref.get() {
            ThemePref::Dark => true,
            ThemePref::Light => false,
            ThemePref::System => dark(),
        });
        let palette = computed(move || get_palette(is_dark.get()));
        let glass_on = computed(move || interface_style.get() == InterfaceStyle::Glass);

        let mut initial_machines = core_io::machines_with_core(core);
        let mut initial_agents: Vec<AgentSession> = Vec::new();
        if let Some(dir) = data_dir.as_deref() {
            if let Some(cached) = cache::load_index(dir) {
                for machine in &mut initial_machines {
                    if let Some(cached_machine) =
                        cached.machines.iter().find(|cached| cached.id == machine.id)
                    {
                        if !cached_machine.hc_version.is_empty() && cached_machine.hc_version != "—"
                        {
                            machine.hc_version = cached_machine.hc_version.clone();
                        }
                        if !cached_machine.agent_version.is_empty()
                            && cached_machine.agent_version != "—"
                        {
                            machine.agent_version = cached_machine.agent_version.clone();
                        }
                        if !cached_machine.fingerprint.is_empty() {
                            machine.fingerprint = cached_machine.fingerprint.clone();
                        }
                        machine.last_seen = cached_machine.last_seen.clone();
                        machine.last_error = cached_machine.last_error.clone();
                    }
                }
                let valid_ids: HashSet<&str> = initial_machines
                    .iter()
                    .filter(|machine| machine.saved)
                    .map(|machine| machine.id.as_str())
                    .collect();
                initial_agents = cached
                    .sessions
                    .into_iter()
                    .filter(|agent| {
                        agent
                            .machine_id
                            .as_deref()
                            .is_some_and(|id| valid_ids.contains(id))
                    })
                    .collect();
            }
            let keep_ids: HashSet<String> = initial_agents
                .iter()
                .map(|agent| agent.id.clone())
                .collect();
            cache::cleanup_orphans(dir, &keep_ids);
        }

        let machines = signal(initial_machines);
        let agents: Signal<Vec<AgentSession>> = signal(initial_agents);
        let active_agent_id = signal(String::new());

        let active_agent = computed(move || {
            let id = active_agent_id.get();
            agents.with(|list| {
                list.iter().find(|a| a.id == id).map(|a| {
                    if a.is_live {
                        a.runtime_clone()
                    } else {
                        a.clone()
                    }
                })
            })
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
            let now_ms = now_epoch_ms();
            let (all, blocked, done, working, archived) = agents.with(|list| {
                let mut all = 0usize;
                let mut blocked = 0usize;
                let mut done = 0usize;
                let mut working = 0usize;
                let mut archived = 0usize;
                for a in list {
                    if is_archived_session(a, now_ms) {
                        archived += 1;
                        continue;
                    }
                    all += 1;
                    match a.status {
                        AgentStatus::Blocked | AgentStatus::Error => blocked += 1,
                        AgentStatus::Done => done += 1,
                        AgentStatus::Working => working += 1,
                        AgentStatus::Idle => {}
                    }
                }
                (all, blocked, done, working, archived)
            });
            let (online_machines, offline_machines) = machines.with(|list| {
                let online = list.iter().filter(|m| m.online).count();
                (online, list.len().saturating_sub(online))
            });
            Counts {
                all,
                blocked,
                done,
                working,
                archived,
                online_machines,
                offline_machines,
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
            active_sync: Rc::new(RefCell::new(ActiveSyncState::default())),
            changed_files,
            active_diff_file_id,
            thought_overrides: signal(HashMap::new()),
            minimal_expanded_groups: signal(HashSet::new()),
            theme_pref,
            interface_style,
            bg_style: signal(bg_style_init),
            glass_blur_px: signal(glass_blur_init),
            glass_opacity: signal(glass_opacity_init),
            motion_mode: signal(motion_mode_init),
            agent_anim: signal(agent_anim_init),
            compose_send_mode: signal(compose_send_mode_init),
            session_display_mode: signal(session_display_mode_init),
            render_markdown: signal(render_markdown_init),
            queued_prompts: signal(HashMap::new()),
            queue_dispatch_at: Rc::new(RefCell::new(HashMap::new())),
            app_active: signal(true),
            claude_hooks_enabled: signal(claude_hooks_init),
            term_font_size: signal(12.0),
            device_pub_key: signal(pubkey),
            device_fingerprint: signal(fingerprint),
            regen_key_confirm_open: signal(false),
            add_host_open: signal(false),
            rename_host_open: signal(false),
            rename_host_id: signal(String::new()),
            rename_host_name: signal(String::new()),
            rename_host_host: signal(String::new()),
            rename_host_port: signal("22".to_owned()),
            rename_host_user: signal("root".to_owned()),
            tab_action_open: signal(false),
            tab_action_agent_id: signal(String::new()),
            tab_action_title: signal(String::new()),
            new_session_open: signal(false),
            new_session_host_id: signal(String::new()),
            new_session_cwd: signal(String::new()),
            new_session_project: signal(None),
            agent_dock_h: signal(88.0),
            settled_keyboard_lift: signal(0.0),
            chat_scroll_to_end_seq: signal(0),
            new_session_dir_picker_open: signal(false),
            detected_agents_by_host: signal(HashMap::new()),
            agents_probing_host: signal(None),
            agents_probe_error_by_host: signal(HashMap::new()),
            templates_by_host: signal(HashMap::new()),
            settings_open: signal(false),
            model_switch_open: signal(false),
            context_sheet_open: signal(false),
            model_list: signal(ModelListState::default()),
            model_catalogs: Rc::new(RefCell::new(HashMap::new())),
            model_window_attempts: Rc::new(RefCell::new(HashMap::new())),
            update_state: signal(UpdateState::Idle),
            update_sheet_open: signal(false),
            machine_action_open: signal(false),
            machine_action_id: signal(String::new()),
            update_pending: Rc::new(RefCell::new(None)),
            update_cancel: Rc::new(RefCell::new(None)),
            update_download_gen: Rc::new(Cell::new(0)),
            skipped_update_version: signal(skipped_update_init),
            last_update_check_ts: signal(last_update_check_init),
            locale_pref: signal(locale_pref_init),
            commit_open: signal(false),
            drawer_open: signal(false),
            detail_drawer_open: signal(false),
            detail_drawer_item: signal(None),
            toast_msg: signal(None),
            ctrl_latched: signal(false),
            alt_latched: signal(false),
            compose_drafts: signal(HashMap::new()),
            terminal_status: signal(TerminalStatus::Idle),
            terminal_feed_seq: signal(0),
            terminal_reset_seq: signal(0),
            terminal_focus_seq: signal(0),
            terminal_clear_input_seq: signal(0),
            terminal_line_draft: signal(String::new()),
            terminal_compose_open: signal(false),
            terminal_compose_drafts: signal(HashMap::new()),
            terminal_session: Rc::new(RefCell::new(None)),
            terminal_target: Rc::new(RefCell::new(None)),
            terminal_attach_gen: Rc::new(Cell::new(0)),
            terminal_feed_gen: Rc::new(Cell::new(0)),
            terminal_size: Rc::new(Cell::new((80, 24))),
            terminal_attach_inflight: Rc::new(Cell::new(false)),
            terminal_failed_key: Rc::new(RefCell::new(None)),
            terminal_retry_at: Rc::new(RefCell::new(None)),
            terminal_retry_attempts: Rc::new(Cell::new(0)),
            terminal_facts_sent: Rc::new(RefCell::new(None)),
            terminal_sync_pending: Rc::new(Cell::new(false)),
            terminal_paste_mode: Rc::new(RefCell::new(BracketedPasteTracker::default())),
            terminal_clear_pending: Rc::new(Cell::new(false)),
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
            live_inflight: Rc::new(RefCell::new(HashMap::new())),
            live_inflight_seq: Rc::new(Cell::new(0)),
            syncing_chat_agents: signal(HashSet::new()),
            syncing_chat_gen: Rc::new(RefCell::new(HashMap::new())),
            live_poll_gen: Rc::new(Cell::new(0)),
            transcript_watch_handle: Rc::new(RefCell::new(None)),
            transcript_watch_gen: Rc::new(Cell::new(0)),
            transcript_watch_opening: Rc::new(RefCell::new(None)),
            transcript_activity_seen: Rc::new(RefCell::new(HashMap::new())),
            transcript_watch_supported: Rc::new(RefCell::new(HashMap::new())),
            transcript_watch_retry_at: Rc::new(RefCell::new(HashMap::new())),
            live_match_retry: Rc::new(RefCell::new(HashMap::new())),
            live_match_attempts: Rc::new(RefCell::new(HashMap::new())),
            transcript_read_failures: Rc::new(RefCell::new(HashMap::new())),
            model_list_gen: Rc::new(Cell::new(0)),
            chat_anim_agent: Rc::new(RefCell::new(String::new())),
            chat_anim_seen: Rc::new(RefCell::new(HashSet::new())),
            app_owner: Owner::current(),
            data_dir,
            auto_paused: Rc::new(RefCell::new(HashSet::new())),
            connect_attempts: Rc::new(RefCell::new(HashMap::new())),
            retry_at: Rc::new(RefCell::new(HashMap::new())),
            sync_inflight: Rc::new(RefCell::new(HashSet::new())),
            last_sync: Rc::new(RefCell::new(HashMap::new())),
            sync_fail_attempts: Rc::new(RefCell::new(HashMap::new())),
            dirty_sessions: Rc::new(RefCell::new(HashSet::new())),
            cache_index_dirty: Rc::new(Cell::new(false)),
            hydrating_sessions: Rc::new(RefCell::new(HashSet::new())),
            cache_last_save: Rc::new(RefCell::new(Instant::now())),
            host_epochs: Rc::new(RefCell::new(HashMap::new())),
            app_lifecycle: Rc::new(Cell::new(Lifecycle::Active)),
            network_online: Rc::new(Cell::new(true)),
            network_kind: Rc::new(Cell::new(NetworkKind::Unknown)),
            last_wake_count: Rc::new(Cell::new(0)),
            events_attach_inflight: Rc::new(RefCell::new(HashSet::new())),
            event_retry_at: Rc::new(RefCell::new(HashMap::new())),
            event_attach_attempts: Rc::new(RefCell::new(HashMap::new())),
            event_versions: Rc::new(RefCell::new(HashMap::new())),
            event_loss_handled: Rc::new(RefCell::new(HashMap::new())),
            online_since: Rc::new(RefCell::new(HashMap::new())),
            liveness_inflight: Rc::new(RefCell::new(HashSet::new())),
            network_route_gen: Rc::new(Cell::new(0)),
            pending_network_route: Rc::new(Cell::new(None)),
            bootstrap_started: Rc::new(Cell::new(false)),
        }
    }

    pub fn next_seq(&self) -> u64 {
        let n = self.seq.get().wrapping_add(1);
        self.seq.set(n);
        n
    }

    fn host_epoch(&self, host_id: &str) -> u64 {
        self.host_epochs
            .borrow()
            .get(host_id)
            .copied()
            .unwrap_or(0)
    }

    fn bump_host_epoch(&self, host_id: &str) -> u64 {
        let mut epochs = self.host_epochs.borrow_mut();
        let next = epochs.get(host_id).copied().unwrap_or(0).wrapping_add(1);
        epochs.insert(host_id.to_owned(), next);
        next
    }

    fn epoch_is_current(&self, host_id: &str, epoch: u64) -> bool {
        self.host_epoch(host_id) == epoch
    }

    fn agent_always_visible(&self) -> bool {
        self.runtime_available && window().width.0 >= 700.0
    }

    /// Whether the Agent panel is currently visible (phone Agent tab or the
    /// tablet split's always-visible island). Tablet sidebar switches change
    /// `active_tab` away from `Agent` without hiding the panel, so live
    /// transcript refresh must key off this instead of `active_tab` alone.
    fn agent_panel_active(&self) -> bool {
        self.active_tab.get_untracked() == MobileTab::Agent || self.agent_always_visible()
    }

    fn terminal_host_active(&self, host_id: &str) -> bool {
        self.terminal_target
            .borrow()
            .as_ref()
            .is_some_and(|(host, _)| host == host_id)
            || self
                .active_agent
                .get_untracked()
                .and_then(|agent| live_target(&agent))
                .is_some_and(|(host, _)| host == host_id)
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

    pub fn open_archived_page(&self) {
        self.inbox_more_limit.set(SESSION_PAGE_SIZE);
        self.inbox_more_open.set(true);
    }

    pub fn close_archived_page(&self) {
        self.inbox_more_open.set(false);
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

    /// Like [`Self::run_background`], but runs `cleanup` when the blocking task
    /// panics/cancels so in-flight guards cannot stay stuck forever.
    fn run_background_guarded<T, F, C, A>(&self, work: F, cleanup: C, apply: A)
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
        C: FnOnce(&AppState) + 'static,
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
                Err(err) => {
                    cleanup(&st);
                    st.show_toast(format!("后台任务失败：{err}"));
                }
            }
        });
    }

    fn remove_live_sessions_for_host(&self, host_id: &str) {
        self.event_versions.borrow_mut().remove(host_id);
        self.event_loss_handled.borrow_mut().remove(host_id);
        self.note_host_offline(host_id);
        let mut removed: Vec<String> = Vec::new();
        self.agents.update(|list| {
            list.retain(|a| {
                let keep = !(a.is_live && a.machine_id.as_deref() == Some(host_id));
                if !keep {
                    removed.push(a.id.clone());
                }
                keep
            });
        });
        if self.terminal_host_active(host_id) {
            self.exit_agent_terminal_only();
        }
        if removed.is_empty() {
            return;
        }
        let removed_set: HashSet<String> = removed.iter().cloned().collect();
        if removed_set.contains(&self.active_agent_id.get_untracked()) {
            self.stop_live_poll();
            self.stop_transcript_watch();
            self.active_agent_id.set(String::new());
        }
        self.live_inflight
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        self.syncing_chat_agents.update(|set| {
            set.retain(|id| !removed_set.contains(id));
        });
        self.syncing_chat_gen
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        self.dirty_sessions
            .borrow_mut()
            .retain(|id| !removed_set.contains(id));
        self.hydrating_sessions
            .borrow_mut()
            .retain(|id| !removed_set.contains(id));
        self.transcript_read_failures
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        self.live_match_retry
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        self.live_match_attempts
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        self.transcript_activity_seen
            .borrow_mut()
            .retain(|id, _| !removed_set.contains(id));
        if let Some(dir) = self.data_dir.clone() {
            if self.runtime_available {
                self.spawn_app(async move {
                    let _ = blocking(move || cache::remove_session_blobs(&dir, &removed)).await;
                });
            } else {
                cache::remove_session_blobs(&dir, &removed);
            }
        }
    }

    /// Close just the terminal/compose state without touching navigation.
    fn exit_agent_terminal_only(&self) {
        self.close_terminal_session();
        self.terminal_compose_open.set(false);
    }

    fn mark_cache_dirty(&self) {
        self.cache_index_dirty.set(true);
    }

    fn mark_session_dirty(&self, agent_id: &str) {
        self.dirty_sessions
            .borrow_mut()
            .insert(agent_id.to_owned());
    }

    fn apply_hydrated_session(&self, agent_id: &str, blob: Option<cache::SessionBlob>) {
        let Some(mut agent) = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == agent_id).cloned())
        else {
            return;
        };
        if !agent.is_live {
            return;
        }
        // If live sync already replaced this session (truncated_reset / path
        // switch / conflict), ignore the late cache blob so old conversations
        // are never resurrected.
        if agent.cache_hydrated {
            return;
        }
        let mut should_mark_dirty = false;
        let mut needs_live_refetch = false;
        agent.cache_hydrated = true;

        match blob {
            Some(blob) => {
                let path_mismatch = blob.transcript_path.is_some()
                    && agent.transcript_path.is_some()
                    && blob.transcript_path != agent.transcript_path;
                if path_mismatch {
                    // Blob came from a different transcript file than the
                    // session's current binding; discard it and ensure we have
                    // a live fetch if chat is empty.
                    if agent.chat.is_empty() && agent.transcript_cursor.is_some() {
                        agent.transcript_cursor = None;
                        needs_live_refetch = true;
                    }
                } else {
                    if !blob.chat.is_empty() {
                        let had_live_items = !agent.chat.is_empty();
                        let mut merged = merge_cached_chat(blob.chat, &agent.chat);
                        trim_live_chat(&mut merged);
                        if agent.chat != merged {
                            agent.chat = merged;
                            // Only re-persist if live items were merged on top
                            // of the cached blob; pure hydration needs no write.
                            should_mark_dirty = had_live_items;
                        }
                    } else if agent.chat.is_empty() && agent.transcript_cursor.is_some() {
                        agent.transcript_cursor = None;
                        needs_live_refetch = true;
                    }
                    // If the blob recorded a cursor earlier than the index
                    // cursor while we had no newer live items, adopt the blob's
                    // cursor so we never skip unread items between blob & index.
                    if !should_mark_dirty
                        && let Some(blob_cursor) = blob.transcript_cursor
                        && agent.transcript_cursor.as_ref().is_none_or(|cur| {
                            cur.path == blob_cursor.path && blob_cursor.offset < cur.offset
                        })
                    {
                        agent.transcript_cursor = Some(blob_cursor);
                        needs_live_refetch = true;
                    }
                    let placeholder = agent.terminal.is_empty()
                        || (agent.terminal.len() == 1
                            && agent.terminal[0].text.starts_with("已连接远端终端 "));
                    if placeholder && !blob.terminal.is_empty() && agent.terminal != blob.terminal {
                        agent.terminal = blob.terminal;
                    }
                }
            }
            None => {
                // Missing/corrupt blob: never keep an EOF cursor over an empty
                // chat or the user would be stuck with a blank transcript.
                if agent.chat.is_empty() && agent.transcript_cursor.is_some() {
                    agent.transcript_cursor = None;
                    needs_live_refetch = true;
                }
            }
        }
        self.agents.update(|list| {
            if let Some(slot) = list.iter_mut().find(|a| a.id == agent_id) {
                *slot = agent;
            }
        });
        if should_mark_dirty {
            self.mark_session_dirty(agent_id);
        }
        if needs_live_refetch {
            self.mark_cache_dirty();
            self.refresh_live_agent(agent_id, false);
        }
    }

    /// Lazy-load the cached chat/terminal blob for a session whose metadata
    /// came from the lightweight index at startup.
    pub fn hydrate_cached_session(&self, agent_id: &str) {
        let Some((is_live, cache_hydrated)) = self.agents.with_untracked(|list| {
            list.iter()
                .find(|a| a.id == agent_id)
                .map(|a| (a.is_live, a.cache_hydrated))
        }) else {
            return;
        };
        if !is_live || cache_hydrated {
            return;
        }
        let Some(dir) = self.data_dir.clone() else {
            self.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == agent_id {
                        a.cache_hydrated = true;
                    }
                }
            });
            return;
        };
        if !self
            .hydrating_sessions
            .borrow_mut()
            .insert(agent_id.to_owned())
        {
            return;
        }
        let id_owned = agent_id.to_owned();
        if !self.runtime_available {
            let blob = cache::load_session_blob(&dir, &id_owned);
            self.hydrating_sessions.borrow_mut().remove(&id_owned);
            self.apply_hydrated_session(&id_owned, blob);
            return;
        }
        let st = self.clone();
        let id_for_work = id_owned.clone();
        let id_for_apply = id_owned;
        self.spawn_app(async move {
            let loaded = blocking(move || cache::load_session_blob(&dir, &id_for_work)).await;
            st.hydrating_sessions.borrow_mut().remove(&id_for_apply);
            match loaded {
                Ok(blob) => st.apply_hydrated_session(&id_for_apply, blob),
                Err(_) => st.apply_hydrated_session(&id_for_apply, None),
            }
        });
    }

    fn mark_host_sessions_stale(&self, host_id: &str, stale: bool) {
        let any_changed = self.agents.with_untracked(|list| {
            list.iter().any(|agent| {
                agent.is_live
                    && agent.machine_id.as_deref() == Some(host_id)
                    && agent.stale != stale
            })
        });
        if !any_changed {
            return;
        }
        self.agents.update(|list| {
            for agent in list.iter_mut() {
                if agent.is_live && agent.machine_id.as_deref() == Some(host_id) {
                    agent.stale = stale;
                }
            }
        });
    }

    fn reset_reconnect(&self, host_id: &str) {
        self.connect_attempts.borrow_mut().remove(host_id);
        self.retry_at.borrow_mut().remove(host_id);
    }

    fn clear_sync_backoff(&self, host_id: &str) {
        self.sync_fail_attempts.borrow_mut().remove(host_id);
        self.retry_at.borrow_mut().remove(host_id);
    }

    /// Schedule the next channel-level session sync retry with exponential
    /// backoff (prevents a 1 Hz reconnect/reset storm while the host stays up).
    fn schedule_sync_retry(&self, host_id: &str) {
        let attempt = {
            let mut map = self.sync_fail_attempts.borrow_mut();
            let entry = map.entry(host_id.to_owned()).or_insert(0);
            let attempt = *entry;
            *entry = entry.saturating_add(1);
            attempt
        };
        let delay = backoff_delay_jittered(attempt.min(SOFT_RETRY_ATTEMPT_CAP), host_seed(host_id));
        self.retry_at
            .borrow_mut()
            .insert(host_id.to_owned(), Instant::now() + delay);
        self.last_sync.borrow_mut().remove(host_id);
    }

    /// Whether `agent_id` is actively catching up on fresh transcript deltas
    /// right after foreground resume or host reconnection.
    pub fn is_chat_syncing(&self, agent_id: &str) -> bool {
        self.syncing_chat_agents.with(|set| set.contains(agent_id))
    }

    fn mark_chat_syncing(&self, agent_id: &str) {
        let token = {
            let mut gens = self.syncing_chat_gen.borrow_mut();
            let next = gens.get(agent_id).copied().unwrap_or(0).wrapping_add(1);
            gens.insert(agent_id.to_owned(), next);
            next
        };
        let already = self
            .syncing_chat_agents
            .with_untracked(|set| set.contains(agent_id));
        if !already {
            self.syncing_chat_agents.update(|set| {
                set.insert(agent_id.to_owned());
            });
        }
        if self.runtime_available {
            let st = self.clone();
            let id = agent_id.to_owned();
            self.spawn_app(async move {
                timer(Duration::from_secs(6)).await;
                let current = st.syncing_chat_gen.borrow().get(&id).copied();
                if current == Some(token) {
                    st.clear_chat_syncing(&id);
                }
            });
        }
    }

    fn clear_chat_syncing(&self, agent_id: &str) {
        {
            let mut gens = self.syncing_chat_gen.borrow_mut();
            if let Some(entry) = gens.get_mut(agent_id) {
                *entry = entry.wrapping_add(1);
            }
        }
        let present = self
            .syncing_chat_agents
            .with_untracked(|set| set.contains(agent_id));
        if present {
            self.syncing_chat_agents.update(|set| {
                set.remove(agent_id);
            });
        }
    }

    fn clear_host_chat_syncing(&self, host_id: &str) {
        let ids: Vec<String> = self.agents.with_untracked(|list| {
            list.iter()
                .filter(|a| a.machine_id.as_deref() == Some(host_id))
                .map(|a| a.id.clone())
                .collect()
        });
        for id in ids {
            self.clear_chat_syncing(&id);
        }
    }

    fn clear_all_chat_syncing(&self) {
        for entry in self.syncing_chat_gen.borrow_mut().values_mut() {
            *entry = entry.wrapping_add(1);
        }
        let non_empty = self
            .syncing_chat_agents
            .with_untracked(|set| !set.is_empty());
        if non_empty {
            self.syncing_chat_agents.update(|set| set.clear());
        }
    }

    /// Record that a host is online without resetting reconnect backoff yet.
    /// Flapping links must survive long enough to earn a fresh attempt budget.
    fn note_host_online(&self, host_id: &str) {
        self.online_since
            .borrow_mut()
            .entry(host_id.to_owned())
            .or_insert_with(Instant::now);
    }

    fn note_host_offline(&self, host_id: &str) {
        self.online_since.borrow_mut().remove(host_id);
    }

    fn maybe_reset_reconnect_if_stable(&self, host_id: &str) {
        let stable = self
            .online_since
            .borrow()
            .get(host_id)
            .is_some_and(|since| since.elapsed() >= STABLE_ONLINE_WINDOW);
        if stable {
            self.reset_reconnect(host_id);
        }
    }

    fn schedule_reconnect(&self, host_id: &str) {
        // While the phone is known offline, don't consume backoff attempts:
        // the network-online transition reconnects immediately.
        if !self.network_online.get() {
            self.retry_at.borrow_mut().remove(host_id);
            return;
        }
        let attempt = {
            let mut attempts = self.connect_attempts.borrow_mut();
            let entry = attempts.entry(host_id.to_owned()).or_insert(0);
            let attempt = *entry;
            *entry = entry.saturating_add(1);
            attempt
        };
        let delay = backoff_delay_jittered(attempt, host_seed(host_id));
        self.retry_at
            .borrow_mut()
            .insert(host_id.to_owned(), Instant::now() + delay);
    }

    /// Mark a host disconnected (keeping cached sessions browsable) and
    /// schedule an automatic reconnect with exponential backoff.
    fn handle_host_transport_loss(&self, host_id: &str, err: &str, announce: bool) {
        self.note_host_offline(host_id);
        self.clear_host_chat_syncing(host_id);
        if self
            .active_agent
            .get_untracked()
            .and_then(|a| a.machine_id)
            .as_deref()
            == Some(host_id)
        {
            self.stop_transcript_watch();
        }
        // Keep `transcript_watch_supported` cached across transient disconnects
        // so reconnecting doesn't pay an extra `backend.ping()` round-trip on
        // the `yard-agent` lock before opening the streaming watch channel.
        self.clear_host_watch_retry(host_id);
        let terminal_here = self.terminal_host_active(host_id);
        if terminal_here {
            let had_terminal = self.terminal_session.borrow().is_some()
                || self.terminal_target.borrow().is_some();
            self.suspend_terminal_for_reconnect();
            if had_terminal || self.panel_mode.get_untracked() == PanelMode::Terminal {
                self.terminal_status.set(TerminalStatus::Reconnecting);
            }
        }
        self.bump_host_epoch(host_id);
        self.event_versions.borrow_mut().remove(host_id);
        self.event_loss_handled.borrow_mut().remove(host_id);
        self.event_retry_at.borrow_mut().remove(host_id);
        self.event_attach_attempts.borrow_mut().remove(host_id);
        let machine = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id);
        let can_reconnect = machine
            .as_ref()
            .is_some_and(|m| m.saved)
            && !self.auto_paused.borrow().contains(host_id)
            && !machine.as_ref().is_some_and(|m| m.tofu_mismatch.is_some());
        let brief: String = err.chars().take(80).collect();
        let friendly = if can_reconnect {
            format!("连接已断开，正在自动重连…（{brief}）")
        } else {
            format!("连接已断开（{brief}）")
        };
        self.sync_fail_attempts.borrow_mut().remove(host_id);
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == host_id {
                    m.connecting = false;
                    m.online = false;
                    m.latency_ms = None;
                    m.active_agents = 0;
                    // Preserve `tofu_mismatch`: a paused TOFU failure must not
                    // be silently cleared by an unrelated transport error.
                    m.last_error = Some(friendly.clone());
                }
            }
        });
        self.mark_host_sessions_stale(host_id, true);
        if can_reconnect {
            self.schedule_reconnect(host_id);
        } else if terminal_here && self.panel_mode.get_untracked() == PanelMode::Terminal {
            self.terminal_status.set(TerminalStatus::Lost);
        }
        self.mark_cache_dirty();
        if self.core_status.core_available {
            if let Some(core) = core_io::core() {
                let id_owned = host_id.to_owned();
                let instance_id = core.connection_instance_id(host_id);
                if self.runtime_available {
                    self.spawn_app(async move {
                        let _ = blocking(move || {
                            core.invalidate_host_instance(&id_owned, instance_id)
                        })
                        .await;
                    });
                } else {
                    let _ = core.invalidate_host_instance(host_id, instance_id);
                }
            }
        }
        if announce {
            self.show_toast(format!("主机连接已断开：{err}"));
        }
    }

    fn apply_connect_result(
        &self,
        host_id: &str,
        machine_name: &str,
        epoch: u64,
        result: ConnectResult,
        announce: bool,
    ) {
        if !self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host_id)
        {
            // Host was deleted while the worker was connecting: close the
            // exact connection instance it produced so no zombie SSH session
            // stays alive in the pool sending keepalives.
            if let ConnectResult::Connected { connection_id, .. } = &result
                && let Some(core) = core_io::core()
            {
                let host_owned = host_id.to_owned();
                let instance_id = *connection_id;
                if self.runtime_available {
                    self.spawn_app(async move {
                        let _ = blocking(move || {
                            core.invalidate_host_instance(&host_owned, Some(instance_id))
                        })
                        .await;
                    });
                } else {
                    let _ = core.invalidate_host_instance(host_id, Some(instance_id));
                }
            }
            self.remove_live_sessions_for_host(host_id);
            return;
        }
        // Use the latest machine name (the host may have been renamed while
        // the async connect worker was running).
        let machine_name = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id)
            .map(|m| m.name)
            .unwrap_or_else(|| machine_name.to_owned());
        let machine_name = machine_name.as_str();
        if !self.epoch_is_current(host_id, epoch) {
            // A late connect from an older intent must not leave a live SSH
            // session behind; close only that exact instance.
            if let ConnectResult::Connected { connection_id, .. } = &result
                && let Some(core) = core_io::core()
            {
                let host_owned = host_id.to_owned();
                let instance_id = *connection_id;
                if self.runtime_available {
                    self.spawn_app(async move {
                        let _ = blocking(move || {
                            core.invalidate_host_instance(&host_owned, Some(instance_id))
                        })
                        .await;
                    });
                } else {
                    let _ = core.invalidate_host_instance(host_id, Some(instance_id));
                }
            }
            return;
        }
        match result {
            ConnectResult::Connected {
                latency_ms,
                fingerprint,
                connection_id: _,
                sessions,
                sync_error,
                prefetched_chat,
            } => {
                if let Some(err) = sync_error
                    .as_deref()
                    .filter(|err| is_ssh_transport_lost_error(err))
                {
                    let err = err.to_owned();
                    if !fingerprint.is_empty() {
                        self.machines.update(|list| {
                            for m in list.iter_mut() {
                                if m.id == host_id {
                                    m.fingerprint = fingerprint.clone();
                                }
                            }
                        });
                    }
                    self.handle_host_transport_loss(host_id, &err, false);
                    if announce {
                        self.show_toast(format!(
                            "已连接 {machine_name}，但同步会话失败：{err}"
                        ));
                    }
                    return;
                }
                let active_on_host = self
                    .active_agent
                    .get_untracked()
                    .filter(|agent| {
                        agent.is_live
                            && agent
                                .machine_id
                                .as_deref()
                                .is_some_and(|id| id == host_id)
                    })
                    .map(|agent| agent.id);
                let prefetch_covers_active = active_on_host.as_deref().is_some_and(|active_id| {
                    prefetched_chat
                        .as_ref()
                        .is_some_and(|res| res.agent_id == active_id && res.tail.is_some())
                });
                // Mark the active chat as syncing *before* clearing `connecting`
                // and `stale` so the status pill transitions smoothly from
                // "正在重连…" to "正在同步最新消息…" with zero disappear/reappear
                // flicker when a fresh transcript delta is still in flight.
                if sync_error.is_none()
                    && self.agent_panel_active()
                    && !prefetch_covers_active
                    && let Some(active_id) = active_on_host.as_deref()
                {
                    self.mark_chat_syncing(active_id);
                }
                let count = sessions.len() as u32;
                let warning = sync_error.clone();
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
                            if sync_error.is_none() {
                                m.active_agents = count;
                            }
                        }
                    }
                });
                if sync_error.is_none() {
                    self.agents.update(|list| {
                        let existing = std::mem::take(list);
                        *list = core_io::merge_live_sessions(
                            existing,
                            host_id,
                            machine_name,
                            sessions,
                        );
                    });
                    self.mark_host_sessions_stale(host_id, false);
                    self.note_host_online(host_id);
                    self.reconcile_active_terminal_after_merge();
                    self.last_sync
                        .borrow_mut()
                        .insert(host_id.to_owned(), Instant::now());
                    self.sync_fail_attempts.borrow_mut().remove(host_id);
                    self.retry_at.borrow_mut().remove(host_id);
                    self.mark_cache_dirty();
                    self.dispatch_queued_prompts(host_id);
                    self.reconcile_shared_active();
                } else {
                    // A channel-level sync failure is recoverable on the same
                    // SSH session; let the supervisor retry with backoff
                    // instead of declaring the whole host offline. The SSH
                    // session is up, so cached sessions must not stay in the
                    // perpetual "正在重连…" stale state.
                    self.note_host_online(host_id);
                    self.mark_host_sessions_stale(host_id, false);
                    self.schedule_sync_retry(host_id);
                    self.mark_cache_dirty();
                }
                self.event_retry_at.borrow_mut().remove(host_id);
                self.event_attach_attempts.borrow_mut().remove(host_id);
                self.event_loss_handled.borrow_mut().remove(host_id);
                self.clear_host_watch_retry(host_id);
                self.start_host_tool_probe(host_id, epoch);
                self.start_event_stream(host_id, epoch);
                self.reset_terminal_failure();
                if self.panel_mode.get_untracked() == PanelMode::Terminal
                    && self.terminal_surface_active()
                    && self
                        .active_agent
                        .get_untracked()
                        .and_then(|agent| live_target(&agent))
                        .is_some_and(|(host, _)| host == host_id)
                {
                    self.request_terminal_sync();
                }
                if let Some(agent) = self.active_agent.get_untracked()
                    && agent
                        .machine_id
                        .as_deref()
                        .is_some_and(|id| id == host_id)
                {
                    let prefetched_for_active = prefetched_chat
                        .filter(|res| res.agent_id == agent.id && res.tail.is_some());
                    if let Some(prefetched) = prefetched_for_active {
                        let empty_tail = prefetched
                            .tail
                            .as_ref()
                            .is_some_and(|t| t.items.is_empty() && !t.truncated_reset);
                        // Apply prefetched delta on the exact frame reconnect
                        // finishes (also clears `syncing_chat` and opens the
                        // streaming watch channel).
                        self.apply_live_refresh(prefetched);
                        if self.agent_panel_active() {
                            self.start_live_poll(&agent.id);
                        }
                        // If the known file had no new lines even though
                        // terminal activity moved forward, quietly check once
                        // for a `/new` transcript file switch in background.
                        if empty_tail {
                            let prev_seen = self
                                .transcript_activity_seen
                                .borrow()
                                .get(&agent.id)
                                .copied()
                                .unwrap_or(0);
                            if agent.last_activity_ms > prev_seen {
                                self.refresh_live_agent(&agent.id, false);
                            }
                        }
                    } else {
                        // Let `refresh_live_agent` take the `yard-agent` lock
                        // first without competing with `transcript_watch`
                        // capability probing; `apply_live_refresh` opens the
                        // watch stream immediately once the first tail lands.
                        self.refresh_live_agent(&agent.id, false);
                        if self.agent_panel_active() {
                            self.start_live_poll(&agent.id);
                        }
                    }
                }
                if announce {
                    if let Some(err) = sync_error {
                        self.show_toast(format!(
                            "已连接 {machine_name}，但同步会话失败：{err}"
                        ));
                    } else {
                        self.show_toast(format!(
                            "已连接 {machine_name} · {count} 个会话 · {latency_ms}ms"
                        ));
                    }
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
                self.auto_paused.borrow_mut().insert(host_id.to_owned());
                self.note_host_offline(host_id);
                self.retry_at.borrow_mut().remove(host_id);
                if self.panel_mode.get_untracked() == PanelMode::Terminal
                    && self.terminal_host_active(host_id)
                {
                    self.terminal_status.set(TerminalStatus::Lost);
                }
                self.mark_host_sessions_stale(host_id, true);
                self.mark_cache_dirty();
                if announce {
                    self.show_toast(format!(
                        "主机指纹已变更，请在主机卡片上重置指纹（{expected} → {actual}）"
                    ));
                }
            }
            ConnectResult::Failed(err) => {
                self.note_host_offline(host_id);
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
                self.mark_host_sessions_stale(host_id, true);
                if is_permanent_connect_error(&err) {
                    self.auto_paused.borrow_mut().insert(host_id.to_owned());
                    self.retry_at.borrow_mut().remove(host_id);
                    if self.panel_mode.get_untracked() == PanelMode::Terminal
                        && self.terminal_host_active(host_id)
                    {
                        self.terminal_status.set(TerminalStatus::Lost);
                    }
                } else {
                    self.schedule_reconnect(host_id);
                }
                self.mark_cache_dirty();
                if announce {
                    self.show_toast(format!("连接 {machine_name} 失败：{err}"));
                }
            }
        }
    }

    /// Optional tool-version probe, delayed slightly after reconnection so it
    /// never contends with the active session's first-frame transcript/terminal
    /// sync on a freshly established SSH link.
    fn start_host_tool_probe(&self, host_id: &str, epoch: u64) {
        if !self.core_status.core_available {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let apply = move |st: &AppState, result: Result<yard_mobile_core::RemoteToolProbe, String>| {
            if !st.epoch_is_current(&host_apply, epoch) {
                return;
            }
            match result {
                Ok(probe) => {
                    let hc_version = clean_tool_version(probe.hc.version.as_deref(), &["hc "]);
                    let agent_version = clean_tool_version(
                        probe.yard_agent.version.as_deref(),
                        &["yard-agent ", "yard_agent "],
                    );
                    let mut agent_version_changed = false;
                    st.machines.update(|list| {
                        for m in list.iter_mut() {
                            if m.id == host_apply {
                                if !hc_version.is_empty() {
                                    m.hc_version = hc_version.clone();
                                }
                                if !agent_version.is_empty() {
                                    if m.agent_version != agent_version {
                                        agent_version_changed = true;
                                    }
                                    m.agent_version = agent_version.clone();
                                }
                            }
                        }
                    });
                    if agent_version_changed {
                        st.transcript_watch_supported
                            .borrow_mut()
                            .remove(&host_apply);
                    }
                    if let Some(core) = core_io::core()
                        && let Some(mut stored) = core.hosts().get(&host_apply)
                    {
                        if !hc_version.is_empty() {
                            stored.hc_version = hc_version;
                        }
                        if !agent_version.is_empty() {
                            stored.agent_version = agent_version;
                        }
                        let _ = core.hosts().update(stored);
                    }
                    st.mark_cache_dirty();
                }
                Err(err) => {
                    if is_ssh_transport_lost_error(&err) {
                        st.handle_host_transport_loss(&host_apply, &err, false);
                    }
                }
            }
        };
        if !self.runtime_available {
            let result = core.probe_host(Some(&host_work));
            apply(self, result);
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(1500)).await;
            if !st.epoch_is_current(&host_work, epoch)
                || st.app_lifecycle.get() != Lifecycle::Active
            {
                return;
            }
            let host_probe = host_work.clone();
            if let Ok(result) = blocking(move || core.probe_host(Some(&host_probe))).await {
                apply(&st, result);
            }
        });
    }

    fn apply_host_probe_ok(&self, host_id: &str, epoch: u64) {
        if !self.epoch_is_current(host_id, epoch) {
            return;
        }
        if !self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host_id)
        {
            return;
        }
        self.note_host_online(host_id);
        self.clear_host_watch_retry(host_id);
        self.sync_host_sessions_impl(host_id, false);
        self.start_event_stream(host_id, epoch);
        self.reset_terminal_failure();
        if self.panel_mode.get_untracked() == PanelMode::Terminal
            && self.terminal_surface_active()
            && self.terminal_host_active(host_id)
        {
            self.request_terminal_sync();
        }
        if let Some(agent) = self.active_agent.get_untracked()
            && agent.machine_id.as_deref() == Some(host_id)
        {
            if self.agent_panel_active() && agent.is_live {
                self.mark_chat_syncing(&agent.id);
                self.start_live_poll(&agent.id);
            }
            self.refresh_live_agent(&agent.id, false);
        }
    }

    /// Probe an already-online host after foreground/network changes. A
    /// timeout or channel-level error rebuilds the hc channel and retries;
    /// only a dead SSH transport (verified by an SSH keepalive ping) marks the
    /// whole host offline.
    fn start_revalidate_probe(&self, host_id: &str, epoch: u64, attempt: u32) {
        if !self.core_status.core_available {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        if !self.liveness_inflight.borrow_mut().insert(host_id.to_owned()) {
            return;
        }
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let host_cleanup = host_id.to_owned();
        let core_work = Arc::clone(&core);
        let work = move || -> Result<(), (HostFailureKind, String)> {
            match core_work.hc_call(
                Some(&host_work),
                "server.status",
                serde_json::json!({}),
                Some(Duration::from_secs(4)),
            ) {
                Ok(_) => Ok(()),
                Err(err) => {
                    let kind = classify_host_failure(&core_work, &host_work, &err);
                    Err((kind, err))
                }
            }
        };
        self.run_background_guarded(
            work,
            move |st| {
                st.liveness_inflight.borrow_mut().remove(&host_cleanup);
            },
            move |st, result| {
                st.liveness_inflight.borrow_mut().remove(&host_apply);
                if !st.epoch_is_current(&host_apply, epoch) {
                    return;
                }
                if !st
                    .machines
                    .get_untracked()
                    .iter()
                    .any(|m| m.id == host_apply)
                {
                    return;
                }
                match result {
                    Ok(()) => st.apply_host_probe_ok(&host_apply, epoch),
                    Err((HostFailureKind::Transport, err)) => {
                        st.handle_host_transport_loss(&host_apply, &err, false);
                    }
                    Err((HostFailureKind::Channel, err)) => {
                        // Rebuild the hc channel once per probe cycle, not on
                        // every retry (resetting it tears down healthy event
                        // and terminal streams sharing the connection).
                        if attempt == 0 && let Some(core) = core_io::core() {
                            core.reset_hc_client(&host_apply);
                        }
                        if attempt < REVALIDATE_RETRY_LIMIT {
                            let delay =
                                backoff_delay_jittered(attempt, host_seed(&host_apply));
                            let next_attempt = attempt + 1;
                            let retry_st = st.clone();
                            let retry_host = host_apply.clone();
                            if st.runtime_available {
                                st.spawn_app(async move {
                                    timer(delay).await;
                                    if retry_st.epoch_is_current(&retry_host, epoch)
                                        && retry_st.network_online.get()
                                        && retry_st.app_lifecycle.get() == Lifecycle::Active
                                    {
                                        retry_st.start_revalidate_probe(
                                            &retry_host,
                                            epoch,
                                            next_attempt,
                                        );
                                    }
                                });
                            } else {
                                st.start_revalidate_probe(&host_apply, epoch, next_attempt);
                            }
                        } else {
                            // Stop the unbounded probe loop. If SSH itself is
                            // alive, resume chat/terminal recovery instead of
                            // leaving live_poll/watch blocked forever.
                            let ssh_alive = core_io::core().is_some_and(|core| {
                                core.ping_host_transport(&host_apply, Duration::from_secs(3))
                                    .is_ok()
                            });
                            if ssh_alive {
                                st.apply_host_probe_ok(&host_apply, epoch);
                            } else {
                                st.handle_host_transport_loss(&host_apply, &err, false);
                            }
                        }
                    }
                }
            },
        );
    }

    /// Start a background liveness check plus environment refresh for all
    /// hosts after the app returns to foreground or the network path changes.
    fn revalidate_after_resume(&self) {
        if !self.core_status.core_available || core_io::core().is_none() {
            return;
        }
        let now = Instant::now();
        let machines = self.machines.get_untracked();
        for machine in machines {
            if !machine.saved || self.auto_paused.borrow().contains(&machine.id) {
                continue;
            }
            if !self.network_online.get() {
                continue;
            }
            if machine.online && !machine.connecting {
                let host_id = machine.id.clone();
                let epoch = self.host_epoch(&host_id);
                self.start_revalidate_probe(&host_id, epoch, 0);
            } else if !machine.online && !machine.connecting {
                self.retry_at.borrow_mut().remove(&machine.id);
                if self.network_online.get() {
                    self.connect_and_sync_host_inner(&machine.id, false);
                }
            }
        }
        // Re-arm delayed starts whose timers may have fired while suspended.
        self.retry_at.borrow_mut().retain(|_, due| *due > now);
    }

    fn apply_live_refresh(&self, result: LiveRefreshResult) {
        if !self.epoch_is_current(&result.host_id, result.host_epoch) {
            return;
        }
        let Some(meta) = self.agents.with_untracked(|list| {
            list.iter()
                .find(|a| a.id == result.agent_id)
                .map(AgentSession::runtime_clone)
        }) else {
            return;
        };
        if !meta.is_live || !meta.cache_hydrated {
            return;
        }
        let incoming_path = result
            .transcript_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty());
        let transcript_conflict = incoming_path.is_some_and(|path| {
            self.agents.with_untracked(|list| {
                list.iter().any(|other| {
                    other.id != result.agent_id
                        && other.is_live
                        && other.machine_id.as_deref() == Some(result.host_id.as_str())
                        && other.transcript_path.as_deref().map(str::trim) == Some(path)
                })
            })
        });
        // Only clone the full session (chat/terminal history) when this
        // refresh can actually mutate transcript content or terminal lines.
        // Idle polls with empty tails stay metadata-only.
        let full_clone_needed = transcript_conflict
            || incoming_path.is_some_and(|path| meta.transcript_path.as_deref() != Some(path))
            || result
                .tail
                .as_ref()
                .is_some_and(|tail| !tail.items.is_empty() || tail.truncated_reset)
            || result.terminal_text.is_some()
            || result.terminal_err.is_some();
        let preserve_content = !full_clone_needed;
        let mut agent = if full_clone_needed {
            self.agents
                .with_untracked(|list| list.iter().find(|a| a.id == result.agent_id).cloned())
                .unwrap_or(meta)
        } else {
            meta
        };
        let host_id = result.host_id.clone();
        let mut changed = false;
        let mut chat_changed = false;
        let mut terminal_changed = false;
        let mut transport_error: Option<String> = None;
        let old_transcript_path = agent.transcript_path.clone();
        let old_transcript_cursor = agent.transcript_cursor.clone();
        let old_transcript_status = agent.transcript_status.clone();
        let old_transcript_checked = agent.transcript_checked;
        let old_transcript_started_ms = agent.transcript_started_ms;
        let old_context_usage = agent.context_usage.clone();
        let mut transcript_binding_changed = false;

        if transcript_conflict {
            // Another live session already owns this transcript. Never share
            // one conversation across two sessions: drop the duplicate binding
            // and let matching retry with the claimed path excluded.
            if agent.transcript_path.is_some() {
                agent.transcript_path = None;
                changed = true;
                transcript_binding_changed = true;
            }
            if agent.transcript_cursor.is_some() {
                agent.transcript_cursor = None;
                changed = true;
            }
            if agent.transcript_started_ms.is_some() {
                agent.transcript_started_ms = None;
                changed = true;
            }
            if agent.context_usage.is_some() {
                agent.context_usage = None;
                changed = true;
            }
            let before = agent.chat.len();
            agent.chat.retain(|item| {
                let id = item.id();
                id.starts_with("u-") || id.starts_with("err-")
            });
            if agent.chat.len() != before {
                chat_changed = true;
                changed = true;
            }
            if agent.transcript_status != TranscriptStatus::Waiting {
                agent.transcript_status = TranscriptStatus::Waiting;
                changed = true;
            }
            if !agent.transcript_checked {
                agent.transcript_checked = true;
                changed = true;
            }
        } else if let Some(path) = &result.transcript_path {
            let path_changed = agent.transcript_path.as_deref() != Some(path.as_str());
            if path_changed {
                let before = agent.chat.len();
                agent.chat.retain(|item| {
                    let id = item.id();
                    id.starts_with("u-") || id.starts_with("err-")
                });
                if agent.chat.len() != before {
                    chat_changed = true;
                }
                agent.transcript_cursor = None;
                agent.context_usage = None;
                agent.transcript_path = Some(path.clone());
                agent.transcript_started_ms = result.transcript_started_ms;
                agent.cache_hydrated = true;
                changed = true;
                transcript_binding_changed = true;
            } else if result.transcript_started_ms.is_some()
                && agent.transcript_started_ms != result.transcript_started_ms
            {
                agent.transcript_started_ms = result.transcript_started_ms;
                changed = true;
            }
            if !agent.transcript_checked {
                agent.transcript_checked = true;
                changed = true;
            }
            if agent.transcript_status != TranscriptStatus::Found {
                agent.transcript_status = TranscriptStatus::Found;
                changed = true;
            }
            if let Some(tail) = &result.tail {
                let accepted = cursor_accepts(
                    agent.transcript_cursor.as_ref(),
                    &tail.cursor,
                    tail.truncated_reset,
                );
                if accepted {
                    let converted: Vec<ChatItem> = core_io::convert_transcript_items(&tail.items);
                    let (chat_diff, chat_mutated) =
                        merge_transcript_items(&mut agent.chat, converted, tail.truncated_reset);
                    changed |= chat_diff;
                    chat_changed |= chat_mutated;
                    if tail.truncated_reset {
                        agent.cache_hydrated = true;
                    }
                    if trim_live_chat(&mut agent.chat) {
                        changed = true;
                        chat_changed = true;
                    }
                    if agent.transcript_cursor.as_ref() != Some(&tail.cursor) {
                        agent.transcript_cursor = Some(tail.cursor.clone());
                        changed = true;
                    }
                    if tail.truncated_reset
                        && tail.context_usage.is_none()
                        && agent.context_usage.is_some()
                    {
                        agent.context_usage = None;
                        changed = true;
                    } else if let Some(usage) = &tail.context_usage
                        && agent.context_usage.as_ref() != Some(usage)
                        && usage_not_older(agent.context_usage.as_ref(), usage)
                    {
                        agent.context_usage = Some(usage.clone());
                        changed = true;
                    }
                }
            }
        }

        if !transcript_conflict && result.tail.is_some() {
            self.reset_transcript_read_failures(&result.agent_id);
            self.live_match_attempts.borrow_mut().remove(&result.agent_id);
        }
        if !transcript_conflict && let Some(failure) = &result.transcript_failure {
            let watch_active = self.transcript_watch_handle.borrow().is_some()
                && self.active_agent_id.get_untracked() == result.agent_id;
            let mut next_status: Option<TranscriptStatus> = None;
            match failure {
                TranscriptFailure::Transport(err) => {
                    if is_ssh_transport_lost_error(err) {
                        transport_error = Some(err.clone());
                        next_status = Some(TranscriptStatus::TransportLost(err.clone()));
                    } else {
                        // A dead hc/yard-agent channel on a live SSH session is
                        // rebuilt on the next poll; keep the last good
                        // transcript and clear any stale read-error strip.
                        if agent.transcript_path.is_some()
                            && matches!(
                                agent.transcript_status,
                                TranscriptStatus::ReadFailed(_)
                                    | TranscriptStatus::Unavailable(_)
                            )
                        {
                            agent.transcript_status = TranscriptStatus::Found;
                            changed = true;
                        }
                        self.reset_transcript_read_failures(&result.agent_id);
                    }
                    // Keep the previously matched path/cursor/usage/chat.
                }
                TranscriptFailure::Unavailable(err) => {
                    if !(watch_active && agent.transcript_path.is_some()) {
                        next_status = Some(TranscriptStatus::Unavailable(err.clone()));
                    }
                }
                TranscriptFailure::NoMatch => {
                    self.reset_transcript_read_failures(&result.agent_id);
                    next_status = Some(TranscriptStatus::Waiting);
                }
                TranscriptFailure::ReadFailed(err) => {
                    let stale_path = is_stale_transcript_error(err);
                    if stale_path && agent.transcript_path.is_some() {
                        // Drop the dead binding so the next poll re-matches a
                        // fresh transcript instead of repeating the same error.
                        agent.transcript_path = None;
                        agent.transcript_cursor = None;
                        agent.transcript_started_ms = None;
                        changed = true;
                        transcript_binding_changed = true;
                        self.reset_transcript_read_failures(&result.agent_id);
                        next_status = Some(TranscriptStatus::Waiting);
                    } else if watch_active && agent.transcript_path.is_some() {
                        // The streaming watch channel is healthy; a polling
                        // RPC hiccup must not flash an error over live chat.
                    } else {
                        let failures = self.bump_transcript_read_failures(&result.agent_id);
                        let keep_last_good = failures <= 2
                            && (agent.transcript_path.is_some()
                                || agent.transcript_status == TranscriptStatus::Found);
                        if !keep_last_good {
                            next_status = Some(TranscriptStatus::ReadFailed(err.clone()));
                        }
                    }
                }
            }
            if let Some(next_status) = next_status
                && agent.transcript_status != next_status
            {
                agent.transcript_status = next_status;
                changed = true;
            }
            if !agent.transcript_checked {
                agent.transcript_checked = true;
                changed = true;
            }
            // Transport/read failures deliberately keep the previously matched
            // transcript path, cursor, context usage and chat history intact.
        }

        if let Some(text) = &result.terminal_text {
            let lines = core_io::terminal_lines_from_text(text);
            if !lines.is_empty() && agent.terminal != lines {
                agent.terminal = lines;
                changed = true;
                terminal_changed = true;
            }
        } else if let Some(err) = &result.terminal_err {
            if is_connection_lost_error(err) {
                if is_ssh_transport_lost_error(err) && transport_error.is_none() {
                    transport_error = Some(err.clone());
                }
            } else {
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
                        terminal_changed = true;
                    }
                }
            }
        }

        // Skip the signal update entirely when nothing changed: polling the
        // same snapshot must not rebuild the whole AgentPanel/chat every tick.
        if changed {
            if chat_changed
                && self.runtime_available
                && motion_enabled(self.motion_mode.get_untracked())
            {
                let mode = self.motion_mode.get_untracked();
                animate_layout(LayoutAnimation {
                    create: None,
                    update: Some(LayoutTransition::spring(spring_for(mode, "gentle"))),
                    delete: None,
                });
            }
            let metadata_changed = agent.transcript_path != old_transcript_path
                || agent.transcript_cursor != old_transcript_cursor
                || agent.transcript_started_ms != old_transcript_started_ms
                || agent.transcript_status != old_transcript_status
                || agent.transcript_checked != old_transcript_checked
                || agent.context_usage != old_context_usage;
            let id = agent.id.clone();
            let id_for_update = id.clone();
            debug_assert!(
                !preserve_content || (!chat_changed && !terminal_changed),
                "metadata-only refresh must not mutate chat/terminal"
            );
            self.agents.update(|list| {
                if let Some(slot) = list.iter_mut().find(|a| a.id == id_for_update) {
                    if preserve_content {
                        let chat = std::mem::take(&mut slot.chat);
                        let terminal = std::mem::take(&mut slot.terminal);
                        *slot = agent;
                        slot.chat = chat;
                        slot.terminal = terminal;
                    } else {
                        *slot = agent;
                    }
                }
            });
            if metadata_changed {
                self.mark_cache_dirty();
            }
            if chat_changed || terminal_changed {
                self.mark_session_dirty(&id);
            }
        }
        self.clear_chat_syncing(&result.agent_id);
        if self.active_agent_id.get_untracked() == result.agent_id {
            self.resolve_context_window_for_agent(&result.agent_id);
        }
        if transcript_binding_changed
            && self.agent_panel_active()
            && self.active_agent_id.get_untracked() == result.agent_id
        {
            self.stop_transcript_watch();
        }
        if transport_error.is_none()
            && self.app_lifecycle.get() == Lifecycle::Active
            && self.network_online.get()
            && self.agent_panel_active()
            && self.active_agent_id.get_untracked() == result.agent_id
            && self.transcript_watch_handle.borrow().is_none()
        {
            self.start_transcript_watch(&result.agent_id);
        }
        if let Some(err) = transport_error {
            self.handle_host_transport_loss(&host_id, &err, false);
        }
    }

    /// Background refresh for one live session: transcript tail (or match on
    /// first open) with `terminal.read` fallback.
    pub fn refresh_live_agent(&self, agent_id: &str, allow_match: bool) {
        let Some(agent) = self
            .agents
            .with_untracked(|list| {
                list.iter()
                    .find(|a| a.id == agent_id)
                    .map(AgentSession::runtime_clone)
            })
        else {
            return;
        };
        let Some((host_id, _address)) = live_target(&agent) else {
            return;
        };
        // Wait for the cached chat/terminal blob to hydrate before tailing
        // with the index cursor; a pre-hydration delta can advance the cursor
        // past history that hydration is about to discard/reload.
        if !agent.cache_hydrated {
            return;
        }
        // While a host is offline/connecting the session is shown from cache
        // (read-only); don't hammer a dead connection until the supervisor
        // restores it.
        let host_online = self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host_id && m.online && !m.connecting);
        if !host_online || !self.core_status.core_available {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        let host_epoch = self.host_epoch(&host_id);
        let inflight_token = {
            let mut inflight = self.live_inflight.borrow_mut();
            if inflight
                .get(agent_id)
                .is_some_and(|(existing_epoch, _)| *existing_epoch == host_epoch)
            {
                return;
            }
            let token = self.live_inflight_seq.get().wrapping_add(1);
            self.live_inflight_seq.set(token);
            inflight.insert(agent_id.to_owned(), (host_epoch, token));
            token
        };
        // A new agent session may not have written its `.jsonl` file when the
        // first match runs. Retry matching with exponential backoff so a
        // shell/session without a transcript never scans remote dirs hot.
        let mut allow_match = allow_match;
        let mut recheck_match_if_empty = false;
        if allow_match {
            self.live_match_attempts.borrow_mut().remove(agent_id);
        }
        // When a terminal reports fresh activity (turn/status/activity_ms) on
        // a known transcript path, stay tail-first for single-RTT updates and
        // only fall back to remote directory matching if the tail comes back
        // empty (e.g. after `/new` switched files).
        if agent.last_activity_ms > 0 {
            let mut seen = self.transcript_activity_seen.borrow_mut();
            let previous = seen.get(agent_id).copied().unwrap_or(0);
            if agent.last_activity_ms > previous {
                seen.insert(agent_id.to_owned(), agent.last_activity_ms);
                if agent.transcript_path.is_some() {
                    recheck_match_if_empty = true;
                } else {
                    allow_match = true;
                }
            }
        }
        if !allow_match && agent.transcript_path.is_none() && agent.transcript_checked {
            let now = Instant::now();
            let attempt = self
                .live_match_attempts
                .borrow()
                .get(agent_id)
                .copied()
                .unwrap_or(0);
            let delay_secs = (4u64 << attempt.min(4)).min(60);
            let mut retries = self.live_match_retry.borrow_mut();
            let due = retries
                .get(agent_id)
                .is_none_or(|last| now.duration_since(*last) >= Duration::from_secs(delay_secs));
            if due {
                retries.insert(agent_id.to_owned(), now);
                self.live_match_attempts
                    .borrow_mut()
                    .insert(agent_id.to_owned(), attempt.saturating_add(1));
                allow_match = true;
            }
        }
        let claimed_paths: HashSet<String> = self.agents.with_untracked(|list| {
            list.iter()
                .filter(|other| {
                    other.id != agent_id
                        && other.is_live
                        && other.machine_id.as_deref() == agent.machine_id.as_deref()
                })
                .filter_map(|other| {
                    other
                        .transcript_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|path| !path.is_empty())
                        .map(str::to_owned)
                })
                .collect()
        });
        let request = LiveRefreshRequest {
            agent_id: agent_id.to_owned(),
            host_id,
            host_epoch,
            cwd: agent.cwd.clone(),
            app_hint: agent.app_hint.clone(),
            pid_hint: agent.pid_hint,
            start_ts_ms: (agent.created_at_ms > 0).then_some(agent.created_at_ms),
            activity_ts_ms: (agent.last_activity_ms > 0).then_some(agent.last_activity_ms),
            transcript_path: agent.transcript_path.clone(),
            transcript_cursor: agent.transcript_cursor.clone(),
            transcript_started_ms: agent.transcript_started_ms,
            claimed_paths,
            allow_match,
            recheck_match_if_empty,
        };
        let apply_id = agent_id.to_owned();
        if !self.runtime_available {
            let result = live_refresh_worker(core, request);
            {
                let mut inflight = self.live_inflight.borrow_mut();
                if inflight.get(&apply_id) == Some(&(host_epoch, inflight_token)) {
                    inflight.remove(&apply_id);
                }
            }
            self.apply_live_refresh(result);
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            let result = blocking(move || live_refresh_worker(core, request)).await;
            {
                let mut inflight = st.live_inflight.borrow_mut();
                if inflight.get(&apply_id) == Some(&(host_epoch, inflight_token)) {
                    inflight.remove(&apply_id);
                }
            }
            match result {
                Ok(result) => st.apply_live_refresh(result),
                Err(err) => {
                    st.clear_chat_syncing(&apply_id);
                    st.show_toast(format!("刷新远端会话异常：{err}"));
                }
            }
        });
    }

    fn reset_transcript_read_failures(&self, agent_id: &str) {
        self.transcript_read_failures
            .borrow_mut()
            .remove(agent_id);
    }

    fn bump_transcript_read_failures(&self, agent_id: &str) -> u32 {
        let mut map = self.transcript_read_failures.borrow_mut();
        let count = map.entry(agent_id.to_owned()).or_insert(0);
        *count = count.saturating_add(1);
        *count
    }

    /// Whether another live session on the same host already owns `path`.
    fn transcript_path_claimed_by_other(&self, agent_id: &str, host_id: &str, path: &str) -> bool {
        let path = path.trim();
        self.agents.with_untracked(|list| {
            list.iter().any(|other| {
                other.id != agent_id
                    && other.is_live
                    && other.machine_id.as_deref() == Some(host_id)
                    && other.transcript_path.as_deref().map(str::trim) == Some(path)
            })
        })
    }

    /// Stop the active transcript watch stream (if any).
    fn stop_transcript_watch(&self) {
        self.transcript_watch_gen
            .set(self.transcript_watch_gen.get().wrapping_add(1));
        *self.transcript_watch_opening.borrow_mut() = None;
        if let Some(watch) = self.transcript_watch_handle.borrow_mut().take() {
            watch.close();
        }
    }

    /// After a live-session merge, make sure the active session's terminal
    /// binding still exists; a vanished session must not stay stuck in
    /// `Reconnecting` with a dead terminal attachment.
    fn reconcile_active_terminal_after_merge(&self) {
        let active_id = self.active_agent_id.get_untracked();
        if active_id.is_empty() {
            return;
        }
        let target = self.agents.with_untracked(|list| {
            list.iter()
                .find(|agent| agent.id == active_id && agent.is_live)
                .and_then(live_target)
        });
        match target {
            None => {
                if self.terminal_session.borrow().is_some()
                    || self.terminal_target.borrow().is_some()
                {
                    self.suspend_terminal_for_reconnect();
                    self.terminal_status.set(TerminalStatus::Idle);
                }
                self.stop_transcript_watch();
            }
            Some((host, address)) => {
                let current = self.terminal_target.borrow().clone();
                if let Some((cur_host, cur_addr)) = current
                    && (cur_host != host || cur_addr != address)
                {
                    self.close_terminal_session();
                    if self.panel_mode.get_untracked() == PanelMode::Terminal {
                        self.request_terminal_sync();
                    }
                }
            }
        }
    }

    fn clear_host_watch_retry(&self, host_id: &str) {
        let prefix = format!("live:{host_id}:");
        self.transcript_watch_retry_at
            .borrow_mut()
            .retain(|id, _| !id.starts_with(&prefix));
    }

    /// Open a streaming `yard-agent --watch` channel for the active session.
    /// Falls back silently to polling when the remote agent does not support
    /// `transcript_watch`.
    fn start_transcript_watch(&self, agent_id: &str) {
        if self.transcript_watch_handle.borrow().is_some() {
            return;
        }
        if self.transcript_watch_opening.borrow().is_some() {
            return;
        }
        if self
            .transcript_watch_retry_at
            .borrow()
            .get(agent_id)
            .is_some_and(|at| Instant::now() < *at)
        {
            return;
        }
        let Some((agent, has_chat)) = self.agents.with_untracked(|list| {
            list.iter()
                .find(|a| a.id == agent_id)
                .map(|a| (a.runtime_clone(), !a.chat.is_empty()))
        }) else {
            return;
        };
        if !agent.is_live || agent.stale || !agent.cache_hydrated {
            return;
        }
        let Some(path) = agent
            .transcript_path
            .clone()
            .filter(|p| !p.trim().is_empty())
        else {
            return;
        };
        let Some(host_id) = agent.machine_id.clone() else {
            return;
        };
        if self.transcript_path_claimed_by_other(agent_id, &host_id, &path) {
            return;
        }
        if !self.host_is_online(&host_id) {
            return;
        }
        let cached_supported = self
            .transcript_watch_supported
            .borrow()
            .get(&host_id)
            .copied();
        if cached_supported == Some(false) {
            return;
        }
        if !self.runtime_available {
            return;
        }
        let generation = self.transcript_watch_gen.get().wrapping_add(1);
        self.transcript_watch_gen.set(generation);
        *self.transcript_watch_opening.borrow_mut() = Some(generation);
        let st = self.clone();
        let id = agent_id.to_owned();
        let host = host_id.clone();
        // Always pass the stored cursor whenever chat already has items:
        // forcing `cursor = None` on a `<= 2MB` file replays from byte 0 with
        // `truncated_reset = false`, scrambling history order and dropping
        // items during `trim_live_chat`. Only omit the cursor when chat is
        // genuinely empty.
        let cursor = if has_chat || !agent.cache_hydrated {
            agent.transcript_cursor.clone()
        } else {
            None
        };
        self.spawn_app(async move {
            let host_work = host.clone();
            let opened = blocking(move || -> Result<Option<std::sync::Arc<MobileTranscriptWatch>>, String> {
                let Some(core) = core_io::core() else {
                    return Ok(None);
                };
                if cached_supported != Some(true) {
                    match core.transcript_watch_capability(Some(&host_work)) {
                        Ok(true) => {}
                        Ok(false) => return Ok(None),
                        Err(err) => return Err(err),
                    }
                }
                core.open_transcript_watch(Some(&host_work), &path, cursor.as_ref(), Some(200))
                    .map(Some)
            })
            .await;
            let watch = match opened {
                Ok(Ok(Some(watch))) => watch,
                Ok(Ok(None)) => {
                    {
                        let mut opening = st.transcript_watch_opening.borrow_mut();
                        if *opening == Some(generation) {
                            *opening = None;
                        }
                    }
                    if st.transcript_watch_gen.get() == generation {
                        st.transcript_watch_supported
                            .borrow_mut()
                            .insert(host, false);
                    }
                    return;
                }
                Ok(Err(_)) | Err(_) => {
                    {
                        let mut opening = st.transcript_watch_opening.borrow_mut();
                        if *opening == Some(generation) {
                            *opening = None;
                        }
                    }
                    if st.transcript_watch_gen.get() == generation {
                        st.transcript_watch_retry_at
                            .borrow_mut()
                            .insert(id, Instant::now() + Duration::from_secs(2));
                    }
                    return;
                }
            };
            {
                let mut opening = st.transcript_watch_opening.borrow_mut();
                if *opening == Some(generation) {
                    *opening = None;
                }
            }
            if st.transcript_watch_gen.get() != generation
                || st.app_lifecycle.get() != Lifecycle::Active
                || !st.network_online.get()
            {
                watch.close();
                return;
            }
            st.transcript_watch_supported
                .borrow_mut()
                .insert(host.clone(), true);
            st.transcript_watch_retry_at.borrow_mut().remove(&id);
            *st.transcript_watch_handle.borrow_mut() = Some(std::sync::Arc::clone(&watch));
            loop {
                // Block on the watch Condvar off the UI thread: 0 idle wakeups
                // per second (vs 33Hz polling) and <1ms latency on new deltas.
                let watch_wait = std::sync::Arc::clone(&watch);
                let Ok((events, closed)) =
                    blocking(move || watch_wait.wait_for_events(Duration::from_millis(500))).await
                else {
                    break;
                };
                if st.transcript_watch_gen.get() != generation {
                    break;
                }
                if st.app_lifecycle.get() != Lifecycle::Active
                    || !st.network_online.get()
                    || !st.agent_panel_active()
                    || st.active_agent_id.get_untracked() != id
                    || !st.host_is_online(&host)
                {
                    break;
                }
                if !events.is_empty() {
                    st.apply_transcript_watch_events(&id, events);
                    if st.transcript_watch_gen.get() != generation {
                        break;
                    }
                }
                if closed {
                    break;
                }
            }
            {
                let mut slot = st.transcript_watch_handle.borrow_mut();
                if slot
                    .as_ref()
                    .is_some_and(|current| std::sync::Arc::ptr_eq(current, &watch))
                {
                    *slot = None;
                }
            }
            watch.close();
            let still_ours = st.transcript_watch_gen.get() == generation;
            if still_ours {
                st.transcript_watch_retry_at
                    .borrow_mut()
                    .insert(id.clone(), Instant::now() + Duration::from_secs(2));
                let active = st.app_lifecycle.get() == Lifecycle::Active
                    && st.network_online.get()
                    && st.agent_panel_active()
                    && st.active_agent_id.get_untracked() == id
                    && st.host_is_online(&host);
                if active {
                    st.refresh_live_agent(&id, false);
                    st.start_live_poll(&id);
                }
            }
        });
    }

    fn apply_transcript_watch_events(&self, agent_id: &str, events: Vec<TranscriptWatchEvent>) {
        let mut items: Vec<yard_core::ChatItem> = Vec::new();
        let mut reset = false;
        let mut has_delta = false;
        let mut cursor: Option<TranscriptCursor> = None;
        let mut context_usage: Option<yard_core::ContextUsage> = None;
        let mut has_context = false;
        let mut fatal_or_stale_error: Option<String> = None;
        for event in events {
            match event {
                TranscriptWatchEvent::Delta(tail) => {
                    has_delta = true;
                    if tail.truncated_reset {
                        reset = true;
                        items.clear();
                        context_usage = None;
                        has_context = false;
                    }
                    items.extend(tail.items);
                    cursor = Some(tail.cursor);
                    if let Some(usage) = tail.context_usage {
                        context_usage = Some(usage);
                        has_context = true;
                    }
                }
                TranscriptWatchEvent::Error { message, fatal } => {
                    if fatal || is_stale_transcript_error(&message) {
                        fatal_or_stale_error = Some(message);
                    }
                }
                TranscriptWatchEvent::Heartbeat { .. } => {}
            }
        }
        if let Some(err) = fatal_or_stale_error {
            let stale_path = is_stale_transcript_error(&err);
            self.stop_transcript_watch();
            self.clear_chat_syncing(agent_id);
            if stale_path {
                self.agents.update(|list| {
                    for agent in list.iter_mut() {
                        if agent.id == agent_id {
                            agent.transcript_path = None;
                            agent.transcript_cursor = None;
                            agent.transcript_started_ms = None;
                            agent.transcript_status = TranscriptStatus::Waiting;
                        }
                    }
                });
                self.mark_cache_dirty();
            }
            self.refresh_live_agent(agent_id, true);
            return;
        }
        if has_delta {
            self.reset_transcript_read_failures(agent_id);
            self.clear_chat_syncing(agent_id);
        }
        if !has_delta {
            return;
        }
        let converted = core_io::convert_transcript_items_owned(items);
        let (should_update, structural_change) = self.agents.with_untracked(|list| {
            let Some(agent) = list.iter().find(|a| a.id == agent_id) else {
                return (false, false);
            };
            // Reject late deltas belonging to a different bound transcript path.
            if let Some(cur) = &cursor
                && let Some(bound) = agent.transcript_path.as_deref()
                && !cur.path.is_empty()
                && cur.path != bound
            {
                return (false, false);
            }
            let cursor_ok = cursor
                .as_ref()
                .is_none_or(|cur| cursor_accepts(agent.transcript_cursor.as_ref(), cur, reset));
            if !cursor_ok {
                return (false, false);
            }
            let structural = reset
                || converted.iter().any(|item| {
                    match agent.chat.iter().find(|e| e.id() == item.id()) {
                        None => true,
                        Some(existing) => {
                            !matches!(item, ChatItem::Assistant { .. }) && existing != item
                        }
                    }
                });
            (true, structural)
        });
        if !should_update {
            return;
        }
        if structural_change
            && self.runtime_available
            && motion_enabled(self.motion_mode.get_untracked())
        {
            let mode = self.motion_mode.get_untracked();
            animate_layout(LayoutAnimation {
                create: None,
                update: Some(LayoutTransition::spring(spring_for(mode, "gentle"))),
                delete: None,
            });
        }
        let mut changed = false;
        let mut chat_changed = false;
        let mut converted_opt = Some(converted);
        self.agents.update(|list| {
            for agent in list.iter_mut() {
                if agent.id != agent_id {
                    continue;
                }
                let batch = converted_opt.take().unwrap_or_default();
                let (c, cc) = merge_transcript_items(&mut agent.chat, batch, reset);
                changed |= c;
                chat_changed |= cc;
                if reset {
                    agent.cache_hydrated = true;
                }
                if trim_live_chat(&mut agent.chat) {
                    changed = true;
                    chat_changed = true;
                }
                if let Some(cursor) = &cursor
                    && cursor_accepts(agent.transcript_cursor.as_ref(), cursor, reset)
                    && agent.transcript_cursor.as_ref() != Some(cursor)
                {
                    agent.transcript_cursor = Some(cursor.clone());
                    changed = true;
                }
                if has_context
                    && let Some(usage) = &context_usage
                    && agent.context_usage.as_ref() != Some(usage)
                    && usage_not_older(agent.context_usage.as_ref(), usage)
                {
                    agent.context_usage = Some(usage.clone());
                    changed = true;
                } else if reset && !has_context && agent.context_usage.is_some() {
                    agent.context_usage = None;
                    changed = true;
                }
                if agent.transcript_status != TranscriptStatus::Found {
                    agent.transcript_status = TranscriptStatus::Found;
                    changed = true;
                }
                agent.transcript_checked = true;
                if agent.stale {
                    agent.stale = false;
                    changed = true;
                }
                if chat_changed {
                    let now = now_epoch_ms();
                    agent.updated_at = "now".to_owned();
                    // Throttle activity timestamp bumps during fast streaming
                    // so every 35ms token chunk doesn't invalidate header/inbox
                    // memos at ~28Hz.
                    if now.saturating_sub(agent.last_activity_ms) >= 1_000 {
                        agent.last_activity_ms = now;
                    }
                }
            }
        });
        if changed {
            self.mark_cache_dirty();
        }
        if chat_changed {
            self.mark_session_dirty(agent_id);
        }
        if self.active_agent_id.get_untracked() == agent_id {
            self.resolve_context_window_for_agent(agent_id);
        }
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
            let mut last_watch_version: Option<u64> = None;
            loop {
                // When the streaming watch channel is active, polling is only
                // a slow safety reconciliation. The watch emits a heartbeat
                // every second; while its version keeps changing we skip the
                // RPC entirely so watch and poll never race on the same file.
                let watch = st.transcript_watch_handle.borrow().clone();
                let watch_active = watch.is_some();
                let (working, has_transcript) = st.agents.with_untracked(|list| {
                    list.iter()
                        .find(|a| a.id == id)
                        .map(|a| (a.status == AgentStatus::Working, a.transcript_path.is_some()))
                        .unwrap_or((false, false))
                });
                let delay_ms = if watch_active {
                    5000
                } else if st.panel_mode.get_untracked() == PanelMode::Chat {
                    // Poll fast only when there is a transcript to tail; a
                    // session waiting for its first match backs off instead
                    // of hammering remote RPCs every 250ms.
                    if working && has_transcript {
                        250
                    } else if working {
                        1200
                    } else {
                        1500
                    }
                } else {
                    1200
                };
                timer(Duration::from_millis(delay_ms)).await;
                if st.live_poll_gen.get() != generation {
                    break;
                }
                if st.app_lifecycle.get() == Lifecycle::Background || !st.network_online.get() {
                    break;
                }
                if !st.agent_panel_active() {
                    break;
                }
                if st.active_agent_id.get_untracked() != id {
                    break;
                }
                let still_live = st
                    .agents
                    .with_untracked(|list| list.iter().any(|a| a.id == id && a.is_live));
                if !still_live {
                    break;
                }
                if let Some(watch) = watch {
                    if !watch.is_closed() {
                        let version = watch.version();
                        if last_watch_version != Some(version) {
                            last_watch_version = Some(version);
                            continue;
                        }
                    }
                } else {
                    last_watch_version = None;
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
        self.save_settings();
    }

    pub fn set_motion_mode(&self, mode: MotionMode) {
        self.motion_mode.set(mode);
        self.save_settings();
    }

    pub fn set_agent_anim(&self, anim: AgentAnim) {
        self.agent_anim.set(anim);
        self.save_settings();
    }

    pub fn set_compose_send_mode(&self, mode: ComposeSendMode) {
        self.compose_send_mode.set(mode);
        self.save_settings();
    }

    pub fn set_session_display_mode(&self, mode: SessionDisplayMode) {
        self.session_display_mode.set(mode);
        self.save_settings();
    }

    pub fn set_render_markdown(&self, on: bool) {
        self.render_markdown.set(on);
        self.save_settings();
    }

    pub fn set_claude_hooks_enabled(&self, on: bool) {
        self.claude_hooks_enabled.set(on);
        self.save_settings();
    }

    pub fn set_interface_style(&self, style: InterfaceStyle) {
        self.interface_style.set(style);
        self.save_settings();
    }

    pub fn set_bg_style(&self, style: BgStyle) {
        self.bg_style.set(style);
        self.save_settings();
    }

    pub fn set_glass_blur_px(&self, blur: f32) {
        self.glass_blur_px.set(blur.clamp(8.0, 44.0));
        self.save_settings();
    }

    pub fn set_glass_opacity(&self, opacity: f32) {
        self.glass_opacity.set(opacity.clamp(25.0, 95.0));
        self.save_settings();
    }

    pub fn save_settings(&self) {
        let Some(dir) = self.data_dir.clone() else {
            return;
        };
        let settings = crate::settings::MobileSettings {
            theme_pref: self.theme_pref.get_untracked(),
            locale_pref: self.locale_pref.get_untracked(),
            interface_style: self.interface_style.get_untracked(),
            bg_style: self.bg_style.get_untracked(),
            glass_blur_px: self.glass_blur_px.get_untracked(),
            glass_opacity: self.glass_opacity.get_untracked(),
            motion_mode: self.motion_mode.get_untracked(),
            agent_anim: self.agent_anim.get_untracked(),
            compose_send_mode: self.compose_send_mode.get_untracked(),
            session_display_mode: self.session_display_mode.get_untracked(),
            render_markdown: self.render_markdown.get_untracked(),
            claude_hooks_enabled: self.claude_hooks_enabled.get_untracked(),
            skipped_update_version: self.skipped_update_version.get_untracked(),
            last_update_check_ts: self.last_update_check_ts.get_untracked(),
        };
        if self.runtime_available {
            self.spawn_app(async move {
                let _ = blocking(move || crate::settings::save(&dir, &settings)).await;
            });
        } else {
            let _ = crate::settings::save(&dir, &settings);
        }
    }

    pub fn open_agent(&self, id: &str, mode: PanelMode) {
        let cur = self.active_tab.get_untracked();
        if let Some(main) = MainTab::from_mobile(cur) {
            self.last_main_tab.set(main);
        }
        self.close_terminal_session();
        self.stop_transcript_watch();
        self.clear_terminal_line_draft();
        self.terminal_compose_open.set(false);
        self.detail_drawer_open.set(false);
        self.detail_drawer_item.set(None);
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
        self.mark_cache_dirty();
        let is_live = self
            .agents
            .get_untracked()
            .iter()
            .find(|a| a.id == id)
            .is_some_and(|a| a.is_live);
        if is_live {
            self.hydrate_cached_session(id);
            self.refresh_live_agent(id, true);
            self.start_live_poll(id);
            self.start_transcript_watch(id);
            self.resolve_context_window_for_agent(id);
            if mode == PanelMode::Terminal {
                self.request_terminal_sync();
            }
            self.publish_shared_active(id);
        } else {
            self.stop_live_poll();
            self.stop_transcript_watch();
        }
    }

    /// Pick the live session carrying the highest shared `neo-yard.active` stamp.
    fn shared_active_candidate(
        &self,
    ) -> Option<(String, String, yard_core::tab_sync::ActiveStamp)> {
        let list = self.agents.with_untracked(|agents| {
            agents
                .iter()
                .filter(|a| a.is_live && !a.stale && a.active_seq > 0)
                .filter_map(|a| {
                    let address = a
                        .terminal_address
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())?;
                    Some((
                        a.id.clone(),
                        address.to_owned(),
                        yard_core::tab_sync::ActiveStamp::new(a.active_seq, a.active_client.clone()),
                    ))
                })
                .collect::<Vec<_>>()
        });
        list.into_iter().max_by(|a, b| {
            (
                a.2.seq,
                a.2.client.as_str(),
                a.1.as_str(),
                a.0.as_str(),
            )
                .cmp(&(
                    b.2.seq,
                    b.2.client.as_str(),
                    b.1.as_str(),
                    b.0.as_str(),
                ))
        })
    }

    /// Publish a local session switch to herdr-core (`neo-yard.active`).
    fn publish_shared_active(&self, agent_id: &str) {
        if self.active_sync.borrow().suppress_publish {
            return;
        }
        let Some(agent) = self.agents.with_untracked(|list| {
            list.iter()
                .find(|a| a.id == agent_id)
                .map(AgentSession::runtime_clone)
        }) else {
            return;
        };
        if !agent.is_live || agent.stale {
            return;
        }
        let Some((host_id, address)) = live_target(&agent) else {
            return;
        };
        let Some(core) = core_io::core() else {
            return;
        };
        let max_seq = self.agents.with_untracked(|list| {
            list.iter().map(|a| a.active_seq).max().unwrap_or(0)
        });
        let pending_seq = self
            .active_sync
            .borrow()
            .pending
            .as_ref()
            .map(|(_, stamp, _)| stamp.seq)
            .unwrap_or(0);
        let seq = max_seq.max(pending_seq).saturating_add(1);
        let stamp = yard_core::tab_sync::ActiveStamp::new(
            seq,
            yard_core::tab_sync::ACTIVE_CLIENT_MOBILE,
        );
        self.active_sync.borrow_mut().pending =
            Some((address.clone(), stamp.clone(), Instant::now()));
        let active_client = stamp.client.clone();
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == agent_id {
                    a.active_seq = seq;
                    a.active_client = active_client.clone();
                }
            }
        });
        let host_work = host_id;
        let addr_work = address.clone();
        let stamp_value = stamp.encode();
        let st = self.clone();
        self.spawn_app(async move {
            let res = blocking(move || -> Result<(), String> {
                let client = core.hc_client_for(Some(&host_work))?;
                client.set_label(
                    &addr_work,
                    yard_core::tab_sync::ACTIVE_LABEL,
                    &stamp_value,
                )?;
                Ok(())
            })
            .await;
            if !matches!(res, Ok(Ok(()))) {
                let mut sync = st.active_sync.borrow_mut();
                if sync
                    .pending
                    .as_ref()
                    .is_some_and(|(a, s, _)| a == &address && s == &stamp)
                {
                    sync.pending = None;
                }
            }
        });
    }

    /// Follow a newer shared active session from another client (desktop or
    /// herdr-app) when the phone's session panel is visible.
    fn reconcile_shared_active(&self) {
        let Some((agent_id, address, stamp)) = self.shared_active_candidate() else {
            return;
        };
        {
            let mut sync = self.active_sync.borrow_mut();
            if let Some((pending_addr, pending_stamp, at)) = sync.pending.clone() {
                let candidate_rank = (stamp.seq, stamp.client.as_str());
                let pending_rank = (pending_stamp.seq, pending_stamp.client.as_str());
                if pending_addr == address && candidate_rank >= pending_rank {
                    sync.pending = None;
                    sync.last_remote = Some((address.clone(), stamp.clone()));
                    return;
                }
                if candidate_rank > pending_rank {
                    // Another client's newer write won the race.
                    sync.pending = None;
                } else if at.elapsed() < Duration::from_secs(8) {
                    return;
                } else {
                    sync.pending = None;
                }
            }
            if !self.agent_panel_active() {
                return;
            }
            if sync
                .last_remote
                .as_ref()
                .is_some_and(|(a, s)| a == &address && s == &stamp)
            {
                return;
            }
            if let Some((_, prev)) = &sync.last_remote {
                let prev_rank = (prev.seq, prev.client.as_str());
                let candidate_rank = (stamp.seq, stamp.client.as_str());
                if candidate_rank <= prev_rank {
                    // Ignore fallback to an older label after the newer session closed.
                    sync.last_remote = Some((address.clone(), stamp.clone()));
                    return;
                }
            }
            sync.last_remote = Some((address.clone(), stamp.clone()));
        }
        if self.active_agent_id.get_untracked() == agent_id
            && self.active_tab.get_untracked() == MobileTab::Agent
        {
            return;
        }
        let mode = self.panel_mode.get_untracked();
        self.active_sync.borrow_mut().suppress_publish = true;
        self.open_agent(&agent_id, mode);
        self.active_sync.borrow_mut().suppress_publish = false;
    }

    pub fn exit_agent(&self) {
        if self.runtime_available {
            dismiss_keyboard();
        }
        if !self.agent_always_visible() {
            self.stop_live_poll();
            self.stop_transcript_watch();
            self.close_terminal_session();
            self.terminal_compose_open.set(false);
        }
        self.active_tab.set(self.last_main_tab.get_untracked().to_mobile());
    }

    pub fn switch_main_tab(&self, tab: MainTab) {
        if self.runtime_available {
            dismiss_keyboard();
        }
        // On tablet the AgentPanel stays visible beside the sidebar; switching
        // sidebar tabs must not tear down its poll/terminal stream.
        if !self.agent_always_visible() {
            self.stop_live_poll();
            self.stop_transcript_watch();
            self.close_terminal_session();
            self.terminal_compose_open.set(false);
        }
        if tab != MainTab::Inbox && self.inbox_more_open.get_untracked() {
            self.inbox_more_open.set(false);
        }
        self.last_main_tab.set(tab);
        self.active_tab.set(tab.to_mobile());
    }

    pub fn set_panel_mode(&self, mode: PanelMode) {
        if self.panel_mode.get_untracked() == mode {
            return;
        }
        // Switching between Chat and Terminal must not leave the IME up over
        // the pane that just appeared.
        if self.runtime_available {
            dismiss_keyboard();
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
        // Refresh on both switches: entering Chat should immediately pick up a
        // transcript file that appeared while the Terminal pane was visible.
        if let Some(agent) = self.active_agent.get_untracked()
            && agent.is_live
        {
            self.refresh_live_agent(&agent.id, false);
        }
        if mode == PanelMode::Terminal {
            self.request_terminal_sync();
        } else {
            self.terminal_compose_open.set(false);
            self.close_terminal_session();
        }
    }

    /// Whether the Agent panel (and its Terminal pane) is currently on screen.
    pub fn terminal_surface_active(&self) -> bool {
        if self.active_tab.get_untracked() == MobileTab::Agent {
            return true;
        }
        if self.runtime_available {
            window().width.0 >= 700.0
        } else {
            false
        }
    }

    /// Detach the current terminal stream and reset terminal UI state. Safe to
    /// call when no attachment exists; invalidates in-flight attaches.
    pub fn close_terminal_session(&self) {
        self.clear_terminal_line_draft();
        self.terminal_attach_gen
            .set(self.terminal_attach_gen.get().wrapping_add(1));
        self.terminal_feed_gen
            .set(self.terminal_feed_gen.get().wrapping_add(1));
        self.terminal_attach_inflight.set(false);
        self.terminal_sync_pending.set(false);
        let target = self.terminal_target.borrow_mut().take();
        let session = self.terminal_session.borrow_mut().take();
        let had_session = session.is_some();
        if let Some(session) = session {
            // UI owns this concrete attachment; detaching it directly avoids
            // racing/replacing a newer attach cached under the same address.
            session.detach();
        }
        self.terminal_paste_mode.borrow_mut().reset();
        self.terminal_clear_pending.set(false);
        self.reset_terminal_failure();
        self.terminal_facts_sent.borrow_mut().take();
        self.terminal_status.set(TerminalStatus::Idle);
        if had_session || target.is_some() {
            self.terminal_reset_seq
                .update(|n| *n = n.wrapping_add(1));
        }
    }

    /// Detach the terminal stream while preserving the rendered screen for a
    /// silent reconnect. Unlike `close_terminal_session`, this never bumps
    /// `terminal_reset_seq`, so the VT emulator keeps its last screen until
    /// the new attachment replays fresh output.
    fn suspend_terminal_for_reconnect(&self) {
        self.terminal_attach_gen
            .set(self.terminal_attach_gen.get().wrapping_add(1));
        self.terminal_feed_gen
            .set(self.terminal_feed_gen.get().wrapping_add(1));
        self.terminal_attach_inflight.set(false);
        self.terminal_sync_pending.set(false);
        let target = self.terminal_target.borrow_mut().take();
        let session = self.terminal_session.borrow_mut().take();
        let had_terminal = session.is_some() || target.is_some();
        if let Some(session) = session {
            session.detach();
        }
        // Do NOT reset `terminal_retry_attempts` here: `handle_terminal_stream_loss`
        // calls this before scheduling the retry, and resetting it made every
        // loss retry at the 500ms base delay forever instead of backing off.
        self.terminal_facts_sent.borrow_mut().take();
        if had_terminal {
            self.terminal_status.set(TerminalStatus::Reconnecting);
        }
    }

    fn reset_terminal_failure(&self) {
        self.terminal_failed_key.borrow_mut().take();
        self.terminal_retry_at.borrow_mut().take();
        self.terminal_retry_attempts.set(0);
    }

    /// Show the non-blocking reconnect pill instead of a blank connecting
    /// screen when the host is offline/connecting or the network is down.
    fn mark_terminal_reconnecting(&self) {
        if matches!(
            self.terminal_status.get_untracked(),
            TerminalStatus::Idle | TerminalStatus::Connecting
        ) {
            self.terminal_status.set(TerminalStatus::Reconnecting);
        }
    }

    /// Coalesce attach/detach requests triggered from reactive effects so state
    /// writes happen in a spawned task rather than inside `effect(...)`.
    pub fn request_terminal_sync(&self) {
        if self.terminal_sync_pending.replace(true) {
            return;
        }
        if !self.runtime_available {
            self.terminal_sync_pending.set(false);
            self.ensure_terminal_attached();
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(0)).await;
            st.terminal_sync_pending.set(false);
            st.ensure_terminal_attached();
        });
    }

    /// Attach the active live terminal if Terminal mode is visible and the
    /// target is not already attached.
    pub fn ensure_terminal_attached(&self) {
        if self.app_lifecycle.get() == Lifecycle::Background
            || !self.terminal_surface_active()
            || self.panel_mode.get_untracked() != PanelMode::Terminal
        {
            return;
        }
        let Some(agent) = self.active_agent.get_untracked() else {
            return;
        };
        if !agent.is_live {
            return;
        }
        let Some((host, address)) = live_target(&agent) else {
            return;
        };
        if let Some(session) = self.terminal_session.borrow().clone() {
            let same = self
                .terminal_target
                .borrow()
                .as_ref()
                .is_some_and(|(h, a)| h == &host && a == &address);
            if same {
                match session.state() {
                    TerminalStreamState::Open => {
                        let (cols, rows) = self.terminal_size.get();
                        session.resize(cols, rows);
                        return;
                    }
                    TerminalStreamState::Closed { reason } => {
                        if !matches!(self.terminal_status.get_untracked(), TerminalStatus::Ended(_)) {
                            self.terminal_status.set(TerminalStatus::Ended(reason));
                        }
                        return;
                    }
                    TerminalStreamState::Lost => {
                        self.handle_terminal_stream_loss(
                            &host,
                            &address,
                            self.host_epoch(&host),
                        );
                        return;
                    }
                    TerminalStreamState::Detached => {
                        self.suspend_terminal_for_reconnect();
                    }
                }
            } else {
                self.close_terminal_session();
            }
        }
        if self.terminal_attach_inflight.get() {
            return;
        }
        let key = terminal_session_key(&host, &address);
        if self
            .terminal_failed_key
            .borrow()
            .as_ref()
            .is_some_and(|failed| failed == &key)
        {
            let now = Instant::now();
            let pending = self
                .terminal_retry_at
                .borrow()
                .is_some_and(|at| now < at);
            if pending {
                return;
            }
            self.terminal_failed_key.borrow_mut().take();
            self.terminal_retry_at.borrow_mut().take();
        }
        if !self.network_online.get() {
            self.mark_terminal_reconnecting();
            return;
        }
        let host_online = self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host && m.online && !m.connecting);
        if !host_online {
            self.mark_terminal_reconnecting();
            return;
        }
        if !self.runtime_available {
            return;
        }
        let Some(core) = core_io::core() else {
            self.terminal_status
                .set(TerminalStatus::Error("核心不可用".to_owned()));
            return;
        };
        let host_epoch = self.host_epoch(&host);
        let attach_gen = self.terminal_attach_gen.get().wrapping_add(1);
        self.terminal_attach_gen.set(attach_gen);
        self.terminal_attach_inflight.set(true);
        if self.terminal_status.get_untracked() != TerminalStatus::Reconnecting {
            self.terminal_status.set(TerminalStatus::Connecting);
        }
        let (cols, rows) = self.terminal_size.get();
        let display = self.terminal_display_facts();
        let display_text = display.to_string();
        let host_for = host.clone();
        let address_for = address.clone();
        let st = self.clone();
        self.spawn_app(async move {
            let res = blocking(
                move || -> Result<Arc<MobileTerminalSession>, (HostFailureKind, String)> {
                    match core.terminal_attach(
                        Some(&host_for),
                        &address_for,
                        cols,
                        rows,
                        2000,
                        display,
                    ) {
                        Ok(session) => Ok(session),
                        Err(err) => {
                            let kind = classify_host_failure(&core, &host_for, &err);
                            Err((kind, err))
                        }
                    }
                },
            )
            .await;
            let result = match res {
                Ok(inner) => inner,
                Err(err) => Err((
                    HostFailureKind::Channel,
                    format!("终端连接任务失败：{err}"),
                )),
            };
            if st.terminal_attach_gen.get() != attach_gen
                || !st.epoch_is_current(&host, host_epoch)
            {
                if let Ok(session) = result {
                    session.detach();
                }
                return;
            }
            st.terminal_attach_inflight.set(false);
            match result {
                Ok(session) => {
                    let still_wanted = st.app_lifecycle.get() == Lifecycle::Active
                        && st.network_online.get()
                        && st.terminal_surface_active()
                        && st.panel_mode.get_untracked() == PanelMode::Terminal
                        && st
                            .active_agent
                            .get_untracked()
                            .and_then(|agent| live_target(&agent))
                            .is_some_and(|(h, a)| h == host && a == address);
                    if !still_wanted {
                        session.detach();
                        return;
                    }
                    let (cur_cols, cur_rows) = st.terminal_size.get();
                    if (cur_cols, cur_rows) != (cols, rows) {
                        session.resize(cur_cols, cur_rows);
                    }
                    *st.terminal_target.borrow_mut() = Some((host, address));
                    *st.terminal_session.borrow_mut() = Some(Arc::clone(&session));
                    // Only clear the failure/backoff counter after the stream
                    // stays healthy for a few seconds; a connect-then-drop
                    // flap must keep backing off instead of resetting to 500ms.
                    if st.runtime_available {
                        let reset_st = st.clone();
                        st.spawn_app(async move {
                            timer(Duration::from_secs(5)).await;
                            if reset_st.terminal_attach_gen.get() == attach_gen
                                && reset_st
                                    .terminal_session
                                    .borrow()
                                    .as_ref()
                                    .is_some_and(|session| {
                                        session.state() == TerminalStreamState::Open
                                    })
                            {
                                reset_st.reset_terminal_failure();
                            }
                        });
                    } else {
                        st.reset_terminal_failure();
                    }
                    st.terminal_paste_mode.borrow_mut().reset();
                    *st.terminal_facts_sent.borrow_mut() = Some(display_text);
                    st.terminal_status.set(TerminalStatus::Attached);
                    // Keep the last screen visible until the first replayed
                    // bytes arrive, then clear + paint in one frame.
                    st.terminal_clear_pending.set(true);
                    st.start_terminal_feed(attach_gen, host_epoch, Arc::clone(&session));
                }
                Err((HostFailureKind::Transport, err)) => {
                    st.handle_host_transport_loss(&host, &err, false);
                }
                Err((HostFailureKind::Channel, err)) => {
                    let soft = is_connection_lost_error(&err) || is_timeout_error(&err);
                    let attempts = st.terminal_retry_attempts.get().saturating_add(1);
                    st.terminal_retry_attempts.set(attempts);
                    if soft && attempts >= 2 {
                        if let Some(core) = core_io::core() {
                            core.reset_hc_client(&host);
                        }
                    }
                    st.terminal_failed_key.borrow_mut().replace(key.clone());
                    if soft {
                        st.terminal_status.set(TerminalStatus::Reconnecting);
                    } else {
                        st.terminal_status.set(TerminalStatus::Error(err));
                    }
                    if soft || attempts <= 5 {
                        let delay = backoff_delay_jittered(
                            attempts.saturating_sub(1).min(SOFT_RETRY_ATTEMPT_CAP),
                            host_seed(&host),
                        );
                        st.terminal_retry_at
                            .borrow_mut()
                            .replace(Instant::now() + delay);
                        st.schedule_terminal_retry_timer(
                            host.clone(),
                            key.clone(),
                            host_epoch,
                            attach_gen,
                            delay,
                        );
                    }
                }
            }
        });
    }

    /// User-requested retry after an attach error or lost connection. Also
    /// reconnects the host from here when the SSH session is offline/paused,
    /// so the terminal page is self-sufficient.
    pub fn retry_terminal(&self) {
        self.reset_terminal_failure();
        self.suspend_terminal_for_reconnect();
        let target_host = self
            .active_agent
            .get_untracked()
            .and_then(|agent| live_target(&agent))
            .map(|(host, _)| host);
        if let Some(host) = target_host {
            let machine = self
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == host);
            if let Some(machine) = machine
                && machine.saved
            {
                self.auto_paused.borrow_mut().remove(&host);
                self.reset_reconnect(&host);
                let needs_connect = !machine.online || machine.connecting;
                if machine.connecting {
                    // Force a fresh attempt instead of waiting on a stuck
                    // in-flight connect worker.
                    self.bump_host_epoch(&host);
                    self.machines.update(|list| {
                        for m in list.iter_mut() {
                            if m.id == host {
                                m.connecting = false;
                            }
                        }
                    });
                }
                if needs_connect {
                    self.connect_and_sync_host_inner(&host, true);
                }
            }
        }
        if self.panel_mode.get_untracked() == PanelMode::Terminal {
            self.terminal_status.set(TerminalStatus::Reconnecting);
        }
        self.request_terminal_sync();
    }

    fn schedule_terminal_retry_timer(
        &self,
        host: String,
        key: String,
        host_epoch: u64,
        attach_gen: u64,
        delay: Duration,
    ) {
        if !self.runtime_available {
            return;
        }
        let retry_st = self.clone();
        self.spawn_app(async move {
            timer(delay + Duration::from_millis(20)).await;
            if retry_st.terminal_attach_gen.get() != attach_gen
                || !retry_st.epoch_is_current(&host, host_epoch)
            {
                return;
            }
            if retry_st
                .terminal_failed_key
                .borrow()
                .as_ref()
                .is_none_or(|failed| failed != &key)
            {
                return;
            }
            if retry_st.app_lifecycle.get() != Lifecycle::Active
                || !retry_st.network_online.get()
            {
                return;
            }
            retry_st.terminal_retry_at.borrow_mut().take();
            retry_st.request_terminal_sync();
        });
    }

    /// A terminal stream can die because its hc channel closed while SSH is
    /// still alive. Keep the last VT screen, pause input, and reattach over a
    /// fresh channel before escalating to a host reconnect.
    fn handle_terminal_stream_loss(&self, host: &str, address: &str, host_epoch: u64) {
        if !self.epoch_is_current(host, host_epoch) {
            return;
        }
        self.suspend_terminal_for_reconnect();
        let key = terminal_session_key(host, address);
        self.terminal_failed_key.borrow_mut().replace(key.clone());
        let attempts = self.terminal_retry_attempts.get().saturating_add(1);
        self.terminal_retry_attempts.set(attempts);
        let delay = backoff_delay_jittered(
            attempts.saturating_sub(1).min(SOFT_RETRY_ATTEMPT_CAP),
            host_seed(host),
        );
        self.terminal_retry_at
            .borrow_mut()
            .replace(Instant::now() + delay);
        let attach_gen = self.terminal_attach_gen.get();
        self.schedule_terminal_retry_timer(
            host.to_owned(),
            key,
            host_epoch,
            attach_gen,
            delay,
        );
    }

    fn start_terminal_feed(
        &self,
        attach_gen: u64,
        host_epoch: u64,
        session: Arc<MobileTerminalSession>,
    ) {
        if !self.runtime_available {
            return;
        }
        let feed_gen = self.terminal_feed_gen.get().wrapping_add(1);
        self.terminal_feed_gen.set(feed_gen);
        let st = self.clone();
        self.spawn_app(async move {
            loop {
                timer(Duration::from_millis(16)).await;
                if st.terminal_attach_gen.get() != attach_gen
                    || st.terminal_feed_gen.get() != feed_gen
                    || st.app_lifecycle.get() == Lifecycle::Background
                    || !st.network_online.get()
                {
                    break;
                }
                let (pending, state) = session.poll_snapshot();
                if pending > 0 {
                    st.terminal_feed_seq.update(|n| *n = n.wrapping_add(1));
                }
                match state {
                    TerminalStreamState::Open => {}
                    TerminalStreamState::Closed { reason } => {
                        st.terminal_status.set(TerminalStatus::Ended(reason));
                        break;
                    }
                    TerminalStreamState::Lost => {
                        let target = st.terminal_target.borrow().clone();
                        let Some((host, address)) = target else {
                            break;
                        };
                        if st.terminal_attach_gen.get() != attach_gen {
                            break;
                        }
                        if !st.epoch_is_current(&host, host_epoch) {
                            break;
                        }
                        st.handle_terminal_stream_loss(&host, &address, host_epoch);
                        break;
                    }
                    TerminalStreamState::Detached => {
                        if st.terminal_attach_gen.get() == attach_gen
                            && st.epoch_is_current(
                                &st.terminal_target
                                    .borrow()
                                    .as_ref()
                                    .map(|(host, _)| host.clone())
                                    .unwrap_or_default(),
                                host_epoch,
                            )
                        {
                            // Detached externally (e.g. host-level cleanup):
                            // keep the last screen and reattach silently when
                            // the host is still online.
                            st.reset_terminal_failure();
                            let host_online = st
                                .terminal_target
                                .borrow()
                                .as_ref()
                                .is_some_and(|(host, _)| {
                                    st.machines.get_untracked().iter().any(|m| {
                                        m.id == *host && m.online && !m.connecting
                                    })
                                });
                            st.suspend_terminal_for_reconnect();
                            if host_online {
                                st.terminal_status.set(TerminalStatus::Reconnecting);
                                st.request_terminal_sync();
                            } else {
                                st.terminal_status.set(TerminalStatus::Lost);
                            }
                        }
                        break;
                    }
                }
            }
        });
    }

    /// Report the grid size measured by `nsh-base::Terminal::on_resize`.
    pub fn on_terminal_resized(&self, cols: u32, rows: u32) {
        let next = (
            cols.clamp(1, 1000) as u16,
            rows.clamp(1, 500) as u16,
        );
        if self.terminal_size.replace(next) == next {
            return;
        }
        if let Some(session) = self.terminal_session.borrow().as_ref() {
            session.resize(next.0, next.1);
        } else if !self.terminal_attach_inflight.get() {
            self.request_terminal_sync();
        }
    }

    /// Feed user-typed/pasted bytes into the live attachment, applying
    /// Ctrl/Alt latches.
    pub fn send_terminal_input(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let Some(session) = self.terminal_session.borrow().clone() else {
            return;
        };
        let ctrl = self.ctrl_latched.get_untracked();
        let alt = self.alt_latched.get_untracked();
        if !ctrl && !alt {
            self.track_terminal_input(data);
            session.write(data);
            return;
        }
        self.ctrl_latched.set(false);
        self.alt_latched.set(false);
        self.clear_terminal_line_draft();
        let bytes = apply_terminal_latches(data, ctrl, alt);
        session.write(&bytes);
    }

    fn track_terminal_input(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(data);
        let mut draft = self.terminal_line_draft.get_untracked();
        advance_terminal_line_draft(&mut draft, &text);
        if self.terminal_line_draft.get_untracked() != draft {
            self.terminal_line_draft.set(draft);
        }
    }

    pub fn clear_terminal_line_draft(&self) {
        if !self.terminal_line_draft.get_untracked().is_empty() {
            self.terminal_line_draft.set(String::new());
        }
    }

    /// Accept an inline slash-command suggestion in Terminal mode: replace the
    /// tracked `/prefix` (if committed) with the full command, clear the
    /// hidden terminal input so its composition state matches, and keep focus.
    pub fn apply_terminal_suggestion(&self, command: &str, accepts_arg: bool) {
        let command = command.trim();
        if !command.starts_with('/') || command.chars().any(char::is_control) {
            return;
        }
        let Some(session) = self.terminal_session.borrow().clone() else {
            self.show_toast("终端尚未连接");
            return;
        };
        let draft = self.terminal_line_draft.get_untracked();
        let replace = draft.trim_start().starts_with('/')
            && !draft.chars().any(char::is_whitespace);
        let mut bytes = Vec::new();
        if replace {
            bytes.extend(std::iter::repeat_n(0x7f_u8, draft.chars().count()));
        }
        bytes.extend_from_slice(command.as_bytes());
        if accepts_arg {
            bytes.push(b' ');
        }
        session.write(&bytes);
        self.terminal_line_draft.set(String::new());
        self.terminal_clear_input_seq
            .update(|n| *n = n.wrapping_add(1));
        self.terminal_focus_seq.update(|n| *n = n.wrapping_add(1));
    }

    /// Feed emulator-generated query replies (DA/DSR/color queries) directly
    /// as automatic input, never through user latches or user-input framing.
    pub fn send_terminal_automatic_input(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let Some(session) = self.terminal_session.borrow().clone() else {
            return;
        };
        session.write_automatic(data);
    }

    /// Re-send display facts when theme/font changes on an attached terminal.
    pub fn sync_terminal_facts(&self) {
        let Some(session) = self.terminal_session.borrow().clone() else {
            return;
        };
        if session.state() != TerminalStreamState::Open {
            return;
        }
        let facts = self.terminal_display_facts();
        let text = facts.to_string();
        let changed = self
            .terminal_facts_sent
            .borrow()
            .as_deref()
            .is_none_or(|sent| sent != text);
        if changed {
            session.facts(&facts);
            *self.terminal_facts_sent.borrow_mut() = Some(text);
        }
    }

    /// Track DEC mode 2004 from output so paste can wrap when the program asked.
    pub fn observe_terminal_output(&self, bytes: &[u8]) {
        self.terminal_paste_mode.borrow_mut().feed(bytes);
    }

    /// Paste clipboard text into the live terminal (bracketed when enabled).
    pub fn send_terminal_paste(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.clear_terminal_line_draft();
        let Some(session) = self.terminal_session.borrow().clone() else {
            self.show_toast("终端尚未连接");
            return;
        };
        let bracketed = self.terminal_paste_mode.borrow().enabled;
        if bracketed {
            let mut payload = Vec::with_capacity(text.len() + 12);
            payload.extend_from_slice(b"\x1b[200~");
            payload.extend_from_slice(text.as_bytes());
            payload.extend_from_slice(b"\x1b[201~");
            session.write(&payload);
        } else {
            session.write(text.as_bytes());
        }
    }

    /// Read the clipboard off the UI thread and paste it into the terminal.
    pub fn paste_into_terminal(&self) {
        if !self.runtime_available {
            self.show_toast("当前环境无法读取剪贴板");
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            let text = clipboard_text().await;
            if text.is_empty() {
                st.show_toast("剪贴板没有文本");
                return;
            }
            st.send_terminal_paste(&text);
        });
    }

    /// Send the terminal compose sheet as one paste + Enter via `terminal.send`
    /// (the same path Chat uses; herdr-core handles bracketed paste safely).
    pub fn send_terminal_compose(&self, text: &str) {
        let payload = text.trim_end_matches(['\r', '\n']);
        if payload.trim().is_empty() {
            self.show_toast("请输入要发送到终端的内容");
            return;
        }
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        if !self.session_is_writable(&target) {
            return;
        }
        let Some((host_id, address)) = live_target(&target) else {
            self.show_toast("当前会话未连接到远端终端");
            return;
        };
        let Some(core) = core_io::core() else {
            self.show_toast("核心不可用，无法发送到终端");
            return;
        };
        let text_owned = payload.to_owned();
        let draft_for_retry = text_owned.clone();
        let target_id = target.id.clone();
        let host_epoch = self.host_epoch(&host_id);
        let host_for_work = host_id.clone();
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_for_work))?;
            client.send(&address, &text_owned)?;
            Ok(())
        };
        self.terminal_compose_open.set(false);
        self.clear_terminal_compose_draft_for(&target_id);
        self.clear_terminal_line_draft();
        self.terminal_focus_seq
            .update(|n| *n = n.wrapping_add(1));
        self.run_background(work, move |st, result| {
            if let Err(err) = result {
                if is_ssh_transport_lost_error(&err) && st.epoch_is_current(&host_id, host_epoch) {
                    st.handle_host_transport_loss(&host_id, &err, false);
                }
                let draft_retry = draft_for_retry.clone();
                st.terminal_compose_drafts.update(|map| {
                    map.insert(target_id.clone(), draft_retry);
                });
                if st.active_agent_id.get_untracked() == target_id
                    && st.panel_mode.get_untracked() == PanelMode::Terminal
                    && st.terminal_surface_active()
                    && st.app_lifecycle.get() != Lifecycle::Background
                {
                    st.terminal_compose_open.set(true);
                }
                st.show_toast(format!("发送到终端失败：{err}"));
            }
        });
    }

    /// Close the terminal compose sheet and give keyboard focus back to the terminal.
    pub fn close_terminal_compose(&self) {
        if !self.terminal_compose_open.get_untracked() {
            return;
        }
        self.terminal_compose_open.set(false);
        self.terminal_focus_seq
            .update(|n| *n = n.wrapping_add(1));
    }

    fn terminal_display_facts(&self) -> serde_json::Value {
        let p = self.palette.get_untracked();
        let font = self.term_font_size.get_untracked().max(8.0);
        let hex = |color: Hsla| -> String {
            let rgba = color.to_rgb();
            format!(
                "#{:02x}{:02x}{:02x}",
                (rgba.r.clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgba.g.clamp(0.0, 1.0) * 255.0).round() as u8,
                (rgba.b.clamp(0.0, 1.0) * 255.0).round() as u8
            )
        };
        serde_json::json!({
            "fg": hex(p.foreground),
            "bg": hex(p.island),
            "cursor": hex(p.primary),
            "cell": [
                (font * 0.6).round().max(1.0) as u32,
                (font * 1.55).round().max(1.0) as u32,
            ]
        })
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
        if !self.session_is_writable(&agent) {
            return;
        }
        let new_pinned = !agent.pinned;
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == id {
                    a.pinned = new_pinned;
                }
            }
        });
        self.mark_cache_dirty();
        let Some((host_id, address)) = live_target(&agent) else {
            return;
        };
        let Some(core) = core_io::core() else {
            self.show_toast(if new_pinned { "已置顶" } else { "已取消置顶" });
            return;
        };
        let id_owned = id.to_owned();
        let host_for_err = host_id.clone();
        let host_epoch = self.host_epoch(&host_id);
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
                if is_ssh_transport_lost_error(&err)
                    && st.epoch_is_current(&host_for_err, host_epoch)
                {
                    st.handle_host_transport_loss(&host_for_err, &err, false);
                }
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
        if !self.session_is_writable(&agent) {
            return;
        }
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
        self.mark_cache_dirty();
        let Some((host_id, address)) = live_target(&agent) else {
            self.show_toast("已标记为未读（herdr.seen）");
            return;
        };
        let Some(core) = core_io::core() else {
            self.show_toast("已标记为未读（herdr.seen）");
            return;
        };
        let id_owned = id.to_owned();
        let host_for_err = host_id.clone();
        let host_epoch = self.host_epoch(&host_id);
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
                if is_ssh_transport_lost_error(&err)
                    && st.epoch_is_current(&host_for_err, host_epoch)
                {
                    st.handle_host_transport_loss(&host_for_err, &err, false);
                }
            }
        });
    }

    fn session_scoped_key(&self, id: &str) -> String {
        let agent = self.active_agent_id.get();
        if agent.is_empty() {
            id.to_owned()
        } else {
            format!("{agent}\u{1f}{id}")
        }
    }

    fn session_scoped_key_untracked(&self, id: &str) -> String {
        let agent = self.active_agent_id.get_untracked();
        if agent.is_empty() {
            id.to_owned()
        } else {
            format!("{agent}\u{1f}{id}")
        }
    }

    pub fn thought_is_open(&self, id: &str, default_open: bool) -> bool {
        let key = self.session_scoped_key(id);
        self.thought_overrides
            .with(|map| map.get(&key).copied().unwrap_or(default_open))
    }

    pub fn thought_is_open_untracked(&self, id: &str, default_open: bool) -> bool {
        let key = self.session_scoped_key_untracked(id);
        self.thought_overrides
            .with_untracked(|map| map.get(&key).copied().unwrap_or(default_open))
    }

    pub fn toggle_thought(&self, id: &str, default_open: bool) {
        let key = self.session_scoped_key_untracked(id);
        self.thought_overrides.update(|map| {
            let open = map.get(&key).copied().unwrap_or(default_open);
            map.insert(key, !open);
        });
    }

    pub fn minimal_group_is_open(&self, key: &str) -> bool {
        let key = self.session_scoped_key(key);
        self.minimal_expanded_groups.with(|set| set.contains(&key))
    }

    pub fn minimal_group_is_open_untracked(&self, key: &str) -> bool {
        let key = self.session_scoped_key_untracked(key);
        self.minimal_expanded_groups
            .with_untracked(|set| set.contains(&key))
    }

    pub fn toggle_minimal_group(&self, key: &str) {
        let key = self.session_scoped_key_untracked(key);
        self.minimal_expanded_groups.update(|set| {
            if !set.remove(&key) {
                set.insert(key);
            }
        });
    }

    /// Chat compose draft for a specific session (isolated per session).
    pub fn compose_draft_for(&self, agent_id: &str) -> String {
        self.compose_drafts
            .get()
            .get(agent_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Reactive Chat compose draft for the currently active session.
    pub fn active_compose_draft(&self) -> String {
        let id = self.active_agent_id.get();
        self.compose_drafts
            .get()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn active_compose_draft_now(&self) -> String {
        let id = self.active_agent_id.get_untracked();
        self.compose_drafts
            .get_untracked()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_active_compose_draft(&self, text: &str) {
        let id = self.active_agent_id.get_untracked();
        if id.is_empty() {
            return;
        }
        let text = text.to_owned();
        self.compose_drafts.update(|map| {
            if text.is_empty() {
                map.remove(&id);
            } else {
                map.insert(id.clone(), text);
            }
        });
    }

    pub fn set_compose_draft_for(&self, agent_id: &str, text: &str) {
        if agent_id.is_empty() {
            return;
        }
        let text = text.to_owned();
        self.compose_drafts.update(|map| {
            if text.is_empty() {
                map.remove(agent_id);
            } else {
                map.insert(agent_id.to_owned(), text);
            }
        });
    }

    pub fn clear_compose_draft_for(&self, agent_id: &str) {
        self.compose_drafts.update(|map| {
            map.remove(agent_id);
        });
    }

    /// Terminal compose draft for a specific session (isolated per session).
    pub fn terminal_compose_draft_for(&self, agent_id: &str) -> String {
        self.terminal_compose_drafts
            .get()
            .get(agent_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn active_terminal_compose_draft(&self) -> String {
        let id = self.active_agent_id.get();
        self.terminal_compose_drafts
            .get()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn active_terminal_compose_draft_now(&self) -> String {
        let id = self.active_agent_id.get_untracked();
        self.terminal_compose_drafts
            .get_untracked()
            .get(&id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_active_terminal_compose_draft(&self, text: &str) {
        let id = self.active_agent_id.get_untracked();
        if id.is_empty() {
            return;
        }
        let text = text.to_owned();
        self.terminal_compose_drafts.update(|map| {
            if text.is_empty() {
                map.remove(&id);
            } else {
                map.insert(id.clone(), text);
            }
        });
    }

    pub fn clear_terminal_compose_draft_for(&self, agent_id: &str) {
        self.terminal_compose_drafts.update(|map| {
            map.remove(agent_id);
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
        diff: Option<String>,
        prefer_diff: bool,
    ) {
        let norm_path = |raw: &str| {
            raw.replace('\\', "/")
                .trim()
                .trim_start_matches("./")
                .to_owned()
        };
        let matched_file_id = file_id.as_ref().and_then(|fid| {
            let target = norm_path(fid);
            self.changed_files.get_untracked().into_iter().find(|f| {
                if f.id == *fid {
                    return true;
                }
                let fp = norm_path(&f.path);
                fp == target || (!target.is_empty() && target.ends_with(&format!("/{fp}")))
            })
        }).map(|f| f.id);
        let has_file = matched_file_id.is_some();
        let has_inline_diff = diff.as_deref().is_some_and(|d| !d.trim().is_empty());
        let has_fallback_diff = crate::ui::detail_drawer::extract_diff_from_tool_payload(&output)
            .is_some();
        let has_any_diff = has_file || has_inline_diff || has_fallback_diff;
        let tab = if has_any_diff && prefer_diff {
            ToolDetailTab::Diff
        } else {
            ToolDetailTab::Output
        };
        if let Some(ref fid) = matched_file_id {
            self.active_diff_file_id.set(fid.clone());
        }
        self.detail_drawer_item.set(Some(ToolDetailItem {
            id,
            name,
            summary,
            output,
            status,
            diff_stats,
            file_id: matched_file_id.or(file_id),
            diff,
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
        let active = self.active_agent_id.get_untracked();
        if !active.is_empty() {
            self.resolve_context_window_for_agent(&active);
        }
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
        if !agent.is_live || AgentCliKind::from_hint(agent.app_hint.as_deref()).is_none() {
            self.model_list.set(ModelListState::default());
            return;
        }
        self.load_model_list_for(&agent, force);
    }

    fn load_model_list_for(&self, agent: &AgentSession, force: bool) {
        let Some(kind) = AgentCliKind::from_hint(agent.app_hint.as_deref()) else {
            return;
        };
        if agent.stale {
            self.model_list.set(ModelListState {
                agent_id: agent.id.clone(),
                kind: Some(kind),
                loading: false,
                loaded: true,
                models: Vec::new(),
                error: Some("主机离线，正在显示缓存内容，重连后可切换模型".to_owned()),
            });
            return;
        }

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
                let models = claude_alias_models();
                self.model_list.set(ModelListState {
                    agent_id: agent.id.clone(),
                    kind: Some(kind),
                    loading: false,
                    loaded: true,
                    models,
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
        let Some((host_id, _address)) = live_target(agent) else {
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
        let host_for_work = host_id.clone();
        let host_for_apply = host_id;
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
                    st.model_catalogs
                        .borrow_mut()
                        .insert(model_catalog_key(&host_for_apply, kind), models.clone());
                    st.apply_model_catalog_to_agents(&host_for_apply, kind, &models);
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

    /// Apply a freshly loaded model catalog to any live sessions on `host_id`
    /// whose transcript reported a model but no context window.
    fn apply_model_catalog_to_agents(
        &self,
        host_id: &str,
        kind: AgentCliKind,
        models: &[AgentModelOption],
    ) {
        let has_match = self.agents.with_untracked(|list| {
            list.iter().any(|agent| {
                agent.is_live
                    && agent.machine_id.as_deref() == Some(host_id)
                    && AgentCliKind::from_hint(agent.app_hint.as_deref()) == Some(kind)
                    && agent.context_usage.as_ref().is_some_and(|usage| {
                        usage.used_tokens > 0
                            && usage.window_tokens.is_none()
                            && usage
                                .model
                                .as_deref()
                                .and_then(|model| resolve_model_context_window(models, model))
                                .is_some()
                    })
            })
        });
        if !has_match {
            return;
        }
        let mut changed_ids = Vec::new();
        self.agents.update(|list| {
            for agent in list.iter_mut() {
                if !agent.is_live
                    || agent.machine_id.as_deref() != Some(host_id)
                    || AgentCliKind::from_hint(agent.app_hint.as_deref()) != Some(kind)
                {
                    continue;
                }
                let Some(usage) = agent.context_usage.as_mut() else {
                    continue;
                };
                if usage.used_tokens == 0 || usage.window_tokens.is_some() {
                    continue;
                }
                let Some(model) = usage.model.as_deref() else {
                    continue;
                };
                let Some(window) = resolve_model_context_window(models, model) else {
                    continue;
                };
                usage.window_tokens = Some(window);
                changed_ids.push(agent.id.clone());
            }
        });
        if !changed_ids.is_empty() {
            self.mark_cache_dirty();
        }
    }

    fn set_agent_context_window(&self, agent_id: &str, window_tokens: u64) {
        let needs = self.agents.with_untracked(|list| {
            list.iter().any(|agent| {
                agent.id == agent_id
                    && agent.context_usage.as_ref().is_some_and(|usage| {
                        usage.used_tokens > 0 && usage.window_tokens.is_none()
                    })
            })
        });
        if !needs {
            return;
        }
        let mut changed = false;
        self.agents.update(|list| {
            for agent in list.iter_mut() {
                if agent.id != agent_id {
                    continue;
                }
                if let Some(usage) = agent.context_usage.as_mut()
                    && usage.used_tokens > 0
                    && usage.window_tokens.is_none()
                {
                    usage.window_tokens = Some(window_tokens);
                    changed = true;
                }
            }
        });
        if changed {
            self.mark_cache_dirty();
        }
    }

    /// Resolve a missing context-window percentage from the cached CLI model
    /// catalog, probing the catalog once per host/model when needed.
    fn resolve_context_window_for_agent(&self, agent_id: &str) {
        let Some(agent) = self.agents.with_untracked(|list| {
            list.iter()
                .find(|agent| agent.id == agent_id)
                .map(AgentSession::runtime_clone)
        }) else {
            return;
        };
        if !agent.is_live || agent.stale {
            return;
        }
        let Some(usage) = agent.context_usage.as_ref() else {
            return;
        };
        if usage.used_tokens == 0 || usage.window_tokens.is_some() {
            return;
        }
        let Some(model) = usage
            .model
            .as_deref()
            .map(str::trim)
            .filter(|model| !model.is_empty())
        else {
            return;
        };
        let Some(kind) = AgentCliKind::from_hint(agent.app_hint.as_deref()) else {
            return;
        };
        let Some(host_id) = agent.machine_id.clone() else {
            return;
        };
        let key = model_catalog_key(&host_id, kind);
        if let Some(models) = self.model_catalogs.borrow().get(&key).cloned() {
            if let Some(window) = resolve_model_context_window(&models, model) {
                self.set_agent_context_window(agent_id, window);
            }
            return;
        }
        if self.active_agent_id.get_untracked() != agent_id {
            return;
        }
        if kind.models_command().is_none()
            || !self.runtime_available
            || core_io::core().is_none()
            || !self.host_is_online(&host_id)
        {
            return;
        }
        let attempt_key = format!("{host_id}\u{1f}{}", model.to_ascii_lowercase());
        {
            let mut attempts = self.model_window_attempts.borrow_mut();
            let now = Instant::now();
            if attempts
                .get(&attempt_key)
                .is_some_and(|at| now.duration_since(*at) < Duration::from_millis(MODEL_WINDOW_RETRY_MS))
            {
                return;
            }
            attempts.insert(attempt_key, now);
        }
        self.load_model_list_for(&agent, false);
    }

    fn host_is_online(&self, host_id: &str) -> bool {
        self.machines.with_untracked(|list| {
            list.iter()
                .any(|m| m.id == host_id && m.online && !m.connecting)
        })
    }

    /// Cached sessions from an offline host stay browsable but must not accept
    /// write actions until the supervisor reconnects.
    fn session_is_writable(&self, target: &AgentSession) -> bool {
        if !target.is_live {
            return true;
        }
        let online = target
            .machine_id
            .as_deref()
            .is_some_and(|host_id| self.host_is_online(host_id));
        if online && !target.stale {
            true
        } else {
            self.show_toast("主机离线，正在显示缓存内容，重连后可操作");
            false
        }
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
        if !self.session_is_writable(&target) {
            return false;
        }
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
        let host_for_err = host_id.clone();
        let host_epoch = self.host_epoch(&host_id);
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
                if is_ssh_transport_lost_error(&err)
                    && st.epoch_is_current(&host_for_err, host_epoch)
                {
                    st.handle_host_transport_loss(&host_for_err, &err, false);
                }
            }
        });
        true
    }

    pub fn send_message(&self, text: &str) {
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        self.send_message_to(target, text, true);
    }

    /// Immediate send (idle turn start, or "引导" steer while working).
    pub fn send_message_to(&self, target: AgentSession, text: &str, clear_draft: bool) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        if !self.session_is_writable(&target) {
            return;
        }
        let n = self.next_seq();
        let msg_id = format!("u-{n}");
        let reply_id = format!("r-{}", n + 1);
        let target_id = target.id.clone();
        let trimmed_owned = trimmed.to_owned();
        // Optimistic user messages use the phone's local timezone (same as
        // transcript timestamps), not UTC.
        let time = chrono::Local::now().format("%H:%M").to_string();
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
        if target.is_live {
            self.mark_session_dirty(&target_id);
            self.mark_cache_dirty();
        }
        if clear_draft {
            self.clear_compose_draft_for(&target_id);
        }
        if self.active_agent_id.get_untracked() == target_id {
            self.chat_scroll_to_end_seq.update(|n| *n = n.wrapping_add(1));
        }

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
            let host_for_err = host_id.clone();
            let host_epoch = self.host_epoch(&host_id);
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
                    st.mark_cache_dirty();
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
                    st.mark_session_dirty(&id_for_apply);
                    st.mark_cache_dirty();
                    st.show_toast(format!("发送失败：{err}"));
                    if is_ssh_transport_lost_error(&err)
                        && st.epoch_is_current(&host_for_err, host_epoch)
                    {
                        st.handle_host_transport_loss(&host_for_err, &err, false);
                    }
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

    /// Sends the composer draft using the resolved working-state behavior.
    /// `alternate` is the long-press action (the opposite of the setting).
    pub fn submit_composer(&self, text: &str, alternate: bool) {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return;
        }
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        if !self.session_is_writable(&target) {
            return;
        }
        let display = {
            let machines = self.machines.get_untracked();
            let machine = crate::session_status::machine_for_agent(&machines, &target);
            crate::session_status::resolve(&target, machine)
        };
        if display == SessionDisplayState::Working {
            let mode = self.compose_send_mode.get_untracked();
            let action = if alternate { mode.alternate() } else { mode };
            match action {
                ComposeSendMode::Queue => {
                    let prompt_id = format!("q-{}", self.next_seq());
                    self.queued_prompts.update(|map| {
                        map.entry(target.id.clone()).or_default().push(QueuedPrompt {
                            id: prompt_id,
                            text: trimmed.to_owned(),
                        });
                    });
                    self.clear_compose_draft_for(&target.id);
                    self.show_toast("已加入排队，当前回合结束后自动发送");
                }
                ComposeSendMode::Steer => {
                    self.send_message_to(target, trimmed, true);
                }
            }
        } else {
            self.send_message_to(target, trimmed, true);
        }
        // The agent's answer is what the user reads next, not the composer:
        // hide the IME so the transcript takes the full screen. Tapping the
        // input again reopens it.
        dismiss_ime_if_visible();
    }

    pub fn remove_queued_prompt(&self, agent_id: &str, prompt_id: &str) {
        let mut map = self.queued_prompts.get_untracked();
        if let Some(list) = map.get_mut(agent_id) {
            list.retain(|p| p.id != prompt_id);
            if list.is_empty() {
                map.remove(agent_id);
            }
        }
        self.queued_prompts.set(map);
    }

    /// Sends one queued prompt immediately (steer while working, or normal send
    /// when the turn already ended).
    pub fn send_queued_prompt_now(&self, agent_id: &str, prompt_id: &str) {
        let mut map = self.queued_prompts.get_untracked();
        let mut text: Option<String> = None;
        if let Some(list) = map.get_mut(agent_id) {
            if let Some(pos) = list.iter().position(|p| p.id == prompt_id) {
                text = Some(list.remove(pos).text);
            }
            if list.is_empty() {
                map.remove(agent_id);
            }
        }
        self.queued_prompts.set(map);
        let Some(text) = text else {
            return;
        };
        let Some(target) = self
            .agents
            .get_untracked()
            .into_iter()
            .find(|a| a.id == agent_id)
        else {
            return;
        };
        self.send_message_to(target, &text, false);
        dismiss_ime_if_visible();
    }

    /// Dispatches the next queued prompt for sessions on `host_id` that have
    /// finished their current turn (Done / Idle). Blocked sessions wait for
    /// approval; offline/reconnecting sessions wait for reconnect.
    fn dispatch_queued_prompts(&self, host_id: &str) {
        let mut map = self.queued_prompts.get_untracked();
        if map.is_empty() {
            return;
        }
        let agents = self.agents.get_untracked();
        let machines = self.machines.get_untracked();
        let mut next: Vec<(AgentSession, String)> = Vec::new();
        let now = Instant::now();
        let mut dispatch_at = self.queue_dispatch_at.borrow_mut();
        for agent in agents
            .iter()
            .filter(|a| a.machine_id.as_deref() == Some(host_id))
        {
            let machine = crate::session_status::machine_for_agent(&machines, agent);
            let display = crate::session_status::resolve(agent, machine);
            if !matches!(
                display,
                SessionDisplayState::Done | SessionDisplayState::Idle
            ) {
                continue;
            }
            if dispatch_at
                .get(&agent.id)
                .is_some_and(|at| now.duration_since(*at) < Duration::from_secs(3))
            {
                continue;
            }
            if let Some(list) = map.get_mut(&agent.id) {
                if !list.is_empty() {
                    let prompt = list.remove(0);
                    dispatch_at.insert(agent.id.clone(), now);
                    next.push((agent.clone(), prompt.text));
                }
            }
        }
        drop(dispatch_at);
        map.retain(|_, v| !v.is_empty());
        if next.is_empty() {
            return;
        }
        self.queued_prompts.set(map);
        for (agent, text) in next {
            self.send_message_to(agent, &text, false);
        }
    }

    /// Stops the active agent turn (`terminal.interrupt`, falling back to
    /// ctrl+c). Keeps queued follow-ups; they dispatch after the turn ends.
    pub fn stop_active_agent(&self) {
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        if !self.session_is_writable(&target) {
            return;
        }
        let target_id = target.id.clone();
        if let Some((host_id, address)) = live_target(&target) {
            let Some(core) = core_io::core() else {
                self.show_toast("核心不可用，无法停止任务");
                return;
            };
            self.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == target_id {
                        a.summary = "已请求停止…".to_owned();
                        a.updated_at = "now".to_owned();
                        a.last_activity_ms = now_epoch_ms();
                    }
                }
            });
            self.mark_cache_dirty();
            self.show_toast("已请求停止当前任务");
            let host_epoch = self.host_epoch(&host_id);
            let id_for_apply = target_id.clone();
            let host_for_err = host_id.clone();
            let work = move || -> Result<(), String> {
                let client = core.hc_client_for(Some(&host_id))?;
                match client.interrupt(&address) {
                    Ok(_) => Ok(()),
                    Err(err) => client
                        .keys_name(&address, "ctrl+c")
                        .map(|_| ())
                        .map_err(|fallback| {
                            format!("{err}; 兜底 ctrl+c 失败：{fallback}")
                        }),
                }
            };
            self.run_background(work, move |st, result| match result {
                Ok(()) => {
                    st.show_toast("已停止");
                    st.refresh_live_agent(&id_for_apply, false);
                }
                Err(err) => {
                    st.show_toast(format!("停止失败：{err}"));
                    if is_ssh_transport_lost_error(&err)
                        && st.epoch_is_current(&host_for_err, host_epoch)
                    {
                        st.handle_host_transport_loss(&host_for_err, &err, false);
                    }
                }
            });
            return;
        }
        // Demo / preview session.
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == target_id {
                    a.status = AgentStatus::Idle;
                    a.summary = "已停止".to_owned();
                    a.updated_at = "now".to_owned();
                    a.last_activity_ms = now_epoch_ms();
                }
            }
        });
        self.show_toast("已停止");
    }

    pub fn respond_approval(&self, allow: bool) {
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        if !self.session_is_writable(&target) {
            return;
        }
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
            self.mark_cache_dirty();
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
            let host_for_err = host_id.clone();
            let host_epoch = self.host_epoch(&host_id);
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
                    if is_ssh_transport_lost_error(&err)
                        && st.epoch_is_current(&host_for_err, host_epoch)
                    {
                        st.handle_host_transport_loss(&host_for_err, &err, false);
                    }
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
        if key == "输入" {
            self.ctrl_latched.set(false);
            self.alt_latched.set(false);
            self.terminal_compose_open.set(true);
            return;
        }
        if key == "粘贴" {
            self.ctrl_latched.set(false);
            self.alt_latched.set(false);
            self.clear_terminal_line_draft();
            self.paste_into_terminal();
            return;
        }
        self.clear_terminal_line_draft();
        let Some(target) = self.active_agent.get_untracked() else {
            return;
        };
        if !self.session_is_writable(&target) {
            return;
        }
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
            let hc_key = hc_key_name(key, ctrl, alt);
            let interrupt = hc_key == "ctrl+c" || key == "^C";
            let Some(core) = core_io::core() else {
                self.show_toast("核心不可用，无法发送按键");
                return;
            };
            let host_for_err = host_id.clone();
            let host_epoch = self.host_epoch(&host_id);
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
                Err(err) => {
                    st.show_toast(format!("发送按键失败：{err}"));
                    if is_ssh_transport_lost_error(&err)
                        && st.epoch_is_current(&host_for_err, host_epoch)
                    {
                        st.handle_host_transport_loss(&host_for_err, &err, false);
                    }
                }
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
            default_host_name(clean_host)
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

    /// Opens the rename sheet for a saved host, prefilled with its current name.
    pub fn open_rename_host(&self, id: &str) {
        let Some(m) = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id)
        else {
            return;
        };
        self.rename_host_id.set(m.id);
        self.rename_host_name.set(m.name);
        self.rename_host_host.set(m.host);
        self.rename_host_port.set(m.port.to_string());
        self.rename_host_user.set(m.user);
        self.rename_host_open.set(true);
    }

    /// Persists edited host info (name, SSH host, port, user) to `hosts.json`.
    /// Changing the endpoint drops the old connection/sessions and reconnects.
    pub fn save_host_rename(&self) {
        let id = self.rename_host_id.get_untracked();
        if id.trim().is_empty() {
            self.rename_host_open.set(false);
            return;
        }
        let Some(m) = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == id)
        else {
            self.rename_host_open.set(false);
            return;
        };
        let raw_name = self.rename_host_name.get_untracked();
        let raw_host = self.rename_host_host.get_untracked();
        let raw_port = self.rename_host_port.get_untracked();
        let raw_user = self.rename_host_user.get_untracked();
        let host = raw_host.trim().to_owned();
        if host.is_empty() || host.chars().any(char::is_whitespace) {
            self.show_toast("请输入有效的 SSH 地址");
            return;
        }
        let port = match raw_port.trim() {
            "" => 22,
            value => match value.parse::<u16>() {
                Ok(port) if port > 0 => port,
                _ => {
                    self.show_toast("端口必须是 1 到 65535 的整数");
                    return;
                }
            },
        };
        let user = {
            let trimmed = raw_user.trim();
            if trimmed.is_empty() {
                "root".to_owned()
            } else {
                trimmed.to_owned()
            }
        };
        let trimmed_name = raw_name.trim();
        let new_name = if trimmed_name.is_empty() {
            default_host_name(&host)
        } else {
            trimmed_name.to_owned()
        };
        let endpoint_changed = host != m.host || port != m.port || user != m.user;
        let name_changed = new_name != m.name;
        if !endpoint_changed && !name_changed {
            self.rename_host_open.set(false);
            return;
        }
        let old_name = m.name.clone();
        let host_port_changed = host != m.host || port != m.port;
        let fingerprint = if host_port_changed {
            String::new()
        } else {
            m.fingerprint.clone()
        };

        if self.core_status.core_available
            && let Some(core) = core_io::core()
            && let Some(mut cfg) = core.hosts().get(&id)
        {
            cfg.name = new_name.clone();
            cfg.host = host.clone();
            cfg.port = port;
            cfg.user = user.clone();
            if host_port_changed {
                cfg.fingerprint.clear();
                core.clear_windows_host_cache(&id);
            }
            if let Err(err) = core.hosts().update(cfg) {
                self.show_toast(format!("保存主机信息失败：{err}"));
                return;
            }
        }

        let can_reconnect = endpoint_changed
            && m.saved
            && self.core_status.core_available;
        if endpoint_changed {
            self.bump_host_epoch(&id);
            self.event_versions.borrow_mut().remove(&id);
            self.event_loss_handled.borrow_mut().remove(&id);
            self.event_retry_at.borrow_mut().remove(&id);
            self.event_attach_attempts.borrow_mut().remove(&id);
            self.auto_paused.borrow_mut().remove(&id);
            self.remove_live_sessions_for_host(&id);
            if !can_reconnect
                && let Some(core) = core_io::core()
            {
                let id_bg = id.clone();
                if self.runtime_available {
                    self.spawn_app(async move {
                        let _ = blocking(move || core.disconnect_host(Some(&id_bg))).await;
                    });
                } else {
                    let _ = core.disconnect_host(Some(&id_bg));
                }
            }
        }

        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == id {
                    m.name = new_name.clone();
                    m.host = host.clone();
                    m.port = port;
                    m.user = user.clone();
                    if endpoint_changed {
                        m.online = false;
                        m.connecting = false;
                        m.active_agents = 0;
                        m.latency_ms = None;
                        m.tofu_mismatch = None;
                        m.fingerprint = fingerprint.clone();
                        m.last_error = Some("主机信息已修改".to_owned());
                        m.last_seen = "已修改".to_owned();
                    }
                }
            }
        });
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.machine_id.as_deref() == Some(id.as_str()) || a.machine_name == old_name {
                    a.machine_name = new_name.clone();
                }
            }
        });
        self.mark_cache_dirty();
        self.rename_host_open.set(false);
        if can_reconnect {
            self.show_toast(format!("已保存主机信息，正在重连 {new_name}…"));
            self.connect_and_sync_host(&id);
        } else if endpoint_changed {
            self.show_toast(format!("已保存主机信息：{new_name}"));
        } else {
            self.show_toast(format!("已保存主机信息：{new_name}"));
        }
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
        self.bump_host_epoch(id);
        // Pause auto-reconnect and clear retry state synchronously so the
        // supervisor cannot start a new connect during the async delete.
        self.auto_paused.borrow_mut().insert(id.to_owned());
        self.retry_at.borrow_mut().remove(id);
        self.last_sync.borrow_mut().remove(id);
        self.sync_fail_attempts.borrow_mut().remove(id);
        self.event_versions.borrow_mut().remove(id);
        self.event_loss_handled.borrow_mut().remove(id);
        self.event_retry_at.borrow_mut().remove(id);
        self.event_attach_attempts.borrow_mut().remove(id);
        if self.terminal_host_active(id) {
            self.exit_agent_terminal_only();
        }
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
                        st.auto_paused.borrow_mut().remove(&id_for_apply);
                        st.connect_attempts.borrow_mut().remove(&id_for_apply);
                        st.retry_at.borrow_mut().remove(&id_for_apply);
                        st.note_host_offline(&id_for_apply);
                        st.last_sync.borrow_mut().remove(&id_for_apply);
                        st.refresh_machines();
                        st.mark_cache_dirty();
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
        self.auto_paused.borrow_mut().remove(id);
        self.connect_attempts.borrow_mut().remove(id);
        self.retry_at.borrow_mut().remove(id);
        self.note_host_offline(id);
        self.clear_host_chat_syncing(id);
        self.last_sync.borrow_mut().remove(id);
        self.mark_cache_dirty();
        self.show_toast(format!("已移除主机 {name}"));
    }

    pub fn locale(&self) -> crate::i18n::Locale {
        let pref = self.locale_pref.get();
        let sys_tag = if self.runtime_available {
            nsh_core::element::locale_settings()
                .languages
                .first()
                .as_str()
                .to_owned()
        } else {
            String::new()
        };
        crate::i18n::resolve_locale(pref, &sys_tag)
    }

    pub fn locale_untracked(&self) -> crate::i18n::Locale {
        let pref = self.locale_pref.get_untracked();
        let sys_tag = if self.runtime_available {
            nsh_core::element::locale_settings()
                .languages
                .first()
                .as_str()
                .to_owned()
        } else {
            String::new()
        };
        crate::i18n::resolve_locale(pref, &sys_tag)
    }

    pub fn t(&self, key: &'static str) -> &'static str {
        crate::i18n::tr(self.locale(), key)
    }

    pub fn t_untracked(&self, key: &'static str) -> &'static str {
        crate::i18n::tr(self.locale_untracked(), key)
    }

    pub fn tf(&self, key: &'static str, args: &[(&str, &str)]) -> String {
        crate::i18n::tr_fmt(self.locale(), key, args)
    }

    pub fn tf_untracked(&self, key: &'static str, args: &[(&str, &str)]) -> String {
        crate::i18n::tr_fmt(self.locale_untracked(), key, args)
    }

    pub fn set_locale_pref(&self, pref: LocalePref) {
        if self.locale_pref.get_untracked() == pref {
            return;
        }
        self.locale_pref.set(pref);
        self.save_settings();
        self.show_toast(self.t_untracked("msg.languageChanged"));
    }

    pub fn check_for_update(&self, quiet: bool) {
        let cur = self.update_state.get_untracked();
        if cur.is_busy() {
            if !quiet {
                self.update_sheet_open.set(true);
            }
            return;
        }
        if !self.network_online.get() && self.runtime_available {
            if !quiet {
                self.show_toast(self.t_untracked("update.offlineToast"));
            }
            return;
        }
        if !quiet {
            self.update_sheet_open.set(true);
        }
        let fallback_flag = Arc::new(AtomicBool::new(false));
        let fallback_watch = fallback_flag.clone();
        self.update_state.set(UpdateState::Checking {
            used_fallback: false,
        });
        let locale_tag = self.locale_untracked().bcp47().to_owned();
        let st_poll = self.clone();
        let done_flag = Arc::new(AtomicBool::new(false));
        let done_watch = done_flag.clone();
        self.spawn_app(async move {
            while !done_watch.load(Ordering::Acquire) {
                timer(Duration::from_millis(180)).await;
                if fallback_watch.load(Ordering::Acquire)
                    && matches!(
                        st_poll.update_state.get_untracked(),
                        UpdateState::Checking {
                            used_fallback: false
                        }
                    )
                {
                    st_poll.update_state.set(UpdateState::Checking {
                        used_fallback: true,
                    });
                }
            }
        });
        let st = self.clone();
        self.spawn_app(async move {
            let res = blocking(move || {
                crate::updater::check_for_update(&locale_tag, &fallback_flag)
            })
            .await;
            done_flag.store(true, Ordering::Release);
            let now_ts = chrono::Utc::now().timestamp();
            match res {
                Ok(Ok(crate::updater::CheckOutcome::Unavailable)) => {
                    st.update_state.set(UpdateState::Unavailable);
                    if !quiet {
                        st.show_toast(st.t_untracked("update.unavailable"));
                    }
                }
                Ok(Ok(crate::updater::CheckOutcome::UpToDate { channel })) => {
                    st.last_update_check_ts.set(Some(now_ts));
                    st.save_settings();
                    st.update_pending.borrow_mut().take();
                    st.update_state.set(UpdateState::UpToDate { channel });
                    if !quiet {
                        let ver = crate::updater::display_version();
                        st.show_toast(st.tf_untracked("update.upToDateToast", &[("ver", ver)]));
                    }
                }
                Ok(Ok(crate::updater::CheckOutcome::Available(pending))) => {
                    st.last_update_check_ts.set(Some(now_ts));
                    st.save_settings();
                    let version = pending.version.clone();
                    let notes = pending.notes.clone();
                    let size = pending.size;
                    let channel = pending.channel;
                    let can_install = pending.can_install;
                    let download_url = pending.url.clone();
                    *st.update_pending.borrow_mut() = Some(pending);
                    st.update_state.set(UpdateState::Available {
                        version: version.clone(),
                        notes,
                        size,
                        channel,
                        can_install,
                        download_url,
                    });
                    if quiet {
                        let skipped = st.skipped_update_version.get_untracked();
                        if skipped.as_deref() != Some(version.as_str()) {
                            st.show_toast(
                                st.tf_untracked("update.availableToast", &[("ver", &version)]),
                            );
                        }
                    } else {
                        st.update_sheet_open.set(true);
                    }
                }
                Ok(Err(err)) => {
                    let msg = crate::updater::localize_error(st.locale_untracked(), &err.raw);
                    st.update_state.set(UpdateState::Failed {
                        stage: err.stage,
                        message: msg,
                        retryable: err.retryable,
                        download_url: None,
                    });
                }
                Err(err) => {
                    let msg =
                        crate::updater::localize_error(st.locale_untracked(), &err.to_string());
                    st.update_state.set(UpdateState::Failed {
                        stage: UpdateFailureStage::Check,
                        message: msg,
                        retryable: true,
                        download_url: None,
                    });
                }
            }
        });
    }

    pub fn open_update_sheet_or_check(&self) {
        match self.update_state.get_untracked() {
            UpdateState::Idle => self.check_for_update(false),
            _ => self.update_sheet_open.set(true),
        }
    }

    pub fn start_update_download(&self) {
        let Some(pending) = self.update_pending.borrow().clone() else {
            self.check_for_update(false);
            return;
        };
        if self.update_state.get_untracked().is_busy() {
            self.update_sheet_open.set(true);
            return;
        }
        if !self.network_online.get() && self.runtime_available {
            self.show_toast(self.t_untracked("update.offlineToast"));
            return;
        }
        let dl_gen = self.update_download_gen.get().wrapping_add(1);
        self.update_download_gen.set(dl_gen);
        let cancel = Arc::new(AtomicBool::new(false));
        *self.update_cancel.borrow_mut() = Some(cancel.clone());
        let progress = Arc::new(crate::updater::DownloadProgress::with_cancel(
            cancel,
            pending.size,
        ));
        let version = pending.version.clone();
        let notes = pending.notes.clone();
        let channel = pending.channel;
        let fallback_url = pending.url.clone();
        let total_hint = pending.size.unwrap_or(0);
        let locale_tag = self.locale_untracked().bcp47().to_owned();

        self.update_state.set(UpdateState::Downloading {
            version: version.clone(),
            received: 0,
            total: total_hint,
            speed_bps: 0,
            channel,
            resuming: false,
            fallback_to_github: false,
        });

        let st_tick = self.clone();
        let prog_tick = progress.clone();
        let ver_tick = version.clone();
        self.spawn_app(async move {
            let mut last_bytes = 0u64;
            let mut last_at = Instant::now();
            let mut smooth_bps = 0f64;
            while !prog_tick.done.load(Ordering::Acquire) {
                timer(Duration::from_millis(120)).await;
                if st_tick.update_download_gen.get() != dl_gen {
                    break;
                }
                if prog_tick.done.load(Ordering::Acquire) {
                    break;
                }
                if prog_tick.verifying.load(Ordering::Acquire) {
                    st_tick.update_state.set(UpdateState::Verifying {
                        version: ver_tick.clone(),
                    });
                    continue;
                }
                let received = prog_tick.received.load(Ordering::Relaxed);
                let total = prog_tick.total.load(Ordering::Relaxed);
                let now = Instant::now();
                let dt = now.duration_since(last_at).as_secs_f64();
                if dt >= 0.25 {
                    let delta = received.saturating_sub(last_bytes);
                    let inst = (delta as f64) / dt;
                    smooth_bps = if smooth_bps <= 0.0 {
                        inst
                    } else {
                        smooth_bps * 0.65 + inst * 0.35
                    };
                    last_bytes = received;
                    last_at = now;
                }
                st_tick.update_state.set(UpdateState::Downloading {
                    version: ver_tick.clone(),
                    received,
                    total,
                    speed_bps: smooth_bps.round() as u64,
                    channel,
                    resuming: prog_tick.resuming.load(Ordering::Acquire),
                    fallback_to_github: prog_tick.fallback_to_github.load(Ordering::Acquire),
                });
            }
        });

        let st = self.clone();
        let prog_work = progress.clone();
        self.spawn_app(async move {
            let pending_work = pending.clone();
            let res = blocking(move || {
                crate::updater::download_and_stage(&pending_work, &locale_tag, &prog_work)
            })
            .await;
            progress.done.store(true, Ordering::Release);
            if st.update_download_gen.get() != dl_gen {
                return;
            }
            *st.update_cancel.borrow_mut() = None;
            match res {
                Ok(Ok(None)) => {
                    st.update_state.set(UpdateState::Available {
                        version: pending.version,
                        notes: pending.notes,
                        size: pending.size,
                        channel: pending.channel,
                        can_install: pending.can_install,
                        download_url: pending.url,
                    });
                }
                Ok(Ok(Some(staged_path))) => {
                    let staged_str = staged_path.to_string_lossy().into_owned();
                    let size = pending.size;
                    let used_channel = if progress.fallback_to_github.load(Ordering::Acquire) {
                        UpdateChannel::GitHub
                    } else {
                        channel
                    };
                    st.update_state.set(UpdateState::ReadyToInstall {
                        version: version.clone(),
                        staged_path: staged_str,
                        size,
                        channel: used_channel,
                        notes,
                    });
                    if st.update_sheet_open.get_untracked() {
                        st.install_staged_update();
                    } else {
                        st.show_toast(st.tf_untracked("update.readyToast", &[("ver", &version)]));
                    }
                }
                Ok(Err(err)) => {
                    let msg = crate::updater::localize_error(st.locale_untracked(), &err.raw);
                    st.update_state.set(UpdateState::Failed {
                        stage: err.stage,
                        message: msg,
                        retryable: err.retryable,
                        download_url: Some(fallback_url),
                    });
                }
                Err(err) => {
                    let msg =
                        crate::updater::localize_error(st.locale_untracked(), &err.to_string());
                    st.update_state.set(UpdateState::Failed {
                        stage: UpdateFailureStage::Download,
                        message: msg,
                        retryable: true,
                        download_url: Some(fallback_url),
                    });
                }
            }
        });
    }

    pub fn cancel_update_download(&self) {
        if let Some(flag) = self.update_cancel.borrow_mut().take() {
            flag.store(true, Ordering::Release);
        }
        self.update_download_gen
            .set(self.update_download_gen.get().wrapping_add(1));
        if let Some(pending) = self.update_pending.borrow().clone() {
            self.update_state.set(UpdateState::Available {
                version: pending.version,
                notes: pending.notes,
                size: pending.size,
                channel: pending.channel,
                can_install: pending.can_install,
                download_url: pending.url,
            });
            self.show_toast(self.t_untracked("update.downloadCancelledToast"));
        } else {
            self.update_state.set(UpdateState::Idle);
        }
    }

    pub fn install_staged_update(&self) {
        let (version, staged_path, size, channel, notes) = match self.update_state.get_untracked() {
            UpdateState::ReadyToInstall {
                version,
                staged_path,
                size,
                channel,
                notes,
            }
            | UpdateState::PermissionRequired {
                version,
                staged_path,
                size,
                channel,
                notes,
            }
            | UpdateState::InstallerLaunched {
                version,
                staged_path,
                size,
                channel,
                notes,
            } => (version, staged_path, size, channel, notes),
            _ => return,
        };
        self.update_state.set(UpdateState::Installing {
            version: version.clone(),
        });
        let st = self.clone();
        let fallback_url = self
            .update_pending
            .borrow()
            .as_ref()
            .map(|p| p.url.clone());
        self.spawn_app(async move {
            let path = PathBuf::from(&staged_path);
            let res = blocking(move || crate::updater::launch_installer(&path)).await;
            match res {
                Ok(Ok(crate::updater::InstallOutcome::Launched)) => {
                    st.update_state.set(UpdateState::InstallerLaunched {
                        version,
                        staged_path,
                        size,
                        channel,
                        notes,
                    });
                }
                Ok(Ok(crate::updater::InstallOutcome::PermissionRequired)) => {
                    st.update_state.set(UpdateState::PermissionRequired {
                        version,
                        staged_path,
                        size,
                        channel,
                        notes,
                    });
                }
                Ok(Err(err)) => {
                    let msg = crate::updater::localize_error(st.locale_untracked(), &err.raw);
                    st.update_state.set(UpdateState::Failed {
                        stage: err.stage,
                        message: msg,
                        retryable: err.retryable,
                        download_url: fallback_url,
                    });
                }
                Err(err) => {
                    let msg =
                        crate::updater::localize_error(st.locale_untracked(), &err.to_string());
                    st.update_state.set(UpdateState::Failed {
                        stage: UpdateFailureStage::Install,
                        message: msg,
                        retryable: true,
                        download_url: fallback_url,
                    });
                }
            }
        });
    }

    pub fn open_install_permission_settings(&self) {
        if let Err(err) = crate::updater::open_install_permission_settings() {
            let msg = crate::updater::localize_error(self.locale_untracked(), &err);
            self.show_toast(msg);
        }
    }

    pub fn recheck_install_permission_and_install(&self) {
        if crate::updater::can_request_package_installs() {
            self.install_staged_update();
        } else {
            self.show_toast(self.t_untracked("update.permissionStillDenied"));
        }
    }

    pub fn skip_current_update(&self) {
        let ver = match self.update_state.get_untracked() {
            UpdateState::Available { version, .. } => Some(version),
            _ => self
                .update_pending
                .borrow()
                .as_ref()
                .map(|p| p.version.clone()),
        };
        if let Some(version) = ver {
            self.skipped_update_version.set(Some(version.clone()));
            self.save_settings();
            self.update_sheet_open.set(false);
            self.show_toast(self.tf_untracked("update.skippedToast", &[("ver", &version)]));
        } else {
            self.update_sheet_open.set(false);
        }
    }

    pub fn clear_skipped_update(&self) {
        if self.skipped_update_version.get_untracked().is_none() {
            return;
        }
        self.skipped_update_version.set(None);
        self.save_settings();
        self.show_toast(self.t_untracked("update.clearedSkippedToast"));
    }

    pub fn open_machine_actions(&self, id: &str) {
        self.machine_action_id.set(id.to_owned());
        self.machine_action_open.set(true);
    }

    pub fn remind_update_later(&self) {
        self.update_sheet_open.set(false);
    }

    pub fn retry_update_stage(&self, stage: UpdateFailureStage) {
        match stage {
            UpdateFailureStage::Check => self.check_for_update(false),
            UpdateFailureStage::Download | UpdateFailureStage::Verify => {
                if self.update_pending.borrow().is_some() {
                    self.start_update_download();
                } else {
                    self.check_for_update(false);
                }
            }
            UpdateFailureStage::Install => {
                if self.update_pending.borrow().is_some() {
                    self.start_update_download();
                } else {
                    self.check_for_update(false);
                }
            }
        }
    }

    pub fn open_update_url(&self, url: &str) {
        let url = url.to_owned();
        if self.runtime_available {
            self.spawn_app(async move {
                let _ = open_url(url).await;
            });
        }
    }

    pub fn update_machine_hc(&self, _id: &str) {
        // Remote `hc machine update` is not yet wired in `yard-mobile-core`;
        // refuse honestly instead of simulating a fake version upgrade.
        self.show_toast(self.t_untracked("machines.hcUpdateUnsupported"));
    }

    /// Real background SSH connect -> probe -> `terminal.list` sync flow.
    pub fn connect_and_sync_host(&self, host_id: &str) {
        self.connect_and_sync_host_inner(host_id, true);
    }

    fn connect_and_sync_host_inner(&self, host_id: &str, announce: bool) {
        // A user-announced connect/reconnect is an explicit fresh intent; auto
        // reconnects may reuse an already-probed live SSH session.
        self.connect_and_sync_host_inner_with_fresh(host_id, announce, announce);
    }

    fn connect_and_sync_host_inner_with_fresh(
        &self,
        host_id: &str,
        announce: bool,
        force_fresh: bool,
    ) {
        let host_id = host_id.trim();
        if host_id.is_empty() {
            return;
        }
        if !self.network_online.get() && self.runtime_available {
            if announce {
                self.show_toast("当前网络已断开，联网后会自动重连");
            }
            return;
        }
        if self
            .machines
            .get_untracked()
            .iter()
            .any(|m| m.id == host_id && m.connecting)
        {
            if announce {
                self.show_toast("正在连接中…");
            }
            return;
        }
        let Some(core) = core_io::core() else {
            if announce {
                self.show_toast("核心不可用，无法发起 SSH 连接");
            }
            return;
        };
        let Some(cfg) = core.hosts().get(host_id) else {
            if announce {
                self.show_toast(format!("主机 `{host_id}` 配置不存在"));
            }
            return;
        };
        if announce {
            self.auto_paused.borrow_mut().remove(host_id);
        }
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
        let epoch = self.bump_host_epoch(host_id);
        self.event_versions.borrow_mut().remove(host_id);
        self.event_loss_handled.borrow_mut().remove(host_id);
        self.event_retry_at.borrow_mut().remove(host_id);
        self.event_attach_attempts.borrow_mut().remove(host_id);
        if self.terminal_host_active(host_id) {
            let had_terminal = self.terminal_session.borrow().is_some()
                || self.terminal_target.borrow().is_some();
            if had_terminal || self.panel_mode.get_untracked() == PanelMode::Terminal {
                self.suspend_terminal_for_reconnect();
                if self.panel_mode.get_untracked() == PanelMode::Terminal {
                    self.terminal_status.set(TerminalStatus::Reconnecting);
                }
            }
        }
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == host_id {
                    m.connecting = true;
                    m.last_error = None;
                    m.tofu_mismatch = None;
                }
            }
        });
        if announce {
            self.show_toast(format!("正在连接 {machine_name}…"));
        }

        let active_prefetch = if self.agent_panel_active() {
            self.active_agent
                .get_untracked()
                .filter(|agent| {
                    agent.is_live
                        && agent.cache_hydrated
                        && agent
                            .machine_id
                            .as_deref()
                            .is_some_and(|id| id == host_id)
                })
                .and_then(|agent| {
                    let path = agent
                        .transcript_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|p| !p.is_empty())?
                        .to_owned();
                    if self.transcript_path_claimed_by_other(&agent.id, host_id, &path) {
                        return None;
                    }
                    Some(ActiveChatPrefetch {
                        agent_id: agent.id,
                        transcript_path: path,
                        transcript_cursor: agent.transcript_cursor,
                        transcript_started_ms: agent.transcript_started_ms,
                    })
                })
        } else {
            None
        };

        let host_id_owned = host_id.to_owned();
        let name_for_work = machine_name.clone();
        let host_for_work = host_id_owned.clone();
        let work = move || {
            connect_worker(
                core,
                &host_for_work,
                &name_for_work,
                epoch,
                force_fresh,
                active_prefetch,
            )
        };
        let host_for_apply = host_id_owned;
        let name_for_apply = machine_name;
        let host_for_cleanup = host_for_apply.clone();
        self.run_background_guarded(
            work,
            move |st| {
                // The connect worker panicked/cancelled: never leave
                // `connecting` stuck forever, otherwise the supervisor and
                // every manual retry skip this host until the app restarts.
                if !st.epoch_is_current(&host_for_cleanup, epoch) {
                    return;
                }
                if !st
                    .machines
                    .get_untracked()
                    .iter()
                    .any(|m| m.id == host_for_cleanup)
                {
                    return;
                }
                st.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == host_for_cleanup {
                            m.connecting = false;
                            m.online = false;
                            m.last_error = Some("连接任务异常退出，正在重试…".to_owned());
                        }
                    }
                });
                st.mark_host_sessions_stale(&host_for_cleanup, true);
                st.schedule_reconnect(&host_for_cleanup);
                st.mark_cache_dirty();
            },
            move |st, result| {
                st.apply_connect_result(
                    &host_for_apply,
                    &name_for_apply,
                    epoch,
                    result,
                    announce,
                );
            },
        );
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
            if machine.connecting {
                // Explicit user retry while a connect is in flight: cancel the
                // stuck epoch, reset backoff and start a fresh attempt instead
                // of showing "正在连接中…" and doing nothing.
                self.bump_host_epoch(id);
                self.machines.update(|list| {
                    for m in list.iter_mut() {
                        if m.id == id {
                            m.connecting = false;
                        }
                    }
                });
                self.reset_reconnect(id);
                self.auto_paused.borrow_mut().remove(id);
            }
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
        self.bump_host_epoch(id);
        self.event_versions.borrow_mut().remove(id);
        self.event_loss_handled.borrow_mut().remove(id);
        self.event_retry_at.borrow_mut().remove(id);
        self.event_attach_attempts.borrow_mut().remove(id);
        self.note_host_offline(id);
        self.clear_host_chat_syncing(id);
        if self.terminal_host_active(id) {
            self.close_terminal_session();
            self.terminal_status.set(TerminalStatus::Lost);
        }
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
        if self
            .active_agent
            .get_untracked()
            .and_then(|a| a.machine_id)
            .as_deref()
            == Some(id)
        {
            self.stop_transcript_watch();
        }
        self.transcript_watch_supported.borrow_mut().remove(id);
        self.auto_paused.borrow_mut().insert(id.to_owned());
        self.retry_at.borrow_mut().remove(id);
        self.mark_host_sessions_stale(id, true);
        self.mark_cache_dirty();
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
                st.auto_paused.borrow_mut().insert(id_for_apply.clone());
                st.mark_cache_dirty();
                st.show_toast(format!("已重置 {name_for_apply} 的主机指纹，请重新连接"));
            }
            Err(err) => {
                st.show_toast(format!("重置主机指纹失败：{err}"));
            }
        });
    }

    /// Schedule an environment update from the root lifecycle/network effect
    /// off the effect body (signal writes must not happen synchronously there).
    pub fn schedule_environment_update(
        &self,
        lifecycle: Lifecycle,
        online: bool,
        kind: NetworkKind,
        wake: u32,
    ) {
        let st = self.clone();
        if !self.runtime_available {
            st.apply_environment(lifecycle, online, kind, wake);
            return;
        }
        self.spawn_app(async move {
            timer(Duration::from_millis(0)).await;
            st.apply_environment(lifecycle, online, kind, wake);
        });
    }

    pub fn apply_environment(
        &self,
        lifecycle: Lifecycle,
        online: bool,
        kind: NetworkKind,
        wake: u32,
    ) {
        let prev_lifecycle = self.app_lifecycle.replace(lifecycle);
        self.app_active.set(lifecycle == Lifecycle::Active);
        let prev_online = self.network_online.replace(online);
        let prev_kind = self.network_kind.replace(kind);
        let prev_wake = self.last_wake_count.replace(wake);

        if lifecycle == Lifecycle::Background {
            if prev_lifecycle != Lifecycle::Background {
                self.cancel_pending_network_route();
                self.stop_live_poll();
                self.stop_transcript_watch();
                self.clear_all_chat_syncing();
                // Cancel in-flight live refresh guards so resuming can start
                // fresh polls even if an old worker is still blocked on a
                // black-holed socket.
                self.live_inflight.borrow_mut().clear();
                self.live_inflight_seq
                    .set(self.live_inflight_seq.get().wrapping_add(1));
                self.flush_cache_now();
                self.terminal_compose_open.set(false);
                // Preserve the terminal screen across background/foreground so
                // resuming shows the last frame instead of a blank reconnect.
                // Always suspend: this also invalidates an in-flight attach
                // before its callback can start the 60 Hz feed loop.
                self.suspend_terminal_for_reconnect();
                if self.panel_mode.get_untracked() == PanelMode::Terminal {
                    self.terminal_status.set(TerminalStatus::Reconnecting);
                }
                self.detach_all_events();
            }
            return;
        }
        if lifecycle != Lifecycle::Active {
            // Inactive (notification shade / system dialog): do NOT reconnect,
            // probe or cancel pending route changes. Remember network route
            // changes so returning to Active applies them instead of missing
            // the transition because `network_kind` was already overwritten.
            if online && (!prev_online || (prev_kind != NetworkKind::Unknown
                && kind != NetworkKind::Unknown
                && prev_kind != kind))
            {
                self.pending_network_route.set(Some(kind));
            }
            return;
        }
        if !online {
            self.cancel_pending_network_route();
            self.clear_all_chat_syncing();
            self.stop_live_poll();
            self.stop_transcript_watch();
            self.detach_all_events();
            // Stop the 60 Hz terminal feed and mark the terminal reconnecting;
            // keep the last screen instead of burning CPU on a dead socket.
            self.suspend_terminal_for_reconnect();
            if self.panel_mode.get_untracked() == PanelMode::Terminal {
                self.terminal_status.set(TerminalStatus::Reconnecting);
            }
            return;
        }
        let route_changed = prev_online
            && prev_kind != NetworkKind::Unknown
            && kind != NetworkKind::Unknown
            && prev_kind != kind;
        let restored = !prev_online && online;
        let foreground = prev_lifecycle == Lifecycle::Background;
        let woke = wake != prev_wake;
        let pending_route = self.pending_network_route.get();
        let route_pending = route_changed || restored || pending_route.is_some();
        let mut revalidated = false;
        if route_changed {
            self.schedule_network_route_change(kind, NETWORK_ROUTE_DEBOUNCE_MS);
        } else if restored {
            self.schedule_network_route_change(kind, NETWORK_RESTORE_DEBOUNCE_MS);
        } else if let Some(pending) = pending_route {
            self.schedule_network_route_change(pending, NETWORK_ROUTE_DEBOUNCE_MS);
        } else if foreground || woke {
            self.revalidate_after_resume();
            revalidated = true;
        }
        // Resuming from background while in Terminal mode should reattach.
        if foreground {
            // Returning from Android "Install unknown apps" settings: if the
            // user granted permission, launch the already-staged APK right away.
            if matches!(
                self.update_state.get_untracked(),
                UpdateState::PermissionRequired { .. }
            ) && crate::updater::can_request_package_installs()
            {
                self.install_staged_update();
            }
            if self.panel_mode.get_untracked() == PanelMode::Terminal && !route_pending {
                self.reset_terminal_failure();
                self.request_terminal_sync();
            }
            if self.agent_panel_active()
                && let Some(agent) = self.active_agent.get_untracked()
                && agent.is_live
            {
                let awaiting_probe = (revalidated || route_pending)
                    && self.core_status.core_available
                    && core_io::core().is_some();
                if awaiting_probe {
                    // Wait for `apply_host_probe_ok` / `apply_connect_result`
                    // to verify or rebuild the SSH transport before starting
                    // poll/watch, so dead pre-background sockets never clog
                    // `live_inflight` or trigger watch retry cooldowns.
                    if let Some(host_id) = agent.machine_id.as_deref()
                        && self.host_is_online(host_id)
                    {
                        self.mark_chat_syncing(&agent.id);
                    }
                } else {
                    self.start_live_poll(&agent.id);
                    self.start_transcript_watch(&agent.id);
                }
            }
        } else if prev_lifecycle != Lifecycle::Active && !route_pending {
            // Inactive -> Active: resume chat streaming that may have been
            // stopped while offline, without a reconnect/probe flash. When a
            // route change is pending, wait for the probe/connect to restore
            // poll/watch on the new route instead of touching the old socket.
            if self.agent_panel_active()
                && let Some(agent) = self.active_agent.get_untracked()
                && agent.is_live
            {
                self.start_live_poll(&agent.id);
                if self.transcript_watch_handle.borrow().is_none() {
                    self.start_transcript_watch(&agent.id);
                }
            }
        }
    }

    fn detach_all_events(&self) {
        self.event_versions.borrow_mut().clear();
        self.event_loss_handled.borrow_mut().clear();
        self.event_retry_at.borrow_mut().clear();
        self.event_attach_attempts.borrow_mut().clear();
        if let Some(core) = core_io::core() {
            for host in self.host_epochs.borrow().keys().cloned().collect::<Vec<_>>() {
                core.events_detach(Some(&host));
            }
        }
    }

    fn schedule_network_route_change(&self, kind: NetworkKind, delay_ms: u64) {
        let route_gen = self.network_route_gen.get().wrapping_add(1);
        self.network_route_gen.set(route_gen);
        self.pending_network_route.set(Some(kind));
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(delay_ms)).await;
            if st.network_route_gen.get() != route_gen
                || st.app_lifecycle.get() != Lifecycle::Active
                || !st.network_online.get()
                || st.network_kind.get() != kind
            {
                return;
            }
            st.apply_pending_network_route_change(kind, route_gen);
        });
    }

    fn cancel_pending_network_route(&self) {
        self.network_route_gen
            .set(self.network_route_gen.get().wrapping_add(1));
        self.pending_network_route.set(None);
    }

    /// Test helper: apply a debounced route change immediately.
    #[cfg(test)]
    fn flush_pending_network_route_change(&self) {
        let Some(kind) = self.pending_network_route.get() else {
            return;
        };
        let route_gen = self.network_route_gen.get();
        if !self.network_online.get() {
            self.pending_network_route.set(None);
            return;
        }
        self.apply_pending_network_route_change(kind, route_gen);
    }

    fn apply_pending_network_route_change(&self, kind: NetworkKind, route_gen: u64) {
        if self.network_route_gen.get() != route_gen {
            return;
        }
        // Consume this generation so a duplicate timer can never re-run it.
        self.network_route_gen
            .set(route_gen.wrapping_add(1));
        self.pending_network_route.set(None);
        if !self.network_online.get() || self.network_kind.get() != kind {
            return;
        }
        let hosts: Vec<(String, bool, bool)> = self
            .machines
            .get_untracked()
            .into_iter()
            .filter(|m| m.saved && !self.auto_paused.borrow().contains(&m.id))
            .map(|m| (m.id, m.online, m.connecting))
            .collect();
        if hosts.is_empty() {
            return;
        }
        if !self.core_status.core_available || core_io::core().is_none() {
            self.reconnect_all_after_network_change();
            return;
        }
        for (id, online, connecting) in hosts {
            if online && !connecting {
                // Keep the SSH session when it still answers on the new route.
                self.probe_host_after_network_change(&id);
            } else if connecting {
                // An in-flight connect used the old route; restart it fresh.
                self.reconnect_host_for_network_change(&id);
            } else {
                self.reset_reconnect(&id);
                self.connect_and_sync_host_inner(&id, false);
            }
        }
    }

    fn probe_host_after_network_change(&self, host_id: &str) {
        self.probe_host_after_network_change_attempt(host_id, 0);
    }

    fn probe_host_after_network_change_attempt(&self, host_id: &str, attempt: u32) {
        if !self.core_status.core_available {
            self.reconnect_host_for_network_change(host_id);
            return;
        }
        let Some(core) = core_io::core() else {
            self.reconnect_host_for_network_change(host_id);
            return;
        };
        if !core.is_host_connected(host_id) {
            self.reconnect_host_for_network_change(host_id);
            return;
        }
        if !self.liveness_inflight.borrow_mut().insert(host_id.to_owned()) {
            return;
        }
        let epoch = self.host_epoch(host_id);
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let host_cleanup = host_id.to_owned();
        let core_work = Arc::clone(&core);
        let work = move || -> Result<(), (HostFailureKind, String)> {
            match core_work.hc_call(
                Some(&host_work),
                "server.status",
                serde_json::json!({}),
                Some(Duration::from_secs(4)),
            ) {
                Ok(_) => Ok(()),
                Err(err) => {
                    let kind = classify_host_failure(&core_work, &host_work, &err);
                    Err((kind, err))
                }
            }
        };
        self.run_background_guarded(
            work,
            move |st| {
                st.liveness_inflight.borrow_mut().remove(&host_cleanup);
            },
            move |st, result| {
                st.liveness_inflight.borrow_mut().remove(&host_apply);
                if !st.epoch_is_current(&host_apply, epoch) {
                    return;
                }
                if !st
                    .machines
                    .get_untracked()
                    .iter()
                    .any(|m| m.id == host_apply)
                {
                    return;
                }
                match result {
                    Ok(()) => st.apply_host_probe_ok(&host_apply, epoch),
                    Err((HostFailureKind::Transport, _err)) => {
                        st.reconnect_host_for_network_change(&host_apply);
                    }
                    Err((HostFailureKind::Channel, err)) => {
                        if attempt == 0 && let Some(core) = core_io::core() {
                            core.reset_hc_client(&host_apply);
                        }
                        if attempt < REVALIDATE_RETRY_LIMIT {
                            let delay =
                                backoff_delay_jittered(attempt, host_seed(&host_apply));
                            let next_attempt = attempt + 1;
                            let retry_st = st.clone();
                            let retry_host = host_apply.clone();
                            if st.runtime_available {
                                st.spawn_app(async move {
                                    timer(delay).await;
                                    if retry_st.epoch_is_current(&retry_host, epoch)
                                        && retry_st.network_online.get()
                                        && retry_st.app_lifecycle.get() == Lifecycle::Active
                                    {
                                        retry_st.probe_host_after_network_change_attempt(
                                            &retry_host,
                                            next_attempt,
                                        );
                                    }
                                });
                            } else {
                                st.probe_host_after_network_change_attempt(
                                    &host_apply,
                                    next_attempt,
                                );
                            }
                        } else {
                            let ssh_alive = core_io::core().is_some_and(|core| {
                                core.ping_host_transport(&host_apply, Duration::from_secs(3))
                                    .is_ok()
                            });
                            if ssh_alive {
                                st.apply_host_probe_ok(&host_apply, epoch);
                            } else {
                                let _ = err;
                                st.reconnect_host_for_network_change(&host_apply);
                            }
                        }
                    }
                }
            },
        );
    }

    fn prepare_host_reconnect_for_network_change(&self, id: &str) {
        self.bump_host_epoch(id);
        self.event_versions.borrow_mut().remove(id);
        self.event_loss_handled.borrow_mut().remove(id);
        self.event_retry_at.borrow_mut().remove(id);
        self.event_attach_attempts.borrow_mut().remove(id);
        self.reset_reconnect(id);
        self.note_host_offline(id);
        self.clear_host_chat_syncing(id);
        if self.terminal_host_active(id) {
            let had_terminal = self.terminal_session.borrow().is_some()
                || self.terminal_target.borrow().is_some();
            if had_terminal || self.panel_mode.get_untracked() == PanelMode::Terminal {
                self.suspend_terminal_for_reconnect();
                if self.panel_mode.get_untracked() == PanelMode::Terminal {
                    self.terminal_status.set(TerminalStatus::Reconnecting);
                }
            }
        }
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == id {
                    m.online = false;
                    m.connecting = false;
                    m.active_agents = 0;
                    m.latency_ms = None;
                    m.last_error = Some("网络已切换，正在重连…".to_owned());
                }
            }
        });
        self.mark_host_sessions_stale(id, true);
        self.mark_cache_dirty();
    }

    fn reconnect_host_for_network_change(&self, id: &str) {
        self.prepare_host_reconnect_for_network_change(id);
        self.connect_and_sync_host_inner_with_fresh(id, false, true);
    }

    fn reconnect_all_after_network_change(&self) {
        self.cancel_pending_network_route();
        let hosts: Vec<String> = self
            .machines
            .get_untracked()
            .into_iter()
            .filter(|m| m.saved && !self.auto_paused.borrow().contains(&m.id))
            .map(|m| m.id)
            .collect();
        if hosts.is_empty() {
            return;
        }
        for id in &hosts {
            self.prepare_host_reconnect_for_network_change(id);
        }
        for id in hosts {
            self.connect_and_sync_host_inner_with_fresh(&id, false, true);
        }
    }

    fn start_event_stream(&self, host_id: &str, epoch: u64) {
        if !self.runtime_available || self.app_lifecycle.get() != Lifecycle::Active {
            return;
        }
        if !self.epoch_is_current(host_id, epoch) || !self.network_online.get() {
            return;
        }
        if self
            .event_retry_at
            .borrow()
            .get(host_id)
            .is_some_and(|at| Instant::now() < *at)
        {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        if let Some(session) = core.events_session(Some(host_id)) {
            if !session.is_closed() {
                return;
            }
            core.events_detach(Some(host_id));
        }
        if !self
            .events_attach_inflight
            .borrow_mut()
            .insert(host_id.to_owned())
        {
            return;
        }
        let host_work = host_id.to_owned();
        let host_apply = host_id.to_owned();
        let st = self.clone();
        self.spawn_app(async move {
            let res = blocking(
                move || -> Result<Arc<MobileEventSession>, (HostFailureKind, String)> {
                    match core.events_attach(Some(&host_work)) {
                        Ok(session) => Ok(session),
                        Err(err) => {
                            let kind = classify_host_failure(&core, &host_work, &err);
                            Err((kind, err))
                        }
                    }
                },
            )
            .await;
            let res = match res {
                Ok(inner) => inner,
                Err(err) => Err((
                    HostFailureKind::Channel,
                    format!("事件流连接任务失败：{err}"),
                )),
            };
            st.events_attach_inflight
                .borrow_mut()
                .remove(&host_apply);
            if !st.epoch_is_current(&host_apply, epoch)
                || st.app_lifecycle.get() != Lifecycle::Active
            {
                if let Ok(session) = res {
                    session.detach();
                }
                return;
            }
            match res {
                Ok(session) => {
                    st.event_retry_at.borrow_mut().remove(&host_apply);
                    st.event_attach_attempts.borrow_mut().remove(&host_apply);
                    st.apply_event_session(&host_apply, &session);
                }
                Err((HostFailureKind::Transport, err)) => {
                    st.handle_host_transport_loss(&host_apply, &err, false);
                }
                Err((HostFailureKind::Channel, err)) => {
                    // The SSH session is alive; only the hc/event channel
                    // failed. Rebuild the hc channel and keep retrying with
                    // capped backoff instead of tearing down the whole host.
                    let attempt = {
                        let mut attempts = st.event_attach_attempts.borrow_mut();
                        let entry = attempts.entry(host_apply.clone()).or_insert(0);
                        let attempt = *entry;
                        *entry = entry.saturating_add(1);
                        attempt
                    };
                    if attempt >= 1 || is_connection_lost_error(&err) {
                        if let Some(core) = core_io::core() {
                            core.reset_hc_client(&host_apply);
                        }
                    }
                    let delay = backoff_delay_jittered(
                        attempt.min(SOFT_RETRY_ATTEMPT_CAP),
                        host_seed(&host_apply),
                    );
                    st.event_retry_at
                        .borrow_mut()
                        .insert(host_apply, Instant::now() + delay);
                }
            }
        });
    }

    fn apply_event_session(&self, host_id: &str, session: &MobileEventSession) {
        let version = session.version();
        if !self.epoch_is_current(host_id, self.host_epoch(host_id)) {
            return;
        }
        let machine_name = self
            .machines
            .get_untracked()
            .into_iter()
            .find(|m| m.id == host_id)
            .map(|m| m.name)
            .unwrap_or_else(|| host_id.to_owned());
        let terminals = session.live_terminals();
        let live_addresses: HashSet<String> = terminals
            .iter()
            .filter_map(|record| record["address"].as_str().map(str::to_owned))
            .collect();
        let list = serde_json::json!({ "terminals": terminals });
        let incoming = core_io::map_hc_terminal_list(host_id, &machine_name, &list);
        let count = incoming.len() as u32;
        let active_id = self.active_agent_id.get_untracked();
        let active_before = self.agents.with_untracked(|list| {
            list.iter()
                .find(|a| {
                    a.id == active_id && a.machine_id.as_deref() == Some(host_id)
                })
                .map(|a| (a.status, a.turn, a.last_activity_ms))
        });
        self.agents.update(|list| {
            let existing = std::mem::take(list);
            *list = core_io::merge_live_sessions(existing, host_id, &machine_name, incoming);
        });
        let active_changed = active_before.is_some_and(|(status, turn, activity)| {
            self.agents.with_untracked(|list| {
                list.iter()
                    .find(|a| {
                        a.id == active_id && a.machine_id.as_deref() == Some(host_id)
                    })
                    .is_some_and(|a| {
                        a.status != status
                            || a.turn != turn
                            || a.last_activity_ms != activity
                    })
            })
        });
        self.machines.update(|list| {
            for m in list.iter_mut() {
                if m.id == host_id && !m.connecting {
                    m.online = true;
                    m.active_agents = count;
                    if m.last_error
                        .as_deref()
                        .is_some_and(|err| {
                            err.starts_with("连接已断开")
                                || err.starts_with("已连接但同步中断")
                                || err.starts_with("网络已切换")
                        })
                    {
                        m.last_error = None;
                    }
                    m.last_seen = "在线".to_owned();
                }
            }
        });
        self.mark_host_sessions_stale(host_id, false);
        self.note_host_online(host_id);
        self.event_loss_handled.borrow_mut().remove(host_id);
        self.event_retry_at.borrow_mut().remove(host_id);
        self.event_attach_attempts.borrow_mut().remove(host_id);
        self.last_sync
            .borrow_mut()
            .insert(host_id.to_owned(), Instant::now());
        self.event_versions
            .borrow_mut()
            .insert(host_id.to_owned(), version);
        self.dispatch_queued_prompts(host_id);
        self.mark_cache_dirty();
        // Desktop input/output changes the terminal's turn/status/activity;
        // when the streaming watch is already open and healthy on this session,
        // avoid hammering remote `transcript_match` + `transcript_tail` on
        // every activity tick (tail-first refresh only runs when no watch is
        // attached).
        let watch_healthy = self
            .transcript_watch_handle
            .borrow()
            .as_ref()
            .is_some_and(|w| !w.is_closed());
        if active_changed && self.agent_panel_active() && !watch_healthy {
            self.refresh_live_agent(&active_id, false);
        }
        if let Some((target_host, address)) = self.terminal_target.borrow().clone()
            && target_host == host_id
            && !live_addresses.contains(&address)
        {
            self.close_terminal_session();
            self.terminal_status
                .set(TerminalStatus::Ended("ended".to_owned()));
        }
        self.reconcile_shared_active();
    }

    fn poll_event_streams(&self) {
        if self.app_lifecycle.get() != Lifecycle::Active || !self.network_online.get() {
            return;
        }
        let Some(core) = core_io::core() else {
            return;
        };
        let hosts: Vec<String> = self
            .machines
            .get_untracked()
            .into_iter()
            .filter(|m| {
                m.saved
                    && m.online
                    && !m.connecting
                    && !self.auto_paused.borrow().contains(&m.id)
            })
            .map(|m| m.id)
            .collect();
        for host in hosts {
            let Some(session) = core.events_session(Some(&host)) else {
                if !self.events_attach_inflight.borrow().contains(&host) {
                    let epoch = self.host_epoch(&host);
                    self.start_event_stream(&host, epoch);
                }
                continue;
            };
            match session.state() {
                EventStreamState::Open => {
                    let version = session.version();
                    let applied = self
                        .event_versions
                        .borrow()
                        .get(&host)
                        .copied()
                        .unwrap_or(0);
                    if version != applied {
                        self.apply_event_session(&host, &session);
                    }
                }
                EventStreamState::Detached => {
                    core.events_detach(Some(&host));
                    let epoch = self.host_epoch(&host);
                    self.start_event_stream(&host, epoch);
                }
                EventStreamState::Lost | EventStreamState::Closed { .. } => {
                    if self.events_attach_inflight.borrow().contains(&host) {
                        continue;
                    }
                    let epoch = self.host_epoch(&host);
                    if self.event_loss_handled.borrow().get(&host).copied() == Some(epoch) {
                        continue;
                    }
                    self.event_loss_handled
                        .borrow_mut()
                        .insert(host.clone(), epoch);
                    // Event stream loss is a channel-level failure: drop the
                    // closed stream and retry on the same SSH session first.
                    core.events_detach(Some(&host));
                    self.event_attach_attempts.borrow_mut().remove(&host);
                    let delay = backoff_delay_jittered(0, host_seed(&host));
                    self.event_retry_at
                        .borrow_mut()
                        .insert(host, Instant::now() + delay);
                }
            }
        }
    }

    pub fn start_event_poll(&self) {
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            loop {
                timer(Duration::from_millis(150)).await;
                if st.app_lifecycle.get() != Lifecycle::Active || !st.network_online.get() {
                    continue;
                }
                st.poll_event_streams();
            }
        });
    }

    /// Run once per app process: after the first frame, auto-connect all saved
    /// hosts and start the background session refresh loop. Guarded per
    /// AppState so a recreated view still starts its connection lifecycle.
    pub fn bootstrap_startup(&self) {
        if self.bootstrap_started.replace(true) {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            timer(Duration::from_millis(120)).await;
            st.auto_connect_saved_hosts();
            st.start_event_poll();
            st.start_live_session_sync();
            // Quiet background update check so Settings shows a subtle badge
            // when a new release is out (skipped versions and errors stay silent).
            if cfg!(target_os = "android") {
                timer(Duration::from_secs(4)).await;
                if st.app_lifecycle.get() == Lifecycle::Active {
                    st.check_for_update(true);
                }
            }
        });
    }

    /// Auto-connect every persisted host on startup so its live `herdr-core`
    /// sessions (including terminals opened from the desktop app) are restored
    /// without requiring a manual tap. Already-online or in-flight hosts are
    /// skipped, so this is safe to call repeatedly.
    pub fn auto_connect_saved_hosts(&self) {
        if !self.core_status.core_available || !self.network_online.get() {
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
            if self.auto_paused.borrow().contains(id) {
                continue;
            }
            self.connect_and_sync_host_inner(id, false);
        }
    }

    /// One supervisor tick: reconnect offline hosts when their backoff is due
    /// and refresh online hosts' session lists on a cadence.
    fn supervisor_tick(&self) {
        if !self.network_online.get() || self.app_lifecycle.get() == Lifecycle::Background {
            return;
        }
        let machines = self.machines.get_untracked();
        let now = Instant::now();
        let mut to_sync: Vec<String> = Vec::new();
        let mut to_connect: Vec<String> = Vec::new();
        let mut online_hosts: Vec<String> = Vec::new();
        {
            let paused = self.auto_paused.borrow();
            let retry = self.retry_at.borrow();
            let last_sync = self.last_sync.borrow();
            let inflight = self.sync_inflight.borrow();
            for m in &machines {
                if !m.saved || m.connecting {
                    continue;
                }
                if m.tofu_mismatch.is_some() || paused.contains(&m.id) {
                    continue;
                }
                if m.online {
                    online_hosts.push(m.id.clone());
                    // Events drive live updates; this is only a slow safety
                    // reconciliation in case the event stream fell behind.
                    let due = last_sync
                        .get(&m.id)
                        .is_none_or(|at| now.saturating_duration_since(*at) >= Duration::from_secs(60));
                    let backoff_ok = retry.get(&m.id).is_none_or(|at| now >= *at);
                    if due && backoff_ok && !inflight.contains(&m.id) {
                        to_sync.push(m.id.clone());
                    }
                } else if self.core_status.core_available {
                    let due = retry.get(&m.id).is_none_or(|at| now >= *at);
                    if due {
                        to_connect.push(m.id.clone());
                    }
                }
            }
        }
        for id in online_hosts {
            if !self.online_since.borrow().contains_key(&id) {
                self.note_host_online(&id);
            }
            self.maybe_reset_reconnect_if_stable(&id);
        }
        for id in to_sync {
            self.sync_host_sessions_impl(&id, false);
        }
        for id in to_connect {
            self.connect_and_sync_host_inner(&id, false);
        }
    }

    /// Flush dirty session blobs BEFORE `index.json` (crash-safe ordering: a
    /// crash between writes can never persist an advanced cursor in the index
    /// without its corresponding chat items in the session blob). Unhydrated
    /// sessions keep their pre-hydration cursor in the index until hydrated.
    fn flush_cache_now(&self) {
        let Some(dir) = self.data_dir.clone() else {
            self.cache_index_dirty.set(false);
            self.dirty_sessions.borrow_mut().clear();
            return;
        };
        let save_index = self.cache_index_dirty.get();
        let has_dirty_sessions = !self.dirty_sessions.borrow().is_empty();
        if !save_index && !has_dirty_sessions {
            return;
        }
        *self.cache_last_save.borrow_mut() = Instant::now();
        if save_index {
            self.cache_index_dirty.set(false);
        }
        let dirty_ids: Vec<String> = self.dirty_sessions.borrow_mut().drain().collect();
        let dirty_set: HashSet<String> = dirty_ids.iter().cloned().collect();
        let mut deferred_ids: Vec<String> = Vec::new();
        let session_snapshots: Vec<AgentSession> = if dirty_set.is_empty() {
            Vec::new()
        } else {
            self.agents.with_untracked(|list| {
                let mut out = Vec::new();
                for agent in list.iter().filter(|agent| dirty_set.contains(&agent.id)) {
                    if agent.is_live && !agent.cache_hydrated {
                        deferred_ids.push(agent.id.clone());
                    } else {
                        out.push(agent.clone());
                    }
                }
                out
            })
        };
        let machines = if save_index {
            Some(self.machines.get_untracked())
        } else {
            None
        };
        let index_sessions = if save_index {
            Some(self.agents.with_untracked(|list| {
                list.iter()
                    .map(|agent| {
                        let mut meta = agent.metadata_clone();
                        // Never advance an unhydrated session's persisted
                        // cursor in `index.json` while its blob has not been
                        // flushed, preventing permanent gaps across restarts.
                        if meta.is_live && !meta.cache_hydrated && dirty_set.contains(&meta.id) {
                            meta.transcript_cursor = None;
                        }
                        meta
                    })
                    .collect::<Vec<_>>()
            }))
        } else {
            None
        };
        let dirty_ids_for_retry = dirty_ids;
        let work = move || -> Result<(), String> {
            // Write session blobs FIRST, then `index.json` second.
            for session in &session_snapshots {
                cache::save_session_blob(&dir, session)?;
            }
            if let (Some(machines), Some(sessions)) = (machines, index_sessions) {
                cache::save_index(&dir, &machines, &sessions)?;
            }
            Ok(())
        };
        if !self.runtime_available {
            if work().is_err() {
                if save_index {
                    self.cache_index_dirty.set(true);
                }
                self.dirty_sessions.borrow_mut().extend(dirty_ids_for_retry);
            } else if !deferred_ids.is_empty() {
                self.dirty_sessions.borrow_mut().extend(deferred_ids);
            }
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            let result = blocking(work).await;
            if !matches!(result, Ok(Ok(()))) {
                if save_index {
                    st.cache_index_dirty.set(true);
                }
                st.dirty_sessions.borrow_mut().extend(dirty_ids_for_retry);
            } else if !deferred_ids.is_empty() {
                st.dirty_sessions.borrow_mut().extend(deferred_ids);
            }
        });
    }

    /// Background supervisor: keeps online hosts' session lists fresh and
    /// automatically reconnects offline hosts with exponential backoff. Also
    /// flushes the debounced local session cache.
    pub fn start_live_session_sync(&self) {
        if !self.runtime_available {
            return;
        }
        let st = self.clone();
        self.spawn_app(async move {
            loop {
                timer(Duration::from_secs(1)).await;
                if st.app_lifecycle.get() != Lifecycle::Active {
                    continue;
                }
                if st.network_online.get() {
                    st.supervisor_tick();
                }
                let should_flush = {
                    let last = st.cache_last_save.borrow();
                    (st.cache_index_dirty.get() || !st.dirty_sessions.borrow().is_empty())
                        && last.elapsed() >= Duration::from_secs(5)
                };
                if should_flush {
                    st.flush_cache_now();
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
        if !self
            .sync_inflight
            .borrow_mut()
            .insert(host_id.to_owned())
        {
            return;
        }
        self.last_sync
            .borrow_mut()
            .insert(host_id.to_owned(), Instant::now());
        let epoch = self.host_epoch(host_id);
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
        let work = move || -> Result<Vec<AgentSession>, (HostFailureKind, String)> {
            match sync_sessions_blocking(&core, &host_for_work, &name_for_work) {
                Ok(sessions) => Ok(sessions),
                Err(err) => {
                    let kind = classify_host_failure(&core, &host_for_work, &err);
                    Err((kind, err))
                }
            }
        };
        let host_for_apply = host_owned;
        let host_for_cleanup = host_for_apply.clone();
        let name_for_apply = machine_name;
        self.run_background_guarded(
            work,
            move |st| {
                st.sync_inflight.borrow_mut().remove(&host_for_cleanup);
            },
            move |st, result| {
            st.sync_inflight.borrow_mut().remove(&host_for_apply);
            if !st.epoch_is_current(&host_for_apply, epoch) {
                return;
            }
            let machine_exists = st
                .machines
                .get_untracked()
                .iter()
                .any(|m| m.id == host_for_apply);
            if !machine_exists {
                return;
            }
            match result {
                Ok(sessions) => {
                    let count = sessions.len() as u32;
                    st.machines.update(|list| {
                        for m in list.iter_mut() {
                            if m.id == host_for_apply {
                                m.online = true;
                                m.connecting = false;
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
                    st.mark_host_sessions_stale(&host_for_apply, false);
                    st.note_host_online(&host_for_apply);
                    st.reconcile_active_terminal_after_merge();
                    st.last_sync
                        .borrow_mut()
                        .insert(host_for_apply.clone(), Instant::now());
                    st.clear_sync_backoff(&host_for_apply);
                    st.mark_cache_dirty();
                    st.dispatch_queued_prompts(&host_for_apply);
                    st.start_event_stream(&host_for_apply, epoch);
                    st.reconcile_shared_active();
                    if announce {
                        st.show_toast(format!(
                            "已刷新 {name_for_apply} · {count} 个会话"
                        ));
                    }
                }
                Err((HostFailureKind::Transport, err)) => {
                    st.sync_fail_attempts.borrow_mut().remove(&host_for_apply);
                    st.handle_host_transport_loss(&host_for_apply, &err, announce);
                }
                Err((HostFailureKind::Channel, err)) => {
                    // Channel-level/temporary sync failure: keep the SSH host
                    // online. Rebuild the hc channel only on the first
                    // failure (repeated resets kill healthy event/terminal
                    // streams) and retry with exponential backoff instead of
                    // a 1 Hz storm.
                    let first_failure = st
                        .sync_fail_attempts
                        .borrow()
                        .get(&host_for_apply)
                        .copied()
                        .unwrap_or(0)
                        == 0;
                    if first_failure && let Some(core) = core_io::core() {
                        core.reset_hc_client(&host_for_apply);
                    }
                    st.mark_host_sessions_stale(&host_for_apply, false);
                    st.note_host_online(&host_for_apply);
                    st.schedule_sync_retry(&host_for_apply);
                    st.machines.update(|list| {
                        for m in list.iter_mut() {
                            if m.id == host_for_apply {
                                m.last_error = Some(err.clone());
                            }
                        }
                    });
                    st.mark_cache_dirty();
                    if announce {
                        st.show_toast(format!("同步 {name_for_apply} 失败：{err}"));
                    }
                }
            }
            },
        );
    }

    /// Connected persisted hosts eligible for creating new remote sessions.
    pub fn online_real_machines(&self) -> Vec<Machine> {
        self.machines
            .get_untracked()
            .into_iter()
            .filter(|m| m.saved && m.online && !m.connecting)
            .collect()
    }

    /// Switch to a sibling tab inside the active project while preserving the
    /// current `panel_mode` (Chat stays Chat, Terminal stays Terminal).
    pub fn switch_project_tab(&self, id: &str) {
        if self.active_agent_id.get_untracked() == id
            && self.active_tab.get_untracked() == MobileTab::Agent
        {
            return;
        }
        let mode = self.panel_mode.get_untracked();
        self.open_agent(id, mode);
    }

    /// Copy a live session's herdr-core terminal address to the clipboard.
    pub fn copy_agent_address(&self, id: &str) {
        let Some(agent) = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == id).map(AgentSession::runtime_clone))
        else {
            return;
        };
        let Some((_, address)) = live_target(&agent) else {
            self.show_toast("当前会话没有终端地址");
            return;
        };
        let _ = set_clipboard_text(address);
        self.show_toast("已复制会话地址");
    }

    /// Open the Tab Actions sheet (rename / detach / close+kill) for `id`.
    pub fn open_tab_actions(&self, id: &str) {
        let existing = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == id).map(AgentSession::runtime_clone));
        let Some(agent) = existing else {
            return;
        };
        let initial = agent.custom_tab_title.unwrap_or_default();
        self.tab_action_agent_id.set(id.to_owned());
        self.tab_action_title.set(initial);
        self.tab_action_open.set(true);
    }

    pub fn save_tab_rename(&self) {
        let id = self.tab_action_agent_id.get_untracked();
        let next = self.tab_action_title.get_untracked().trim().to_owned();
        self.apply_tab_rename(&id, &next);
    }

    pub fn reset_tab_rename(&self) {
        let id = self.tab_action_agent_id.get_untracked();
        self.tab_action_title.set(String::new());
        self.apply_tab_rename(&id, "");
    }

    fn apply_tab_rename(&self, id: &str, raw_name: &str) {
        let name = raw_name.trim().to_owned();
        let Some(agent) = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == id).map(AgentSession::runtime_clone))
        else {
            self.tab_action_open.set(false);
            return;
        };
        if !self.session_is_writable(&agent) {
            return;
        }
        let prev_custom = agent.custom_tab_title.clone();
        let prev_title = agent.title.clone();
        let fallback_title = if name.is_empty() {
            agent
                .app_hint
                .as_deref()
                .or(agent.terminal_address.as_deref())
                .unwrap_or("shell")
                .to_owned()
        } else {
            name.clone()
        };
        self.agents.update(|list| {
            for a in list.iter_mut() {
                if a.id == id {
                    a.custom_tab_title = (!name.is_empty()).then(|| name.clone());
                    a.title = fallback_title.clone();
                }
            }
        });
        self.tab_action_open.set(false);
        self.mark_cache_dirty();
        let Some((host_id, address)) = live_target(&agent) else {
            self.show_toast(if name.is_empty() {
                "已恢复自动标题"
            } else {
                "已重命名 Tab"
            });
            return;
        };
        let Some(core) = core_io::core() else {
            return;
        };
        let id_owned = id.to_owned();
        let label_value = name.clone();
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_id))?;
            client.set_label(
                &address,
                yard_core::tab_sync::TAB_TITLE_LABEL,
                &label_value,
            )?;
            Ok(())
        };
        let toast_ok = if name.is_empty() {
            "已恢复自动标题并同步"
        } else {
            "已重命名并同步"
        };
        self.run_background(work, move |st, res| match res {
            Ok(()) => st.show_toast(toast_ok),
            Err(err) => {
                st.agents.update(|list| {
                    for a in list.iter_mut() {
                        if a.id == id_owned {
                            a.custom_tab_title = prev_custom.clone();
                            a.title = prev_title.clone();
                        }
                    }
                });
                st.show_toast(format!("同步重命名失败：{err}"));
            }
        });
    }

    /// Close a tab synced with desktop: always sets `neo-yard.tab = "0"`, and
    /// kills the remote process when `kill_process` is true.
    pub fn close_tab_session(&self, id: &str, kill_process: bool) {
        let Some(agent) = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == id).map(AgentSession::runtime_clone))
        else {
            return;
        };
        if !self.session_is_writable(&agent) {
            return;
        }
        let siblings: Vec<AgentSession> = self.agents.with_untracked(|list| {
            project_tabs_for_session(list, &agent)
                .into_iter()
                .filter(|t| t.id != id)
                .collect()
        });
        let was_active = self.active_agent_id.get_untracked() == id;
        let removed_backup = self
            .agents
            .with_untracked(|list| list.iter().find(|a| a.id == id).cloned());
        if was_active {
            self.close_terminal_session();
            self.stop_transcript_watch();
            self.stop_live_poll();
        }
        self.agents.update(|list| list.retain(|a| a.id != id));
        if let Some(host_id) = agent.machine_id.as_deref() {
            let hid = host_id.to_owned();
            self.machines.update(|list| {
                for m in list.iter_mut() {
                    if m.id == hid {
                        m.active_agents = m.active_agents.saturating_sub(1);
                    }
                }
            });
        }
        self.mark_cache_dirty();
        if was_active {
            if let Some(next) = siblings.first() {
                let mode = self.panel_mode.get_untracked();
                self.open_agent(&next.id, mode);
            } else {
                self.exit_agent();
            }
        }

        let Some((host_id, address)) = live_target(&agent) else {
            self.show_toast(if kill_process {
                "已关闭并结束会话"
            } else {
                "已移出 Tab"
            });
            return;
        };
        let Some(core) = core_io::core() else {
            return;
        };
        let host_for_sync = host_id.clone();
        let host_epoch = self.host_epoch(&host_id);
        let work = move || -> Result<(), String> {
            let client = core.hc_client_for(Some(&host_id))?;
            let label_res = client.label(
                &address,
                serde_json::json!({
                    yard_core::tab_sync::TAB_LABEL: yard_core::tab_sync::TAB_CLOSED,
                    yard_core::tab_sync::ACTIVE_LABEL: "",
                }),
            );
            if kill_process {
                client.kill(&address)?;
            } else {
                label_res?;
            }
            Ok(())
        };
        let toast_ok = if kill_process {
            "已关闭并结束进程（双端同步）"
        } else {
            "已移出 Tab（后台保留，双端同步）"
        };
        self.run_background(work, move |st, res| match res {
            Ok(()) => st.show_toast(toast_ok),
            Err(err) => {
                if let Some(backup) = removed_backup.clone() {
                    st.agents.update(|list| {
                        if !list.iter().any(|a| a.id == backup.id) {
                            list.insert(0, backup);
                        }
                    });
                }
                if is_ssh_transport_lost_error(&err)
                    && st.epoch_is_current(&host_for_sync, host_epoch)
                {
                    st.handle_host_transport_loss(&host_for_sync, &err, false);
                } else {
                    st.sync_host_sessions_impl(&host_for_sync, false);
                }
                st.show_toast(format!("关闭 Tab 失败：{err}"));
            }
        });
    }

    /// Unique non-empty working directories observed on live sessions for `host_id`.
    pub fn recent_cwds_for_host(&self, host_id: &str) -> Vec<String> {
        let mut out = Vec::new();
        for a in self.agents.get_untracked() {
            if a.is_live && a.machine_id.as_deref() == Some(host_id) {
                for candidate in [a.project_cwd.as_deref(), Some(a.cwd.as_str())]
                    .into_iter()
                    .flatten()
                {
                    let cwd = candidate.trim();
                    if !cwd.is_empty() && !out.iter().any(|existing: &String| existing == cwd) {
                        out.push(cwd.to_owned());
                    }
                }
            }
        }
        out
    }

    /// Open the New Session sheet preselecting the active session's project
    /// `(host_id, project_cwd, project_meta)` so the new tab syncs cleanly into
    /// the same desktop project.
    pub fn open_new_session_for_active_project(&self) {
        let Some(agent) = self.active_agent.get_untracked() else {
            self.open_new_session(None);
            return;
        };
        let cwd = agent
            .project_cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| agent.cwd.trim())
            .to_owned();
        let meta = if !cwd.is_empty() {
            let name = agent
                .project_name
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    cwd.trim_end_matches(['/', '\\'])
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or(&cwd)
                        .to_owned()
                });
            let accent = agent
                .project_accent
                .clone()
                .unwrap_or_else(|| "blue".to_owned());
            Some(yard_core::tab_sync::TabProjectMeta::normalized(
                &cwd,
                &name,
                &agent.project_badge,
                &accent,
            ))
        } else {
            None
        };
        self.open_new_session_with_project(agent.machine_id.as_deref(), &cwd, meta);
    }

    /// Open the New Session sheet preselecting `host_id`, or the active/first
    /// online real host. When no real host is online, guide the user to Add Host.
    pub fn open_new_session(&self, host_id: Option<&str>) {
        self.open_new_session_with_project(host_id, "", None);
    }

    fn open_new_session_with_project(
        &self,
        host_id: Option<&str>,
        preset_cwd: &str,
        preset_meta: Option<yard_core::tab_sync::TabProjectMeta>,
    ) {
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
        self.new_session_dir_picker_open.set(false);
        self.new_session_cwd.set(preset_cwd.to_owned());
        self.new_session_project.set(preset_meta);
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
        let host_cleanup = host_id.to_owned();
        let work = move || core.probe_agents(Some(&host_work));
        self.run_background_guarded(
            work,
            move |st| {
                if st.agents_probing_host.get_untracked().as_deref() == Some(host_cleanup.as_str()) {
                    st.agents_probing_host.set(None);
                }
            },
            move |st, res| {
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
            },
        );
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
        // Resolve owning project metadata so desktop auto-adopts the new tab
        // into the exact same project (and never drops it into the wrong one).
        let project_meta: Option<yard_core::tab_sync::TabProjectMeta> = {
            let preset = self.new_session_project.get_untracked();
            let norm_cwd = cwd_spec
                .as_deref()
                .map(yard_core::tab_sync::project_key_for_compare)
                .unwrap_or_default();
            if let Some(p) = preset
                && !norm_cwd.is_empty()
                && yard_core::tab_sync::project_key_for_compare(&p.cwd) == norm_cwd
            {
                Some(p)
            } else if let Some(ref cwd_val) = cwd_spec {
                self.agents
                    .with_untracked(|list| {
                        list.iter()
                            .find(|a| {
                                a.is_live
                                    && a.machine_id.as_deref() == Some(host_id)
                                    && project_group_key(a).as_deref() == Some(norm_cwd.as_str())
                            })
                            .map(|a| {
                                let name = a
                                    .project_name
                                    .clone()
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or_else(|| {
                                        cwd_val
                                            .trim_end_matches(['/', '\\'])
                                            .rsplit(['/', '\\'])
                                            .next()
                                            .unwrap_or(cwd_val)
                                            .to_owned()
                                    });
                                yard_core::tab_sync::TabProjectMeta::normalized(
                                    cwd_val,
                                    &name,
                                    &a.project_badge,
                                    a.project_accent.as_deref().unwrap_or("blue"),
                                )
                            })
                    })
                    .or_else(|| {
                        let name = cwd_val
                            .trim_end_matches(['/', '\\'])
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or(cwd_val)
                            .to_owned();
                        let code = core_io::project_badge_from_cwd(cwd_val);
                        Some(yard_core::tab_sync::TabProjectMeta::normalized(
                            cwd_val, &name, &code, "blue",
                        ))
                    })
            } else {
                None
            }
        };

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
            let labels = match project_meta {
                Some(meta) => {
                    let space = core.herdr_space_id(Some(&host_work), &meta.cwd, &meta.name);
                    yard_core::tab_sync::with_herdr_space_label(
                        meta.build_labels("mobile", None, name_spec.as_deref(), false),
                        &space,
                    )
                }
                None => serde_json::json!({
                    yard_core::tab_sync::TAB_LABEL: yard_core::tab_sync::TAB_OPEN,
                    yard_core::tab_sync::SOURCE_LABEL: "mobile",
                }),
            };
            let spec = yard_hc::TerminalRunSpec {
                argv: launch_argv,
                line,
                cwd: cwd_spec,
                labels,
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
                    if s.created_at_ms == 0 {
                        s.created_at_ms = now_epoch_ms();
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
                    let sid = core_io::live_session_id(&host_apply, &address);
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
                if is_ssh_transport_lost_error(&err) {
                    st.handle_host_transport_loss(&host_apply, &err, false);
                }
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
    fn submit_composer_queues_or_steers_while_working() {
        with_state(|s| {
            let agent_id = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.saved)
                .map(|_| ())
                .and_then(|_| s.agents.get_untracked().into_iter().next())
                .map(|a| a.id)
                .unwrap_or_default();
            let id = if agent_id.is_empty() {
                s.agents
                    .get_untracked()
                    .into_iter()
                    .next()
                    .expect("preview agent")
                    .id
            } else {
                agent_id
            };
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == id {
                        a.status = AgentStatus::Working;
                        a.is_live = false;
                    }
                }
            });
            s.set_compose_send_mode(ComposeSendMode::Queue);
            s.set_active_compose_draft("follow up");
            s.submit_composer("follow up", false);
            assert!(s.active_compose_draft_now().is_empty());
            let queued = s
                .queued_prompts
                .get_untracked()
                .get(&id)
                .cloned()
                .unwrap_or_default();
            assert_eq!(queued.len(), 1);
            assert_eq!(queued[0].text, "follow up");
            let chat_len_before = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .map(|a| a.chat.len())
                .unwrap_or(0);

            // Long-press alternate action steers immediately instead of queueing.
            s.set_active_compose_draft("steer now");
            s.submit_composer("steer now", true);
            assert!(s.active_compose_draft_now().is_empty());
            assert_eq!(
                s.queued_prompts
                    .get_untracked()
                    .get(&id)
                    .map(Vec::len)
                    .unwrap_or(0),
                1
            );
            let chat_len_after = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .map(|a| a.chat.len())
                .unwrap_or(0);
            assert_eq!(chat_len_after, chat_len_before + 1);

            let prompt_id = s.queued_prompts.get_untracked()[&id][0].id.clone();
            s.remove_queued_prompt(&id, &prompt_id);
            assert!(s.queued_prompts.get_untracked().is_empty());
        });
    }

    #[test]
    fn rename_host_updates_machine_and_restores_default_when_empty() {
        with_state(|s| {
            let machine = s
                .machines
                .get_untracked()
                .into_iter()
                .next()
                .expect("machine");
            let id = machine.id.clone();
            s.open_rename_host(&id);
            assert!(s.rename_host_open.get_untracked());
            assert_eq!(s.rename_host_name.get_untracked(), machine.name);

            s.rename_host_name.set("开发机".to_owned());
            s.save_host_rename();
            assert!(!s.rename_host_open.get_untracked());
            let updated = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == id)
                .unwrap();
            assert_eq!(updated.name, "开发机");

            s.open_rename_host(&id);
            s.rename_host_name.set(String::new());
            s.save_host_rename();
            let restored = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == id)
                .unwrap();
            assert_eq!(restored.name, default_host_name(&machine.host));
        });
    }

    #[test]
    fn tab_actions_open_prefills_and_renames_demo_tab() {
        with_state(|s| {
            let id = s.agents.get_untracked()[0].id.clone();
            s.open_tab_actions(&id);
            assert!(s.tab_action_open.get_untracked());
            assert_eq!(s.tab_action_agent_id.get_untracked(), id);
            s.tab_action_title.set("我的标签".to_owned());
            s.save_tab_rename();
            assert!(!s.tab_action_open.get_untracked());
            let renamed = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .unwrap();
            assert_eq!(renamed.custom_tab_title.as_deref(), Some("我的标签"));
            assert_eq!(renamed.title, "我的标签");
        });
    }

    #[test]
    fn edit_host_updates_endpoint_and_validates_port() {
        with_state(|s| {
            let machine = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == "workpc")
                .expect("workpc");
            s.open_rename_host(&machine.id);
            assert_eq!(s.rename_host_host.get_untracked(), machine.host);
            assert_eq!(s.rename_host_port.get_untracked(), machine.port.to_string());
            assert_eq!(s.rename_host_user.get_untracked(), machine.user);

            s.rename_host_name.set("新开发机".to_owned());
            s.rename_host_host.set("new.example.com".to_owned());
            s.rename_host_port.set("2222".to_owned());
            s.rename_host_user.set("alice".to_owned());
            s.save_host_rename();
            assert!(!s.rename_host_open.get_untracked());
            let updated = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == "workpc")
                .unwrap();
            assert_eq!(updated.name, "新开发机");
            assert_eq!(updated.host, "new.example.com");
            assert_eq!(updated.port, 2222);
            assert_eq!(updated.user, "alice");

            s.open_rename_host(&machine.id);
            s.rename_host_port.set("0".to_owned());
            s.save_host_rename();
            assert!(s.rename_host_open.get_untracked());
            let unchanged = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == "workpc")
                .unwrap();
            assert_eq!(unchanged.port, 2222);
            s.rename_host_open.set(false);
        });
    }

    #[test]
    fn shared_active_candidate_uses_highest_stamp_and_ignores_demos() {
        with_state(|s| {
            let mut a = s.agents.get_untracked().into_iter().next().unwrap();
            a.id = "live:a".into();
            a.is_live = true;
            a.machine_id = Some("h1".into());
            a.terminal_address = Some("t1".into());
            a.active_seq = 3;
            a.active_client = "desktop".into();
            let mut b = a.clone();
            b.id = "live:b".into();
            b.terminal_address = Some("t2".into());
            b.active_seq = 7;
            b.active_client = "mobile".into();
            let mut demo = a.clone();
            demo.id = "demo".into();
            demo.is_live = false;
            demo.active_seq = 99;
            s.agents.set(vec![a, b, demo]);
            let (id, addr, stamp) = s.shared_active_candidate().unwrap();
            assert_eq!(id, "live:b");
            assert_eq!(addr, "t2");
            assert_eq!(stamp.seq, 7);
            assert_eq!(stamp.client, "mobile");
        });
    }

    #[test]
    fn shared_active_follows_remote_session_only_when_agent_panel_visible() {
        with_state(|s| {
            let mut a = s.agents.get_untracked().into_iter().next().unwrap();
            a.id = "live:a".into();
            a.is_live = true;
            a.machine_id = Some("h1".into());
            a.terminal_address = Some("t1".into());
            a.active_seq = 4;
            a.active_client = "desktop".into();
            s.agents.set(vec![a]);
            // Inbox is visible: do not yank the user into the agent panel.
            s.active_tab.set(MobileTab::Inbox);
            s.reconcile_shared_active();
            assert_eq!(s.active_agent_id.get_untracked(), "a1");

            // Agent panel is visible: follow the shared active session.
            s.active_tab.set(MobileTab::Agent);
            s.reconcile_shared_active();
            assert_eq!(s.active_agent_id.get_untracked(), "live:a");
            assert_eq!(s.active_tab.get_untracked(), MobileTab::Agent);
        });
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
                None,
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
            assert_eq!(c.archived, 0);
            assert_eq!(c.online_machines, 2);
            assert_eq!(c.offline_machines, 1);
        });
    }

    #[test]
    fn counts_exclude_archived_sessions_and_track_archived_count() {
        with_state(|s| {
            let now = now_epoch_ms();
            let mut list = initial_agents();
            // a1 (Blocked) becomes archived by age (>7d); a3 (Working) becomes
            // archived because it is not a synced tab.
            list[0].last_activity_ms = now.saturating_sub(SESSION_ARCHIVE_AFTER_MS + 60_000);
            list[2].is_synced_tab = false;
            s.agents.set(list);

            let c = s.counts.get_untracked();
            assert_eq!(c.all, 3);
            assert_eq!(c.blocked, 0);
            assert_eq!(c.working, 1);
            assert_eq!(c.done, 1);
            assert_eq!(c.archived, 2);

            s.open_archived_page();
            assert!(s.inbox_more_open.get_untracked());
            s.switch_main_tab(MainTab::Code);
            assert!(!s.inbox_more_open.get_untracked());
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
                None,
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
    fn model_catalog_resolves_missing_context_window_percentage() {
        use yard_core::ContextUsage;

        with_state(|s| {
            let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
            agent.is_live = true;
            agent.machine_id = Some("vps".into());
            agent.app_hint = Some("pi".into());
            agent.context_usage = Some(ContextUsage {
                used_tokens: 250_000,
                window_tokens: None,
                model: Some("group/dsf4.1".into()),
                ts_ms: Some(1_000),
            });
            let id = agent.id.clone();
            s.agents.set(vec![agent]);
            s.model_catalogs.borrow_mut().insert(
                model_catalog_key("vps", AgentCliKind::Pi),
                vec![AgentModelOption {
                    id: "magpie/group/dsf4.1".into(),
                    label: "group/dsf4.1".into(),
                    detail: "magpie · 1.0M ctx".into(),
                    context_tokens: Some(1_000_000),
                }],
            );
            s.resolve_context_window_for_agent(&id);
            let updated = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|agent| agent.id == id)
                .unwrap();
            let usage = updated.context_usage.expect("usage");
            assert_eq!(usage.window_tokens, Some(1_000_000));
            assert_eq!(usage.percent(), Some(25));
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
                host_id: "vps".into(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: false,
                    source: TranscriptSource::Claude,
                    context_usage: Some(usage.clone()),
                }),
                transcript_failure: None,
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
                host_id: "vps".into(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: false,
                    source: TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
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
                host_id: "vps".into(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: true,
                    source: TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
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
            session_start_ms: None,
            score: 110,
            reason: "pi sessions dir; app hint matches; modified 5s ago".into(),
            size_bytes: 10,
        };
        let own = TranscriptCandidate {
            path: "/root/.pi/agent/sessions/--tmp-b--/old.jsonl".into(),
            source: TranscriptSource::Pi,
            mtime_ms: Some(1),
            session_start_ms: None,
            score: 105,
            reason: "pi sessions dir; session cwd matches; app hint matches; older session file".into(),
            size_bytes: 10,
        };
        assert_eq!(
            pick_transcript_candidate(&[wrong.clone(), own.clone()], Some("pi"), None, None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(own.path.as_str())
        );
        // A new session with no file of its own must not borrow another
        // directory's recent transcript.
        assert!(pick_transcript_candidate(&[wrong.clone()], Some("pi"), None, None, &HashSet::new()).is_none());
        // A session started after an old same-cwd file must wait for its own
        // transcript instead of attaching the older conversation.
        assert!(pick_transcript_candidate(
            &[own.clone()],
            Some("pi"),
            Some(10_000_000),
            None,
            &HashSet::new()
        )
        .is_none());
        // A fresh same-cwd file created around session start is accepted.
        assert_eq!(
            pick_transcript_candidate(&[own.clone()], Some("pi"), Some(1_500), None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(own.path.as_str())
        );
        // OpenCode cmdline candidates (Linux `/proc` scan) are strong matches
        // even though their reason does not contain "session cwd matches".
        let opencode_cmdline = TranscriptCandidate {
            path: "opencode-db:///home/u/.local/share/opencode/opencode.db#ses_1".into(),
            source: TranscriptSource::OpenCode,
            mtime_ms: None,
            session_start_ms: None,
            score: 1000,
            reason: "opencode cmdline -s ses_1 on pid 42".into(),
            size_bytes: 100,
        };
        assert_eq!(
            pick_transcript_candidate(&[opencode_cmdline.clone()], Some("opencode"), None, None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(opencode_cmdline.path.as_str())
        );
        // Non-cwd-scoped sources (antigravity) still fall back normally.
        let agy = TranscriptCandidate {
            source: TranscriptSource::Antigravity,
            ..wrong
        };
        assert_eq!(
            pick_transcript_candidate(&[agy.clone()], Some("antigravity"), None, None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(agy.path.as_str())
        );
    }

    #[test]
    fn transcript_candidate_follows_active_file_after_pi_session_switch() {
        use yard_core::{TranscriptCandidate, TranscriptSource};
        let make = |name: &str, mtime_ms: u64, score: i32| TranscriptCandidate {
            path: format!("/root/.pi/agent/sessions/--home--/{name}"),
            source: TranscriptSource::Pi,
            mtime_ms: Some(mtime_ms),
            session_start_ms: None,
            score,
            reason: "pi sessions dir; session cwd matches; app hint matches".into(),
            size_bytes: 100,
        };
        let t16_file = make(
            "2026-12-09T14-31-27-661Z_01a25b37.jsonl",
            1_798_784_391_116,
            105,
        );
        let old_t17_file = make(
            "2026-12-09T14-48-31-530Z_01a25b47.jsonl",
            1_796_907_843_872,
            117,
        );
        let active_t17_file = make(
            "2026-12-10T13-04-06-482Z_01a2600d.jsonl",
            1_798_784_303_218,
            105,
        );
        assert_eq!(
            parse_transcript_path_start_ms(&t16_file.path),
            Some(1_796_826_687_661)
        );
        assert_eq!(
            parse_transcript_path_start_ms(&old_t17_file.path),
            Some(1_796_827_711_530)
        );
        assert_eq!(
            parse_transcript_path_start_ms(&active_t17_file.path),
            Some(1_796_907_846_482)
        );
        let all = [
            t16_file.clone(),
            old_t17_file.clone(),
            active_t17_file.clone(),
        ];
        // Terminal t17 was created just before the old 22:48 transcript, then
        // `/new` switched it to the newer file that is still being written.
        // The stale old file must not win just because its start is nearer.
        assert_eq!(
            pick_transcript_candidate(
                &all,
                Some("pi"),
                Some(1_796_827_708_807),
                Some(1_798_784_303_222),
                &HashSet::new(),
            )
            .map(|c| c.path.as_str()),
            Some(active_t17_file.path.as_str())
        );
        // Terminal t16 is actively writing its own file while t17's file is
        // slightly newer; activity proximity + start isolation keeps t16.
        assert_eq!(
            pick_transcript_candidate(
                &all,
                Some("pi"),
                Some(1_796_729_074_917),
                Some(1_798_784_391_116),
                &HashSet::new(),
            )
            .map(|c| c.path.as_str()),
            Some(t16_file.path.as_str())
        );
    }

    #[test]
    fn transcript_candidates_isolate_same_cwd_sessions() {
        use yard_core::{TranscriptCandidate, TranscriptSource};
        let make = |path: &str, started: u64, score: i32| TranscriptCandidate {
            path: path.to_owned(),
            source: TranscriptSource::Claude,
            mtime_ms: Some(9_000_000),
            session_start_ms: Some(started),
            score,
            reason: "claude project dir; session cwd matches; app hint matches".into(),
            size_bytes: 10,
        };
        let a = make("/home/u/.claude/projects/-repo/a.jsonl", 1_000_000, 100);
        let b = make("/home/u/.claude/projects/-repo/b.jsonl", 5_000_000, 140);
        let both = [a.clone(), b.clone()];

        // Session A (started at 1_000_000) picks its own older transcript even
        // though B's file has a higher mtime-based score.
        assert_eq!(
            pick_transcript_candidate(&both, Some("claude"), Some(1_000_500), None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(a.path.as_str())
        );
        // Session B (started later) rejects A's older conversation and picks B.
        assert_eq!(
            pick_transcript_candidate(&both, Some("claude"), Some(5_000_500), None, &HashSet::new())
                .map(|c| c.path.as_str()),
            Some(b.path.as_str())
        );
        // A path already claimed by another session is never borrowed.
        let mut claimed = HashSet::new();
        claimed.insert(a.path.clone());
        assert_eq!(
            pick_transcript_candidate(&both, Some("claude"), Some(1_000_500), None, &claimed)
                .map(|c| c.path.as_str()),
            Some(b.path.as_str())
        );
        assert!(
            pick_transcript_candidate(&[a.clone()], Some("claude"), Some(1_000_500), None, &claimed)
                .is_none()
        );
    }

    #[test]
    fn new_session_never_borrows_prior_same_agent_history_even_without_hint_or_for_agy() {
        use yard_core::{TranscriptCandidate, TranscriptSource};

        let claude_prev = TranscriptCandidate {
            path: "/home/u/.claude/projects/-repo/prev.jsonl".into(),
            source: TranscriptSource::Claude,
            mtime_ms: Some(1_025_000),
            session_start_ms: Some(1_000_000),
            score: 140,
            reason: "claude project dir; session cwd matches; app hint matches".into(),
            size_bytes: 500,
        };
        // Even 30 seconds after the previous session started (well within the
        // old 120s window), a brand-new session must wait for its own file.
        assert!(pick_transcript_candidate(
            &[claude_prev.clone()],
            Some("claude"),
            Some(1_030_000),
            Some(1_030_000),
            &HashSet::new(),
        )
        .is_none());
        // Even if app_hint is temporarily None (e.g. before OSC 7501 arrives),
        // an older transcript must never leak via the best_any fallback.
        assert!(pick_transcript_candidate(
            &[claude_prev.clone()],
            None,
            Some(1_030_000),
            Some(1_030_000),
            &HashSet::new(),
        )
        .is_none());
        // Unrelated directory cwd-scoped candidate must also be rejected when
        // app_hint is None.
        let other_dir_pi = TranscriptCandidate {
            path: "/home/u/.pi/agent/sessions/--other--/2026-12-09T14-31-27-661Z_a.jsonl".into(),
            source: TranscriptSource::Pi,
            mtime_ms: Some(1_030_500),
            session_start_ms: Some(1_030_100),
            score: 120,
            reason: "pi sessions dir; modified 1s ago".into(),
            size_bytes: 100,
        };
        assert!(pick_transcript_candidate(
            &[other_dir_pi],
            None,
            Some(1_030_000),
            Some(1_030_000),
            &HashSet::new(),
        )
        .is_none());

        // Antigravity (`agy`) newly created sessions must also reject prior
        // conversations created before this terminal started.
        let agy_prev = TranscriptCandidate {
            path: "/home/u/.gemini/antigravity-cli/brain/old-id/.system_generated/logs/transcript.jsonl".into(),
            source: TranscriptSource::Antigravity,
            mtime_ms: Some(1_029_000),
            session_start_ms: Some(1_000_000),
            score: 120,
            reason: "antigravity brain log; app hint matches".into(),
            size_bytes: 500,
        };
        assert!(pick_transcript_candidate(
            &[agy_prev],
            Some("antigravity"),
            Some(1_030_000),
            Some(1_030_000),
            &HashSet::new(),
        )
        .is_none());

        // Local-time Codex rollout filenames (no trailing `Z`) must not be
        // misparsed as UTC (which would shift them +8h into the future in UTC+8).
        assert!(parse_transcript_path_start_ms(
            "/home/u/.codex/sessions/2026/12/30/rollout-2026-12-30T14-31-27-abc.jsonl"
        )
        .is_none());
    }

    #[test]
    fn apply_live_refresh_rejects_transcript_claimed_by_another_session() {
        use yard_core::{ChatItem as CoreItem, ChatItemKind, TranscriptSource};
        with_state(|s| {
            s.motion_mode.set(MotionMode::Off);
            let mut a = s.agents.get_untracked().into_iter().next().unwrap();
            a.id = "live:vps:t1".into();
            a.is_live = true;
            a.machine_id = Some("vps".into());
            a.terminal_address = Some("t1".into());
            a.transcript_path = Some("/tmp/a.jsonl".into());
            a.transcript_started_ms = Some(1_000);
            a.transcript_status = TranscriptStatus::Found;
            a.transcript_checked = true;
            a.chat = vec![ChatItem::Assistant {
                id: "a-1".into(),
                text: "session A".into(),
            }];
            let mut b = a.clone();
            b.id = "live:vps:t2".into();
            b.terminal_address = Some("t2".into());
            b.transcript_path = None;
            b.transcript_started_ms = None;
            b.chat = vec![
                ChatItem::User {
                    id: "u-9".into(),
                    text: "local draft message".into(),
                    time: "10:00".into(),
                },
                ChatItem::Assistant {
                    id: "wrong".into(),
                    text: "leaked from A".into(),
                },
            ];
            s.agents.set(vec![a, b]);

            s.apply_live_refresh(LiveRefreshResult {
                agent_id: "live:vps:t2".into(),
                host_id: "vps".into(),
                host_epoch: 0,
                transcript_path: Some("/tmp/a.jsonl".into()),
                transcript_started_ms: Some(1_000),
                tail: Some(TranscriptTailResult {
                    items: vec![CoreItem {
                        id: "a-1".into(),
                        seq: 1,
                        ts_ms: Some(1_000),
                        kind: ChatItemKind::AssistantText {
                            markdown: "session A".into(),
                            streaming: false,
                        },
                    }],
                    cursor: TranscriptCursor::new("/tmp/a.jsonl"),
                    truncated_reset: false,
                    source: TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });

            let agents = s.agents.get_untracked();
            let a = agents.iter().find(|a| a.id == "live:vps:t1").unwrap();
            let b = agents.iter().find(|a| a.id == "live:vps:t2").unwrap();
            assert_eq!(a.transcript_path.as_deref(), Some("/tmp/a.jsonl"));
            assert_eq!(a.chat.len(), 1);
            // B loses the duplicate transcript and leaked chat, keeps only
            // its own optimistic local message, and waits for a fresh match.
            assert!(b.transcript_path.is_none());
            assert!(b.transcript_cursor.is_none());
            assert!(b.transcript_started_ms.is_none());
            assert_eq!(b.transcript_status, TranscriptStatus::Waiting);
            assert_eq!(b.chat.len(), 1);
            assert!(matches!(&b.chat[0], ChatItem::User { id, .. } if id == "u-9"));
        });
    }

    #[test]
    fn compose_and_terminal_drafts_are_isolated_per_session() {
        with_state(|s| {
            s.open_agent("a1", PanelMode::Chat);
            s.set_active_compose_draft("draft for a1");
            s.set_active_terminal_compose_draft("term a1");
            s.open_agent("a2", PanelMode::Chat);
            assert_eq!(s.active_compose_draft_now(), "");
            assert_eq!(s.active_terminal_compose_draft_now(), "");
            s.set_active_compose_draft("draft for a2");
            s.set_active_terminal_compose_draft("term a2");

            s.open_agent("a1", PanelMode::Chat);
            assert_eq!(s.active_compose_draft_now(), "draft for a1");
            assert_eq!(s.active_terminal_compose_draft_now(), "term a1");
            s.open_agent("a2", PanelMode::Chat);
            assert_eq!(s.active_compose_draft_now(), "draft for a2");
            assert_eq!(s.active_terminal_compose_draft_now(), "term a2");
        });
    }

    #[test]
    fn terminal_line_draft_tracks_slash_commands_and_controls() {
        let mut draft = String::new();
        advance_terminal_line_draft(&mut draft, "/com");
        assert_eq!(draft, "/com");
        advance_terminal_line_draft(&mut draft, "\x7f");
        assert_eq!(draft, "/co");
        advance_terminal_line_draft(&mut draft, "m");
        assert_eq!(draft, "/com");
        advance_terminal_line_draft(&mut draft, "\r");
        assert!(draft.is_empty());
        advance_terminal_line_draft(&mut draft, "/compact");
        // Cursor movement invalidates the shadow line.
        advance_terminal_line_draft(&mut draft, "\x1b[A");
        assert!(draft.is_empty());
        advance_terminal_line_draft(&mut draft, "abc");
        advance_terminal_line_draft(&mut draft, "\x03");
        assert!(draft.is_empty());
    }

    #[test]
    fn runtime_clone_drops_transcripts_but_keeps_live_metadata() {
        with_state(|s| {
            let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
            agent.is_live = true;
            agent.cache_hydrated = true;
            agent.transcript_status = TranscriptStatus::Found;
            agent.transcript_path = Some("/tmp/s.jsonl".into());
            agent.transcript_started_ms = Some(123);
            let light = agent.runtime_clone();
            assert_eq!(light.id, agent.id);
            assert_eq!(light.status, agent.status);
            assert_eq!(light.transcript_status, TranscriptStatus::Found);
            assert_eq!(light.transcript_path.as_deref(), Some("/tmp/s.jsonl"));
            assert_eq!(light.transcript_started_ms, Some(123));
            assert!(light.cache_hydrated);
            assert!(light.chat.is_empty());
            assert!(light.terminal.is_empty());
        });
    }

    #[test]
    fn metadata_only_refresh_preserves_chat_and_terminal_history() {
        with_state(|s| {
            s.motion_mode.set(MotionMode::Off);
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == agent_id {
                        a.terminal = vec![TermLine {
                            text: "kept terminal".into(),
                            tone: TermTone::Muted,
                        }];
                        a.transcript_started_ms = Some(1_000);
                    }
                }
            });
            // Empty incremental tail: metadata-only path must not wipe history.
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: Some(1_000),
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: false,
                    source: yard_core::TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.chat.len(), 1);
            assert_eq!(agent.chat[0].id(), "a1");
            assert_eq!(agent.terminal.len(), 1);
            assert_eq!(agent.terminal[0].text, "kept terminal");
        });
    }

    #[test]
    fn active_agent_never_falls_back_to_another_session() {
        with_state(|s| {
            assert!(s.active_agent.get_untracked().is_some());
            s.active_agent_id.set(String::new());
            assert!(s.active_agent.get_untracked().is_none());
            s.active_agent_id.set("missing".into());
            assert!(s.active_agent.get_untracked().is_none());
        });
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
            ChatItem::User { id, time, .. } if id == "pi:user:abc" && time == "13:20"
        ));
        // The same tail again is a no-op (polling must not rebuild the chat).
        let (changed, chat_changed) = merge_transcript_items(&mut chat, echoed, false);
        assert!(!changed && !chat_changed);
        // Repeating the same text on a later turn is NOT swallowed now that
        // the earlier optimistic `u-7` was promoted to `pi:user:abc`.
        let repeat = vec![ChatItem::User {
            id: "pi:user:def".into(),
            text: "hello".into(),
            time: "13:22".into(),
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut chat, repeat, false);
        assert!(changed && chat_changed);
        assert_eq!(chat.len(), 3);
        // An existing item updating in place counts as a chat change.
        let updated = vec![ChatItem::Assistant {
            id: "pi:msg:abc:0".into(),
            text: "hi there".into(),
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut chat, updated, false);
        assert!(changed && chat_changed);
        assert!(matches!(&chat[1], ChatItem::Assistant { text, .. } if text == "hi there"));
        // A tool result update from a stateless server keeps the richer
        // tool-call name, summary, diff_stats, file_id, and diff.
        let mut tools = vec![ChatItem::Tool {
            id: "pi:tool:1".into(),
            name: "Bash".into(),
            summary: "echo done".into(),
            output: Some("echo done".into()),
            status: ToolStatus::Running,
            diff_stats: Some((4, 1)),
            file_id: Some("src/lib.rs".into()),
            diff: Some("+line".into()),
        }];
        let result = vec![ChatItem::Tool {
            id: "pi:tool:1".into(),
            name: "Tool".into(),
            summary: "done".into(),
            output: Some("done".into()),
            status: ToolStatus::Done,
            diff_stats: None,
            file_id: None,
            diff: None,
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut tools, result, false);
        assert!(changed && chat_changed);
        assert!(matches!(
            &tools[0],
            ChatItem::Tool { name, summary, status, diff_stats, file_id, diff, .. }
                if name == "Bash"
                    && summary == "echo done"
                    && *status == ToolStatus::Done
                    && *diff_stats == Some((4, 1))
                    && file_id.as_deref() == Some("src/lib.rs")
                    && diff.as_deref() == Some("+line")
        ));
        // Truncated resets replace the transcript list while keeping un-echoed
        // optimistic `u-*` items.
        chat.push(ChatItem::User {
            id: "u-pending".into(),
            text: "just sent".into(),
            time: "13:23".into(),
        });
        let reset = vec![ChatItem::User {
            id: "pi:user:new".into(),
            text: "fresh".into(),
            time: "13:21".into(),
        }];
        let (changed, chat_changed) = merge_transcript_items(&mut chat, reset.clone(), true);
        assert!(changed && chat_changed);
        assert_eq!(chat.len(), 2);
        assert_eq!(chat[0].id(), "pi:user:new");
        assert_eq!(chat[1].id(), "u-pending");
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

    fn seed_online_live_session(s: &AppState, host_id: &str, agent_id: &str) {
        s.motion_mode.set(MotionMode::Off);
        let mut machine = s.machines.get_untracked().into_iter().next().unwrap();
        machine.id = host_id.to_owned();
        machine.saved = true;
        machine.online = true;
        machine.connecting = false;
        s.machines.set(vec![machine]);
        let mut agent = s.agents.get_untracked().into_iter().next().unwrap();
        agent.id = agent_id.to_owned();
        agent.is_live = true;
        agent.machine_id = Some(host_id.to_owned());
        agent.terminal_address = Some("t1".into());
        agent.transcript_path = Some("/tmp/s.jsonl".into());
        agent.transcript_cursor = Some(TranscriptCursor::new("/tmp/s.jsonl"));
        agent.transcript_status = TranscriptStatus::Found;
        agent.transcript_checked = true;
        agent.stale = false;
        agent.chat = vec![ChatItem::Assistant {
            id: "a1".into(),
            text: "cached".into(),
        }];
        s.agents.set(vec![agent]);
    }

    #[test]
    fn transport_failure_keeps_cached_session_and_schedules_reconnect() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::Transport(
                    "SSH connection is closed".into(),
                )),
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("cached session must survive transport loss");
            assert_eq!(agent.transcript_path.as_deref(), Some("/tmp/s.jsonl"));
            assert!(agent.transcript_cursor.is_some());
            assert_eq!(agent.chat.len(), 1);
            assert!(agent.stale);
            assert!(matches!(
                agent.transcript_status,
                TranscriptStatus::TransportLost(_)
            ));
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(!machine.online);
            assert!(s.retry_at.borrow().contains_key(host_id));
        });
    }

    #[test]
    fn channel_transport_failure_keeps_host_online_without_stale_chat() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::Transport(
                    "hc writer closed".into(),
                )),
                terminal_text: None,
                terminal_err: Some("channel closed".into()),
            });
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("session must survive channel failure");
            assert!(!agent.stale);
            assert_eq!(agent.transcript_status, TranscriptStatus::Found);
            assert_eq!(agent.chat.len(), 1);
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(machine.online);
            assert!(!s.retry_at.borrow().contains_key(host_id));
        });
    }

    #[test]
    fn soft_terminal_stream_loss_reattaches_without_host_offline() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_agent_id.set(agent_id.to_owned());
            s.panel_mode.set(PanelMode::Terminal);
            *s.terminal_target.borrow_mut() =
                Some((host_id.to_owned(), "t1".to_owned()));
            let reset_before = s.terminal_reset_seq.get_untracked();

            s.handle_terminal_stream_loss(host_id, "t1", 0);

            assert_eq!(
                s.terminal_status.get_untracked(),
                TerminalStatus::Reconnecting
            );
            assert_eq!(s.terminal_reset_seq.get_untracked(), reset_before);
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(machine.online);
            assert!(!s.retry_at.borrow().contains_key(host_id));
            assert!(s.terminal_failed_key.borrow().is_some());
            assert_eq!(s.terminal_retry_attempts.get(), 1);
            assert!(s.terminal_retry_at.borrow().is_some());
        });
    }

    #[test]
    fn reconnect_attempts_reset_only_after_stable_online_window() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.connect_attempts.borrow_mut().insert(host_id.to_owned(), 3);
            s.apply_connect_result(
                host_id,
                "VPS",
                0,
                ConnectResult::Connected {
                    latency_ms: 5,
                    fingerprint: "fp".into(),
                    connection_id: 1,
                    sessions: Vec::new(),
                    sync_error: None,
                    prefetched_chat: None,
                },
                false,
            );
            // A single successful connect must not immediately reset backoff.
            assert_eq!(
                s.connect_attempts.borrow().get(host_id).copied(),
                Some(3)
            );
            assert!(s.online_since.borrow().contains_key(host_id));
            *s.online_since
                .borrow_mut()
                .get_mut(host_id)
                .expect("online_since") =
                Instant::now() - Duration::from_secs(6);
            s.maybe_reset_reconnect_if_stable(host_id);
            assert!(!s.connect_attempts.borrow().contains_key(host_id));
        });
    }

    #[test]
    fn terminal_transport_loss_suspends_silently_for_reconnect() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_agent_id.set(agent_id.to_owned());
            s.panel_mode.set(PanelMode::Terminal);
            let reset_before = s.terminal_reset_seq.get_untracked();

            s.handle_host_transport_loss(host_id, "终端连接已断开", false);

            assert_eq!(
                s.terminal_status.get_untracked(),
                TerminalStatus::Reconnecting
            );
            // Preserve the last rendered VT screen during reconnect.
            assert_eq!(s.terminal_reset_seq.get_untracked(), reset_before);
            let machine = s
                .machines
                .get_untracked()
                .into_iter()
                .find(|m| m.id == host_id)
                .unwrap();
            assert!(!machine.online);
            assert!(s.retry_at.borrow().contains_key(host_id));
            assert!(!s.auto_paused.borrow().contains(host_id));
        });
    }

    #[test]
    fn offline_host_terminal_entry_uses_reconnecting_state_not_blank_connecting() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_agent_id.set(agent_id.to_owned());
            s.active_tab.set(MobileTab::Agent);
            s.panel_mode.set(PanelMode::Terminal);
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    if m.id == host_id {
                        m.online = false;
                        m.connecting = false;
                    }
                }
            });
            let reset_before = s.terminal_reset_seq.get_untracked();
            s.terminal_status.set(TerminalStatus::Idle);

            s.request_terminal_sync();

            assert_eq!(
                s.terminal_status.get_untracked(),
                TerminalStatus::Reconnecting
            );
            assert_eq!(s.terminal_reset_seq.get_untracked(), reset_before);
        });
    }

    #[test]
    fn backgrounding_terminal_keeps_last_screen_for_silent_reattach() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_agent_id.set(agent_id.to_owned());
            s.panel_mode.set(PanelMode::Terminal);
            *s.terminal_target.borrow_mut() = Some((host_id.to_owned(), "t1".to_owned()));
            let reset_before = s.terminal_reset_seq.get_untracked();

            s.apply_environment(
                nsh_core::platform::Lifecycle::Background,
                true,
                nsh_core::platform::NetworkKind::Unknown,
                0,
            );

            assert_eq!(
                s.terminal_status.get_untracked(),
                TerminalStatus::Reconnecting
            );
            assert_eq!(s.terminal_reset_seq.get_untracked(), reset_before);
            assert!(s.terminal_target.borrow().is_none());
        });
    }

    #[test]
    fn connect_failure_keeps_sessions_as_stale_cache_and_backs_off() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.apply_connect_result(
                host_id,
                "VPS",
                0,
                ConnectResult::Failed("SSH handshake timed out".into()),
                false,
            );
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("cached session must survive connect failure");
            assert!(agent.stale);
            assert_eq!(agent.chat.len(), 1);
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(!machine.online);
            assert!(s.retry_at.borrow().contains_key(host_id));
            assert!(!s.auto_paused.borrow().contains(host_id));

            // A permanent auth rejection pauses auto-retries but keeps cache.
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    m.online = true;
                }
            });
            s.apply_connect_result(
                host_id,
                "VPS",
                0,
                ConnectResult::Failed(
                    "SSH publickey authentication rejected; authorize the device public key on the remote host"
                        .into(),
                ),
                false,
            );
            assert!(s.auto_paused.borrow().contains(host_id));
            assert!(s
                .agents
                .get_untracked()
                .iter()
                .any(|a| a.id == agent_id && a.stale));
        });
    }

    #[test]
    fn transcript_no_match_reports_waiting_and_preserves_chat() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            // Simulate a brand-new session whose .jsonl does not exist yet.
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    a.transcript_path = None;
                    a.transcript_cursor = None;
                    a.transcript_status = TranscriptStatus::Pending;
                    a.transcript_checked = false;
                }
            });
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::NoMatch),
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.transcript_status, TranscriptStatus::Waiting);
            assert!(agent.transcript_checked);
            assert_eq!(agent.chat.len(), 1);
            assert!(!agent.stale);
        });
    }

    #[test]
    fn backend_transcript_errors_are_transient_not_read_failed() {
        assert!(is_transient_transcript_error(
            "yard-agent connection closed"
        ));
        assert!(is_transient_transcript_error(
            "yard-agent RPC timed out after 10s"
        ));
        assert!(is_transient_transcript_error(
            "yard-agent unavailable on host `vps`: yard-agent connection closed"
        ));
        assert!(is_transient_transcript_error(
            "opening SSH channel timed out after 10s"
        ));
        assert!(!is_transient_transcript_error(
            "transcript metadata `/tmp/s.jsonl` failed: sharing violation"
        ));
        assert!(!is_transient_transcript_error(
            "transcript read `/home/u/yard-agent/connection closed.jsonl` failed: sharing violation"
        ));
        assert!(!is_transient_transcript_error(
            "opencode db not found: `/tmp/opencode.db`"
        ));
        assert!(!is_transient_transcript_error(
            "yard-agent unavailable on host `vps`: protocol mismatch"
        ));
    }

    #[test]
    fn transient_channel_error_clears_stale_read_error_without_offline() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == agent_id {
                        a.transcript_status = TranscriptStatus::ReadFailed(
                            "yard-agent connection closed".into(),
                        );
                    }
                }
            });
            s.bump_transcript_read_failures(agent_id);
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::Transport(
                    "yard-agent connection closed".into(),
                )),
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.transcript_status, TranscriptStatus::Found);
            assert_eq!(agent.chat.len(), 1);
            assert!(!s.transcript_read_failures.borrow().contains_key(agent_id));
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(machine.online);
        });
    }

    #[test]
    fn transient_transcript_read_failures_keep_last_good_chat() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);

            let failure = || LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::ReadFailed(
                    "transcript read `/tmp/s.jsonl` failed: sharing violation".into(),
                )),
                terminal_text: None,
                terminal_err: None,
            };

            // First two transient failures keep the last good Found state.
            for _ in 0..2 {
                s.apply_live_refresh(failure());
                let agent = s.agents.get_untracked().into_iter().next().unwrap();
                assert_eq!(agent.transcript_status, TranscriptStatus::Found);
                assert_eq!(agent.chat.len(), 1);
            }
            // Persistent failure surfaces the retry strip.
            s.apply_live_refresh(failure());
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert!(matches!(agent.transcript_status, TranscriptStatus::ReadFailed(_)));
            assert_eq!(agent.chat.len(), 1);

            // A successful tail clears the failure counter.
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: Vec::new(),
                    cursor: TranscriptCursor::new("/tmp/s.jsonl"),
                    truncated_reset: false,
                    source: yard_core::TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.transcript_status, TranscriptStatus::Found);
            assert!(!s.transcript_read_failures.borrow().contains_key(agent_id));
        });
    }

    #[test]
    fn stale_transcript_path_is_dropped_for_rematch_instead_of_erroring() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::ReadFailed(
                    "transcript metadata `/tmp/s.jsonl` failed: No such file or directory".into(),
                )),
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert!(agent.transcript_path.is_none());
            assert!(agent.transcript_cursor.is_none());
            assert_eq!(agent.transcript_status, TranscriptStatus::Waiting);
            assert_eq!(agent.chat.len(), 1);
        });
    }

    #[test]
    fn build_restores_cached_sessions_as_stale_while_host_is_offline() {
        let dir = std::env::temp_dir().join(format!(
            "yard-mobile-state-cache-{}-{}",
            std::process::id(),
            now_epoch_ms()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        // Build a cache file with one saved host and one live session.
        let mut machine = initial_machines().into_iter().next().unwrap();
        machine.id = "vps".into();
        machine.saved = true;
        machine.online = true;
        let mut agents = initial_agents();
        agents[0].is_live = true;
        agents[0].machine_id = Some("vps".into());
        agents[0].terminal_address = Some("t1".into());
        agents[0].chat = vec![ChatItem::Assistant {
            id: "cached".into(),
            text: "hello".into(),
        }];
        agents[0].terminal = vec![TermLine {
            text: "cached terminal".into(),
            tone: TermTone::Muted,
        }];
        let cached_id = agents[0].id.clone();
        cache::save_index(&dir, &[machine.clone()], &agents).expect("save index");
        cache::save_session_blob(&dir, &agents[0]).expect("save session blob");

        let core = MobileCore::in_memory().expect("in-memory core");
        core.hosts_add(HostConfig::new("vps", "VPS", "vps.example.com", 22, "root"))
            .expect("add host");
        let rt = Runtime::default();
        let _entered = rt.enter();
        let (_owner, s) = create_root(|| {
            let status = CoreStatus {
                core_available: true,
                persistent: false,
                key_path: None,
                storage_label: "test".into(),
                init_error: None,
            };
            AppState::build(
                Some(&core),
                status,
                INITIAL_PUBKEY.to_owned(),
                "SHA256:test".to_owned(),
                false,
                Some(dir.clone()),
            )
        });
        let machines = s.machines.get_untracked();
        assert_eq!(machines.len(), 1);
        assert!(!machines[0].online);
        assert_eq!(machines[0].hc_version, "0.1.23");
        assert!(machines[0]
            .last_error
            .as_deref()
            .is_some_and(|err| err.contains("缓存")));
        let restored = s.agents.get_untracked();
        assert_eq!(restored.len(), 1);
        assert!(restored[0].stale);
        assert!(restored[0].is_live);
        assert_eq!(restored[0].id, cached_id);
        // Startup only reads the small index; chat/terminal stay empty until
        // the session is opened and its blob is lazy-loaded.
        assert!(restored[0].chat.is_empty());
        assert!(restored[0].terminal.is_empty());
        assert!(!restored[0].cache_hydrated);
        s.hydrate_cached_session(&cached_id);
        let hydrated = s.agents.get_untracked();
        assert!(hydrated[0].cache_hydrated);
        assert_eq!(hydrated[0].chat.len(), 1);
        assert_eq!(hydrated[0].chat[0].id(), "cached");
        assert_eq!(hydrated[0].terminal.len(), 1);
        assert_eq!(hydrated[0].terminal[0].text, "cached terminal");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_cached_chat_orders_cache_first_and_keeps_newer_versions() {
        let cached = vec![
            ChatItem::User {
                id: "u1".into(),
                text: "old".into(),
                time: "10:00".into(),
            },
            ChatItem::Assistant {
                id: "a1".into(),
                text: "streaming".into(),
            },
        ];
        let current = vec![
            ChatItem::Assistant {
                id: "a1".into(),
                text: "streaming final".into(),
            },
            ChatItem::User {
                id: "u2".into(),
                text: "new".into(),
                time: "10:01".into(),
            },
        ];
        let merged = merge_cached_chat(cached, &current);
        let ids: Vec<&str> = merged.iter().map(ChatItem::id).collect();
        assert_eq!(ids, vec!["u1", "a1", "u2"]);
        assert!(matches!(
            &merged[1],
            ChatItem::Assistant { text, .. } if text == "streaming final"
        ));
    }

    #[test]
    fn live_refresh_marks_only_changed_session_and_metadata_dirty() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    a.cache_hydrated = true;
                }
            });
            s.dirty_sessions.borrow_mut().clear();
            s.cache_index_dirty.set(false);
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: 0,
                transcript_path: Some("/tmp/s.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: vec![yard_core::ChatItem {
                        id: "new-item".into(),
                        seq: 2,
                        ts_ms: Some(1_000),
                        kind: yard_core::ChatItemKind::AssistantText {
                            markdown: "hi".into(),
                            streaming: false,
                        },
                    }],
                    cursor: {
                        let mut cursor = TranscriptCursor::new("/tmp/s.jsonl");
                        cursor.next_seq = 2;
                        cursor
                    },
                    truncated_reset: false,
                    source: yard_core::TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            });
            assert!(s.dirty_sessions.borrow().contains(agent_id));
            assert!(s.cache_index_dirty.get());
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .unwrap();
            assert_eq!(agent.chat.len(), 2);
        });
    }

    #[test]
    fn stale_cached_session_is_read_only() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    m.online = false;
                }
            });
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    a.stale = true;
                }
            });
            s.active_agent_id.set(agent_id.to_owned());
            s.send_message("should not send");
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.chat.len(), 1);
            assert!(s.toast_msg.get_untracked().is_some());
        });
    }

    #[test]
    fn terminal_latches_map_ctrl_and_alt_bytes() {
        assert_eq!(apply_terminal_latches(b"c", true, false), vec![0x03]);
        assert_eq!(apply_terminal_latches(b"c", false, true), vec![0x1b, b'c']);
        assert_eq!(
            apply_terminal_latches(b"x", true, true),
            vec![0x1b, 0x18]
        );
        assert_eq!(apply_terminal_latches(b"?", true, false), vec![0x7f]);
        assert_eq!(apply_terminal_latches(b"1", true, false), b"1".to_vec());
        assert_eq!(apply_terminal_latches(b"ls", false, false), b"ls".to_vec());
    }

    #[test]
    fn stale_epoch_connect_and_refresh_results_are_ignored() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    m.online = false;
                    m.connecting = true;
                }
            });
            let old_epoch = s.host_epoch(host_id);
            let new_epoch = s.bump_host_epoch(host_id);
            s.apply_connect_result(
                host_id,
                "VPS",
                old_epoch,
                ConnectResult::Connected {
                    latency_ms: 5,
                    fingerprint: "fp".into(),
                    connection_id: 1,
                    sessions: Vec::new(),
                    sync_error: None,
                    prefetched_chat: None,
                },
                false,
            );
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(!machine.online);
            assert!(machine.connecting);

            // A stale live refresh cannot mutate the session either.
            s.apply_live_refresh(LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: old_epoch,
                transcript_path: None,
                transcript_started_ms: None,
                tail: None,
                transcript_failure: Some(TranscriptFailure::NoMatch),
                terminal_text: None,
                terminal_err: None,
            });
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert_eq!(agent.transcript_status, TranscriptStatus::Found);

            s.apply_connect_result(
                host_id,
                "VPS",
                new_epoch,
                ConnectResult::Connected {
                    latency_ms: 5,
                    fingerprint: "fp".into(),
                    connection_id: 1,
                    sessions: Vec::new(),
                    sync_error: None,
                    prefetched_chat: None,
                },
                false,
            );
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(!machine.connecting);
        });
    }

    #[test]
    fn lifecycle_background_and_network_change_bump_epoch_and_go_offline() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.live_poll_gen.set(99);
            s.apply_environment(Lifecycle::Background, true, NetworkKind::Wifi, 0);
            assert_eq!(s.app_lifecycle.get(), Lifecycle::Background);
            assert_ne!(s.live_poll_gen.get(), 99);
            s.apply_environment(Lifecycle::Active, true, NetworkKind::Wifi, 0);
            assert_eq!(s.app_lifecycle.get(), Lifecycle::Active);

            let before = s.host_epoch(host_id);
            s.apply_environment(Lifecycle::Active, true, NetworkKind::Cellular, 0);
            // Route changes are debounced: the host stays online until the
            // pending revalidation actually runs.
            assert_eq!(s.host_epoch(host_id), before);
            assert_eq!(s.pending_network_route.get(), Some(NetworkKind::Cellular));
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(machine.online);
            s.flush_pending_network_route_change();
            assert!(s.host_epoch(host_id) > before);
            assert_eq!(s.pending_network_route.get(), None);
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(!machine.online);
            assert!(machine
                .last_error
                .as_deref()
                .is_some_and(|err| err.contains("网络已切换")));
            let agent = s.agents.get_untracked().into_iter().next().unwrap();
            assert!(agent.stale);
        });
    }

    #[test]
    fn network_route_debounce_cancels_when_network_goes_offline() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.apply_environment(Lifecycle::Active, true, NetworkKind::Wifi, 0);
            s.apply_environment(Lifecycle::Active, true, NetworkKind::Cellular, 0);
            assert_eq!(s.pending_network_route.get(), Some(NetworkKind::Cellular));
            let before = s.host_epoch(host_id);

            s.apply_environment(Lifecycle::Active, false, NetworkKind::Cellular, 0);
            assert_eq!(s.pending_network_route.get(), None);
            s.flush_pending_network_route_change();
            assert_eq!(s.host_epoch(host_id), before);
            let machine = s.machines.get_untracked().into_iter().next().unwrap();
            assert!(machine.online);
        });
    }

    #[test]
    fn reconnect_prefetched_chat_applies_reply_immediately_without_syncing_gap() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_tab.set(MobileTab::Agent);
            s.active_agent_id.set(agent_id.to_owned());
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    if m.id == host_id {
                        m.connecting = true;
                        m.online = false;
                    }
                }
            });
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == agent_id {
                        a.stale = true;
                        a.chat.clear();
                        a.transcript_path = Some("/tmp/session.jsonl".into());
                        a.transcript_status = TranscriptStatus::Found;
                    }
                }
            });
            let epoch = s.host_epoch(host_id);
            let mut synced_session = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("seeded session");
            synced_session.stale = false;
            synced_session.status = AgentStatus::Done;
            let prefetched = LiveRefreshResult {
                agent_id: agent_id.to_owned(),
                host_id: host_id.to_owned(),
                host_epoch: epoch,
                transcript_path: Some("/tmp/session.jsonl".into()),
                transcript_started_ms: None,
                tail: Some(TranscriptTailResult {
                    items: vec![yard_core::ChatItem {
                        id: "a-fresh".into(),
                        seq: 1,
                        ts_ms: Some(5_000),
                        kind: yard_core::ChatItemKind::AssistantText {
                            markdown: "latest reply after background".into(),
                            streaming: false,
                        },
                    }],
                    cursor: TranscriptCursor {
                        path: "/tmp/session.jsonl".into(),
                        offset: 64,
                        ..Default::default()
                    },
                    truncated_reset: false,
                    source: yard_core::TranscriptSource::Claude,
                    context_usage: None,
                }),
                transcript_failure: None,
                terminal_text: None,
                terminal_err: None,
            };
            s.apply_connect_result(
                host_id,
                "VPS",
                epoch,
                ConnectResult::Connected {
                    latency_ms: 12,
                    fingerprint: "fp".into(),
                    connection_id: 2,
                    sessions: vec![synced_session],
                    sync_error: None,
                    prefetched_chat: Some(prefetched),
                },
                false,
            );
            assert!(!s.is_chat_syncing(agent_id));
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("agent");
            assert!(
                agent
                    .chat
                    .iter()
                    .any(|item| matches!(item, ChatItem::Assistant { id, .. } if id == "a-fresh")),
                "prefetched reply should land on the exact frame reconnect finishes"
            );
        });
    }

    #[test]
    fn reconnect_without_prefetch_bridges_into_syncing_chat_until_delta_arrives() {
        with_state(|s| {
            let host_id = "vps";
            let agent_id = "live:vps:t1";
            seed_online_live_session(&s, host_id, agent_id);
            s.active_tab.set(MobileTab::Agent);
            s.panel_mode.set(PanelMode::Chat);
            s.active_agent_id.set(agent_id.to_owned());
            s.machines.update(|list| {
                for m in list.iter_mut() {
                    if m.id == host_id {
                        m.connecting = true;
                        m.online = false;
                    }
                }
            });
            let epoch = s.host_epoch(host_id);
            let mut synced_session = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == agent_id)
                .expect("seeded session");
            synced_session.stale = false;
            synced_session.status = AgentStatus::Done;
            s.apply_connect_result(
                host_id,
                "VPS",
                epoch,
                ConnectResult::Connected {
                    latency_ms: 15,
                    fingerprint: "fp".into(),
                    connection_id: 2,
                    sessions: vec![synced_session],
                    sync_error: None,
                    prefetched_chat: None,
                },
                false,
            );
            // Status capsule must smoothly bridge into SyncingChat instead of disappearing.
            assert!(s.is_chat_syncing(agent_id));
            assert_eq!(
                crate::session_status::active_dock_display(&s, PanelMode::Chat),
                Some(SessionDisplayState::SyncingChat)
            );
            assert_ne!(
                crate::session_status::active_dock_display(&s, PanelMode::Terminal),
                Some(SessionDisplayState::SyncingChat)
            );
            // Watch capability cache survives transient transport loss while syncing clears.
            s.transcript_watch_supported
                .borrow_mut()
                .insert(host_id.to_owned(), true);
            s.apply_transcript_watch_events(
                agent_id,
                vec![TranscriptWatchEvent::Delta(TranscriptTailResult {
                    items: vec![],
                    cursor: TranscriptCursor {
                        path: "/tmp/session.jsonl".into(),
                        offset: 64,
                        ..Default::default()
                    },
                    truncated_reset: false,
                    source: yard_core::TranscriptSource::Claude,
                    context_usage: None,
                })],
            );
            assert!(!s.is_chat_syncing(agent_id));
            s.mark_chat_syncing(agent_id);
            s.handle_host_transport_loss(host_id, "connection reset", false);
            assert!(!s.is_chat_syncing(agent_id));
            assert_eq!(
                s.transcript_watch_supported.borrow().get(host_id).copied(),
                Some(true)
            );
        });
    }

    #[test]
    fn bracketed_paste_tracker_handles_split_sequences() {
        let mut tracker = BracketedPasteTracker::default();
        assert!(!tracker.enabled);
        tracker.feed(b"output\x1b[?20");
        assert!(!tracker.enabled);
        tracker.feed(b"04h more");
        assert!(tracker.enabled);
        tracker.feed(b"tail\x1b[?2004l");
        assert!(!tracker.enabled);
        // State survives chunks that carry no new mode change.
        tracker.feed(b"plain output");
        assert!(!tracker.enabled);
        tracker.feed(b"\x1b[?2004h");
        tracker.feed(b"plain output");
        assert!(tracker.enabled);
        tracker.reset();
        assert!(!tracker.enabled);
    }
}

#[cfg(test)]
mod transcript_watch_tests {
    use super::*;
    use nsh_core::element::{Runtime, create_root};

    fn with_state<R>(f: impl FnOnce(AppState) -> R) -> R {
        let rt = Runtime::default();
        let _entered = rt.enter();
        let (_owner, state) = create_root(AppState::test_new);
        f(state)
    }

    #[test]
    fn watch_deltas_merge_update_and_reset_without_losing_cursor() {
        with_state(|s| {
            let id = s
                .agents
                .get_untracked()
                .into_iter()
                .next()
                .expect("agent")
                .id;
            s.active_agent_id.set(id.clone());
            s.agents.update(|list| {
                for a in list.iter_mut() {
                    if a.id == id {
                        a.is_live = true;
                        a.stale = false;
                        a.cache_hydrated = true;
                        a.chat.clear();
                        a.transcript_path = Some("/tmp/session.jsonl".into());
                        a.transcript_status = TranscriptStatus::Waiting;
                        a.machine_id = Some("host1".into());
                    }
                }
            });
            let cursor = |offset| TranscriptCursor {
                path: "/tmp/session.jsonl".into(),
                offset,
                ..Default::default()
            };
            let delta = |items, offset, reset| TranscriptWatchEvent::Delta(TranscriptTailResult {
                items,
                cursor: cursor(offset),
                truncated_reset: reset,
                source: yard_core::TranscriptSource::Claude,
                context_usage: None,
            });
            s.apply_transcript_watch_events(
                &id,
                vec![delta(
                    vec![
                        yard_core::ChatItem {
                            id: "u1".into(),
                            seq: 1,
                            ts_ms: Some(1_000),
                            kind: yard_core::ChatItemKind::UserMessage {
                                text: "hello".into(),
                                attachments: vec![],
                            },
                        },
                        yard_core::ChatItem {
                            id: "a1".into(),
                            seq: 2,
                            ts_ms: Some(2_000),
                            kind: yard_core::ChatItemKind::AssistantText {
                                markdown: "hi".into(),
                                streaming: true,
                            },
                        },
                    ],
                    10,
                    false,
                )],
            );
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .unwrap();
            assert_eq!(agent.chat.len(), 2);
            assert_eq!(agent.transcript_cursor.as_ref().unwrap().offset, 10);
            assert_eq!(agent.transcript_status, TranscriptStatus::Found);

            // Same item id grows in place.
            s.apply_transcript_watch_events(
                &id,
                vec![delta(
                    vec![yard_core::ChatItem {
                        id: "a1".into(),
                        seq: 3,
                        ts_ms: Some(2_100),
                        kind: yard_core::ChatItemKind::AssistantText {
                            markdown: "hi there".into(),
                            streaming: false,
                        },
                    }],
                    20,
                    false,
                )],
            );
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .unwrap();
            assert_eq!(agent.chat.len(), 2);
            assert!(matches!(&agent.chat[1], ChatItem::Assistant { text, .. } if text == "hi there"));
            assert_eq!(agent.transcript_cursor.as_ref().unwrap().offset, 20);

            // Truncated reset replaces the transcript-derived chat.
            s.apply_transcript_watch_events(
                &id,
                vec![delta(
                    vec![yard_core::ChatItem {
                        id: "u2".into(),
                        seq: 1,
                        ts_ms: Some(3_000),
                        kind: yard_core::ChatItemKind::UserMessage {
                            text: "fresh".into(),
                            attachments: vec![],
                        },
                    }],
                    5,
                    true,
                )],
            );
            let agent = s
                .agents
                .get_untracked()
                .into_iter()
                .find(|a| a.id == id)
                .unwrap();
            assert_eq!(agent.chat.len(), 1);
            assert_eq!(agent.transcript_cursor.as_ref().unwrap().offset, 5);
        });
    }
}
