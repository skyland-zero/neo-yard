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

mod chat;
mod diff;
mod helpers;
mod i18n;
mod images;
mod machines;
mod sessions;
mod settings;
mod sync;
mod terminal;
mod transcript;
mod updater;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod transcript_watch_tests;

pub use helpers::{
    BracketedPasteTracker, apply_ssh_target_input, apply_terminal_latches,
    format_create_session_error, hc_key_name, live_target, parse_tofu_mismatch, short_pubkey,
    target_has_explicit_port,
};
pub use images::{
    ImageFullState, ImageThumbState, ImageViewerTarget, PendingChatImage, image_cache_key,
};
use helpers::{
    advance_terminal_line_draft,
    clean_tool_version,
    default_host_name,
    dismiss_ime_if_visible,
    host_seed,
    is_permanent_connect_error,
    model_catalog_key,
    normalize_agent_hint,
    terminal_session_key,
};
use transcript::{
    ActiveChatPrefetch,
    ConnectResult,
    HostFailureKind,
    LiveRefreshRequest,
    LiveRefreshResult,
    TranscriptFailure,
    classify_host_failure,
    connect_worker,
    cursor_accepts,
    is_stale_transcript_error,
    live_refresh_worker,
    merge_cached_chat,
    merge_transcript_items,
    sync_sessions_blocking,
    trim_live_chat,
    usage_not_older,
};
#[cfg(test)]
use transcript::{is_transient_transcript_error, parse_transcript_path_start_ms, pick_transcript_candidate};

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
    /// Whether the next `chat_scroll_to_end_seq` jump should animate smoothly.
    pub chat_scroll_next_animated: Rc<Cell<bool>>,
    /// Whether the active chat list is anchored to the newest message.
    pub chat_follow_mode: Signal<bool>,
    /// Whether the user has scrolled far enough up to show the jump-to-bottom pill.
    pub chat_can_jump_bottom: Signal<bool>,
    /// New messages/appends received while `chat_follow_mode` is `false`.
    pub chat_unread_count: Signal<u32>,
    /// LRU-cached image thumbnails keyed by `host_id\x1fpath`.
    pub chat_image_thumbs: Signal<HashMap<String, ImageThumbState>>,
    /// LRU-cached full-resolution images keyed by `host_id\x1fpath`.
    pub chat_image_fulls: Signal<HashMap<String, ImageFullState>>,
    pub image_thumb_order: Rc<RefCell<std::collections::VecDeque<String>>>,
    pub image_full_order: Rc<RefCell<std::collections::VecDeque<String>>>,
    /// Per-host `(supports_image_thumbnail, supports_upload_bytes)` cache.
    pub host_image_caps: Rc<RefCell<HashMap<String, (bool, bool)>>>,
    pub image_viewer_open: Signal<bool>,
    pub image_viewer_target: Signal<Option<ImageViewerTarget>>,
    pub pending_chat_images: Signal<Vec<PendingChatImage>>,
    pub uploading_chat_images: Signal<bool>,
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
            chat_scroll_next_animated: Rc::new(Cell::new(false)),
            chat_follow_mode: signal(true),
            chat_can_jump_bottom: signal(false),
            chat_unread_count: signal(0),
            chat_image_thumbs: signal(HashMap::new()),
            chat_image_fulls: signal(HashMap::new()),
            image_thumb_order: Rc::new(RefCell::new(std::collections::VecDeque::new())),
            image_full_order: Rc::new(RefCell::new(std::collections::VecDeque::new())),
            host_image_caps: Rc::new(RefCell::new(HashMap::new())),
            image_viewer_open: signal(false),
            image_viewer_target: signal(None),
            pending_chat_images: signal(Vec::new()),
            uploading_chat_images: signal(false),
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

}
