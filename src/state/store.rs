//! Central reactive application state for pure-Rust Neo Yard.
//!
//! `AppState` is a tiny `Copy` bundle of NSH reactive signals and memos — zero
//! QuickJS, zero JSON marshaling between UI and backend, full direct access to
//! `yard-backend`, `HcHub`, `remote::call_remote`, and `watcher::file_sync_hub`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use nsh_core::prelude::*;
use yard_backend::symbols::{
    JumpCandidate, JumpRole, OutlineSymbol, SearchHitFile, build_symbol_search_regex,
    extract_outline, extract_word_at, find_symbol_in_text, merge_symbol_hits,
};
use yard_backend::{HostBackend, LocalBackend, paths};
use yard_core::{DirEntry, FileContentMeta, GitFileDiff, GitStatusInfo, SearchResponse};

use crate::native::ports::{
    PORT_LABEL, PortManager, StartPlan, is_port_tunnel, listen_host, live_tunnels, new_port_id,
    now_ms, rule_url,
};
use crate::native::remote;
use crate::native::store::hc_hub;
use crate::native::watcher;
use crate::state::i18n::{Locale, tr, tr_fmt};
use crate::state::persist::{
    self, PersistedPorts, PersistedSession, PersistedSettings, SessionOpenFile, SessionProject,
    SessionTerminalTab,
};
use crate::state::resize::{ResizeState, DEFAULT_SPLIT_RATIO};
use crate::state::types::*;

const MAX_CLOSED_TABS: usize = 20;
const MAX_NAV_HISTORY: usize = 60;

fn host_label_from_map(map: &HashMap<String, String>, machine: &str) -> String {
    map.get(machine)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| machine.to_owned())
}

fn project_accent_name(accent: ProjectAccent) -> &'static str {
    match accent {
        ProjectAccent::Blue => "blue",
        ProjectAccent::Amber => "amber",
        ProjectAccent::Green => "green",
        ProjectAccent::Violet => "violet",
    }
}

fn project_sync_meta(proj: &Project) -> yard_core::tab_sync::TabProjectMeta {
    yard_core::tab_sync::TabProjectMeta::normalized(
        &proj.cwd,
        &proj.name,
        &proj.code,
        project_accent_name(proj.accent),
    )
}

fn terminal_record_cwd(term: &serde_json::Value) -> Option<String> {
    term.pointer("/foreground/cwd")
        .and_then(|v| v.as_str())
        .or_else(|| term.get("cwd").and_then(|v| v.as_str()))
        .or_else(|| term.pointer("/status/cwd").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn find_matching_project_for_terminal(
    projects: &[Project],
    address: &str,
    term: &serde_json::Value,
) -> Option<Project> {
    let (host_id, _) = yard_core::tab_sync::split_hc_address(address);
    let mut cwd = yard_core::tab_sync::record_project_cwd(term);
    if cwd.is_none() {
        cwd = terminal_record_cwd(term);
    }
    let cwd = cwd?;
    let key = yard_core::tab_sync::project_key_for_compare(&cwd);
    if key.is_empty() {
        return None;
    }
    projects
        .iter()
        .find(|p| {
            p.host_id == host_id && yard_core::tab_sync::project_key_for_compare(&p.cwd) == key
        })
        .cloned()
        .or_else(|| {
            // Remote projects are often saved with cwd "." (the host's home).
            // Fall back to that host project when the terminal's live cwd differs.
            (host_id != "local").then(|| {
                projects.iter().find(|p| {
                    p.host_id == host_id
                        && matches!(p.cwd.trim(), "" | ".")
                })
            })?
            .cloned()
        })
}

/// Shared active-session synchronization state for desktop ↔ mobile ↔ herdr-app.
#[derive(Default)]
struct DesktopActiveSync {
    initialized: bool,
    last_tab: Option<(String, Option<String>)>,
    pending: Option<(String, yard_core::tab_sync::ActiveStamp, std::time::Instant)>,
    applying_remote: Option<(String, yard_core::tab_sync::ActiveStamp)>,
    last_remote: Option<(String, yard_core::tab_sync::ActiveStamp)>,
    last_known_seq: u64,
    last_herdr_view: Option<String>,
}

fn desktop_eligible_active(term: &serde_json::Value) -> bool {
    yard_core::tab_sync::is_live_terminal_record(term)
        && yard_core::tab_sync::terminal_is_tab_visible(term)
}

fn herdr_app_home() -> Option<std::path::PathBuf> {
    if let Some(home) = std::env::var_os("HERDR_APP_HOME").filter(|v| !v.is_empty()) {
        return Some(std::path::PathBuf::from(home));
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .filter(|v| !v.is_empty())
                .map(|home| std::path::PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("herdr-app"))
}

/// Ask the running herdr-app window to focus `addr` via its local control
/// socket (same protocol as `herdr-app do agent.focus --terminal ...`).
fn herdr_app_focus_once(home: &std::path::Path, addr: &str) -> bool {
    #[cfg(unix)]
    use std::os::unix::net::UnixStream;
    #[cfg(windows)]
    use uds_windows::UnixStream;

    use std::io::{BufRead, BufReader, Write};

    let socket = home.join("herdr-app.sock");
    if !socket.exists() {
        return false;
    }
    let Ok(mut stream) = UnixStream::connect(&socket) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let req = serde_json::json!({
        "do": "agent.focus",
        "args": { "terminal": addr },
    });
    if stream
        .write_all(format!("{req}\n").as_bytes())
        .is_err()
    {
        return false;
    }
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(&line)
        .map(|v| v.get("error").is_none())
        .unwrap_or(false)
}

static HERDR_FOCUS_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Best-effort outbound bridge: ask the running herdr-app window to focus the
/// terminal (works once herdr-app has adopted the terminal via `herdr.space`).
fn focus_herdr_app_terminal(addr: &str) {
    let addr = addr.trim();
    if addr.is_empty() {
        return;
    }
    let Some(home) = herdr_app_home() else {
        return;
    };
    if !home.join("herdr-app.sock").exists() {
        return;
    }
    let focus_gen = HERDR_FOCUS_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let addr = addr.to_owned();
    std::thread::spawn(move || {
        for attempt in 0..2 {
            if HERDR_FOCUS_GEN.load(std::sync::atomic::Ordering::SeqCst) != focus_gen {
                break;
            }
            let _ = herdr_app_focus_once(&home, &addr);
            if attempt == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(700));
        }
    });
}

fn publish_desktop_active(
    addr: String,
    client: &'static str,
    sync: Rc<std::cell::RefCell<DesktopActiveSync>>,
) {
    let Some(hc_client) = hc_hub().client() else {
        return;
    };
    let max_seq = yard_core::tab_sync::max_active_seq(
        &hc_hub().state.get_untracked().terminals,
    );
    let (pending_seq, known_seq) = {
        let guard = sync.borrow();
        (
            guard.pending.as_ref().map(|(_, s, _)| s.seq).unwrap_or(0),
            guard.last_known_seq,
        )
    };
    let seq = max_seq.max(pending_seq).max(known_seq).saturating_add(1);
    let stamp = yard_core::tab_sync::ActiveStamp::new(seq, client);
    {
        let mut guard = sync.borrow_mut();
        guard.last_known_seq = seq;
        guard.pending = Some((addr.clone(), stamp.clone(), std::time::Instant::now()));
    }
    let patch = yard_core::tab_sync::active_label_patch(seq, client);
    let addr_work = addr.clone();
    let addr_check = addr.clone();
    let sync_work = Rc::clone(&sync);
    if client != yard_core::tab_sync::ACTIVE_CLIENT_HERDR {
        focus_herdr_app_terminal(&addr);
    }
    hc_hub().spawn_bg(async move {
        let res = blocking(move || hc_client.terminal_label(&addr_work, patch)).await;
        let ok = matches!(res, Ok(Ok(_)));
        if !ok {
            let mut guard = sync_work.borrow_mut();
            if guard
                .pending
                .as_ref()
                .is_some_and(|(a, s, _)| a == &addr_check && s == &stamp)
            {
                guard.pending = None;
            }
        }
    });
}

/// Stamp project/tab labels and (once) a herdr-app `herdr.space` label onto an
/// existing live terminal so herdr-app adopts it into the matching space.
fn spawn_terminal_label_backfill(
    meta: yard_core::tab_sync::TabProjectMeta,
    addr: String,
    mut patch: serde_json::Value,
    resolve_herdr_space: bool,
) {
    let Some(client) = hc_hub().client() else {
        return;
    };
    hc_hub().spawn_bg(async move {
        let _ = blocking(move || {
            if resolve_herdr_space {
                let (host, _) = yard_core::tab_sync::split_hc_address(&addr);
                let on = (host != "local").then_some(host);
                let space = client.herdr_app_space_id(on, &meta.cwd, &meta.name, host);
                if let Some(map) = patch.as_object_mut() {
                    map.insert(
                        yard_core::tab_sync::HERDR_SPACE_LABEL.to_owned(),
                        serde_json::Value::String(space),
                    );
                }
            }
            let _ = client.terminal_label(&addr, patch);
        })
        .await;
    });
}

fn build_session_snapshot(
    projs: Vec<Project>,
    active_pid: String,
    expanded: Vec<String>,
    cur_tabs: Vec<TabItem>,
    cur_active: Option<TabItem>,
    split_dir: SplitDir,
    split_ratio: f32,
    cur_groups: Vec<PaneGroup>,
    cur_active_gid: String,
) -> PersistedSession {
    let terminal_tabs: Vec<SessionTerminalTab> = cur_tabs
        .iter()
        .filter(|t| t.kind == TabKind::Terminal)
        .filter_map(|t| {
            t.hc_address
                .as_ref()
                .filter(|a| !a.trim().is_empty())
                .map(|addr| SessionTerminalTab {
                    project_id: t.project_id.clone(),
                    hc_address: addr.clone(),
                    title: t.title.clone(),
                    pinned: t.pinned,
                    named: t.named,
                })
        })
        .collect();
    let active_terminal = cur_active
        .as_ref()
        .filter(|t| t.kind == TabKind::Terminal)
        .and_then(|t| t.hc_address.clone());
    let session_tabs: Vec<persist::SessionTab> = cur_tabs
        .iter()
        .filter_map(|t| match t.kind {
            TabKind::Terminal => t
                .hc_address
                .as_ref()
                .filter(|a| !a.trim().is_empty())
                .map(|addr| persist::SessionTab {
                    id: t.id.clone(),
                    project_id: t.project_id.clone(),
                    kind: "terminal".into(),
                    hc_address: Some(addr.clone()),
                    path: None,
                    title: t.title.clone(),
                    pinned: t.pinned,
                    named: t.named,
                }),
            TabKind::Editor => t.path.as_ref().map(|p| persist::SessionTab {
                id: t.id.clone(),
                project_id: t.project_id.clone(),
                kind: "editor".into(),
                hc_address: None,
                path: Some(p.clone()),
                title: t.title.clone(),
                pinned: t.pinned,
                named: t.named,
            }),
            _ => None,
        })
        .collect();
    let saved_ids: HashSet<&str> = session_tabs.iter().map(|t| t.id.as_str()).collect();
    let session_groups: Vec<persist::SessionGroup> = cur_groups
        .iter()
        .filter_map(|g| {
            let tab_ids: Vec<String> = g
                .tab_ids
                .iter()
                .filter(|id| saved_ids.contains(id.as_str()))
                .cloned()
                .collect();
            if tab_ids.is_empty() {
                return None;
            }
            let active_tab_id = if tab_ids.contains(&g.active_tab_id) {
                g.active_tab_id.clone()
            } else {
                tab_ids[0].clone()
            };
            Some(persist::SessionGroup {
                id: g.id.clone(),
                tab_ids,
                active_tab_id,
            })
        })
        .collect();
    PersistedSession {
        version: 1,
        projects: projs
            .into_iter()
            .map(|p| SessionProject {
                id: p.id,
                name: p.name,
                code: p.code,
                accent: p.accent,
                host_id: p.host_id,
                cwd: p.cwd,
            })
            .collect(),
        active_project_id: Some(active_pid),
        expanded_dirs: expanded,
        open_files: cur_tabs
            .iter()
            .filter(|t| t.kind == TabKind::Editor && t.path.is_some())
            .map(|t| SessionOpenFile {
                path: t.path.clone().unwrap_or_default(),
                project_id: t.project_id.clone(),
                pinned: t.pinned,
                named: t.named,
                custom_title: if t.named { Some(t.title.clone()) } else { None },
            })
            .collect(),
        active_file_path: cur_active
            .filter(|t| t.kind == TabKind::Editor)
            .and_then(|t| t.path),
        split_dir,
        split_ratio,
        terminal_tabs,
        active_terminal,
        tabs: session_tabs,
        groups: session_groups,
        active_group_id: Some(cur_active_gid),
    }
}

thread_local! {
    /// Non-reactive per-tab text buffer cache so keystrokes never mutate `Signal<Vec<TabItem>>`
    /// and never cascade into `agents`, the tab strip, persistence, or the file watcher.
    static TAB_BUFFERS: std::cell::RefCell<HashMap<String, String>> =
        std::cell::RefCell::new(HashMap::new());
    static OUTLINE_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy)]
pub struct AppState {
    // Preferences & chrome
    pub locale: Signal<Locale>,
    pub interface_style: Signal<InterfaceStyle>,
    pub theme_pref: Signal<ThemePref>,
    pub dark_theme: Signal<String>,
    pub light_theme: Signal<String>,
    pub system_dark: Signal<bool>,
    pub appearance: Memo<AppearanceMode>,
    pub glass_on: Memo<bool>,
    pub motion_mode: Signal<MotionMode>,
    pub agent_anim: Signal<AgentAnim>,
    pub phase_mode: Signal<PhaseMode>,
    pub agents_dock_right: Signal<bool>,
    pub sidebar_open: Signal<bool>,
    pub sidebar_view: Signal<SidebarView>,
    /// Last local project directory picked in the Add Project browser (the
    /// picker's next start directory).
    pub last_project_dir: Signal<String>,
    /// User-assigned display names for SSH hosts, keyed by hc machine name.
    pub host_names: Signal<HashMap<String, String>>,
    pub outline_expanded: Signal<bool>,
    pub window_focused: Signal<bool>,
    pub window_maximized: Signal<bool>,
    pub window_minimized: Signal<bool>,

    // Typography settings (UI / Editor / Terminal)
    pub ui_font_family: Signal<String>,
    pub ui_fallback_font_family: Signal<String>,
    pub ui_font_size: Signal<f32>,
    pub editor_font_family: Signal<String>,
    pub editor_fallback_font_family: Signal<String>,
    pub editor_font_size: Signal<f32>,
    pub editor_line_height: Signal<f32>,
    pub term_font_family: Signal<String>,
    pub term_fallback_font_family: Signal<String>,
    pub term_font_size: Signal<f32>,
    pub term_line_height: Signal<f32>,
    pub term_font_weight: Signal<u16>,
    pub term_win32_input: Signal<bool>,
    pub term_smooth_scroll: Signal<bool>,
    pub term_default_shell: Signal<DefaultShell>,
    pub term_cursor_glide: Signal<bool>,
    pub term_cursor_blink: Signal<bool>,
    pub term_cursor_rounded: Signal<bool>,
    pub term_show_debug_bar: Signal<bool>,
    pub editor_minimap: Signal<bool>,
    pub file_icon_style: Signal<FileIconStyle>,
    pub update_state: Signal<UpdateState>,
    pub hc_update_state: Signal<HcUpdateState>,
    pub hc_machine_updates: Signal<HashMap<String, HcMachineUpdateState>>,
    /// SSH host awaiting secondary confirmation before `hc machine rm`.
    pub hc_host_confirm_remove: Signal<Option<String>>,

    // Resize
    pub resize: ResizeState,

    // Workspace data
    pub projects: Signal<Vec<Project>>,
    pub active_project_id: Signal<String>,
    pub tabs: Signal<Vec<TabItem>>,
    pub groups: Signal<Vec<PaneGroup>>,
    pub active_group_id: Signal<String>,
    pub split_dir: Signal<SplitDir>,
    pub expanded_dirs: Signal<HashSet<String>>,
    pub closed_tabs: Signal<Vec<ClosedTabEntry>>,
    pub tab_drag: Signal<Option<TabDragState>>,
    /// Number of open Liquid Glass popup menus (used to occlude extension slots).
    pub open_menus: Signal<u32>,
    pub tab_editing_id: Signal<Option<String>>,
    pub tab_editing_buf: Signal<String>,
    pub tab_editing_initial: Signal<String>,
    pub unseen_done: Signal<HashSet<String>>,
    pub remote_loading: Signal<HashMap<String, bool>>,
    pub remote_errors: Signal<HashMap<String, String>>,
    pub tab_seq: Signal<u64>,

    // Inline tree / git UI state
    pub tree_create: Signal<Option<TreeCreateState>>,
    pub tree_rename: Signal<Option<TreeRenameState>>,
    pub tree_confirm_delete: Signal<Option<TreeDeleteState>>,
    pub git_confirm_discard: Signal<Option<String>>,
    pub file_hover: Signal<Option<FileHoverState>>,

    // Editor cursor / reveal / find
    pub editor_cursor: Signal<EditorCursor>,
    pub editor_reveal: Signal<Option<EditorReveal>>,
    pub find_open: Signal<bool>,
    pub find_query: Signal<String>,
    pub find_case: Signal<bool>,
    pub find_regex: Signal<bool>,
    pub find_result: Signal<FindState>,
    pub find_nav: Signal<FindNav>,

    // Navigation history
    pub nav_back_stack: Signal<Vec<NavEntry>>,
    pub nav_forward_stack: Signal<Vec<NavEntry>>,

    // Workspace search
    pub ws_search_query: Signal<String>,
    pub ws_search_case: Signal<bool>,
    pub ws_search_regex: Signal<bool>,
    pub ws_search_glob: Signal<String>,
    pub ws_search_running: Signal<bool>,
    pub ws_search_error: Signal<Option<String>>,
    pub ws_search_result: Signal<Option<SearchResponse>>,
    pub ws_search_seq: Signal<u64>,
    pub symbol_jump_seq: Signal<u64>,

    // Overlays, flash, toasts
    pub overlay: Signal<OverlayKind>,
    pub status_msg: Signal<Option<String>>,
    pub status_seq: Signal<u64>,
    pub toasts: Signal<Vec<ToastItem>>,
    pub toast_seq: Signal<u64>,

    // Derived memos
    pub active_project: Memo<Option<Project>>,
    pub active_tab: Memo<Option<TabItem>>,
    pub active_outline: Memo<Vec<OutlineSymbol>>,
    pub hc_machines: Memo<Vec<HcMachine>>,
    pub hc_connected: Memo<bool>,
    pub hc_connecting: Memo<bool>,
    pub hc_error: Memo<Option<String>>,
    pub agents: Memo<Vec<AgentItem>>,
    pub agent_counts: Memo<(usize, usize, usize)>,
    pub outline_rev: Signal<u64>,

    // Isolated SSH port forwarding (neo-yard.port + ports.json)
    pub port_rules: Signal<Vec<PortRule>>,
    pub port_runtime: Signal<HashMap<String, PortRuntime>>,
    pub port_folded: Signal<HashSet<String>>,

    // Installed Agent CLI discovery cache for the `+` launcher menu
    pub detected_agents_by_host:
        Signal<HashMap<String, Vec<yard_core::programs::DetectedAgent>>>,
    pub agents_probing_host: Signal<Option<String>>,
    pub agents_probe_error_by_host: Signal<HashMap<String, String>>,
}

impl AppState {
    pub fn new() -> Self {
        // Clean what an earlier NSH update could not remove (Windows: the old
        // executable, held open until the app exited).
        crate::native::updater::remove_leftovers();
        let locale = signal(Locale::ZhCn);
        let interface_style = signal(InterfaceStyle::Glass);
        let theme_pref = signal(ThemePref::Dark);
        let dark_theme = signal(crate::ui::themes::DEFAULT_DARK_THEME.to_owned());
        let light_theme = signal(crate::ui::themes::DEFAULT_LIGHT_THEME.to_owned());
        let system_dark = signal(true);
        let appearance = computed(move || match theme_pref.get() {
            ThemePref::Dark => AppearanceMode::Dark,
            ThemePref::Light => AppearanceMode::Light,
            ThemePref::Auto => {
                if nsh_core::element::try_os().is_some() {
                    if dark() {
                        AppearanceMode::Dark
                    } else {
                        AppearanceMode::Light
                    }
                } else if system_dark.get() {
                    AppearanceMode::Dark
                } else {
                    AppearanceMode::Light
                }
            }
        });
        let glass_on = computed(move || interface_style.get() == InterfaceStyle::Glass);

        let projects = signal::<Vec<Project>>(Vec::new());
        let active_project_id = signal(String::new());
        let tabs = signal::<Vec<TabItem>>(Vec::new());
        let groups = signal::<Vec<PaneGroup>>(Vec::new());
        let active_group_id = signal("g-main".to_owned());

        let active_project = computed(move || {
            let pid = active_project_id.get();
            let list = projects.get();
            list.iter()
                .find(|p| p.id == pid)
                .cloned()
                .or_else(|| list.first().cloned())
        });
        let active_tab = computed(move || {
            let gid = active_group_id.get();
            let g_list = groups.get();
            let g = g_list
                .iter()
                .find(|g| g.id == gid)
                .or_else(|| g_list.first())?;
            let tid = &g.active_tab_id;
            tabs.get().into_iter().find(|t| t.id == *tid)
        });
        let outline_expanded = signal(false);
        let outline_rev = signal(0_u64);
        let active_outline = computed(move || {
            // Skip regex outline scanning while Outline is collapsed.
            if !outline_expanded.get() {
                return Vec::new();
            }
            let _rev = outline_rev.get();
            let Some(tab) = active_tab.get() else {
                return Vec::new();
            };
            if tab.kind != TabKind::Editor {
                return Vec::new();
            }
            let buf = TAB_BUFFERS.with(|m| m.borrow().get(&tab.id).cloned());
            let Some(content) = buf.as_deref().or(tab.content.as_deref()) else {
                return Vec::new();
            };
            extract_outline(content, tab.path.as_deref().or(Some(tab.title.as_str())))
        });

        let host_names = signal::<HashMap<String, String>>(HashMap::new());
        let hc_state = hc_hub().state;
        let hc_connected = computed(move || hc_state.get().connected);
        let hc_connecting = computed(move || hc_state.get().connecting);
        let hc_error = computed(move || hc_state.get().error);
        let hc_machines = computed(move || {
            let names = host_names.get();
            hc_state
                .get()
                .machines
                .into_iter()
                .map(|m| {
                    let name = m
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_owned();
                    let display_name = host_label_from_map(&names, &name);
                    HcMachine {
                        name,
                        display_name,
                        target: m
                            .get("target")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_owned(),
                        state: m
                            .get("state")
                            .and_then(|v| v.as_str())
                            .unwrap_or("unreachable")
                            .to_owned(),
                        why: m.get("why").and_then(|v| v.as_str()).map(str::to_owned),
                        via: m.get("via").is_some_and(|v| {
                            v.as_bool().unwrap_or_else(|| {
                                v.as_str().is_some_and(|s| !s.trim().is_empty())
                            })
                        }),
                        temporary: m
                            .get("temporary")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false),
                        version: m
                            .get("version")
                            .and_then(|v| v.as_str())
                            .map(|s| s.trim().strip_prefix("hc ").unwrap_or(s.trim()).to_owned())
                            .filter(|s| !s.is_empty()),
                    }
                })
                .filter(|m| !m.name.is_empty())
                .collect()
        });
        let unseen_done = signal::<HashSet<String>>(HashSet::new());
        let agents = computed(move || {
            let snap = hc_state.get();
            let cur_tabs = tabs.get();
            let fallback_pid = active_project_id.get();
            let unseen_set = unseen_done.get();
            let now = now_ms();
            let mut out = Vec::new();
            for term in snap.terminals {
                if is_port_tunnel(&term) {
                    continue;
                }
                let addr = term
                    .get("address")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned();
                if addr.is_empty() {
                    continue;
                }
                let status_obj_word = yard_hc::status_word(&term["status"]);
                let status_app = yard_hc::status_str(&term, "app");
                let fg_name = term
                    .pointer("/foreground/name")
                    .and_then(|v| v.as_str())
                    .or_else(|| term.pointer("/foreground/argv/0").and_then(|v| v.as_str()))
                    .or_else(|| term.get("foreground").and_then(|v| v.as_str()));
                let argv: Option<Vec<String>> = term.get("argv").and_then(|v| {
                    v.as_array().map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect()
                    })
                });
                let attached = cur_tabs
                    .iter()
                    .find(|t| t.hc_address.as_deref() == Some(addr.as_str()));
                let prog = crate::ui::programs::resolve_program(
                    status_app,
                    fg_name,
                    argv.as_deref(),
                    attached.and_then(|t| t.shell.as_deref()),
                );
                let turn = term.get("turn").and_then(|v| v.as_u64()).unwrap_or(0);
                let raw_seen = yard_hc::seen_turn(&term);
                let hi_seen = hc_hub().seen_high_water(&addr);
                let seen_turn = match (raw_seen, hi_seen) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
                let status = match status_obj_word {
                    Some("working") => AgentStatus::Working,
                    Some("blocked") | Some("needs_input") | Some("error") => AgentStatus::Blocked,
                    Some("done") => {
                        if seen_turn.map_or(true, |s| turn > s) {
                            AgentStatus::Done
                        } else {
                            AgentStatus::Idle
                        }
                    }
                    Some("idle") => {
                        if seen_turn.map_or(unseen_set.contains(&addr), |s| turn > s) {
                            AgentStatus::Done
                        } else {
                            AgentStatus::Idle
                        }
                    }
                    _ => AgentStatus::Idle,
                };
                let status_title = yard_hc::status_str(&term, "title");
                let hc_title = term
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let session_title = crate::state::title::resolve_agent_title(
                    attached.is_some_and(|t| t.named),
                    attached.map(|t| t.title.as_str()),
                    status_title,
                    hc_title,
                    &addr,
                    &prog.name,
                    &prog.key,
                );
                let task = yard_hc::status_str(&term, "msg")
                    .or_else(|| yard_hc::status_str(&term, "detail"))
                    .or_else(|| term.get("detail").and_then(|v| v.as_str()))
                    .or_else(|| term.get("cwd").and_then(|v| v.as_str()))
                    .unwrap_or("")
                    .to_owned();
                let blocked_kind = yard_hc::status_str(&term, "kind").map(str::to_owned);
                let progress = yard_hc::status_progress(&term);
                let since_ms = yard_hc::agent_since(&term);
                let elapsed = since_ms
                    .map(|ms| format_elapsed_ms(now.saturating_sub(ms)))
                    .unwrap_or_else(|| {
                        if turn > 0 {
                            format!("turn {turn}")
                        } else {
                            "live".to_owned()
                        }
                    });
                let pinned = yard_hc::is_pinned_label(&term);
                let display_name = if prog.name.eq_ignore_ascii_case(&session_title) {
                    format!("{} · {addr}", prog.name)
                } else {
                    session_title.clone()
                };
                out.push(AgentItem {
                    id: format!("hc:{addr}"),
                    project_id: attached
                        .map(|t| t.project_id.clone())
                        .unwrap_or_else(|| fallback_pid.clone()),
                    name: display_name,
                    program_key: prog.key,
                    program_name: prog.name,
                    session_title,
                    status,
                    blocked_kind,
                    progress,
                    task,
                    elapsed,
                    since_ms,
                    turn,
                    seen_turn,
                    pinned,
                    tab_id: attached.map(|t| t.id.clone()),
                    hc_address: Some(addr),
                });
            }
            out.sort_by(|a, b| {
                let rank = |s: AgentStatus| match s {
                    AgentStatus::Blocked => 0u8,
                    AgentStatus::Done => 1,
                    AgentStatus::Working => 2,
                    AgentStatus::Idle => 3,
                };
                b.pinned
                    .cmp(&a.pinned)
                    .then_with(|| rank(a.status).cmp(&rank(b.status)))
                    .then_with(|| b.since_ms.unwrap_or(0).cmp(&a.since_ms.unwrap_or(0)))
            });
            out
        });

        let agent_counts = computed(move || {
            let mut working = 0usize;
            let mut blocked = 0usize;
            let mut done = 0usize;
            for a in agents.get() {
                match a.status {
                    AgentStatus::Working => working += 1,
                    AgentStatus::Blocked => blocked += 1,
                    AgentStatus::Done => done += 1,
                    AgentStatus::Idle => {}
                }
            }
            (working, blocked, done)
        });

        let st = Self {
            locale,
            interface_style,
            theme_pref,
            dark_theme,
            light_theme,
            system_dark,
            appearance,
            glass_on,
            motion_mode: signal(MotionMode::Fluid),
            agent_anim: signal(AgentAnim::Arc),
            phase_mode: signal(PhaseMode::Phase2),
            agents_dock_right: signal(false),
            sidebar_open: signal(true),
            sidebar_view: signal(SidebarView::Files),
            last_project_dir: signal(String::new()),
            host_names,
            outline_expanded,
            window_focused: signal(true),
            window_maximized: signal(false),
            window_minimized: signal(false),
            ui_font_family: signal(String::new()),
            ui_fallback_font_family: signal(String::new()),
            ui_font_size: signal(crate::ui::tokens::DEFAULT_UI_FONT_SIZE),
            editor_font_family: signal(String::new()),
            editor_fallback_font_family: signal(String::new()),
            editor_font_size: signal(crate::ui::tokens::DEFAULT_EDITOR_FONT_SIZE),
            editor_line_height: signal(crate::ui::tokens::DEFAULT_EDITOR_LINE_HEIGHT),
            term_font_family: signal(String::new()),
            term_fallback_font_family: signal(String::new()),
            term_font_size: signal(crate::ui::tokens::DEFAULT_TERM_FONT_SIZE),
            term_line_height: signal(crate::ui::tokens::DEFAULT_TERM_LINE_HEIGHT),
            term_font_weight: signal(crate::ui::tokens::DEFAULT_TERM_FONT_WEIGHT),
            term_win32_input: signal(false),
            term_smooth_scroll: signal(true),
            term_default_shell: signal(DefaultShell::Auto),
            term_cursor_glide: signal(true),
            term_cursor_blink: signal(true),
            term_cursor_rounded: signal(true),
            term_show_debug_bar: signal(false),
            editor_minimap: signal(true),
            file_icon_style: signal(FileIconStyle::Color),
            update_state: signal(if crate::native::updater::shipped_config().is_some() {
                UpdateState::Idle
            } else {
                UpdateState::Unavailable
            }),
            hc_update_state: signal(HcUpdateState::Idle {
                current: None,
                path: None,
            }),
            hc_machine_updates: signal(HashMap::new()),
            hc_host_confirm_remove: signal(None),
            resize: ResizeState::new(),
            projects,
            active_project_id,
            tabs,
            groups,
            active_group_id,
            split_dir: signal(SplitDir::Horizontal),
            expanded_dirs: signal(HashSet::new()),
            closed_tabs: signal(Vec::new()),
            tab_drag: signal(None),
            open_menus: signal(0),
            tab_editing_id: signal(None),
            tab_editing_buf: signal(String::new()),
            tab_editing_initial: signal(String::new()),
            unseen_done,
            remote_loading: signal(HashMap::new()),
            remote_errors: signal(HashMap::new()),
            tab_seq: signal(1),
            tree_create: signal(None),
            tree_rename: signal(None),
            tree_confirm_delete: signal(None),
            git_confirm_discard: signal(None),
            file_hover: signal(None),
            editor_cursor: signal(EditorCursor { line: 1, col: 1 }),
            editor_reveal: signal(None),
            find_open: signal(false),
            find_query: signal(String::new()),
            find_case: signal(false),
            find_regex: signal(false),
            find_result: signal(FindState {
                count: 0,
                current: None,
                error: None,
            }),
            find_nav: signal(FindNav { dir: "next", seq: 0 }),
            nav_back_stack: signal(Vec::new()),
            nav_forward_stack: signal(Vec::new()),
            ws_search_query: signal(String::new()),
            ws_search_case: signal(false),
            ws_search_regex: signal(false),
            ws_search_glob: signal(String::new()),
            ws_search_running: signal(false),
            ws_search_error: signal(None),
            ws_search_result: signal(None),
            ws_search_seq: signal(0),
            symbol_jump_seq: signal(0),
            overlay: signal(OverlayKind::None),
            status_msg: signal(None),
            status_seq: signal(0),
            toasts: signal(Vec::new()),
            toast_seq: signal(0),
            active_project,
            active_tab,
            active_outline,
            hc_machines,
            hc_connected,
            hc_connecting,
            hc_error,
            agents,
            agent_counts,
            outline_rev,
            port_rules: signal(Vec::new()),
            port_runtime: signal(HashMap::new()),
            port_folded: signal(HashSet::new()),
            detected_agents_by_host: signal(HashMap::new()),
            agents_probing_host: signal(None),
            agents_probe_error_by_host: signal(HashMap::new()),
        };
        st.hydrate_all();
        st
    }

    pub fn t(&self, key: &str) -> &'static str {
        tr(self.locale.get(), key)
    }

    pub fn tf(&self, key: &str, args: &[(&str, &str)]) -> String {
        tr_fmt(self.locale.get(), key, args)
    }

    pub fn ui_font_stack(&self) -> String {
        crate::ui::tokens::compose_font_stack(
            &self.ui_font_family.get(),
            &self.ui_fallback_font_family.get(),
            "system-ui",
            crate::ui::tokens::default_fallback_family(),
            "sans-serif",
        )
    }

    pub fn editor_font_stack(&self) -> String {
        crate::ui::tokens::compose_font_stack(
            &self.editor_font_family.get(),
            &self.editor_fallback_font_family.get(),
            crate::ui::tokens::default_mono_family(),
            crate::ui::tokens::default_fallback_family(),
            "monospace",
        )
    }

    pub fn editor_line_height_px(&self) -> f32 {
        crate::ui::tokens::snapped_line_height(
            self.editor_font_size.get(),
            self.editor_line_height.get(),
        )
    }

    pub fn editor_line_height_px_untracked(&self) -> f32 {
        crate::ui::tokens::snapped_line_height(
            self.editor_font_size.get_untracked(),
            self.editor_line_height.get_untracked(),
        )
    }

    pub fn ui_text_px(&self) -> f32 {
        crate::ui::tokens::ui_font_size(self.ui_font_size.get())
    }

    pub fn ui_small_px(&self) -> f32 {
        crate::ui::tokens::ui_small_font_size(self.ui_font_size.get())
    }

    pub fn ui_caption_px(&self) -> f32 {
        crate::ui::tokens::ui_caption_font_size(self.ui_font_size.get())
    }

    pub fn ui_badge_px(&self) -> f32 {
        crate::ui::tokens::ui_badge_font_size(self.ui_font_size.get())
    }

    pub fn ui_title_px(&self) -> f32 {
        crate::ui::tokens::ui_title_font_size(self.ui_font_size.get())
    }

    pub fn tree_row_px(&self) -> f32 {
        crate::ui::tokens::tree_row_height(self.ui_font_size.get())
    }

    pub fn set_theme_id(&self, id: &str) {
        let Some(spec) = crate::ui::themes::theme_by_id(id) else {
            return;
        };
        let label = tr(self.locale.get_untracked(), spec.name_key);
        if spec.dark {
            self.dark_theme.set(spec.id.to_owned());
        } else {
            self.light_theme.set(spec.id.to_owned());
        }
        let pref = self.theme_pref.get_untracked();
        let cur_app = self.appearance.get_untracked();
        let target_app = if spec.dark {
            AppearanceMode::Dark
        } else {
            AppearanceMode::Light
        };
        if pref != ThemePref::Auto && cur_app != target_app {
            self.theme_pref.set(if spec.dark {
                ThemePref::Dark
            } else {
                ThemePref::Light
            });
            self.flash_status(tr_fmt(
                self.locale.get_untracked(),
                "msg.themeChanged",
                &[("theme", label)],
            ));
        } else if pref == ThemePref::Auto && cur_app != target_app {
            let key = if spec.dark {
                "msg.themeSavedForDark"
            } else {
                "msg.themeSavedForLight"
            };
            self.flash_status(tr_fmt(
                self.locale.get_untracked(),
                key,
                &[("theme", label)],
            ));
        } else {
            self.flash_status(tr_fmt(
                self.locale.get_untracked(),
                "msg.themeChanged",
                &[("theme", label)],
            ));
        }
    }

    /// Checks NSH's signed update manifest (`latest.json` + `.sig`) in the background.
    pub fn check_update(&self) {
        let state = self.update_state;
        match state.get_untracked() {
            UpdateState::Unavailable => {
                self.flash_status(self.t("settings.updateDev"));
                return;
            }
            UpdateState::Checking
            | UpdateState::Downloading { .. }
            | UpdateState::Installing { .. } => return,
            _ => {}
        }
        state.set(UpdateState::Checking);
        spawn(async move {
            let res = blocking(crate::native::updater::check).await;
            match res {
                Ok(Ok(Some(available))) => {
                    let version = available.version.clone();
                    let notes = available.notes.clone().unwrap_or_default();
                    crate::native::updater::set_pending(Some(available));
                    state.set(UpdateState::Available { version, notes });
                }
                Ok(Ok(None)) => state.set(UpdateState::UpToDate),
                Ok(Err(err)) => state.set(UpdateState::Failed(err)),
                Err(err) => state.set(UpdateState::Failed(err.to_string())),
            }
        });
    }

    /// Downloads and verifies the pending update (full archive or zstd delta).
    pub fn download_update(&self) {
        let state = self.update_state;
        let UpdateState::Available { version, .. } = state.get_untracked() else {
            return;
        };
        let Some(available) = crate::native::updater::take_pending() else {
            state.set(UpdateState::Failed(
                self.t("settings.updateMissing").to_owned(),
            ));
            return;
        };
        let progress = std::sync::Arc::new(crate::native::updater::DownloadProgress::default());
        let total = available.size.unwrap_or(0);
        state.set(UpdateState::Downloading {
            version: version.clone(),
            received: 0,
            total,
        });
        let reporter = progress.clone();
        let reporter_version = version.clone();
        spawn(async move {
            while !reporter.done.load(std::sync::atomic::Ordering::Acquire) {
                timer(Duration::from_millis(120)).await;
                let received = reporter.received.load(std::sync::atomic::Ordering::Relaxed);
                let total = reporter.total.load(std::sync::atomic::Ordering::Relaxed);
                state.set(UpdateState::Downloading {
                    version: reporter_version.clone(),
                    received,
                    total,
                });
            }
        });
        let download_progress = progress.clone();
        spawn(async move {
            let dir = crate::native::updater::updates_dir();
            let res = blocking(move || {
                crate::native::updater::download(&available, &dir, &download_progress)
            })
            .await;
            progress
                .done
                .store(true, std::sync::atomic::Ordering::Release);
            match res {
                Ok(Ok(path)) => {
                    crate::native::updater::set_archive(Some(path));
                    state.set(UpdateState::Ready { version });
                }
                Ok(Err(err)) => state.set(UpdateState::Failed(err)),
                Err(err) => state.set(UpdateState::Failed(err.to_string())),
            }
        });
    }

    /// Installs the downloaded update and restarts into the new version.
    pub fn install_update(&self) {
        let state = self.update_state;
        let UpdateState::Ready { version } = state.get_untracked() else {
            return;
        };
        let Some(archive) = crate::native::updater::take_archive() else {
            state.set(UpdateState::Failed(
                self.t("settings.updateMissing").to_owned(),
            ));
            return;
        };
        state.set(UpdateState::Installing { version });
        spawn(async move {
            let res = blocking(move || crate::native::updater::install(&archive)).await;
            match res {
                Ok(Ok(_exe)) => {
                    state.set(UpdateState::Idle);
                    nsh_core::element::desktop::restart();
                }
                Ok(Err(err)) => state.set(UpdateState::Failed(err)),
                Err(err) => state.set(UpdateState::Failed(err.to_string())),
            }
        });
    }

    /// Refreshes the shared local `herdr-core` (`hc`) path and version in the background.
    pub fn refresh_hc_info(&self) {
        let state = self.hc_update_state;
        match state.get_untracked() {
            HcUpdateState::Checking { .. } | HcUpdateState::Updating { .. } => return,
            _ => {}
        }
        spawn(async move {
            let res = blocking(crate::native::hc_updater::probe_local).await;
            let Ok((path, current)) = res else { return };
            match state.get_untracked() {
                HcUpdateState::Checking { .. } | HcUpdateState::Updating { .. } => {}
                HcUpdateState::Available { latest, notes, .. } => {
                    if current
                        .as_deref()
                        .is_some_and(|have| crate::native::hc_updater::newer(&latest, have))
                    {
                        state.set(HcUpdateState::Available {
                            current,
                            latest,
                            notes,
                            path,
                        });
                    } else {
                        state.set(HcUpdateState::UpToDate { current, path });
                    }
                }
                HcUpdateState::UpToDate { .. } => {
                    state.set(HcUpdateState::UpToDate { current, path });
                }
                HcUpdateState::Failed { error, .. } => {
                    state.set(HcUpdateState::Failed {
                        current,
                        path,
                        error,
                    });
                }
                HcUpdateState::Idle { .. } => {
                    state.set(HcUpdateState::Idle { current, path });
                }
            }
        });
    }

    /// Checks `releases.herdr.dev/core/latest.json` for a newer `herdr-core` release.
    pub fn check_hc_update(&self) {
        let state = self.hc_update_state;
        let (current, path) = match state.get_untracked() {
            HcUpdateState::Checking { .. } | HcUpdateState::Updating { .. } => return,
            HcUpdateState::Idle { current, path }
            | HcUpdateState::UpToDate { current, path }
            | HcUpdateState::Available { current, path, .. }
            | HcUpdateState::Failed { current, path, .. } => (current, path),
        };
        state.set(HcUpdateState::Checking {
            current: current.clone(),
            path: path.clone(),
        });
        spawn(async move {
            let res = blocking(crate::native::hc_updater::check_latest).await;
            match res {
                Ok(Ok(info)) => {
                    if info.update_available {
                        state.set(HcUpdateState::Available {
                            current: info.current,
                            latest: info.latest,
                            notes: info.notes,
                            path: info.bin_path,
                        });
                    } else {
                        state.set(HcUpdateState::UpToDate {
                            current: info.current,
                            path: info.bin_path,
                        });
                    }
                }
                Ok(Err(error)) => state.set(HcUpdateState::Failed {
                    current,
                    path,
                    error,
                }),
                Err(err) => state.set(HcUpdateState::Failed {
                    current,
                    path,
                    error: err.to_string(),
                }),
            }
        });
    }

    /// Runs `hc update --json` on the shared local `herdr-core` install (terminals keep running).
    pub fn update_local_hc(&self) {
        let state = self.hc_update_state;
        let (current, target, path) = match state.get_untracked() {
            HcUpdateState::Checking { .. } | HcUpdateState::Updating { .. } => return,
            HcUpdateState::Available {
                current,
                latest,
                path,
                ..
            } => (current, Some(latest), path),
            HcUpdateState::Idle { current, path }
            | HcUpdateState::UpToDate { current, path }
            | HcUpdateState::Failed { current, path, .. } => (current, None, path),
        };
        state.set(HcUpdateState::Updating {
            current: current.clone(),
            target,
            path: path.clone(),
        });
        spawn(async move {
            let res = blocking(crate::native::hc_updater::update_local).await;
            match res {
                Ok(Ok((bin_path, new_ver))) => {
                    state.set(HcUpdateState::UpToDate {
                        current: Some(new_ver),
                        path: Some(bin_path),
                    });
                    hc_hub().refresh_machines();
                }
                Ok(Err(error)) => state.set(HcUpdateState::Failed {
                    current,
                    path,
                    error,
                }),
                Err(err) => state.set(HcUpdateState::Failed {
                    current,
                    path,
                    error: err.to_string(),
                }),
            }
        });
    }

    /// Runs `hc machine update <name> --json` to update a registered remote machine.
    pub fn update_remote_hc(&self, machine_name: String) {
        let updates = self.hc_machine_updates;
        if matches!(
            updates.get_untracked().get(&machine_name),
            Some(HcMachineUpdateState::Updating)
        ) {
            return;
        }
        {
            let mut map = updates.get_untracked();
            map.insert(machine_name.clone(), HcMachineUpdateState::Updating);
            updates.set(map);
        }
        let name_for_worker = machine_name.clone();
        spawn(async move {
            let res = blocking(move || {
                crate::native::hc_updater::update_remote_machine(&name_for_worker)
            })
            .await;
            let next = match res {
                Ok(Ok(ver)) => HcMachineUpdateState::Updated(ver),
                Ok(Err(err)) => HcMachineUpdateState::Failed(err),
                Err(err) => HcMachineUpdateState::Failed(err.to_string()),
            };
            let mut map = updates.get_untracked();
            map.insert(machine_name, next);
            updates.set(map);
            hc_hub().refresh_machines();
        });
    }

    pub fn flash_status(&self, msg: impl Into<String>) {
        let seq = self.status_seq.get_untracked() + 1;
        self.status_seq.set(seq);
        self.status_msg.set(Some(msg.into()));
        let status_seq = self.status_seq;
        let status_msg = self.status_msg;
        // Detached owner: `flash_status` is often called right before the view
        // that triggered it unmounts (e.g. the Add Project modal closing), which
        // would cancel a normally owned task and leave the hint stuck forever.
        Owner::detached().run(|| {
            spawn(async move {
                timer(Duration::from_millis(2600)).await;
                if status_seq.get_untracked() == seq {
                    status_msg.set(None);
                }
            });
        });
    }

    pub fn notify(&self, title: impl Into<String>, body: Option<String>) {
        let id = self.toast_seq.get_untracked() + 1;
        self.toast_seq.set(id);
        let item = ToastItem {
            id,
            title: title.into(),
            body,
        };
        let toasts = self.toasts;
        toasts.update(|list| {
            list.push(item);
            if list.len() > 3 {
                list.remove(0);
            }
        });
        Owner::detached().run(|| {
            spawn(async move {
                timer(Duration::from_millis(4200)).await;
                toasts.update(|list| list.retain(|t| t.id != id));
            });
        });
    }

    pub fn dismiss_toast(&self, id: u64) {
        self.toasts.update(|list| list.retain(|t| t.id != id));
    }

    fn next_seq(&self) -> u64 {
        let n = self.tab_seq.get_untracked() + 1;
        self.tab_seq.set(n);
        n
    }

    pub fn project_by_id(&self, pid: &str) -> Option<Project> {
        self.projects
            .get_untracked()
            .into_iter()
            .find(|p| p.id == pid)
    }

    pub fn tab_by_id(&self, tid: &str) -> Option<TabItem> {
        self.tabs.get_untracked().into_iter().find(|t| t.id == tid)
    }

    pub fn ssh_target_for_host(&self, host_id: &str) -> String {
        self.hc_machines
            .get_untracked()
            .into_iter()
            .find(|m| m.name == host_id)
            .map(|m| m.target)
            .filter(|s| !s.is_empty())
            .or_else(|| crate::native::ssh_hosts::remembered_ssh_target(host_id))
            .unwrap_or_else(|| host_id.to_owned())
    }

    /// Friendly display name for an SSH host/machine id (falls back to the id).
    pub fn host_display_name(&self, machine: &str) -> String {
        host_label_from_map(&self.host_names.get(), machine)
    }

    pub fn host_display_name_untracked(&self, machine: &str) -> String {
        host_label_from_map(&self.host_names.get_untracked(), machine)
    }

    /// Saves (or clears) the friendly display name for an SSH host/machine id.
    pub fn set_host_name(&self, machine: &str, label: &str) {
        let machine = machine.trim();
        if machine.is_empty() {
            return;
        }
        let label = label.trim();
        let mut map = self.host_names.get_untracked();
        let changed = if label.is_empty() || label == machine {
            map.remove(machine).is_some()
        } else if map.get(machine).map(String::as_str) == Some(label) {
            false
        } else {
            map.insert(machine.to_owned(), label.to_owned());
            true
        };
        if changed {
            self.host_names.set(map);
        }
    }

    fn hydrate_all(&self) {
        // 1. Settings
        let s = persist::load_settings();
        self.locale.set(s.locale);
        self.interface_style.set(s.interface_style);
        self.theme_pref.set(s.theme_pref);
        self.dark_theme
            .set(crate::ui::themes::resolve_theme(true, &s.dark_theme).id.to_owned());
        self.light_theme
            .set(crate::ui::themes::resolve_theme(false, &s.light_theme).id.to_owned());
        self.motion_mode.set(s.motion_mode);
        self.agent_anim.set(s.agent_anim);
        self.phase_mode.set(s.phase_mode);
        self.agents_dock_right.set(s.agents_dock_right);
        self.sidebar_open.set(s.sidebar_open);
        self.sidebar_view.set(s.sidebar_view);
        self.last_project_dir.set(s.last_project_dir);
        self.host_names.set(s.host_names);
        self.resize.sidebar_width.set(s.sidebar_width.clamp(204.0, 460.0));
        self.resize.right_dock_width.set(s.right_dock_width.clamp(184.0, 420.0));
        self.resize.outline_height.set(s.outline_height.clamp(60.0, 380.0));
        let p = persist::load_ports();
        self.port_rules.set(p.rules);
        self.port_folded.set(p.folded_machines.into_iter().collect());
        self.ui_font_family.set(s.ui_font_family);
        self.ui_fallback_font_family.set(s.ui_fallback_font_family);
        self.ui_font_size.set(s.ui_font_size.clamp(
            crate::ui::tokens::MIN_UI_FONT_SIZE,
            crate::ui::tokens::MAX_UI_FONT_SIZE,
        ));
        self.editor_font_family.set(s.editor_font_family);
        self.editor_fallback_font_family
            .set(s.editor_fallback_font_family);
        self.editor_font_size.set(s.editor_font_size.clamp(
            crate::ui::tokens::MIN_EDITOR_FONT_SIZE,
            crate::ui::tokens::MAX_EDITOR_FONT_SIZE,
        ));
        self.editor_line_height.set(s.editor_line_height.clamp(
            crate::ui::tokens::MIN_EDITOR_LINE_HEIGHT,
            crate::ui::tokens::MAX_EDITOR_LINE_HEIGHT,
        ));
        self.term_font_family.set(s.term_font_family);
        self.term_fallback_font_family
            .set(s.term_fallback_font_family);
        self.term_font_size.set(s.term_font_size.clamp(
            crate::ui::tokens::MIN_TERM_FONT_SIZE,
            crate::ui::tokens::MAX_TERM_FONT_SIZE,
        ));
        self.term_line_height.set(s.term_line_height.clamp(
            crate::ui::tokens::MIN_TERM_LINE_HEIGHT,
            crate::ui::tokens::MAX_TERM_LINE_HEIGHT,
        ));
        self.term_font_weight
            .set(s.term_font_weight.clamp(300, 700));
        self.term_win32_input.set(s.term_win32_input);
        self.term_smooth_scroll.set(s.term_smooth_scroll);
        self.term_default_shell.set(s.term_default_shell);
        self.term_cursor_glide.set(s.term_cursor_glide);
        self.term_cursor_blink.set(s.term_cursor_blink);
        self.term_cursor_rounded.set(s.term_cursor_rounded);
        self.term_show_debug_bar.set(s.term_show_debug_bar);
        self.editor_minimap.set(s.editor_minimap);
        self.file_icon_style.set(s.file_icon_style);

        // 2. Launch directory project (always present)
        let launch_cwd = std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| ".".to_owned());
        let launch_proj = make_local_project(&launch_cwd, 0);
        let launch_id = launch_proj.id.clone();

        // 3. Session restore
        let ses = persist::load_session();
        let mut projs = Vec::new();
        for (idx, sp) in ses.projects.into_iter().enumerate() {
            if sp.host_id == "local" && !Path::new(&sp.cwd).is_dir() {
                continue;
            }
            if projs.iter().any(|p: &Project| p.id == sp.id) {
                continue;
            }
            let files = if sp.host_id == "local" {
                read_local_nodes(&sp.cwd)
            } else {
                Vec::new()
            };
            projs.push(Project {
                id: sp.id,
                name: if sp.name.is_empty() {
                    base_name(&sp.cwd)
                } else {
                    sp.name
                },
                code: if sp.code.is_empty() {
                    make_code(&sp.cwd, idx)
                } else {
                    sp.code
                },
                accent: sp.accent,
                host_id: sp.host_id,
                cwd: sp.cwd,
                branch: String::new(),
                ahead: 0,
                files,
                git_changes: Vec::new(),
            });
        }
        if projs.is_empty() {
            projs.push(launch_proj);
        }

        let active_pid = ses
            .active_project_id
            .filter(|id| projs.iter().any(|p| p.id == *id))
            .unwrap_or_else(|| {
                if projs.iter().any(|p| p.id == launch_id) {
                    launch_id.clone()
                } else {
                    projs[0].id.clone()
                }
            });

        let active_proj = projs
            .iter()
            .find(|p| p.id == active_pid)
            .cloned()
            .unwrap();
        // ---- Session tabs & split groups ----
        // Prefer the unified snapshot; legacy sessions (openFiles / terminalTabs
        // only) are synthesized into a single g-main group.
        let mut saved_tabs: Vec<persist::SessionTab> = ses.tabs;
        let mut saved_groups: Vec<persist::SessionGroup> = ses.groups;
        let mut saved_active_group: Option<String> = ses.active_group_id.clone();
        if saved_tabs.is_empty() || saved_groups.is_empty() {
            saved_tabs.clear();
            saved_groups.clear();
            let mut ids: Vec<String> = Vec::new();
            let mut active_id: Option<String> = None;
            for (i, t) in ses.terminal_tabs.iter().enumerate() {
                let id = format!("t-{}", i + 1);
                if ses.active_terminal.as_deref() == Some(t.hc_address.as_str()) {
                    active_id = Some(id.clone());
                }
                saved_tabs.push(persist::SessionTab {
                    id: id.clone(),
                    project_id: t.project_id.clone(),
                    kind: "terminal".into(),
                    hc_address: Some(t.hc_address.clone()),
                    path: None,
                    title: t.title.clone(),
                    pinned: t.pinned,
                    named: t.named,
                });
                ids.push(id);
            }
            let base = ids.len();
            for (i, f) in ses.open_files.iter().enumerate() {
                let id = format!("t-{}", base + i + 1);
                if ses.active_terminal.is_none()
                    && ses.active_file_path.as_deref().map(paths::normalize_slashes)
                        == Some(paths::normalize_slashes(&f.path))
                {
                    active_id = Some(id.clone());
                }
                saved_tabs.push(persist::SessionTab {
                    id: id.clone(),
                    project_id: f.project_id.clone(),
                    kind: "editor".into(),
                    hc_address: None,
                    path: Some(f.path.clone()),
                    title: f.custom_title.clone().unwrap_or_default(),
                    pinned: f.pinned,
                    named: f.named,
                });
                ids.push(id);
            }
            if !ids.is_empty() {
                let active_tab_id = active_id.unwrap_or_else(|| ids[0].clone());
                saved_groups.push(persist::SessionGroup {
                    id: "g-main".into(),
                    tab_ids: ids,
                    active_tab_id,
                });
                saved_active_group = Some("g-main".into());
            }
        }

        // Keep newly generated tab ids from colliding with restored saved ids.
        let mut max_seq = self.tab_seq.get_untracked();
        for t in &saved_tabs {
            if let Some(n) = t.id.strip_prefix("t-").and_then(|s| s.parse::<u64>().ok()) {
                max_seq = max_seq.max(n);
            }
        }
        self.tab_seq.set(max_seq);

        struct EditorRestore {
            saved_id: String,
            path: String,
            project_id: String,
            pinned: bool,
            named: bool,
            title: String,
        }
        let mut id_map: HashMap<String, String> = HashMap::new();
        let mut used_ids: HashSet<String> = HashSet::new();
        let mut restored_tabs: Vec<TabItem> = Vec::new();
        let mut restored_links: Vec<(String, String)> = Vec::new();
        let mut editor_restores: Vec<EditorRestore> = Vec::new();
        for t in &saved_tabs {
            match t.kind.as_str() {
                "terminal" => {
                    let addr = t.hc_address.as_deref().unwrap_or("").trim().to_owned();
                    if addr.is_empty() || restored_links.iter().any(|(_, a)| *a == addr) {
                        continue;
                    }
                    let pid = if projs.iter().any(|p| p.id == t.project_id) {
                        t.project_id.clone()
                    } else {
                        active_pid.clone()
                    };
                    let actual_id = if !t.id.trim().is_empty() && used_ids.insert(t.id.clone()) {
                        t.id.clone()
                    } else {
                        let seq = self.next_seq();
                        let id = format!("t-{seq}");
                        used_ids.insert(id.clone());
                        id
                    };
                    let title = if t.title.trim().is_empty() {
                        addr.clone()
                    } else {
                        t.title.clone()
                    };
                    let mut tab = TabItem::new_terminal(
                        actual_id.clone(),
                        pid,
                        title,
                        "hc",
                        format!("attach:{addr}"),
                        None,
                    );
                    tab.hc_address = Some(addr.clone());
                    tab.pinned = t.pinned;
                    tab.named = t.named;
                    id_map.insert(t.id.clone(), actual_id.clone());
                    restored_links.push((actual_id, addr));
                    restored_tabs.push(tab);
                }
                "editor" => {
                    let Some(path) = t.path.as_deref().filter(|p| !p.trim().is_empty()) else {
                        continue;
                    };
                    let pid = if projs.iter().any(|p| p.id == t.project_id) {
                        t.project_id.clone()
                    } else {
                        active_pid.clone()
                    };
                    editor_restores.push(EditorRestore {
                        saved_id: t.id.clone(),
                        path: path.to_owned(),
                        project_id: pid,
                        pinned: t.pinned,
                        named: t.named,
                        title: t.title.clone(),
                    });
                }
                _ => {}
            }
        }

        // Temporary groups carry the restored terminal tabs; the full saved
        // group layout is rebuilt once the editor tabs finish loading.
        let mut temp_groups: Vec<PaneGroup> = Vec::new();
        for g in &saved_groups {
            let mut ids: Vec<String> = Vec::new();
            for tid in &g.tab_ids {
                if let Some(actual) = id_map.get(tid)
                    && !ids.contains(actual)
                {
                    ids.push(actual.clone());
                }
            }
            if ids.is_empty() {
                continue;
            }
            let active = id_map
                .get(&g.active_tab_id)
                .filter(|a| ids.contains(a))
                .cloned()
                .unwrap_or_else(|| ids[0].clone());
            temp_groups.push(PaneGroup {
                id: g.id.clone(),
                tab_ids: ids,
                active_tab_id: active,
            });
        }
        if temp_groups.is_empty() && !restored_tabs.is_empty() {
            let ids: Vec<String> = restored_tabs.iter().map(|t| t.id.clone()).collect();
            let active_tab_id = ids[0].clone();
            temp_groups.push(PaneGroup {
                id: "g-main".to_owned(),
                tab_ids: ids,
                active_tab_id,
            });
        }
        if saved_tabs.is_empty() {
            // First launch: one fresh initial shell tab (previous behaviour).
            let default_shell = self.term_default_shell.get_untracked();
            let is_ssh = active_proj.host_id != "local";
            let shell = if is_ssh {
                if cfg!(windows) { "pwsh" } else { "sh" }
            } else {
                default_shell.display_name()
            };
            hc_hub().session("sess-1").set_shell(if is_ssh {
                None
            } else {
                Some(default_shell.command().to_owned())
            });
            hc_hub()
                .session("sess-1")
                .set_project_meta(Some(project_sync_meta(&active_proj)));
            let initial_tab = TabItem::new_terminal(
                "t-1".to_owned(),
                active_proj.id.clone(),
                shell.to_owned(),
                shell,
                "sess-1".to_owned(),
                if is_ssh {
                    Some(active_proj.host_id.clone())
                } else {
                    None
                },
            );
            let tid = initial_tab.id.clone();
            restored_tabs.push(initial_tab);
            temp_groups.push(PaneGroup {
                id: "g-main".to_owned(),
                tab_ids: vec![tid.clone()],
                active_tab_id: tid,
            });
        }
        let temp_active_gid = saved_active_group
            .as_ref()
            .filter(|g| temp_groups.iter().any(|x| &x.id == *g))
            .cloned()
            .unwrap_or_else(|| {
                temp_groups
                    .first()
                    .map(|g| g.id.clone())
                    .unwrap_or_else(|| "g-main".to_owned())
            });
        self.projects.set(projs.clone());
        self.active_project_id.set(active_pid);
        self.tabs.set(restored_tabs);
        self.groups.set(temp_groups);
        self.active_group_id.set(temp_active_gid);
        self.split_dir.set(ses.split_dir);
        self.resize
            .split_ratio
            .set(ses.split_ratio.clamp(0.22, 0.78));
        self.expanded_dirs.set(
            ses.expanded_dirs
                .into_iter()
                .map(|d| dir_key(&d))
                .filter(|d| !d.is_empty())
                .collect(),
        );

        // Start hc hub & refresh Git/remote trees + restore expanded dirs + reopen saved files asynchronously.
        hc_hub().ensure_started();
        for p in &projs {
            if p.host_id == "local" {
                self.refresh_git_status(&p.id);
                self.hydrate_expanded_dirs(&p.id);
            } else {
                self.refresh_remote_root(&p.id);
            }
        }
        let has_saved_editors = !editor_restores.is_empty();
        let st = *self;
        let saved_groups_restore = saved_groups.clone();
        let saved_active_group_restore = saved_active_group.clone();
        spawn(async move {
            // Open saved editor tabs (async reads); they land in the temporary
            // active group and are re-homed into the saved groups below.
            for e in &editor_restores {
                if st.project_by_id(&e.project_id).is_some() {
                    st.open_file(&e.path, None, Some(e.project_id.clone()), false);
                }
            }
            if !editor_restores.is_empty() {
                // Bounded wait for the async reads to create the tabs.
                for _ in 0..30 {
                    let tabs_now = st.tabs.get_untracked();
                    let all_ready = editor_restores.iter().all(|e| {
                        let norm = paths::normalize_slashes(&e.path);
                        tabs_now.iter().any(|t| {
                            t.kind == TabKind::Editor
                                && t.project_id == e.project_id
                                && t.path.as_deref().map(paths::normalize_slashes).as_deref()
                                    == Some(norm.as_str())
                        })
                    });
                    if all_ready {
                        break;
                    }
                    timer(Duration::from_millis(100)).await;
                }
                // Apply pinned/named metadata and map saved ids -> actual ids.
                let mut editor_map: HashMap<String, String> = HashMap::new();
                for e in &editor_restores {
                    let norm = paths::normalize_slashes(&e.path);
                    let Some(tid) = st
                        .tabs
                        .get_untracked()
                        .into_iter()
                        .find(|t| {
                            t.kind == TabKind::Editor
                                && t.project_id == e.project_id
                                && t.path.as_deref().map(paths::normalize_slashes).as_deref()
                                    == Some(norm.as_str())
                        })
                        .map(|t| t.id)
                    else {
                        continue;
                    };
                    editor_map.insert(e.saved_id.clone(), tid.clone());
                    st.tabs.update(|list| {
                        if let Some(t) = list.iter_mut().find(|t| t.id == tid) {
                            t.pinned = e.pinned;
                            if e.named && !e.title.trim().is_empty() {
                                t.named = true;
                                t.title = e.title.clone();
                            }
                        }
                    });
                }
                // Rebuild the saved split groups (pane order, tab order, active
                // tabs) with the actual restored tab ids.
                let mut full_map = id_map.clone();
                full_map.extend(editor_map);
                let existing: HashSet<String> =
                    st.tabs.get_untracked().into_iter().map(|t| t.id).collect();
                let mut used: HashSet<String> = HashSet::new();
                let mut rebuilt: Vec<PaneGroup> = Vec::new();
                let mut seen_gids: HashSet<String> = HashSet::new();
                for g in &saved_groups_restore {
                    let mut ids: Vec<String> = Vec::new();
                    for tid in &g.tab_ids {
                        if let Some(actual) = full_map.get(tid)
                            && existing.contains(actual)
                            && used.insert(actual.clone())
                        {
                            ids.push(actual.clone());
                        }
                    }
                    if ids.is_empty() {
                        continue;
                    }
                    let active = full_map
                        .get(&g.active_tab_id)
                        .filter(|a| ids.contains(a))
                        .cloned()
                        .unwrap_or_else(|| ids[0].clone());
                    let mut gid = g.id.clone();
                    if gid.is_empty() || !seen_gids.insert(gid.clone()) {
                        let mut n = rebuilt.len() + 1;
                        loop {
                            let cand = format!("g-{n}");
                            if seen_gids.insert(cand.clone()) {
                                gid = cand;
                                break;
                            }
                            n += 1;
                        }
                    }
                    rebuilt.push(PaneGroup {
                        id: gid,
                        tab_ids: ids,
                        active_tab_id: active,
                    });
                }
                let unassigned: Vec<String> = st
                    .tabs
                    .get_untracked()
                    .into_iter()
                    .map(|t| t.id)
                    .filter(|id| !used.contains(id))
                    .collect();
                if rebuilt.is_empty() {
                    if !unassigned.is_empty() {
                        let active_tab_id = unassigned[0].clone();
                        rebuilt.push(PaneGroup {
                            id: "g-main".to_owned(),
                            tab_ids: unassigned,
                            active_tab_id,
                        });
                    }
                } else if !unassigned.is_empty() {
                    rebuilt[0].tab_ids.extend(unassigned);
                }
                if !rebuilt.is_empty() {
                    let active_gid = saved_active_group_restore
                        .as_ref()
                        .filter(|g| rebuilt.iter().any(|x| &x.id == *g))
                        .cloned()
                        .unwrap_or_else(|| rebuilt[0].id.clone());
                    let active_tid = rebuilt
                        .iter()
                        .find(|g| g.id == active_gid)
                        .map(|g| g.active_tab_id.clone())
                        .unwrap_or_default();
                    st.groups.set(rebuilt);
                    st.select_tab(&active_gid, &active_tid);
                }
            }
        });

        // Once herdr-core reports its live terminals, drop restored tabs whose
        // session ended while Yard was closed. Remote tabs are checked only
        // after their machine is connected (a still-connecting or unreachable
        // machine keeps its tabs so they can reattach when it comes back).
        if !restored_links.is_empty() {
            let st = *self;
            let links = restored_links;
            spawn(async move {
                for _ in 0..200 {
                    if hc_hub().state.get_untracked().connected {
                        break;
                    }
                    timer(Duration::from_millis(100)).await;
                }
                // Give machines referenced by restored remote tabs a moment to
                // finish dialing so a live remote terminal is not mistaken gone.
                for _ in 0..100 {
                    let snap = hc_hub().state.get_untracked();
                    if !snap.connected {
                        break;
                    }
                    let machines: HashMap<String, String> = snap
                        .machines
                        .iter()
                        .filter_map(|m| {
                            Some((
                                m.get("name").and_then(|v| v.as_str())?.to_owned(),
                                m.get("state")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or_default()
                                    .to_owned(),
                            ))
                        })
                        .collect();
                    let still_connecting = links.iter().any(|(_, addr)| {
                        addr.split_once('/').is_some_and(|(machine, _)| {
                            machines.get(machine).is_some_and(|s| s == "connecting")
                        })
                    });
                    if !still_connecting {
                        break;
                    }
                    timer(Duration::from_millis(100)).await;
                }
                let snap = hc_hub().state.get_untracked();
                if snap.connected {
                    let live: HashSet<String> = snap
                        .terminals
                        .iter()
                        .filter_map(|t| {
                            t.get("address")
                                .and_then(|v| v.as_str())
                                .map(str::to_owned)
                        })
                        .collect();
                    let machine_states: HashMap<String, String> = snap
                        .machines
                        .iter()
                        .filter_map(|m| {
                            Some((
                                m.get("name").and_then(|v| v.as_str())?.to_owned(),
                                m.get("state")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or_default()
                                    .to_owned(),
                            ))
                        })
                        .collect();
                    let client = hc_hub().client();
                    for (tid, addr) in &links {
                        if live.contains(addr) {
                            continue;
                        }
                        let gone = match addr.split_once('/') {
                            Some((machine, _)) => {
                                if !machine_states
                                    .get(machine)
                                    .is_some_and(|s| s == "connected")
                                {
                                    false
                                } else if let Some(client) = client.as_ref() {
                                    let c = std::sync::Arc::clone(client);
                                    let a = addr.clone();
                                    match blocking(move || c.terminal_get(&a)).await {
                                        Ok(Ok(rec)) => rec
                                            .get("state")
                                            .and_then(|v| v.as_str())
                                            .is_some_and(|s| s == "finished"),
                                        Ok(Err(err)) => matches!(
                                            yard_hc::error_kind(&err).as_deref(),
                                            Some("not_found" | "finished")
                                        ),
                                        Err(_) => false,
                                    }
                                } else {
                                    false
                                }
                            }
                            None => true,
                        };
                        if !gone {
                            continue;
                        }
                        if let Some(gid) = st
                            .groups
                            .get_untracked()
                            .into_iter()
                            .find(|g| g.tab_ids.iter().any(|id| id == tid))
                            .map(|g| g.id)
                        {
                            st.close_tab_inner(&gid, tid, false, false);
                        }
                    }
                    // Keep every pane's active tab valid after pruning.
                    let valid: HashSet<String> =
                        st.tabs.get_untracked().into_iter().map(|t| t.id).collect();
                    st.groups.update(|gs| {
                        for g in gs.iter_mut() {
                            g.tab_ids.retain(|id| valid.contains(id));
                            if !g.tab_ids.contains(&g.active_tab_id) {
                                g.active_tab_id = g.tab_ids.last().cloned().unwrap_or_default();
                            }
                        }
                        if gs.iter().any(|g| !g.tab_ids.is_empty()) {
                            gs.retain(|g| !g.tab_ids.is_empty());
                        }
                    });
                    let gs = st.groups.get_untracked();
                    let cur_gid = st.active_group_id.get_untracked();
                    if let Some(g) = gs
                        .iter()
                        .find(|g| g.id == cur_gid && !g.tab_ids.is_empty())
                        .or_else(|| gs.iter().find(|g| !g.tab_ids.is_empty()))
                        .cloned()
                    {
                        st.select_tab(&g.id, &g.active_tab_id);
                    }
                }
                if st.tabs.get_untracked().is_empty() && !has_saved_editors {
                    st.new_terminal_tab(None, None);
                }
            });
        }
    }

    pub fn start_persistence(&self) {
        let st = *self;
        let set_gen = Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let snap = PersistedSettings {
                version: 1,
                locale: st.locale.get(),
                interface_style: st.interface_style.get(),
                theme_pref: st.theme_pref.get(),
                dark_theme: st.dark_theme.get(),
                light_theme: st.light_theme.get(),
                motion_mode: st.motion_mode.get(),
                agent_anim: st.agent_anim.get(),
                phase_mode: st.phase_mode.get(),
                agents_dock_right: st.agents_dock_right.get(),
                sidebar_open: st.sidebar_open.get(),
                sidebar_view: st.sidebar_view.get(),
                last_project_dir: st.last_project_dir.get(),
                host_names: st.host_names.get(),
                sidebar_width: st.resize.sidebar_width.get().round(),
                right_dock_width: st.resize.right_dock_width.get().round(),
                outline_height: st.resize.outline_height.get().round(),
                ui_font_family: st.ui_font_family.get(),
                ui_fallback_font_family: st.ui_fallback_font_family.get(),
                ui_font_size: st.ui_font_size.get(),
                editor_font_family: st.editor_font_family.get(),
                editor_fallback_font_family: st.editor_fallback_font_family.get(),
                editor_font_size: st.editor_font_size.get(),
                editor_line_height: st.editor_line_height.get(),
                term_font_family: st.term_font_family.get(),
                term_fallback_font_family: st.term_fallback_font_family.get(),
                term_font_size: st.term_font_size.get(),
                term_line_height: st.term_line_height.get(),
                term_font_weight: st.term_font_weight.get(),
                term_win32_input: st.term_win32_input.get(),
                term_smooth_scroll: st.term_smooth_scroll.get(),
                term_default_shell: st.term_default_shell.get(),
                term_cursor_glide: st.term_cursor_glide.get(),
                term_cursor_blink: st.term_cursor_blink.get(),
                term_cursor_rounded: st.term_cursor_rounded.get(),
                term_show_debug_bar: st.term_show_debug_bar.get(),
                editor_minimap: st.editor_minimap.get(),
                file_icon_style: st.file_icon_style.get(),
            };
            let g = set_gen.get().wrapping_add(1);
            set_gen.set(g);
            let sg = set_gen.clone();
            spawn(async move {
                timer(Duration::from_millis(250)).await;
                if sg.get() == g {
                    let _ = blocking(move || persist::save_settings(&snap)).await;
                }
            });
        });

        let ses_gen = Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let snap = build_session_snapshot(
                st.projects.get(),
                st.active_project_id.get(),
                st.expanded_dirs.get().into_iter().collect(),
                st.tabs.get(),
                st.active_tab.get(),
                st.split_dir.get(),
                st.resize.split_ratio.get(),
                st.groups.get(),
                st.active_group_id.get(),
            );
            let g = ses_gen.get().wrapping_add(1);
            ses_gen.set(g);
            let sg = ses_gen.clone();
            spawn(async move {
                timer(Duration::from_millis(500)).await;
                if sg.get() == g {
                    let _ = blocking(move || persist::save_session(&snap)).await;
                }
            });
        });
    }

    /// Writes the current session synchronously (used as soon as a terminal
    /// binds its `hc_address`, so a quick close cannot lose the restored tab).
    pub fn save_session_now(&self) {
        let snap = build_session_snapshot(
            self.projects.get_untracked(),
            self.active_project_id.get_untracked(),
            self.expanded_dirs.get_untracked().into_iter().collect(),
            self.tabs.get_untracked(),
            self.active_tab.get_untracked(),
            self.split_dir.get_untracked(),
            self.resize.split_ratio.get_untracked(),
            self.groups.get_untracked(),
            self.active_group_id.get_untracked(),
        );
        let _ = persist::save_session(&snap);
    }

    pub fn start_file_sync_watcher(&self) {
        let st = *self;
        effect(move || {
            let active = st.window_focused.get();
            let proj = st.active_project.get();
            let root = if active {
                proj.as_ref()
                    .filter(|p| p.host_id == "local")
                    .map(|p| p.cwd.clone())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let files: Vec<String> = if let (true, Some(p)) = (!root.is_empty(), proj.as_ref()) {
                st.tabs
                    .get()
                    .into_iter()
                    .filter(|t| t.kind == TabKind::Editor && t.project_id == p.id)
                    .filter_map(|t| t.path)
                    .collect()
            } else {
                Vec::new()
            };
            watcher::set_watch_target(root.clone(), files, active && !root.is_empty());
        });

        let sync_sig = watcher::file_sync_hub().state;
        let last_seq = Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let ev = sync_sig.get();
            if ev.seq == 0 || ev.seq == last_seq.get() {
                return;
            }
            last_seq.set(ev.seq);
            let ev_clone = ev.clone();
            spawn(async move {
                let Some(proj) = st.active_project.get_untracked() else {
                    return;
                };
                if proj.host_id != "local" || proj.cwd != ev_clone.root {
                    return;
                }
                if ev_clone.git_changed {
                    st.refresh_git_status(&proj.id);
                }
                if ev_clone.dir_changed {
                    st.refresh_project_dir(&proj.id, &proj.cwd);
                }
                if ev_clone.changed_files.is_empty() {
                    return;
                }
                let changed: HashSet<String> = ev_clone.changed_files.into_iter().collect();
                let open_local: Vec<TabItem> = st
                    .tabs
                    .get_untracked()
                    .into_iter()
                    .filter(|t| {
                        t.kind == TabKind::Editor
                            && t.project_id == proj.id
                            && t.path.as_ref().is_some_and(|p| changed.contains(p))
                    })
                    .collect();
                for tab in open_local {
                    let Some(path) = tab.path.clone() else {
                        continue;
                    };
                    if tab.dirty {
                        st.flash_status(st.tf("msg.externalConflict", &[("file", &tab.title)]));
                        continue;
                    }
                    if tab.is_image {
                        let res = blocking(move || {
                            yard_backend::files::read_file_bytes_local(
                                &path,
                                yard_backend::files::MAX_IMAGE_BYTES,
                            )
                        })
                        .await;
                        if let Ok(Ok(meta)) = res {
                            let next_uri = if !meta.truncated && !meta.content_base64.is_empty() {
                                crate::state::image::mime_for_image_path(&tab.title)
                                    .map(|m| crate::state::image::build_data_uri(m, &meta.content_base64))
                            } else {
                                None
                            };
                            if next_uri != tab.image_uri || meta.size != tab.image_size {
                                let tid = tab.id.clone();
                                st.tabs.update(|list| {
                                    if let Some(item) = list.iter_mut().find(|i| i.id == tid) {
                                        item.image_uri = next_uri;
                                        item.image_size = meta.size;
                                        item.size = crate::state::image::format_bytes(meta.size);
                                        item.image_dims = None;
                                        item.truncated = meta.truncated;
                                        item.reload_seq += 1;
                                    }
                                });
                                st.flash_status(st.tf("image.reloaded", &[("file", &tab.title)]));
                            }
                        }
                        continue;
                    }
                    let res = blocking(move || yard_backend::files::read_file_meta_local(&path)).await;
                    if let Ok(Ok(meta)) = res {
                        let next_content = meta.content;
                        if Some(&next_content) != tab.saved_content.as_ref() {
                            let eol = Eol::from_lossy(&meta.eol);
                            let tid = tab.id.clone();
                            TAB_BUFFERS.with(|m| {
                                m.borrow_mut().remove(&tid);
                            });
                            st.tabs.update(|list| {
                                if let Some(item) = list.iter_mut().find(|i| i.id == tid) {
                                    item.content = Some(next_content.clone());
                                    item.saved_content = Some(next_content);
                                    item.eol = eol;
                                    item.encoding = meta.encoding;
                                    item.bom = meta.bom;
                                    item.truncated = meta.truncated;
                                    item.reload_seq += 1;
                                }
                            });
                            st.flash_status(st.tf("msg.externalReloaded", &[("file", &tab.title)]));
                        }
                    }
                }
            });
        });
    }

    // ---- Project, Tab & Pane actions ----

    pub fn select_project(&self, project_id: &str) {
        if self.project_by_id(project_id).is_none() {
            return;
        }
        self.active_project_id.set(project_id.to_owned());
        if let Some(p) = self.project_by_id(project_id) {
            self.flash_status(self.tf("msg.switchedTo", &[("name", &p.name)]));
        }
    }

    pub fn select_group(&self, group_id: &str) {
        if self.active_group_id.get_untracked() != group_id {
            self.active_group_id.set(group_id.to_owned());
        }
        if let Some(g) = self.groups.get_untracked().into_iter().find(|g| g.id == group_id)
            && let Some(t) = self.tab_by_id(&g.active_tab_id)
        {
            self.active_project_id.set(t.project_id);
        }
    }

    pub fn select_tab(&self, group_id: &str, tab_id: &str) {
        let needs_group_update = self
            .groups
            .get_untracked()
            .iter()
            .find(|g| g.id == group_id)
            .is_some_and(|g| g.active_tab_id != tab_id);
        if needs_group_update {
            self.groups.update(|list| {
                if let Some(g) = list.iter_mut().find(|g| g.id == group_id) {
                    g.active_tab_id = tab_id.to_owned();
                }
            });
        }
        if self.active_group_id.get_untracked() != group_id {
            self.active_group_id.set(group_id.to_owned());
        }
        if let Some(t) = self.tab_by_id(tab_id)
            && self.active_project_id.get_untracked() != t.project_id
        {
            self.active_project_id.set(t.project_id);
        }
    }

    pub fn focus_or_attach_tab(&self, tab_id: &str) {
        let groups = self.groups.get_untracked();
        if let Some(g) = groups.iter().find(|g| g.tab_ids.iter().any(|id| id == tab_id)) {
            self.select_tab(&g.id, tab_id);
        }
    }

    pub fn cycle_active_pane_tab(&self) {
        self.cycle_active_pane_tab_by(1);
    }

    pub fn cycle_active_pane_tab_by(&self, delta: isize) {
        let gid = self.active_group_id.get_untracked();
        let groups = self.groups.get_untracked();
        let Some(g) = groups.iter().find(|g| g.id == gid) else {
            return;
        };
        if g.tab_ids.len() <= 1 {
            return;
        }
        let idx = g
            .tab_ids
            .iter()
            .position(|id| id == &g.active_tab_id)
            .unwrap_or(0) as isize;
        let len = g.tab_ids.len() as isize;
        let next_idx = ((idx + delta) % len + len) % len;
        let next = &g.tab_ids[next_idx as usize];
        self.select_tab(&gid, next);
    }

    pub fn toggle_pin_tab(&self, group_id: &str, tab_id: &str) {
        let mut next_pinned = false;
        self.tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                t.pinned = !t.pinned;
                next_pinned = t.pinned;
            }
        });
        let all_tabs = self.tabs.get_untracked();
        self.groups.update(|gs| {
            if let Some(g) = gs.iter_mut().find(|g| g.id == group_id) {
                // Place newly pinned at end of pinned zone, newly unpinned at start of unpinned zone.
                let pinned_count = g
                    .tab_ids
                    .iter()
                    .filter(|id| *id != tab_id && all_tabs.iter().any(|t| &t.id == *id && t.pinned))
                    .count();
                if let Some(pos) = g.tab_ids.iter().position(|id| id == tab_id) {
                    let id = g.tab_ids.remove(pos);
                    let target = pinned_count.min(g.tab_ids.len());
                    g.tab_ids.insert(target, id);
                }
                sort_group_pinned(&mut g.tab_ids, &all_tabs);
            }
        });
        self.flash_status(if next_pinned {
            self.t("tab.pinnedHint")
        } else {
            self.t("tab.menu.unpin")
        });
    }

    pub fn begin_tab_rename(&self, tab_id: &str, initial: String) {
        self.tab_editing_initial.set(initial.clone());
        self.tab_editing_buf.set(initial);
        self.tab_editing_id.set(Some(tab_id.to_owned()));
    }

    pub fn commit_tab_rename(&self, tab_id: &str, from_blur: bool) {
        if self.tab_editing_id.get_untracked().as_deref() != Some(tab_id) {
            return;
        }
        let buf = self.tab_editing_buf.get_untracked();
        let initial = self.tab_editing_initial.get_untracked();
        let trimmed = buf.trim();
        if from_blur {
            if trimmed.is_empty() || trimmed == initial.trim() {
                self.tab_editing_id.set(None);
                return;
            }
        } else if trimmed == initial.trim() {
            // Leave unchanged titles alone so auto-updating terminal titles stay dynamic.
            self.tab_editing_id.set(None);
            return;
        }
        self.rename_tab(tab_id, &buf);
    }

    pub fn rename_tab(&self, tab_id: &str, raw_name: &str) {
        let name = raw_name.trim();
        self.tab_editing_id.set(None);
        let mut synced_label_title: Option<String> = None;
        let mut synced_addr: Option<String> = None;
        if name.is_empty() {
            self.tabs.update(|list| {
                if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                    t.named = false;
                    if t.kind == TabKind::Terminal {
                        synced_addr = t.hc_address.clone();
                        synced_label_title = Some(String::new());
                        t.title = t
                            .hc_on_host
                            .clone()
                            .or_else(|| t.hc_address.clone())
                            .or_else(|| t.shell.clone())
                            .unwrap_or_else(|| "shell".to_owned());
                    } else if let Some(p) = t.path.as_deref() {
                        let base = base_name(p);
                        t.title = if t.kind == TabKind::Diff {
                            format!("{base} (Diff)")
                        } else {
                            base
                        };
                    }
                }
            });
            if let (Some(addr), Some(label_title)) = (synced_addr, synced_label_title) {
                hc_hub().set_synced_title(&addr, Some(label_title.clone()));
                if let Some(client) = hc_hub().client() {
                    hc_hub().spawn_bg(async move {
                        let _ = blocking(move || {
                            client.terminal_label(
                                &addr,
                                serde_json::json!({
                                    yard_core::tab_sync::TAB_TITLE_LABEL: label_title
                                }),
                            )
                        })
                        .await;
                    });
                }
            }
            self.flash_status(self.t("tab.msgResetTitle"));
            return;
        }
        let owned = name.to_owned();
        self.tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                t.named = true;
                t.title = owned.clone();
                if t.kind == TabKind::Terminal {
                    synced_addr = t.hc_address.clone();
                    synced_label_title = Some(owned.clone());
                }
            }
        });
        if let (Some(addr), Some(label_title)) = (synced_addr, synced_label_title) {
            hc_hub().set_synced_title(&addr, Some(label_title.clone()));
            if let Some(client) = hc_hub().client() {
                hc_hub().spawn_bg(async move {
                    let _ = blocking(move || {
                        client.terminal_label(
                            &addr,
                            serde_json::json!({
                                yard_core::tab_sync::TAB_TITLE_LABEL: label_title
                            }),
                        )
                    })
                    .await;
                });
            }
        }
        self.flash_status(self.t("tab.msgRenamed"));
    }

    pub fn move_tab(
        &self,
        from_group_id: &str,
        tab_id: &str,
        to_group_id: &str,
        target_index: usize,
    ) {
        let all_tabs = self.tabs.get_untracked();
        let mut next_groups = self.groups.get_untracked();
        let mut next_active_gid = self.active_group_id.get_untracked();
        if move_tab_in_groups(
            &mut next_groups,
            &all_tabs,
            from_group_id,
            tab_id,
            to_group_id,
            target_index,
        ) {
            if !next_groups.iter().any(|g| g.id == next_active_gid)
                && let Some(first) = next_groups.first()
            {
                next_active_gid = first.id.clone();
            }
            if from_group_id != to_group_id {
                next_active_gid = to_group_id.to_owned();
            }
            self.groups.set(next_groups);
            self.active_group_id.set(next_active_gid);
        }
    }

    pub fn duplicate_tab(&self, group_id: &str, tab_id: &str) {
        let Some(tab) = self.tab_by_id(tab_id) else {
            return;
        };
        if tab.kind == TabKind::Terminal {
            self.new_terminal_tab(Some(group_id), Some(&tab.project_id));
            self.flash_status(self.t("tab.msgDuplicated"));
        } else if let Some(path) = tab.path {
            self.open_file(&path, None, Some(tab.project_id), true);
        }
    }

    pub fn move_tab_to_split(&self, group_id: &str, tab_id: &str, dir: SplitDir) {
        let mut gs = self.groups.get_untracked();
        let Some(src_pos) = gs.iter().position(|g| g.id == group_id) else {
            return;
        };
        if gs[src_pos].tab_ids.len() <= 1 && gs.len() == 1 {
            // Single tab: create a regular split beside it.
            self.toggle_split(dir);
            return;
        }
        self.split_dir.set(dir);
        if gs.len() == 1 {
            let seq = self.next_seq();
            let new_gid = format!("g-{seq}");
            gs.push(PaneGroup {
                id: new_gid.clone(),
                tab_ids: Vec::new(),
                active_tab_id: String::new(),
            });
            self.groups.set(gs);
            self.resize.split_ratio.set(DEFAULT_SPLIT_RATIO);
            self.move_tab(group_id, tab_id, &new_gid, 0);
        } else if let Some(other) = gs.iter().find(|g| g.id != group_id).map(|g| g.id.clone()) {
            let len = gs.iter().find(|g| g.id == other).map(|g| g.tab_ids.len()).unwrap_or(0);
            self.move_tab(group_id, tab_id, &other, len);
        }
    }

    pub fn copy_tab_location(&self, tab_id: &str) {
        let Some(tab) = self.tab_by_id(tab_id) else {
            return;
        };
        let (val, msg_key) = if let Some(p) = tab.path {
            (p, "msg.copiedPath")
        } else if let Some(addr) = tab.hc_address {
            (addr, "tab.msgCopiedAddress")
        } else {
            return;
        };
        let st = *self;
        spawn(async move {
            let _ = set_clipboard_text(val).await;
            st.flash_status(st.t(msg_key));
        });
    }

    pub fn close_tab_guarded(&self, group_id: &str, tab_id: &str, record_closed: bool) {
        let Some(tab) = self.tab_by_id(tab_id) else {
            return;
        };
        let groups = self.groups.get_untracked();
        let can_close = groups
            .iter()
            .find(|g| g.id == group_id)
            .is_some_and(|g| g.tab_ids.len() > 1 || groups.len() > 1);
        if !can_close {
            return;
        }
        if tab.dirty && tab.kind == TabKind::Editor {
            self.overlay.set(OverlayKind::ConfirmCloseTabs {
                group_id: group_id.to_owned(),
                tab_ids: vec![tab_id.to_owned()],
                dirty_titles: vec![tab.title],
                record_closed,
            });
            return;
        }
        self.close_tab(group_id, tab_id, record_closed);
    }

    pub fn close_tabs_bulk(&self, group_id: &str, target_ids: Vec<String>, record_closed: bool) {
        if target_ids.is_empty() {
            return;
        }
        let all_tabs = self.tabs.get_untracked();
        let dirty_titles: Vec<String> = target_ids
            .iter()
            .filter_map(|id| all_tabs.iter().find(|t| &t.id == id))
            .filter(|t| t.dirty && t.kind == TabKind::Editor)
            .map(|t| t.title.clone())
            .collect();
        if !dirty_titles.is_empty() {
            self.overlay.set(OverlayKind::ConfirmCloseTabs {
                group_id: group_id.to_owned(),
                tab_ids: target_ids,
                dirty_titles,
                record_closed,
            });
            return;
        }
        self.close_tabs_confirmed(group_id, &target_ids, false, record_closed);
    }

    pub fn close_tabs_confirmed(
        &self,
        group_id: &str,
        tab_ids: &[String],
        save_first: bool,
        record_closed: bool,
    ) {
        self.overlay.set(OverlayKind::None);
        if save_first {
            let st = *self;
            let ids: Vec<String> = tab_ids.to_vec();
            let gid = group_id.to_owned();
            spawn(async move {
                let mut failed = false;
                for tid in &ids {
                    if let Some(tab) = st.tab_by_id(tid)
                        && tab.dirty
                        && tab.kind == TabKind::Editor
                        && !st.save_tab_by_id_async(tid).await
                    {
                        failed = true;
                    }
                }
                if !failed {
                    st.close_tabs_now(&gid, &ids, record_closed);
                }
            });
            return;
        }
        self.close_tabs_now(group_id, tab_ids, record_closed);
    }

    fn close_tabs_now(&self, group_id: &str, tab_ids: &[String], record_closed: bool) {
        for tid in tab_ids {
            let groups = self.groups.get_untracked();
            let can_close = groups
                .iter()
                .find(|g| g.id == group_id)
                .is_some_and(|g| g.tab_ids.len() > 1 || groups.len() > 1);
            if !can_close {
                break;
            }
            self.close_tab(group_id, tid, record_closed);
        }
    }

    pub fn close_other_tabs(&self, group_id: &str, keep_tab_id: &str) {
        let Some(g) = self.groups.get_untracked().into_iter().find(|g| g.id == group_id) else {
            return;
        };
        let all_tabs = self.tabs.get_untracked();
        let targets = compute_close_targets(&g.tab_ids, &all_tabs, CloseScope::Others(keep_tab_id));
        self.close_tabs_bulk(group_id, targets, true);
    }

    pub fn close_tabs_to_right(&self, group_id: &str, tab_id: &str) {
        let Some(g) = self.groups.get_untracked().into_iter().find(|g| g.id == group_id) else {
            return;
        };
        let all_tabs = self.tabs.get_untracked();
        let targets = compute_close_targets(&g.tab_ids, &all_tabs, CloseScope::RightOf(tab_id));
        self.close_tabs_bulk(group_id, targets, true);
    }

    pub fn close_saved_tabs(&self, group_id: &str) {
        let Some(g) = self.groups.get_untracked().into_iter().find(|g| g.id == group_id) else {
            return;
        };
        let all_tabs = self.tabs.get_untracked();
        let targets = compute_close_targets(&g.tab_ids, &all_tabs, CloseScope::Saved);
        self.close_tabs_bulk(group_id, targets, true);
    }

    pub fn close_all_tabs(&self, group_id: &str) {
        let groups = self.groups.get_untracked();
        let Some(g) = groups.iter().find(|g| g.id == group_id) else {
            return;
        };
        let all_tabs = self.tabs.get_untracked();
        let keep_last = groups.len() == 1;
        let targets = compute_close_targets(&g.tab_ids, &all_tabs, CloseScope::All { keep_last });
        self.close_tabs_bulk(group_id, targets, true);
    }

    pub fn pin_agent(&self, address: &str, pinned: bool) {
        let Some(client) = hc_hub().client() else {
            return;
        };
        let addr = address.to_owned();
        let val = if pinned { "1" } else { "" };
        hc_hub().spawn_bg(async move {
            let _ = blocking(move || {
                client.terminal_label(&addr, serde_json::json!({ "herdr.pinned": val }))
            })
            .await;
        });
    }

    pub fn mark_agent_unread(&self, address: &str, turn: u64) {
        if turn == 0 {
            self.unseen_done.update(|s| {
                s.insert(address.to_owned());
            });
            return;
        }
        let Some(client) = hc_hub().client() else {
            return;
        };
        let addr = address.to_owned();
        let seen = turn.saturating_sub(1).to_string();
        hc_hub().spawn_bg(async move {
            let _ = blocking(move || {
                client.terminal_label(&addr, serde_json::json!({ "herdr.seen": seen }))
            })
            .await;
        });
    }

    pub fn start_shared_active_sync(&self) {
        let st = *self;
        let hc_state = hc_hub().state;
        let sync = Rc::new(std::cell::RefCell::new(DesktopActiveSync::default()));

        // Local tab selection publishes `neo-yard.active`; a newer active label
        // from desktop/mobile/herdr-app switches the desktop to that session.
        let sync_effect = Rc::clone(&sync);
        effect(move || {
            let snap = hc_state.get();
            let active = st.active_tab.get();
            if !snap.connected {
                return;
            }
            let active_key = active.as_ref().map(|t| {
                let addr = if t.kind == TabKind::Terminal {
                    t.hc_address
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                } else {
                    None
                };
                (t.id.clone(), addr)
            });
            let local_addr = active_key.as_ref().and_then(|(_, a)| a.clone());
            let max_seq = yard_core::tab_sync::max_active_seq(&snap.terminals);
            let remote = yard_core::tab_sync::pick_active_terminal(
                &snap.terminals,
                desktop_eligible_active,
            );
            let mut publish: Option<String> = None;
            let mut follow: Option<(
                String,
                yard_core::tab_sync::ActiveStamp,
                Option<serde_json::Value>,
            )> = None;
            {
                let mut state = sync_effect.borrow_mut();
                state.last_known_seq = state.last_known_seq.max(max_seq);
                if let Some((_, _, at)) = &state.pending
                    && at.elapsed() > Duration::from_secs(8)
                {
                    state.pending = None;
                }
                if let Some((p_addr, p_stamp, _)) = state.pending.clone()
                    && let Some((r_addr, r_stamp)) = &remote
                {
                    if r_addr == &p_addr
                        && (r_stamp.seq, r_stamp.client.as_str())
                            >= (p_stamp.seq, p_stamp.client.as_str())
                    {
                        state.pending = None;
                    } else if (r_stamp.seq, r_stamp.client.as_str())
                        > (p_stamp.seq, p_stamp.client.as_str())
                    {
                        // Another client won the race with a newer stamp.
                        state.pending = None;
                    }
                }
                let active_changed = state.last_tab != active_key;
                let target_for = |addr: &str| -> Option<serde_json::Value> {
                    let term = snap
                        .terminals
                        .iter()
                        .find(|t| t["address"].as_str() == Some(addr))
                        .cloned()?;
                    let has_tab = st.tabs.get_untracked().iter().any(|t| {
                        t.kind == TabKind::Terminal && t.hc_address.as_deref() == Some(addr)
                    });
                    if has_tab
                        || find_matching_project_for_terminal(
                            &st.projects.get_untracked(),
                            addr,
                            &term,
                        )
                        .is_some()
                    {
                        Some(term)
                    } else {
                        None
                    }
                };
                if !state.initialized {
                    state.initialized = true;
                    state.last_tab = active_key.clone();
                    if let Some((r_addr, r_stamp)) = remote.clone() {
                        state.last_remote = Some((r_addr.clone(), r_stamp.clone()));
                        if local_addr.as_deref() != Some(r_addr.as_str())
                            && let Some(term) = target_for(&r_addr)
                        {
                            state.applying_remote = Some((r_addr.clone(), r_stamp.clone()));
                            follow = Some((r_addr, r_stamp, Some(term)));
                        }
                    } else if let Some(addr) = local_addr.clone() {
                        publish = Some(addr);
                    }
                } else if active_changed {
                    state.last_tab = active_key.clone();
                    let applied = state
                        .applying_remote
                        .as_ref()
                        .is_some_and(|(a, _)| local_addr.as_deref() == Some(a.as_str()));
                    if applied {
                        state.applying_remote = None;
                    } else if let Some(addr) = local_addr.clone() {
                        publish = Some(addr);
                    }
                } else if state.pending.is_none() {
                    if let Some((r_addr, r_stamp)) = remote.clone() {
                        let changed = state.last_remote.as_ref()
                            != Some(&(r_addr.clone(), r_stamp.clone()));
                        if changed {
                            let newer = state.last_remote.as_ref().is_none_or(|(_, prev)| {
                                (r_stamp.seq, r_stamp.client.as_str())
                                    > (prev.seq, prev.client.as_str())
                            });
                            state.last_remote = Some((r_addr.clone(), r_stamp.clone()));
                            if newer
                                && local_addr.as_deref() != Some(r_addr.as_str())
                                && state.applying_remote.as_ref()
                                    != Some(&(r_addr.clone(), r_stamp.clone()))
                                && let Some(term) = target_for(&r_addr)
                            {
                                state.applying_remote = Some((r_addr.clone(), r_stamp.clone()));
                                follow = Some((r_addr, r_stamp, Some(term)));
                            }
                        }
                    } else {
                        state.last_remote = None;
                    }
                }
            }
            if let Some(addr) = publish {
                publish_desktop_active(
                    addr,
                    yard_core::tab_sync::ACTIVE_CLIENT_DESKTOP,
                    Rc::clone(&sync_effect),
                );
            }
            if let Some((addr, stamp, term)) = follow {
                if stamp.client != yard_core::tab_sync::ACTIVE_CLIENT_HERDR {
                    focus_herdr_app_terminal(&addr);
                }
                let st_follow = st;
                let sync_follow = Rc::clone(&sync_effect);
                spawn(async move {
                    let existing = st_follow
                        .tabs
                        .get_untracked()
                        .into_iter()
                        .find(|t| {
                            t.kind == TabKind::Terminal
                                && t.hc_address.as_deref() == Some(addr.as_str())
                        })
                        .map(|t| t.id);
                    let target = if let Some(tid) = existing {
                        Some(tid)
                    } else if let Some(term) = term {
                        find_matching_project_for_terminal(
                            &st_follow.projects.get_untracked(),
                            &addr,
                            &term,
                        )
                        .and_then(|proj| st_follow.adopt_live_terminal_tab(&proj, &addr, &term))
                    } else {
                        None
                    };
                    if let Some(tid) = target {
                        st_follow.focus_or_attach_tab(&tid);
                    } else {
                        let mut state = sync_follow.borrow_mut();
                        if state.applying_remote.as_ref() == Some(&(addr.clone(), stamp.clone())) {
                            state.applying_remote = None;
                        }
                    }
                });
            }
        });

        // Best-effort herdr-app bridge: when the official Herdr window changes
        // its shown terminal, publish that as the shared active session.
        let sync_bridge = Rc::clone(&sync);
        hc_hub().spawn_bg(async move {
            let last_view = herdr_app_home()
                .and_then(|home| std::fs::read_to_string(home.join("view.json")).ok());
            sync_bridge.borrow_mut().last_herdr_view = last_view;
            loop {
                timer(Duration::from_millis(500)).await;
                let Some(home) = herdr_app_home() else {
                    continue;
                };
                let Ok(view_text) = std::fs::read_to_string(home.join("view.json")) else {
                    continue;
                };
                if sync_bridge.borrow().last_herdr_view.as_deref() == Some(view_text.as_str()) {
                    continue;
                }
                sync_bridge.borrow_mut().last_herdr_view = Some(view_text.clone());
                let Ok(view) = serde_json::from_str::<serde_json::Value>(&view_text) else {
                    continue;
                };
                let Some(client) = hc_hub().client() else {
                    continue;
                };
                let active_addr = blocking(move || -> Option<String> {
                    let (machine, space, pane) =
                        yard_core::tab_sync::herdr_view_active_pane(&view)?;
                    let result = client
                        .doc_get_on(yard_core::tab_sync::HERDR_APP_DOC, machine.as_deref())
                        .ok()?;
                    let doc = result.get("value")?;
                    let local =
                        yard_core::tab_sync::herdr_doc_active_terminal(doc, &space, &pane)?;
                    Some(match machine {
                        Some(m) => format!("{m}/{local}"),
                        None => local,
                    })
                })
                .await
                .ok()
                .flatten();
                let Some(addr) = active_addr else {
                    continue;
                };
                let snap = hc_hub().state.get_untracked();
                let shared = yard_core::tab_sync::pick_active_terminal(
                    &snap.terminals,
                    desktop_eligible_active,
                );
                if shared.as_ref().is_some_and(|(a, _)| a == &addr) {
                    continue;
                }
                if sync_bridge
                    .borrow()
                    .pending
                    .as_ref()
                    .is_some_and(|(a, _, _)| a == &addr)
                {
                    continue;
                }
                if let Some(rec) = snap
                    .terminals
                    .iter()
                    .find(|t| t["address"].as_str() == Some(addr.as_str()))
                    && yard_core::tab_sync::label_raw(
                        rec,
                        yard_core::tab_sync::TAB_LABEL,
                    )
                    .map(str::trim)
                        == Some(yard_core::tab_sync::TAB_CLOSED)
                    && let Some(client) = hc_hub().client()
                {
                    let addr_patch = addr.clone();
                    hc_hub().spawn_bg(async move {
                        let _ = blocking(move || {
                            client.terminal_label(
                                &addr_patch,
                                serde_json::json!({
                                    yard_core::tab_sync::TAB_LABEL: yard_core::tab_sync::TAB_OPEN
                                }),
                            )
                        })
                        .await;
                    });
                }
                publish_desktop_active(
                    addr,
                    yard_core::tab_sync::ACTIVE_CLIENT_HERDR,
                    Rc::clone(&sync_bridge),
                );
            }
        });
    }

    pub fn start_terminal_sync(&self) {
        let st = *self;
        let bound_sig = hc_hub().bound_address_event;
        let last_bound_seq = Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let Some((seq, session_id, address)) = bound_sig.get() else {
                return;
            };
            if seq == last_bound_seq.get() {
                return;
            }
            last_bound_seq.set(seq);
            spawn(async move {
                let mut changed = false;
                st.tabs.update(|list| {
                    if let Some(t) = list
                        .iter_mut()
                        .find(|t| t.live_session_id.as_deref() == Some(session_id.as_str()))
                        && t.hc_address.is_none()
                    {
                        t.hc_address = Some(address.clone());
                        changed = true;
                    }
                });
                if changed {
                    st.save_session_now();
                }
            });
        });

        let notify_sig = hc_hub().notify_event;
        let last_notify_seq = Rc::new(std::cell::Cell::new(0u64));
        effect(move || {
            let Some((seq, session_id, title, body)) = notify_sig.get() else {
                return;
            };
            if seq == last_notify_seq.get() {
                return;
            }
            last_notify_seq.set(seq);
            spawn(async move {
                let win_focused = st.window_focused.get_untracked();
                let is_active = st
                    .active_tab
                    .get_untracked()
                    .is_some_and(|t| t.live_session_id.as_deref() == Some(session_id.as_str()));
                if !win_focused || !is_active {
                    let heading = if title.is_empty() {
                        "Yard".to_owned()
                    } else {
                        title
                    };
                    let body_opt = if body.is_empty() { None } else { Some(body) };
                    st.notify(heading, body_opt);
                }
            });
        });

        // Share `herdr.seen=<turn>` once per turn when a terminal is actively on screen.
        let written_seen: Rc<std::cell::RefCell<HashMap<String, u64>>> =
            Rc::new(std::cell::RefCell::new(HashMap::new()));
        let seen_agents = st.agents;
        effect(move || {
            let focused = st.window_focused.get();
            if !focused {
                return;
            }
            let groups = st.groups.get();
            let tabs = st.tabs.get();
            let agents = seen_agents.get();
            let visible_addrs: Vec<String> = groups
                .iter()
                .filter_map(|g| tabs.iter().find(|t| t.id == g.active_tab_id))
                .filter(|t| t.kind == TabKind::Terminal)
                .filter_map(|t| t.hc_address.clone())
                .collect();
            if visible_addrs.is_empty() {
                return;
            }
            let mut to_mark: Vec<(String, u64)> = Vec::new();
            let mut to_clear_local: Vec<String> = Vec::new();
            {
                let mut map = written_seen.borrow_mut();
                for ag in &agents {
                    let Some(addr) = ag.hc_address.as_deref() else {
                        continue;
                    };
                    if !visible_addrs.iter().any(|a| a == addr) {
                        continue;
                    }
                    if ag.status == AgentStatus::Done {
                        let prev = map.get(addr).copied();
                        if ag.seen_turn.is_none() || ag.turn > ag.seen_turn.unwrap_or(0) {
                            if prev != Some(ag.turn) {
                                map.insert(addr.to_owned(), ag.turn);
                                to_mark.push((addr.to_owned(), ag.turn));
                            }
                            to_clear_local.push(addr.to_owned());
                        }
                    } else if ag.seen_turn.is_none() && ag.turn == 0 && !map.contains_key(addr) {
                        map.insert(addr.to_owned(), 0);
                    }
                }
            }
            if to_mark.is_empty() && to_clear_local.is_empty() {
                return;
            }
            spawn(async move {
                if !to_clear_local.is_empty() {
                    st.unseen_done.update(|s| {
                        for a in &to_clear_local {
                            s.remove(a);
                        }
                    });
                }
                if let Some(client) = hc_hub().client() {
                    for (addr, turn) in to_mark {
                        let c = std::sync::Arc::clone(&client);
                        let turn_s = turn.to_string();
                        hc_hub().spawn_bg(async move {
                            let _ = blocking(move || {
                                c.terminal_label(&addr, serde_json::json!({ "herdr.seen": turn_s }))
                            })
                            .await;
                        });
                    }
                }
            });
        });

        // Two-way terminal/agent tab sync with mobile over `herdr-core` labels:
        // - Backfill `neo-yard.tab=1` + `neo-yard.project_*` onto open desktop terminal tabs.
        // - Adopt new `neo-yard.tab=1` terminals matching an open desktop project (never stealing focus).
        // - Leave unmatched projects solely in the Agents list (user choice).
        // - Apply remote closes (`neo-yard.tab=0`) and renames (`neo-yard.tab_title`).
        let hc_state = hc_hub().state;
        effect(move || {
            let snap = hc_state.get();
            if !snap.connected {
                return;
            }
            let cur_tabs = st.tabs.get_untracked();
            let cur_groups = st.groups.get_untracked();
            let cur_projects = st.projects.get_untracked();
            let live_addrs: HashSet<String> = snap
                .terminals
                .iter()
                .filter_map(|t| t["address"].as_str().map(str::to_owned))
                .collect();

            let mut to_close: Vec<(String, String, String)> = Vec::new();
            let mut to_backfill: Vec<(
                String,
                serde_json::Value,
                bool,
                yard_core::tab_sync::TabProjectMeta,
            )> = Vec::new();
            let mut to_adopt: Vec<(Project, String, serde_json::Value)> = Vec::new();
            let mut to_rename: Vec<(String, Option<String>)> = Vec::new();
            let mut clear_closed: Vec<String> = Vec::new();
            let mut clear_titles: Vec<String> = Vec::new();

            for addr in hc_hub().locally_closed_snapshot() {
                if !live_addrs.contains(&addr) {
                    clear_closed.push(addr);
                }
            }
            for addr in hc_hub().synced_title_keys() {
                if !live_addrs.contains(&addr) {
                    clear_titles.push(addr);
                }
            }

            for term in &snap.terminals {
                if yard_core::tab_sync::is_port_tunnel_record(term) {
                    continue;
                }
                let Some(addr) = term["address"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let tab_label =
                    yard_core::tab_sync::label_raw(term, yard_core::tab_sync::TAB_LABEL)
                        .map(str::trim);
                if tab_label == Some(yard_core::tab_sync::TAB_CLOSED) {
                    clear_closed.push(addr.to_owned());
                    if let Some(tab) = cur_tabs
                        .iter()
                        .find(|t| t.kind == TabKind::Terminal && t.hc_address.as_deref() == Some(addr))
                        && let Some(gid) = cur_groups
                            .iter()
                            .find(|g| g.tab_ids.iter().any(|id| id == &tab.id))
                            .map(|g| g.id.clone())
                    {
                        to_close.push((gid, tab.id.clone(), addr.to_owned()));
                    }
                    continue;
                }

                let label_session =
                    yard_core::tab_sync::label_str(term, yard_core::tab_sync::SESSION_LABEL);
                let attached = cur_tabs.iter().find(|t| {
                    t.kind == TabKind::Terminal
                        && (t.hc_address.as_deref() == Some(addr)
                            || (t.hc_address.is_none()
                                && label_session.is_some()
                                && t.live_session_id.as_deref() == label_session))
                });

                if let Some(tab) = attached {
                    let missing_tab = tab_label.is_none();
                    let missing_project =
                        yard_core::tab_sync::label_str(term, yard_core::tab_sync::PROJECT_CWD_LABEL)
                            .is_none();
                    let missing_herdr_space =
                        yard_core::tab_sync::label_raw(term, yard_core::tab_sync::HERDR_SPACE_LABEL)
                            .is_none();
                    if (missing_tab || missing_project || missing_herdr_space)
                        && !hc_hub().is_tab_locally_closed(addr)
                        && let Some(proj) =
                            cur_projects.iter().find(|p| p.id == tab.project_id)
                        && hc_hub().mark_backfilled(addr)
                    {
                        let meta = project_sync_meta(proj);
                        let patch = meta.backfill_patch(tab.named.then_some(tab.title.as_str()));
                        to_backfill.push((
                            addr.to_owned(),
                            patch,
                            missing_herdr_space,
                            meta,
                        ));
                    }

                    let remote_title =
                        yard_core::tab_sync::label_raw(term, yard_core::tab_sync::TAB_TITLE_LABEL)
                            .map(|s| s.trim().to_owned());
                    let prev_title = hc_hub().synced_title(addr);
                    match (prev_title, remote_title) {
                        (None, Some(ref rt)) if !rt.is_empty() => {
                            hc_hub().set_synced_title(addr, Some(rt.clone()));
                            to_rename.push((tab.id.clone(), Some(rt.clone())));
                        }
                        (None, rt) => {
                            hc_hub().set_synced_title(addr, rt);
                        }
                        (Some(ref prev), ref rt) if prev != rt => {
                            hc_hub().set_synced_title(addr, rt.clone());
                            if let Some(val) = rt {
                                to_rename.push((
                                    tab.id.clone(),
                                    if val.is_empty() {
                                        None
                                    } else {
                                        Some(val.clone())
                                    },
                                ));
                            }
                        }
                        _ => {}
                    }
                    continue;
                }

                // Auto-adopt new tabs explicitly marked `neo-yard.tab = "1"` that
                // belong to a currently open desktop project.
                if yard_core::tab_sync::is_explicitly_open_tab(term)
                    && !hc_hub().is_tab_locally_closed(addr)
                    && let Some(proj) =
                        find_matching_project_for_terminal(&cur_projects, addr, term)
                {
                    to_adopt.push((proj, addr.to_owned(), term.clone()));
                }
            }

            if to_close.is_empty()
                && to_backfill.is_empty()
                && to_adopt.is_empty()
                && to_rename.is_empty()
                && clear_closed.is_empty()
                && clear_titles.is_empty()
            {
                return;
            }

            spawn(async move {
                for addr in clear_closed {
                    hc_hub().clear_tab_locally_closed(&addr);
                }
                for addr in clear_titles {
                    hc_hub().remove_synced_title(&addr);
                }
                for (gid, tid, addr) in to_close {
                    hc_hub().remove_synced_title(&addr);
                    st.close_tab_inner(&gid, &tid, false, false);
                }
                for (tid, next_title) in to_rename {
                    st.tabs.update(|list| {
                        if let Some(t) = list.iter_mut().find(|t| t.id == tid) {
                            match &next_title {
                                Some(title) => {
                                    t.named = true;
                                    t.title = title.clone();
                                }
                                None => {
                                    t.named = false;
                                    t.title = t
                                        .hc_on_host
                                        .clone()
                                        .or_else(|| t.hc_address.clone())
                                        .or_else(|| t.shell.clone())
                                        .unwrap_or_else(|| "shell".to_owned());
                                }
                            }
                        }
                    });
                }
                if !to_adopt.is_empty() {
                    let target_gid = st.active_group_id.get_untracked();
                    let mut adopted_count = 0usize;
                    let mut last_name = String::new();
                    for (proj, addr, term) in to_adopt {
                        let already_present = st.tabs.get_untracked().iter().any(|t| {
                            t.kind == TabKind::Terminal
                                && (t.hc_address.as_deref() == Some(addr.as_str())
                                    || (t.hc_address.is_none()
                                        && yard_core::tab_sync::label_str(
                                            &term,
                                            yard_core::tab_sync::SESSION_LABEL,
                                        )
                                        .is_some()
                                        && t.live_session_id.as_deref()
                                            == yard_core::tab_sync::label_str(
                                                &term,
                                                yard_core::tab_sync::SESSION_LABEL,
                                            )))
                        });
                        if already_present || hc_hub().is_tab_locally_closed(&addr) {
                            continue;
                        }
                        let (host_id, local_addr) = yard_core::tab_sync::split_hc_address(&addr);
                        let custom_title = yard_core::tab_sync::label_str(
                            &term,
                            yard_core::tab_sync::TAB_TITLE_LABEL,
                        )
                        .map(str::to_owned);
                        let fallback_title = yard_hc::status_str(&term, "title")
                            .or_else(|| yard_hc::status_str(&term, "app"))
                            .or_else(|| {
                                term.get("title")
                                    .and_then(serde_json::Value::as_str)
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                            })
                            .unwrap_or(local_addr)
                            .to_owned();
                        let seq = st.next_seq();
                        let mut tab = TabItem::new_terminal(
                            format!("t-{seq}"),
                            proj.id.clone(),
                            custom_title.clone().unwrap_or(fallback_title),
                            "hc",
                            format!("attach:{addr}"),
                            (host_id != "local").then(|| host_id.to_owned()),
                        );
                        tab.hc_address = Some(addr.clone());
                        tab.named = custom_title.is_some();
                        hc_hub().set_synced_title(
                            &addr,
                            yard_core::tab_sync::label_raw(
                                &term,
                                yard_core::tab_sync::TAB_TITLE_LABEL,
                            )
                            .map(|s| s.trim().to_owned()),
                        );
                        st.tabs.update(|list| list.push(tab.clone()));
                        st.groups.update(|gs| {
                            if let Some(g) = gs.iter_mut().find(|g| g.id == target_gid) {
                                g.tab_ids.push(tab.id.clone());
                            } else if let Some(g) = gs.first_mut() {
                                g.tab_ids.push(tab.id.clone());
                            }
                        });
                        last_name = proj.name;
                        adopted_count += 1;
                    }
                    if adopted_count > 0 {
                        st.save_session_now();
                        st.flash_status(format!("已同步 {adopted_count} 个终端 Tab · {last_name}"));
                    }
                }
                if hc_hub().client().is_some() {
                    for (addr, patch, need_space, meta) in to_backfill {
                        spawn_terminal_label_backfill(meta, addr, patch, need_space);
                    }
                }
            });
        });
    }

    pub fn probe_agents_for_host(&self, on_host: Option<String>) {
        let cache_key = on_host.clone().unwrap_or_else(|| "local".to_owned());
        if self.agents_probing_host.get_untracked().as_deref() == Some(cache_key.as_str()) {
            return;
        }
        self.agents_probing_host.set(Some(cache_key.clone()));
        let client = hc_hub().client();
        let state = *self;
        let host_work = on_host;
        hc_hub().spawn_bg(async move {
            let res = blocking(move || {
                crate::native::agent_probe::probe_installed_agents(client, host_work.as_deref())
            })
            .await;
            if state.agents_probing_host.get_untracked().as_deref() == Some(cache_key.as_str()) {
                state.agents_probing_host.set(None);
            }
            match res {
                Ok(Ok(list)) => {
                    state.detected_agents_by_host.update(|map| {
                        map.insert(cache_key.clone(), list);
                    });
                    state.agents_probe_error_by_host.update(|map| {
                        map.remove(&cache_key);
                    });
                }
                Ok(Err(err)) => {
                    state.agents_probe_error_by_host.update(|map| {
                        map.insert(cache_key, err);
                    });
                }
                Err(err) => {
                    state.agents_probe_error_by_host.update(|map| {
                        map.insert(cache_key, err.to_string());
                    });
                }
            }
        });
    }

    pub fn new_agent_tab(
        &self,
        group_id: Option<&str>,
        project_id: Option<&str>,
        title: &str,
        argv: Vec<String>,
    ) {
        let _ = self.launch_agent_tab(group_id, project_id, title, argv);
    }

    /// Creates a terminal tab launching an Agent CLI and returns `(tabId, liveSessionId)`.
    pub fn launch_agent_tab(
        &self,
        group_id: Option<&str>,
        project_id: Option<&str>,
        title: &str,
        argv: Vec<String>,
    ) -> Option<(String, String)> {
        let pid = project_id
            .map(str::to_owned)
            .unwrap_or_else(|| self.active_project_id.get_untracked());
        let proj = self.project_by_id(&pid)?;
        let target_gid = group_id
            .map(str::to_owned)
            .unwrap_or_else(|| self.active_group_id.get_untracked());
        let seq = self.next_seq();
        let is_ssh = proj.host_id != "local";
        let session_id = format!("sess-{seq}");
        let cmd_name = argv.first().map(String::as_str).unwrap_or("agent");
        hc_hub()
            .session(&session_id)
            .set_launch_argv(Some(argv.clone()));
        hc_hub()
            .session(&session_id)
            .set_project_meta(Some(project_sync_meta(&proj)));
        let tab = TabItem::new_terminal(
            format!("t-{seq}"),
            proj.id.clone(),
            title.to_owned(),
            cmd_name,
            session_id.clone(),
            if is_ssh {
                Some(proj.host_id.clone())
            } else {
                None
            },
        );
        let tab_id = tab.id.clone();
        self.tabs.update(|list| list.push(tab.clone()));
        self.groups.update(|list| {
            if let Some(g) = list.iter_mut().find(|g| g.id == target_gid) {
                g.tab_ids.push(tab.id.clone());
                g.active_tab_id = tab.id.clone();
            }
        });
        self.active_group_id.set(target_gid);
        self.active_project_id.set(proj.id.clone());
        self.flash_status(self.tf("msg.newTermIn", &[("name", &proj.name)]));
        Some((tab_id, session_id))
    }

    /// Focuses an existing terminal tab bound to `address`, attaching it when needed.
    pub fn focus_terminal_address(&self, address: &str) -> bool {
        let addr = address.trim();
        if addr.is_empty() {
            return false;
        }
        if let Some(existing) = self
            .tabs
            .get_untracked()
            .into_iter()
            .find(|t| t.hc_address.as_deref() == Some(addr))
        {
            self.focus_or_attach_tab(&existing.id);
            return true;
        }
        self.attach_hc_terminal(addr);
        true
    }

    /// Opens (or focuses) a registered extension panel in a flat tab.
    pub fn open_extension_panel(
        &self,
        group_id: Option<&str>,
        project_id: Option<&str>,
        ext_id: &str,
        panel_id: &str,
        title: &str,
    ) {
        let pid = project_id
            .map(str::to_owned)
            .unwrap_or_else(|| self.active_project_id.get_untracked());
        let Some(proj) = self.project_by_id(&pid) else {
            return;
        };
        if let Some(existing_id) =
            find_extension_tab_id(&self.tabs.get_untracked(), &pid, ext_id, panel_id)
        {
            self.focus_or_attach_tab(&existing_id);
            return;
        }
        let target_gid = group_id
            .map(str::to_owned)
            .unwrap_or_else(|| self.active_group_id.get_untracked());
        if !self
            .groups
            .get_untracked()
            .iter()
            .any(|g| g.id == target_gid)
        {
            return;
        }
        let seq = self.next_seq();
        let tab = TabItem::new_extension(
            format!("t-{seq}"),
            proj.id.clone(),
            title.to_owned(),
            ext_id.to_owned(),
            panel_id.to_owned(),
        );
        self.tabs.update(|list| list.push(tab.clone()));
        self.groups.update(|list| {
            if let Some(g) = list.iter_mut().find(|g| g.id == target_gid) {
                g.tab_ids.push(tab.id.clone());
                g.active_tab_id = tab.id.clone();
            }
        });
        self.active_group_id.set(target_gid);
        self.active_project_id.set(proj.id.clone());
        self.flash_status(self.tf("msg.openedExtension", &[("title", title)]));
    }

    /// Closes extension tabs belonging to `ext_id` (and optionally one panel), e.g. on uninstall.
    pub fn close_extension_tabs(&self, ext_id: &str, panel_id: Option<&str>) {
        let remove_ids = extension_tab_ids_to_close(&self.tabs.get_untracked(), ext_id, panel_id);
        if remove_ids.is_empty() {
            return;
        }
        self.closed_tabs.update(|stack| {
            stack.retain(|e| !remove_ids.contains(&e.tab.id));
        });
        let mut groups = self.groups.get_untracked();
        for g in &mut groups {
            g.tab_ids.retain(|id| !remove_ids.contains(id));
            if remove_ids.contains(&g.active_tab_id) {
                g.active_tab_id = g.tab_ids.last().cloned().unwrap_or_default();
            }
        }
        let active_gid = self.active_group_id.get_untracked();
        if groups.len() > 1 {
            groups.retain(|g| !g.tab_ids.is_empty());
        }
        let next_active_gid = if groups.iter().any(|g| g.id == active_gid) {
            active_gid
        } else {
            groups
                .first()
                .map(|g| g.id.clone())
                .unwrap_or_else(|| "g-main".to_owned())
        };
        self.tabs
            .update(|list| list.retain(|t| !remove_ids.contains(&t.id)));
        self.groups.set(groups);
        self.active_group_id.set(next_active_gid);
        TAB_BUFFERS.with(|m| {
            let mut map = m.borrow_mut();
            for id in &remove_ids {
                map.remove(id);
            }
        });
        crate::native::ext_bridge::clear_slot_if_removed(&remove_ids);
    }

    pub fn new_terminal_tab(&self, group_id: Option<&str>, project_id: Option<&str>) {
        let pid = project_id
            .map(str::to_owned)
            .unwrap_or_else(|| self.active_project_id.get_untracked());
        let Some(proj) = self.project_by_id(&pid) else {
            return;
        };
        let target_gid = group_id
            .map(str::to_owned)
            .unwrap_or_else(|| self.active_group_id.get_untracked());
        let seq = self.next_seq();
        let is_ssh = proj.host_id != "local";
        let default_shell = self.term_default_shell.get_untracked();
        let shell = if is_ssh {
            let target = self.ssh_target_for_host(&proj.host_id);
            crate::native::ssh_hosts::remember_ssh_target(&proj.host_id, &target);
            match yard_backend::remote_target_os(&target) {
                Some(yard_backend::RemoteTargetOs::Windows) => "pwsh",
                _ => "sh",
            }
        } else {
            default_shell.display_name()
        };
        let session_id = format!("sess-{seq}");
        hc_hub().session(&session_id).set_shell(if is_ssh {
            None
        } else {
            Some(default_shell.command().to_owned())
        });
        hc_hub()
            .session(&session_id)
            .set_project_meta(Some(project_sync_meta(&proj)));
        let tab = TabItem::new_terminal(
            format!("t-{seq}"),
            proj.id.clone(),
            if is_ssh {
                self.host_display_name_untracked(&proj.host_id)
            } else {
                shell.to_owned()
            },
            shell,
            session_id,
            if is_ssh {
                Some(proj.host_id.clone())
            } else {
                None
            },
        );
        self.tabs.update(|list| list.push(tab.clone()));
        self.groups.update(|list| {
            if let Some(g) = list.iter_mut().find(|g| g.id == target_gid) {
                g.tab_ids.push(tab.id.clone());
                g.active_tab_id = tab.id.clone();
            }
        });
        self.active_group_id.set(target_gid);
        self.active_project_id.set(proj.id.clone());
        self.flash_status(self.tf("msg.newTermIn", &[("name", &proj.name)]));
    }

    pub fn close_tab(&self, group_id: &str, tab_id: &str, record_closed: bool) {
        self.close_tab_inner(group_id, tab_id, record_closed, true);
    }

    fn close_tab_inner(
        &self,
        group_id: &str,
        tab_id: &str,
        record_closed: bool,
        sync_label: bool,
    ) {
        let closing = self.tab_by_id(tab_id);
        let mut next_active_gid = self.active_group_id.get_untracked();
        let mut next_groups = self.groups.get_untracked();
        if let Some(g) = next_groups.iter_mut().find(|g| g.id == group_id) {
            g.tab_ids.retain(|id| id != tab_id);
            if g.active_tab_id == tab_id {
                g.active_tab_id = g.tab_ids.last().cloned().unwrap_or_default();
            }
        }
        if next_groups.len() > 1 {
            next_groups.retain(|g| !g.tab_ids.is_empty());
            if !next_groups.iter().any(|g| g.id == next_active_gid)
                && let Some(first) = next_groups.first()
            {
                next_active_gid = first.id.clone();
            }
        }
        if let Some(tab) = closing.clone() {
            if record_closed {
                self.closed_tabs.update(|stack| {
                    stack.push(ClosedTabEntry {
                        tab: tab.clone(),
                        group_id: group_id.to_owned(),
                    });
                    if stack.len() > MAX_CLOSED_TABS {
                        stack.remove(0);
                    }
                });
            }
            if tab.kind == TabKind::Terminal
                && let Some(addr) = tab.hc_address.clone()
                && sync_label
            {
                self.flash_status(self.t("tab.msgDetached"));
                hc_hub().mark_tab_locally_closed(&addr);
                if let Some(client) = hc_hub().client() {
                    hc_hub().spawn_bg(async move {
                        let _ = blocking(move || {
                            client.terminal_label(
                                &addr,
                                serde_json::json!({
                                    yard_core::tab_sync::TAB_LABEL: yard_core::tab_sync::TAB_CLOSED,
                                    yard_core::tab_sync::ACTIVE_LABEL: ""
                                }),
                            )
                        })
                        .await;
                    });
                }
            }
            if let Some(sid) = tab.live_session_id {
                // Detach only: the terminal stays alive in herdr-core (`keep: true`)
                // so closing a Yard tab never stops a running agent or build.
                hc_hub().close_session(&sid);
            }
        }
        self.groups.set(next_groups);
        self.tabs.update(|list| list.retain(|t| t.id != tab_id));
        TAB_BUFFERS.with(|m| {
            m.borrow_mut().remove(tab_id);
        });
        self.active_group_id.set(next_active_gid);
    }

    pub fn reopen_closed_tab(&self) {
        let entry = {
            let mut popped = None;
            self.closed_tabs.update(|stack| {
                popped = stack.pop();
            });
            popped
        };
        let Some(entry) = entry else {
            self.flash_status(self.t("msg.noClosedTabs"));
            return;
        };
        let seq = self.next_seq();
        let mut tab = entry.tab;
        tab.id = format!("t-{seq}");
        if tab.kind == TabKind::Terminal {
            if let Some(addr) = tab.hc_address.clone() {
                hc_hub().clear_tab_locally_closed(&addr);
                if let Some(client) = hc_hub().client() {
                    hc_hub().spawn_bg(async move {
                        let _ = blocking(move || {
                            client.terminal_label(
                                &addr,
                                serde_json::json!({
                                    yard_core::tab_sync::TAB_LABEL: yard_core::tab_sync::TAB_OPEN
                                }),
                            )
                        })
                        .await;
                    });
                }
            } else {
                tab.live_session_id = Some(format!("sess-{seq}"));
            }
        }
        let target_gid = if self
            .groups
            .get_untracked()
            .iter()
            .any(|g| g.id == entry.group_id)
        {
            entry.group_id
        } else {
            self.active_group_id.get_untracked()
        };
        let title = tab.title.clone();
        self.tabs.update(|list| list.push(tab.clone()));
        self.groups.update(|list| {
            if let Some(g) = list.iter_mut().find(|g| g.id == target_gid) {
                g.tab_ids.push(tab.id.clone());
                g.active_tab_id = tab.id.clone();
            }
        });
        self.active_group_id.set(target_gid);
        self.active_project_id.set(tab.project_id);
        self.flash_status(self.tf("msg.reopenedTab", &[("title", &title)]));
    }

    pub fn add_local_project(&self, raw_dir: &str) {
        let dir = raw_dir.trim();
        if dir.is_empty() {
            return;
        }
        self.last_project_dir.set(dir.to_owned());
        let norm = paths::normalize_slashes(dir);
        let id = format!("local:{}", norm.trim_end_matches('/'));
        if self.project_by_id(&id).is_some() {
            self.select_project(&id);
            self.new_terminal_tab(None, Some(&id));
            self.overlay.set(OverlayKind::None);
            return;
        }
        let idx = self.projects.get_untracked().len();
        let proj = make_local_project(dir, idx);
        let pid = proj.id.clone();
        let pname = proj.name.clone();
        self.projects.update(|list| list.push(proj));
        self.active_project_id.set(pid.clone());
        self.refresh_git_status(&pid);
        self.new_terminal_tab(None, Some(&pid));
        self.overlay.set(OverlayKind::None);
        self.flash_status(self.tf("msg.addedProject", &[("name", &pname)]));
    }

    pub fn add_ssh_project(&self, host_name: &str, raw_cwd: &str) {
        let host = host_name.trim();
        if host.is_empty() {
            return;
        }
        let host_display = self.host_display_name_untracked(host);
        let cwd = if raw_cwd.trim().is_empty() {
            "."
        } else {
            raw_cwd.trim()
        };
        let id = format!("ssh:{host}:{cwd}");
        if self.project_by_id(&id).is_some() {
            self.select_project(&id);
            self.new_terminal_tab(None, Some(&id));
            self.overlay.set(OverlayKind::None);
            return;
        }
        let idx = self.projects.get_untracked().len();
        let accents = [
            ProjectAccent::Amber,
            ProjectAccent::Green,
            ProjectAccent::Violet,
            ProjectAccent::Blue,
        ];
        let proj = Project {
            id: id.clone(),
            name: remote_dir_name(cwd).unwrap_or_else(|| host_display.clone()),
            code: make_code(host, idx),
            accent: accents[idx % accents.len()],
            host_id: host.to_owned(),
            cwd: cwd.to_owned(),
            branch: String::new(),
            ahead: 0,
            files: Vec::new(),
            git_changes: Vec::new(),
        };
        self.projects.update(|list| list.push(proj));
        self.active_project_id.set(id.clone());
        self.refresh_remote_root(&id);
        self.new_terminal_tab(None, Some(&id));
        self.overlay.set(OverlayKind::None);
        self.flash_status(self.tf("msg.openedSsh", &[("host", &host_display), ("cwd", cwd)]));
    }

    pub fn remove_project(&self, project_id: &str) {
        let projs = self.projects.get_untracked();
        if projs.len() <= 1 {
            self.flash_status(self.t("msg.cannotRemoveLastProject"));
            return;
        }
        let Some(removing) = projs.iter().find(|p| p.id == project_id).cloned() else {
            return;
        };
        let owned_tabs: Vec<TabItem> = self
            .tabs
            .get_untracked()
            .into_iter()
            .filter(|t| t.project_id == project_id)
            .collect();
        for tab in &owned_tabs {
            if let Some(sid) = tab.live_session_id.as_deref() {
                hc_hub().close_session(sid);
            }
        }
        let owned_ids: HashSet<String> = owned_tabs.into_iter().map(|t| t.id).collect();
        let remaining_projs: Vec<Project> = projs
            .into_iter()
            .filter(|p| p.id != project_id)
            .collect();
        let fallback_pid = remaining_projs[0].id.clone();
        self.projects.set(remaining_projs);
        self.tabs.update(|list| list.retain(|t| !owned_ids.contains(&t.id)));
        self.closed_tabs
            .update(|stack| stack.retain(|e| e.tab.project_id != project_id));
        self.groups.update(|gs| {
            for g in gs.iter_mut() {
                g.tab_ids.retain(|id| !owned_ids.contains(id));
                if !g.tab_ids.iter().any(|id| id == &g.active_tab_id) {
                    g.active_tab_id = g.tab_ids.last().cloned().unwrap_or_default();
                }
            }
            if gs.len() > 1 {
                gs.retain(|g| !g.tab_ids.is_empty());
            }
        });
        if self.active_project_id.get_untracked() == project_id {
            self.active_project_id.set(fallback_pid.clone());
        }
        // Ensure at least one tab exists if all owned tabs were removed.
        if self.tabs.get_untracked().is_empty() {
            self.new_terminal_tab(None, Some(&self.active_project_id.get_untracked()));
        }
        self.flash_status(self.tf("msg.removedProject", &[("name", &removing.name)]));
    }

    pub fn toggle_split(&self, dir: SplitDir) {
        let mut gs = self.groups.get_untracked();
        if gs.len() > 1 && self.split_dir.get_untracked() == dir {
            // Merge back to single pane
            let second = gs.pop().unwrap();
            let first = &mut gs[0];
            for tid in second.tab_ids {
                if !first.tab_ids.contains(&tid) {
                    first.tab_ids.push(tid);
                }
            }
            self.active_group_id.set(first.id.clone());
            self.groups.set(gs);
            self.flash_status(self.t("msg.mergedPane"));
            return;
        }
        self.split_dir.set(dir);
        let dir_label = if dir == SplitDir::Horizontal {
            self.t("msg.dirH")
        } else {
            self.t("msg.dirV")
        };
        if gs.len() > 1 {
            self.flash_status(self.tf("msg.splitMode", &[("dir", dir_label)]));
            return;
        }
        let pid = self.active_project_id.get_untracked();
        let proj = self.project_by_id(&pid);
        let is_ssh = proj.as_ref().is_some_and(|p| p.host_id != "local");
        let host_for_title = proj
            .as_ref()
            .map(|p| p.host_id.clone())
            .unwrap_or_else(|| "ssh".into());
        let remote_host = proj
            .filter(|p| p.host_id != "local")
            .map(|p| p.host_id);
        let default_shell = self.term_default_shell.get_untracked();
        let shell = if is_ssh {
            "sh"
        } else {
            default_shell.display_name()
        };
        let seq = self.next_seq();
        let session_id = format!("sess-{seq}");
        hc_hub().session(&session_id).set_shell(if is_ssh {
            None
        } else {
            Some(default_shell.command().to_owned())
        });
        if let Some(proj) = self.project_by_id(&pid) {
            hc_hub()
                .session(&session_id)
                .set_project_meta(Some(project_sync_meta(&proj)));
        }
        let tab = TabItem::new_terminal(
            format!("t-{seq}"),
            pid.clone(),
            if is_ssh {
                host_for_title
            } else {
                shell.to_owned()
            },
            shell,
            session_id,
            remote_host,
        );
        let new_gid = format!("g-{seq}");
        self.tabs.update(|list| list.push(tab.clone()));
        gs.push(PaneGroup {
            id: new_gid.clone(),
            tab_ids: vec![tab.id.clone()],
            active_tab_id: tab.id,
        });
        self.groups.set(gs);
        self.active_group_id.set(new_gid);
        self.resize.split_ratio.set(DEFAULT_SPLIT_RATIO);
        self.flash_status(self.tf("msg.createdSplit", &[("dir", dir_label)]));
    }

    /// Adopt a live herdr-core terminal (e.g. one started in herdr-app) as a
    /// Yard terminal tab for the matching project. Returns the new tab id.
    fn adopt_live_terminal_tab(
        &self,
        proj: &Project,
        addr: &str,
        term: &serde_json::Value,
    ) -> Option<String> {
        if let Some(existing) = self
            .tabs
            .get_untracked()
            .into_iter()
            .find(|t| {
                t.kind == TabKind::Terminal && t.hc_address.as_deref() == Some(addr)
            })
        {
            return Some(existing.id);
        }
        if hc_hub().is_tab_locally_closed(addr) {
            return None;
        }
        let (host_id, local_addr) = yard_core::tab_sync::split_hc_address(addr);
        let custom_title =
            yard_core::tab_sync::label_str(term, yard_core::tab_sync::TAB_TITLE_LABEL)
                .map(str::to_owned);
        let fallback_title = yard_hc::status_str(term, "title")
            .or_else(|| yard_hc::status_str(term, "app"))
            .or_else(|| {
                term.get("title")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(local_addr)
            .to_owned();
        let seq = self.next_seq();
        let mut tab = TabItem::new_terminal(
            format!("t-{seq}"),
            proj.id.clone(),
            custom_title.clone().unwrap_or(fallback_title),
            "hc",
            format!("attach:{addr}"),
            (host_id != "local").then(|| host_id.to_owned()),
        );
        tab.hc_address = Some(addr.to_owned());
        tab.named = custom_title.is_some();
        hc_hub().set_synced_title(
            addr,
            yard_core::tab_sync::label_raw(term, yard_core::tab_sync::TAB_TITLE_LABEL)
                .map(|s| s.trim().to_owned()),
        );
        let tid = tab.id.clone();
        self.tabs.update(|list| list.push(tab));
        let target_gid = self.active_group_id.get_untracked();
        self.groups.update(|gs| {
            if let Some(g) = gs.iter_mut().find(|g| g.id == target_gid) {
                g.tab_ids.push(tid.clone());
            } else if let Some(g) = gs.first_mut() {
                g.tab_ids.push(tid.clone());
            }
        });
        self.active_project_id.set(proj.id.clone());
        self.save_session_now();
        let need_space = yard_core::tab_sync::label_raw(
            term,
            yard_core::tab_sync::HERDR_SPACE_LABEL,
        )
        .is_none();
        let meta = project_sync_meta(proj);
        let patch = meta.backfill_patch(custom_title.as_deref());
        spawn_terminal_label_backfill(meta, addr.to_owned(), patch, need_space);
        Some(tid)
    }

    pub fn attach_hc_terminal(&self, address: &str) {
        if let Some(existing) = self
            .tabs
            .get_untracked()
            .into_iter()
            .find(|t| t.hc_address.as_deref() == Some(address))
        {
            self.focus_or_attach_tab(&existing.id);
            return;
        }
        let matched_proj = hc_hub()
            .state
            .get_untracked()
            .terminals
            .iter()
            .find(|t| t["address"].as_str() == Some(address))
            .and_then(|t| find_matching_project_for_terminal(&self.projects.get_untracked(), address, t));
        let proj_for_label = matched_proj
            .clone()
            .or_else(|| self.project_by_id(&self.active_project_id.get_untracked()));
        let seq = self.next_seq();
        let tab = TabItem {
            id: format!("t-{seq}"),
            project_id: matched_proj
                .map(|p| p.id)
                .unwrap_or_else(|| self.active_project_id.get_untracked()),
            kind: TabKind::Terminal,
            title: address.to_owned(),
            path: None,
            agent_id: None,
            shell: Some("hc".to_owned()),
            ext_id: None,
            ext_panel_id: None,
            size: "live".to_owned(),
            live_session_id: Some(format!("attach:{address}")),
            hc_address: Some(address.to_owned()),
            hc_on_host: None,
            pinned: false,
            named: false,
            md_mode: crate::state::markdown::MarkdownMode::Source,
            image_mode: crate::state::image::ImageMode::Preview,
            view_mode: crate::state::file_types::FileViewMode::Preview,
            chunk_mode: crate::state::file_types::ChunkViewMode::Hex,
            is_image: false,
            is_hex: false,
            is_pdf: false,
            image_uri: None,
            binary_b64: None,
            image_size: 0,
            image_dims: None,
            language_override: None,
            content: None,
            saved_content: None,
            encoding: "UTF-8".to_owned(),
            eol: Eol::Lf,
            bom: false,
            truncated: false,
            dirty: false,
            language: None,
            reload_seq: 0,
            diff_old: None,
            diff_new: None,
            diff_old_eol: None,
            diff_new_eol: None,
            diff_has_head: false,
            diff_exists_working: true,
            diff_binary: false,
            diff_truncated: false,
            diff_old_image_uri: None,
            diff_new_image_uri: None,
            diff_old_size: 0,
            diff_new_size: 0,
        };
        let target_gid = self.active_group_id.get_untracked();
        self.tabs.update(|list| list.push(tab.clone()));
        self.groups.update(|gs| {
            if let Some(g) = gs.iter_mut().find(|g| g.id == target_gid) {
                g.tab_ids.push(tab.id.clone());
                g.active_tab_id = tab.id.clone();
            }
        });
        hc_hub().clear_tab_locally_closed(address);
        if let Some(proj) = proj_for_label {
            let need_space = hc_hub()
                .state
                .get_untracked()
                .terminals
                .iter()
                .find(|t| t["address"].as_str() == Some(address))
                .is_some_and(|t| {
                    yard_core::tab_sync::label_raw(t, yard_core::tab_sync::HERDR_SPACE_LABEL)
                        .is_none()
                });
            let meta = project_sync_meta(&proj);
            let patch = meta.backfill_patch(None);
            spawn_terminal_label_backfill(meta, address.to_owned(), patch, need_space);
        }
        self.flash_status(self.tf("msg.attached", &[("addr", address)]));
    }

    pub fn jump_to_agent(&self, agent: &AgentItem) {
        if let Some(tid) = &agent.tab_id {
            self.focus_or_attach_tab(tid);
            self.overlay.set(OverlayKind::None);
            self.flash_status(self.tf("msg.focused", &[("name", &agent.name)]));
        } else if let Some(addr) = &agent.hc_address {
            self.attach_hc_terminal(addr);
            self.overlay.set(OverlayKind::None);
        }
    }

    pub fn reconnect_machine(&self, name: &str) {
        self.flash_status(self.tf("msg.reconnecting", &[("name", name)]));
        let Some(client) = hc_hub().client() else {
            self.notify(
                self.tf("msg.connectFailTitle", &[("name", name)]),
                Some("herdr-core is not connected".to_owned()),
            );
            return;
        };
        let st = *self;
        let name_s = name.to_owned();
        hc_hub().spawn_bg(async move {
            let n = name_s.clone();
            let res = blocking(move || client.machine_connect(&n).map(|_| ())).await;
            hc_hub().refresh_machines();
            match res {
                Ok(Ok(())) => {
                    st.notify(
                        st.tf("msg.connectedTitle", &[("name", &name_s)]),
                        Some(st.t("msg.connectedBody").to_owned()),
                    );
                }
                Ok(Err(e)) => {
                    st.notify(
                        st.tf("msg.connectFailTitle", &[("name", &name_s)]),
                        Some(e),
                    );
                }
                Err(e) => {
                    st.notify(
                        st.tf("msg.connectFailTitle", &[("name", &name_s)]),
                        Some(e.to_string()),
                    );
                }
            }
        });
    }

    /// Forgets an SSH host registered in `herdr-core` (`hc machine rm <name>`).
    /// Remote terminals keep running; only this machine's registration is removed.
    pub fn remove_machine(&self, name: &str) {
        let display = self.host_display_name_untracked(name);
        let Some(client) = hc_hub().client() else {
            self.notify(
                self.tf("msg.removeHostFailTitle", &[("name", &display)]),
                Some("herdr-core is not connected".to_owned()),
            );
            return;
        };
        let st = *self;
        let name_s = name.to_owned();
        hc_hub().spawn_bg(async move {
            let n = name_s.clone();
            let res = blocking(move || client.machine_remove(&n).map(|_| ())).await;
            hc_hub().refresh_machines();
            match res {
                Ok(Ok(())) => {
                    st.host_names.update(|map| {
                        map.remove(&name_s);
                    });
                    st.flash_status(st.tf("msg.removedHost", &[("name", &display)]));
                }
                Ok(Err(e)) => {
                    st.notify(
                        st.tf("msg.removeHostFailTitle", &[("name", &display)]),
                        Some(e),
                    );
                }
                Err(e) => {
                    st.notify(
                        st.tf("msg.removeHostFailTitle", &[("name", &display)]),
                        Some(e.to_string()),
                    );
                }
            }
        });
    }

    // ---- SSH Port Forwarding (isolated via neo-yard.port + ports.json) ----

    pub fn save_ports_now(&self) {
        let snap = PersistedPorts {
            version: 1,
            rules: self.port_rules.get_untracked(),
            folded_machines: self.port_folded.get_untracked().into_iter().collect(),
        };
        hc_hub().spawn_bg(async move {
            let _ = blocking(move || persist::save_ports(&snap)).await;
        });
    }

    pub fn sync_port_runtime(&self) {
        let rules = self.port_rules.get_untracked();
        let terminals = hc_hub().state.get_untracked().terminals;
        let live = live_tunnels(&terminals);
        let next = PORT_MGR.with(|m| m.borrow().runtime_map(&rules, &live));
        if self.port_runtime.get_untracked() != next {
            self.port_runtime.set(next);
        }
    }

    pub fn start_ports_monitor(&self) {
        let st = *self;
        hc_hub().spawn_bg(async move {
            loop {
                timer(Duration::from_millis(2000)).await;
                st.ports_check_tick();
            }
        });
        let st_auto = *self;
        hc_hub().spawn_bg(async move {
            loop {
                timer(Duration::from_millis(4000)).await;
                st_auto.ports_auto_tick();
            }
        });
        self.sync_port_runtime();
    }

    fn ports_check_tick(&self) {
        let rules = self.port_rules.get_untracked();
        let terminals = hc_hub().state.get_untracked().terminals;
        let live = live_tunnels(&terminals);
        let now = now_ms();
        let (orphans, screens) =
            PORT_MGR.with(|m| m.borrow_mut().check_tick(&rules, &live, now));
        self.sync_port_runtime();

        if !orphans.is_empty()
            && let Some(client) = hc_hub().client()
        {
            for id in orphans {
                let c = std::sync::Arc::clone(&client);
                hc_hub().spawn_bg(async move {
                    let _ = blocking(move || {
                        let _ = c.terminal_kill(&id);
                        let _ = c.terminal_rm(&id);
                    })
                    .await;
                });
            }
        }

        if !screens.is_empty()
            && let Some(client) = hc_hub().client()
        {
            let st = *self;
            for (rule_id, target, is_dead) in screens {
                let c = std::sync::Arc::clone(&client);
                hc_hub().spawn_bg(async move {
                    let t_read = target.clone();
                    let res = blocking(move || {
                        c.terminal_read(&t_read)
                            .ok()
                            .and_then(|v| v.get("text").and_then(|x| x.as_str()).map(str::to_owned))
                    })
                    .await;
                    let text = res.ok().flatten();
                    PORT_MGR.with(|m| {
                        m.borrow_mut().apply_screen_result(
                            &rule_id,
                            &target,
                            is_dead,
                            text.as_deref(),
                            now_ms(),
                        );
                    });
                    st.sync_port_runtime();
                });
            }
        }
    }

    fn ports_auto_tick(&self) {
        let rules = self.port_rules.get_untracked();
        if rules.is_empty() {
            return;
        }
        let machines = self.hc_machines.get_untracked();
        let terminals = hc_hub().state.get_untracked().terminals;
        let live = live_tunnels(&terminals);
        let picked = PORT_MGR.with(|m| {
            m.borrow_mut()
                .pick_auto_start(&rules, &machines, &live, now_ms())
        });
        if let Some((rule, plan)) = picked {
            self.execute_port_start_plan(rule.id, plan);
        } else {
            self.sync_port_runtime();
        }
    }

    fn execute_port_start_plan(&self, rule_id: String, plan: StartPlan) {
        self.sync_port_runtime();
        let StartPlan::Launch { rule_id: id, args } = plan else {
            return;
        };
        let Some(client) = hc_hub().client() else {
            let offline_msg = self.t("ports.hcOffline").to_owned();
            PORT_MGR.with(|m| {
                m.borrow_mut()
                    .on_start_failed(&rule_id, offline_msg, now_ms());
            });
            self.sync_port_runtime();
            return;
        };
        let st = *self;
        hc_hub().spawn_bg(async move {
            // Clear any leftover terminal carrying the same rule id first.
            let c_clean = std::sync::Arc::clone(&client);
            let id_clean = id.clone();
            let _ = blocking(move || {
                let _ = c_clean.terminal_kill(&id_clean);
                let _ = c_clean.terminal_rm(&id_clean);
            })
            .await;

            // User pressed Stop while cleanup was in flight: Stop wins.
            if PORT_MGR.with(|m| m.borrow().is_held(&id)) {
                st.sync_port_runtime();
                return;
            }

            let id_run = id.clone();
            let res = blocking(move || {
                let mut argv = Vec::with_capacity(args.len() + 1);
                argv.push("ssh".to_owned());
                argv.extend(args);
                let labels = serde_json::json!({ PORT_LABEL: id_run });
                client.terminal_run_named(
                    argv,
                    None,
                    labels,
                    None,
                    None,
                    false,
                    serde_json::json!({}),
                    Some(&id_run),
                    true,
                )
            })
            .await;
            match res {
                Ok(Ok(addr)) => {
                    PORT_MGR.with(|m| m.borrow_mut().on_started(&id, addr, now_ms()));
                }
                Ok(Err(err)) => {
                    let msg = err
                        .lines()
                        .map(str::trim)
                        .rfind(|l| !l.is_empty())
                        .unwrap_or("start failed")
                        .to_owned();
                    PORT_MGR.with(|m| m.borrow_mut().on_start_failed(&id, msg, now_ms()));
                }
                Err(err) => {
                    PORT_MGR.with(|m| {
                        m.borrow_mut()
                            .on_start_failed(&id, err.to_string(), now_ms());
                    });
                }
            }
            st.sync_port_runtime();
        });
    }

    pub fn add_port_rule(
        &self,
        machine: String,
        host: String,
        remote: u16,
        local: u16,
        auto: bool,
    ) -> Result<PortRule, String> {
        let machines = self.hc_machines.get_untracked();
        let machine_display = self.host_display_name_untracked(&machine);
        let Some(m) = machines.iter().find(|m| m.name == machine) else {
            return Err(self.tf("ports.errNoMachine", &[("machine", &machine_display)]));
        };
        if m.via {
            return Err(self.tf("ports.errViaUnsupported", &[("machine", &machine_display)]));
        }
        let rules = self.port_rules.get_untracked();
        if let Some(taken) = rules.iter().find(|r| {
            listen_host(&r.bind) == "localhost" && r.local == local && r.machine == machine
        }) {
            let taken_display = self.host_display_name_untracked(&taken.machine);
            return Err(self.tf(
                "ports.errTaken",
                &[("port", &local.to_string()), ("machine", &taken_display)],
            ));
        }
        let host_trimmed = host.trim();
        let rule = PortRule {
            id: new_port_id(&machine),
            machine: machine.clone(),
            host: if host_trimmed.is_empty() {
                "127.0.0.1".to_owned()
            } else {
                host_trimmed.to_owned()
            },
            remote,
            local,
            bind: "127.0.0.1".to_owned(),
            auto,
        };
        self.port_rules.update(|list| list.push(rule.clone()));
        self.port_folded.update(|set| {
            set.remove(&machine);
        });
        self.save_ports_now();
        self.sync_port_runtime();
        if m.state == "connected" {
            self.start_port_rule(&rule.id);
        }
        self.flash_status(self.tf(
            "ports.msgAdded",
            &[("local", &local.to_string()), ("machine", &machine_display)],
        ));
        Ok(rule)
    }

    pub fn start_port_rule(&self, rule_id: &str) {
        let rules = self.port_rules.get_untracked();
        let Some(rule) = rules.iter().find(|r| r.id == rule_id).cloned() else {
            return;
        };
        let machines = self.hc_machines.get_untracked();
        let terminals = hc_hub().state.get_untracked().terminals;
        let live = live_tunnels(&terminals);
        let plan = PORT_MGR.with(|m| {
            m.borrow_mut()
                .plan_start(&rule, &rules, &machines, &live, now_ms())
        });
        self.execute_port_start_plan(rule.id, plan);
    }

    pub fn stop_port_rule(&self, rule_id: &str) {
        let terminals = hc_hub().state.get_untracked().terminals;
        let live = live_tunnels(&terminals);
        PORT_MGR.with(|m| m.borrow_mut().mark_stopped(rule_id, &live, now_ms()));
        self.sync_port_runtime();
        if let Some(client) = hc_hub().client() {
            let id = rule_id.to_owned();
            hc_hub().spawn_bg(async move {
                let _ = blocking(move || {
                    let _ = client.terminal_kill(&id);
                    let _ = client.terminal_rm(&id);
                })
                .await;
            });
        }
    }

    pub fn remove_port_rule(&self, rule_id: &str) {
        PORT_MGR.with(|m| m.borrow_mut().mark_removed(rule_id));
        self.port_rules.update(|list| list.retain(|r| r.id != rule_id));
        self.save_ports_now();
        self.sync_port_runtime();
        if let Some(client) = hc_hub().client() {
            let id = rule_id.to_owned();
            hc_hub().spawn_bg(async move {
                let _ = blocking(move || {
                    let _ = client.terminal_kill(&id);
                    let _ = client.terminal_rm(&id);
                })
                .await;
            });
        }
        self.flash_status(self.t("ports.msgRemoved"));
    }

    pub fn toggle_port_machine_fold(&self, machine: &str) {
        self.port_folded.update(|set| {
            if !set.remove(machine) {
                set.insert(machine.to_owned());
            }
        });
        self.save_ports_now();
    }

    pub fn open_port_url(&self, rule: &PortRule) {
        let url = rule_url(rule);
        let u = url.clone();
        hc_hub().spawn_bg(async move {
            let _ = open_url(u).await;
        });
        self.flash_status(self.tf("msg.openedUrl", &[("url", &url)]));
    }

    pub fn copy_port_text(&self, value: String, msg_key: &'static str) {
        let v = value.clone();
        hc_hub().spawn_bg(async move {
            let _ = set_clipboard_text(v).await;
        });
        self.flash_status(self.t(msg_key));
    }

    // ---- File Tree, FS CRUD, Git ----

    pub fn is_dir_expanded(&self, path: &str) -> bool {
        let key = dir_key(path);
        self.expanded_dirs.get().contains(&key)
    }

    fn dir_is_loaded(&self, project_id: &str, path: &str) -> bool {
        let key = dir_key(path);
        let Some(proj) = self.project_by_id(project_id) else {
            return true;
        };
        dir_key(&proj.cwd) == key || has_loaded_children(&proj.files, path)
    }

    pub fn set_dir_expanded(&self, path: &str, expanded: bool) {
        let key = dir_key(path);
        if key.is_empty() {
            return;
        }
        if !expanded {
            self.expanded_dirs.update(|s| {
                s.remove(&key);
            });
            return;
        }
        let pid = self.active_project_id.get_untracked();
        if self.dir_is_loaded(&pid, path) {
            self.expanded_dirs.update(|s| {
                s.insert(key);
            });
        } else {
            self.refresh_dir_after_load(&pid, path, Some(key));
        }
    }

    pub fn toggle_dir_scoped(&self, path: &str) {
        let key = dir_key(path);
        if key.is_empty() {
            return;
        }
        let mut expanded = self.expanded_dirs.get_untracked();
        if expanded.contains(&key) {
            expanded.remove(&key);
            self.expanded_dirs.set(expanded);
            return;
        }
        let pid = self.active_project_id.get_untracked();
        if self.dir_is_loaded(&pid, path) {
            expanded.insert(key);
            self.expanded_dirs.set(expanded);
            self.refresh_project_dir(&pid, path);
        } else {
            // Lazy-loaded dir: wait for its children so the first open commit
            // already carries the rows the reveal springs around.
            self.refresh_dir_after_load(&pid, path, Some(key));
        }
    }

    pub fn hydrate_expanded_dirs(&self, project_id: &str) {
        let Some(proj) = self.project_by_id(project_id) else {
            return;
        };
        let root_key = dir_key(&proj.cwd);
        let prefix = if root_key.ends_with('/') {
            root_key.clone()
        } else {
            format!("{root_key}/")
        };
        let mut targets: Vec<String> = self
            .expanded_dirs
            .get_untracked()
            .into_iter()
            .map(|d| dir_key(&d))
            .filter(|d| d.starts_with(&prefix))
            .collect();
        if targets.is_empty() {
            return;
        }
        // Sort shallowest-first so parents are always inserted before children.
        targets.sort_by_key(|d| (d.matches('/').count(), d.len()));
        targets.dedup();

        let pid = project_id.to_owned();
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let st = *self;
        spawn(async move {
            let loaded = blocking(move || {
                let mut out: Vec<(String, Vec<DirEntry>)> = Vec::with_capacity(targets.len());
                for dir in targets {
                    let res = if host_id == "local" {
                        LocalBackend::new().list_dir(&dir)
                    } else {
                        remote::call_remote(&ssh_target, |b| b.list_dir(&dir))
                    };
                    if let Ok(entries) = res {
                        out.push((dir, entries));
                    }
                }
                out
            })
            .await;
            let Ok(batches) = loaded else {
                return;
            };
            if batches.is_empty() {
                return;
            }
            st.projects.update(|list| {
                if let Some(p) = list.iter_mut().find(|p| p.id == pid) {
                    let gm = git_map_for(&p.git_changes);
                    for (dir, entries) in batches {
                        let nodes = apply_git_badges(entries_to_nodes(entries), &p.cwd, &gm);
                        set_node_children(&mut p.files, &dir, nodes);
                    }
                }
            });
        });
    }

    pub fn refresh_remote_root(&self, project_id: &str) {
        let Some(proj) = self.project_by_id(project_id) else {
            return;
        };
        if proj.host_id == "local" {
            return;
        }
        let target = self.ssh_target_for_host(&proj.host_id);
        crate::native::ssh_hosts::remember_ssh_target(&proj.host_id, &target);
        let cwd = proj.cwd.clone();
        let pid = project_id.to_owned();
        let host_label = self.host_display_name_untracked(&proj.host_id);
        self.remote_loading.update(|m| {
            m.insert(pid.clone(), true);
        });
        self.remote_errors.update(|m| {
            m.remove(&pid);
        });
        let st = *self;
        spawn(async move {
            let res = blocking(move || {
                remote::call_remote(&target, |b| {
                    if let Ok(info) = b.ping() {
                        let os = if info.os.eq_ignore_ascii_case("windows") {
                            yard_backend::RemoteTargetOs::Windows
                        } else {
                            yard_backend::RemoteTargetOs::Posix
                        };
                        yard_backend::set_remote_target_os(&target, os);
                    }
                    b.list_dir(&cwd)
                })
            })
            .await;
            match res {
                Ok(Ok(entries)) => {
                    let nodes = entries_to_nodes(entries);
                    st.projects.update(|list| {
                        if let Some(p) = list.iter_mut().find(|p| p.id == pid) {
                            let gm = git_map_for(&p.git_changes);
                            let badged = apply_git_badges(nodes, &p.cwd, &gm);
                            p.files = merge_dir_children(&p.files, badged);
                        }
                    });
                    st.remote_loading.update(|m| {
                        m.insert(pid.clone(), false);
                    });
                    st.hydrate_expanded_dirs(&pid);
                    st.refresh_git_status(&pid);
                }
                Ok(Err(err)) => {
                    st.remote_loading.update(|m| {
                        m.insert(pid.clone(), false);
                    });
                    st.remote_errors.update(|m| {
                        m.insert(pid.clone(), err);
                    });
                    st.flash_status(st.tf("msg.sshListFailed", &[("host", &host_label)]));
                }
                Err(err) => {
                    st.remote_loading.update(|m| {
                        m.insert(pid.clone(), false);
                    });
                    st.remote_errors.update(|m| {
                        m.insert(pid.clone(), err.to_string());
                    });
                }
            }
        });
    }

    pub fn refresh_project_dir(&self, project_id: &str, dir_path: &str) {
        self.refresh_dir_after_load(project_id, dir_path, None);
    }

    /// Lists `dir_path` and updates the project tree; `expand_key` is added to
    /// `expanded_dirs` after the children land, so the reveal animates with
    /// the content already present on the first open.
    fn refresh_dir_after_load(
        &self,
        project_id: &str,
        dir_path: &str,
        expand_key: Option<String>,
    ) {
        let Some(proj) = self.project_by_id(project_id) else {
            return;
        };
        let pid = project_id.to_owned();
        let target_dir = dir_path.to_owned();
        let is_root = dir_key(&target_dir) == dir_key(&proj.cwd);
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let st = *self;
        spawn(async move {
            let td = target_dir.clone();
            let res = blocking(move || {
                if host_id == "local" {
                    LocalBackend::new().list_dir(&td)
                } else {
                    remote::call_remote(&ssh_target, |b| b.list_dir(&td))
                }
            })
            .await;
            if let Ok(Ok(entries)) = res {
                let nodes = entries_to_nodes(entries);
                st.projects.update(|list| {
                    if let Some(p) = list.iter_mut().find(|p| p.id == pid) {
                        let gm = git_map_for(&p.git_changes);
                        let badged = apply_git_badges(nodes, &p.cwd, &gm);
                        if is_root {
                            p.files = merge_dir_children(&p.files, badged);
                        } else {
                            set_node_children(&mut p.files, &target_dir, badged);
                        }
                    }
                });
            }
            if let Some(key) = expand_key {
                st.expanded_dirs.update(|s| {
                    s.insert(key);
                });
            }
        });
    }

    pub fn refresh_git_status(&self, project_id: &str) {
        let Some(proj) = self.project_by_id(project_id) else {
            return;
        };
        let pid = project_id.to_owned();
        let cwd = proj.cwd.clone();
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let st = *self;
        spawn(async move {
            let res = blocking(move || -> Result<GitStatusInfo, String> {
                if host_id == "local" {
                    LocalBackend::new().git_status(&cwd)
                } else {
                    remote::call_remote(&ssh_target, |b| b.git_status(&cwd))
                }
            })
            .await;
            if let Ok(Ok(info)) = res {
                let changes: Vec<GitChange> = info
                    .changes
                    .into_iter()
                    .map(|c| {
                        let status = match c.status.as_str() {
                            "A" => GitBadge::A,
                            "D" => GitBadge::D,
                            "U" => GitBadge::U,
                            _ => GitBadge::M,
                        };
                        GitChange {
                            path: c.path,
                            status,
                            staged: c.staged,
                            additions: c.add,
                            deletions: c.del,
                        }
                    })
                    .collect();
                let gm = git_map_for(&changes);
                st.projects.update(|list| {
                    if let Some(p) = list.iter_mut().find(|p| p.id == pid) {
                        p.branch = info.branch;
                        p.ahead = 0;
                        p.git_changes = changes;
                        p.files = apply_git_badges(std::mem::take(&mut p.files), &p.cwd, &gm);
                    }
                });
            }
        });
    }

    pub fn create_tree_entry(&self, parent_dir: &str, raw_name: &str, is_dir: bool) {
        let name = raw_name.trim();
        let pid = self.active_project_id.get_untracked();
        let Some(proj) = self.project_by_id(&pid) else {
            return;
        };
        if name.is_empty() {
            self.tree_create.set(None);
            return;
        }
        let is_local = proj.host_id == "local";
        let full = yard_backend::paths::join_child_path(
            parent_dir,
            name,
            is_local && cfg!(windows),
        );
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let pdir = parent_dir.to_owned();
        let cwd = proj.cwd.clone();
        let name_s = name.to_owned();
        let st = *self;
        spawn(async move {
            let f = full.clone();
            let res = blocking(move || {
                if host_id == "local" {
                    let b = LocalBackend::new();
                    if is_dir {
                        b.create_dir(&f)
                    } else {
                        b.create_file(&f)
                    }
                } else {
                    remote::call_remote_once(&ssh_target, |b| {
                        if is_dir {
                            b.create_dir(&f)
                        } else {
                            b.create_file(&f)
                        }
                    })
                }
            })
            .await;
            match res {
                Ok(Ok(())) => {
                    st.tree_create.set(None);
                    st.refresh_project_dir(&pid, &pdir);
                    if paths::normalize_slashes(&pdir) != paths::normalize_slashes(&cwd) {
                        st.refresh_project_dir(&pid, &cwd);
                    }
                    st.refresh_git_status(&pid);
                    st.flash_status(st.tf("msg.fileCreated", &[("name", &name_s)]));
                    if !is_dir {
                        st.open_file(&full, None, Some(pid), true);
                    }
                }
                Ok(Err(e)) => st.notify(st.t("msg.fsOpFailed"), Some(e)),
                Err(e) => st.notify(st.t("msg.fsOpFailed"), Some(e.to_string())),
            }
        });
    }

    pub fn rename_tree_entry(&self, node: &FileNode, raw_name: &str) {
        let name = raw_name.trim();
        if name.is_empty() || name == node.name {
            self.tree_rename.set(None);
            return;
        }
        let pid = self.active_project_id.get_untracked();
        let Some(proj) = self.project_by_id(&pid) else {
            return;
        };
        let parent = yard_backend::paths::parent_path(&node.path);
        let new_path = yard_backend::paths::join_child_path(
            &parent,
            name,
            proj.host_id == "local" && cfg!(windows),
        );
        let old_path = node.path.clone();
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let cwd = proj.cwd.clone();
        let name_s = name.to_owned();
        let st = *self;
        spawn(async move {
            let (op, np) = (old_path.clone(), new_path.clone());
            let res = blocking(move || {
                if host_id == "local" {
                    LocalBackend::new().rename_path(&op, &np)
                } else {
                    remote::call_remote_once(&ssh_target, |b| b.rename_path(&op, &np))
                }
            })
            .await;
            match res {
                Ok(Ok(())) => {
                    st.tree_rename.set(None);
                    let old_norm = paths::normalize_slashes(&old_path);
                    st.tabs.update(|list| {
                        for t in list.iter_mut() {
                            if t.kind == TabKind::Editor
                                && t.project_id == pid
                                && t.path.as_deref().map(paths::normalize_slashes).as_deref()
                                    == Some(old_norm.as_str())
                            {
                                t.path = Some(new_path.clone());
                                t.title = name_s.clone();
                            }
                        }
                    });
                    st.refresh_project_dir(&pid, &parent);
                    st.refresh_project_dir(&pid, &cwd);
                    st.refresh_git_status(&pid);
                    st.flash_status(st.tf("msg.fileRenamed", &[("name", &name_s)]));
                }
                Ok(Err(e)) => st.notify(st.t("msg.fsOpFailed"), Some(e)),
                Err(e) => st.notify(st.t("msg.fsOpFailed"), Some(e.to_string())),
            }
        });
    }

    pub fn delete_tree_entry(&self, node: &FileNode) {
        let pid = self.active_project_id.get_untracked();
        let Some(proj) = self.project_by_id(&pid) else {
            return;
        };
        let path = node.path.clone();
        let name = node.name.clone();
        let parent = yard_backend::paths::parent_path(&path);
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let cwd = proj.cwd.clone();
        let st = *self;
        spawn(async move {
            let p = path.clone();
            let res = blocking(move || {
                if host_id == "local" {
                    LocalBackend::new().delete_path(&p)
                } else {
                    remote::call_remote_once(&ssh_target, |b| b.delete_path(&p))
                }
            })
            .await;
            match res {
                Ok(Ok(())) => {
                    st.tree_confirm_delete.set(None);
                    let del_norm = paths::normalize_slashes(&path);
                    let to_close: Vec<(String, String)> = st
                        .tabs
                        .get_untracked()
                        .into_iter()
                        .filter(|t| {
                            t.kind == TabKind::Editor
                                && t.project_id == pid
                                && t.path.as_deref().is_some_and(|tp| {
                                    let tn = paths::normalize_slashes(tp);
                                    tn == del_norm || tn.starts_with(&format!("{del_norm}/"))
                                })
                        })
                        .filter_map(|t| {
                            let gid = st
                                .groups
                                .get_untracked()
                                .into_iter()
                                .find(|g| g.tab_ids.contains(&t.id))
                                .map(|g| g.id)?;
                            Some((gid, t.id))
                        })
                        .collect();
                    for (gid, tid) in to_close {
                        st.close_tab(&gid, &tid, false);
                    }
                    st.refresh_project_dir(&pid, &parent);
                    st.refresh_project_dir(&pid, &cwd);
                    st.refresh_git_status(&pid);
                    st.flash_status(st.tf("msg.fileDeleted", &[("name", &name)]));
                }
                Ok(Err(e)) => st.notify(st.t("msg.fsOpFailed"), Some(e)),
                Err(e) => st.notify(st.t("msg.fsOpFailed"), Some(e.to_string())),
            }
        });
    }

    pub fn git_stage(&self, rel_path: &str) {
        self.run_git_op(rel_path, GitOp::Stage);
    }

    pub fn git_unstage(&self, rel_path: &str) {
        self.run_git_op(rel_path, GitOp::Unstage);
    }

    pub fn git_discard(&self, rel_path: &str) {
        self.git_confirm_discard.set(None);
        self.run_git_op(rel_path, GitOp::Discard);
    }

    fn run_git_op(&self, rel_path: &str, op: GitOp) {
        let pid = self.active_project_id.get_untracked();
        let Some(proj) = self.project_by_id(&pid) else {
            return;
        };
        let cwd = proj.cwd.clone();
        let rel = rel_path.to_owned();
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let st = *self;
        let is_discard = matches!(op, GitOp::Discard);
        spawn(async move {
            let (c, r) = (cwd.clone(), rel.clone());
            let res = blocking(move || {
                let run = |b: &dyn HostBackend| match op {
                    GitOp::Stage => b.git_stage(&c, &r),
                    GitOp::Unstage => b.git_unstage(&c, &r),
                    GitOp::Discard => b.git_discard(&c, &r),
                };
                if host_id == "local" {
                    run(&LocalBackend::new())
                } else {
                    remote::call_remote_once(&ssh_target, run)
                }
            })
            .await;
            match res {
                Ok(Ok(())) => {
                    if is_discard {
                        st.refresh_project_dir(&pid, &cwd);
                    }
                    st.refresh_git_status(&pid);
                }
                Ok(Err(e)) => st.notify(st.t("msg.gitOpFailed"), Some(e)),
                Err(e) => st.notify(st.t("msg.gitOpFailed"), Some(e.to_string())),
            }
        });
    }

    pub fn git_commit(&self, raw_msg: String, on_ok: impl FnOnce() + 'static) {
        let msg = raw_msg.trim().to_owned();
        if msg.is_empty() {
            return;
        }
        let pid = self.active_project_id.get_untracked();
        let Some(proj) = self.project_by_id(&pid) else {
            return;
        };
        if !proj.git_changes.iter().any(|c| c.staged) {
            self.flash_status(self.t("msg.gitNoStaged"));
            return;
        }
        let cwd = proj.cwd.clone();
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let st = *self;
        spawn(async move {
            let res = blocking(move || {
                if host_id == "local" {
                    LocalBackend::new().git_commit(&cwd, &msg)
                } else {
                    remote::call_remote_once(&ssh_target, |b| b.git_commit(&cwd, &msg))
                }
            })
            .await;
            match res {
                Ok(Ok(hash)) => {
                    st.refresh_git_status(&pid);
                    let h = if hash.is_empty() { "HEAD" } else { &hash };
                    st.flash_status(st.tf("msg.gitCommitted", &[("hash", h)]));
                    on_ok();
                }
                Ok(Err(e)) => st.notify(st.t("msg.gitOpFailed"), Some(e)),
                Err(e) => st.notify(st.t("msg.gitOpFailed"), Some(e.to_string())),
            }
        });
    }

    // ---- Editor, Diff, Symbols, Search ----

    pub fn open_file(&self, path: &str, line: Option<usize>, project_id: Option<String>, focus: bool) {
        let pid = project_id.unwrap_or_else(|| self.active_project_id.get_untracked());
        let Some(proj) = self.project_by_id(&pid) else {
            return;
        };
        let full_path = if is_abs_path(path) {
            path.to_owned()
        } else {
            yard_backend::paths::join_child_path(
                &proj.cwd,
                path,
                proj.host_id == "local" && cfg!(windows),
            )
        };
        let norm_full = paths::normalize_slashes(&full_path);
        if let Some(existing) = self.tabs.get_untracked().into_iter().find(|t| {
            t.kind == TabKind::Editor
                && t.project_id == pid
                && t.path.as_deref().map(paths::normalize_slashes).as_deref()
                    == Some(norm_full.as_str())
        }) {
            if focus {
                self.focus_or_attach_tab(&existing.id);
            }
            if let Some(ln) = line {
                self.reveal_line(&existing.id, ln);
            }
            return;
        }
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let st = *self;
        if crate::state::image::is_raster_image_path(&full_path) {
            spawn(async move {
                let fp = full_path.clone();
                let res = blocking(move || -> Result<yard_core::FileBytesMeta, String> {
                    if host_id == "local" {
                        LocalBackend::new()
                            .read_file_bytes(&fp, yard_backend::files::MAX_IMAGE_BYTES)
                    } else {
                        remote::call_remote(&ssh_target, |b| {
                            b.read_file_bytes(&fp, yard_backend::files::MAX_IMAGE_BYTES)
                        })
                    }
                })
                .await;
                match res {
                    Ok(Ok(meta)) => {
                        let seq = st.next_seq();
                        let name = base_name(&full_path);
                        let mime = crate::state::image::mime_for_image_path(&full_path)
                            .unwrap_or("application/octet-stream");
                        let uri = if !meta.truncated && !meta.content_base64.is_empty() {
                            Some(crate::state::image::build_data_uri(mime, &meta.content_base64))
                        } else {
                            None
                        };
                        let tab = TabItem {
                            id: format!("t-{seq}"),
                            project_id: pid.clone(),
                            kind: TabKind::Editor,
                            title: name.clone(),
                            path: Some(full_path.clone()),
                            agent_id: None,
                            shell: None,
                            ext_id: None,
                            ext_panel_id: None,
                            size: crate::state::image::format_bytes(meta.size),
                            live_session_id: None,
                            hc_address: None,
                            hc_on_host: None,
                            pinned: false,
                            named: false,
                            md_mode: crate::state::markdown::MarkdownMode::Source,
                            image_mode: crate::state::image::ImageMode::Preview,
                            view_mode: crate::state::file_types::FileViewMode::Preview,
                            chunk_mode: crate::state::file_types::ChunkViewMode::Hex,
                            is_image: true,
                            is_hex: false,
                            is_pdf: false,
                            image_uri: uri,
                            binary_b64: None,
                            image_size: meta.size,
                            image_dims: None,
                            language_override: None,
                            content: None,
                            saved_content: None,
                            encoding: "BINARY".to_owned(),
                            eol: Eol::Lf,
                            bom: false,
                            truncated: meta.truncated,
                            dirty: false,
                            language: Some(crate::state::image::image_format_label(&full_path).to_owned()),
                            reload_seq: 0,
                            diff_old: None,
                            diff_new: None,
                            diff_old_eol: None,
                            diff_new_eol: None,
                            diff_has_head: false,
                            diff_exists_working: true,
                            diff_binary: false,
                            diff_truncated: false,
                            diff_old_image_uri: None,
                            diff_new_image_uri: None,
                            diff_old_size: 0,
                            diff_new_size: 0,
                        };
                        let tid = tab.id.clone();
                        let target_gid = st.active_group_id.get_untracked();
                        st.tabs.update(|list| list.push(tab));
                        st.groups.update(|gs| {
                            if let Some(g) = gs.iter_mut().find(|g| g.id == target_gid) {
                                g.tab_ids.push(tid.clone());
                                if focus {
                                    g.active_tab_id = tid.clone();
                                }
                            }
                        });
                        if focus {
                            st.active_project_id.set(pid);
                            st.flash_status(st.tf("msg.openedFile", &[("file", &name)]));
                        }
                    }
                    Ok(Err(e)) => st.notify(st.t("msg.openFileFailed"), Some(e)),
                    Err(e) => st.notify(st.t("msg.openFileFailed"), Some(e.to_string())),
                }
            });
            return;
        }
        if crate::state::file_types::is_pdf_path(&full_path) {
            spawn(async move {
                let fp = full_path.clone();
                let res = blocking(move || -> Result<yard_core::FileBytesMeta, String> {
                    if host_id == "local" {
                        LocalBackend::new()
                            .read_file_bytes(&fp, yard_backend::files::MAX_IMAGE_BYTES)
                    } else {
                        remote::call_remote(&ssh_target, |b| {
                            b.read_file_bytes(&fp, yard_backend::files::MAX_IMAGE_BYTES)
                        })
                    }
                })
                .await;
                match res {
                    Ok(Ok(meta)) => {
                        let seq = st.next_seq();
                        let name = base_name(&full_path);
                        let tab = TabItem {
                            id: format!("t-{seq}"),
                            project_id: pid.clone(),
                            kind: TabKind::Editor,
                            title: name.clone(),
                            path: Some(full_path),
                            agent_id: None,
                            shell: None,
                            ext_id: None,
                            ext_panel_id: None,
                            size: crate::state::image::format_bytes(meta.size),
                            live_session_id: None,
                            hc_address: None,
                            hc_on_host: None,
                            pinned: false,
                            named: false,
                            md_mode: crate::state::markdown::MarkdownMode::Source,
                            image_mode: crate::state::image::ImageMode::Preview,
                            view_mode: crate::state::file_types::FileViewMode::Preview,
                            chunk_mode: crate::state::file_types::ChunkViewMode::Hex,
                            is_image: false,
                            is_hex: false,
                            is_pdf: true,
                            image_uri: None,
                            binary_b64: if meta.truncated || meta.content_base64.is_empty() {
                                None
                            } else {
                                Some(meta.content_base64)
                            },
                            image_size: meta.size,
                            image_dims: None,
                            language_override: None,
                            content: None,
                            saved_content: None,
                            encoding: "BINARY".to_owned(),
                            eol: Eol::Lf,
                            bom: false,
                            truncated: meta.truncated,
                            dirty: false,
                            language: Some("PDF".to_owned()),
                            reload_seq: 0,
                            diff_old: None,
                            diff_new: None,
                            diff_old_eol: None,
                            diff_new_eol: None,
                            diff_has_head: false,
                            diff_exists_working: true,
                            diff_binary: false,
                            diff_truncated: false,
                            diff_old_image_uri: None,
                            diff_new_image_uri: None,
                            diff_old_size: 0,
                            diff_new_size: 0,
                        };
                        let tid = tab.id.clone();
                        let target_gid = st.active_group_id.get_untracked();
                        st.tabs.update(|list| list.push(tab));
                        st.groups.update(|gs| {
                            if let Some(g) = gs.iter_mut().find(|g| g.id == target_gid) {
                                g.tab_ids.push(tid.clone());
                                if focus {
                                    g.active_tab_id = tid.clone();
                                }
                            }
                        });
                        if focus {
                            st.active_project_id.set(pid);
                            st.flash_status(st.tf("msg.openedFile", &[("file", &name)]));
                        }
                    }
                    Ok(Err(e)) => st.notify(st.t("msg.openFileFailed"), Some(e)),
                    Err(e) => st.notify(st.t("msg.openFileFailed"), Some(e.to_string())),
                }
            });
            return;
        }
        if crate::state::file_types::is_hex_binary_ext(&full_path) {
            st.open_chunk_tab(
                pid,
                full_path,
                host_id,
                ssh_target,
                crate::state::file_types::ChunkViewMode::Hex,
                0,
                focus,
            );
            return;
        }
        spawn(async move {
            let fp = full_path.clone();
            let hid_t = host_id.clone();
            let ssh_t = ssh_target.clone();
            let res = blocking(move || -> Result<FileContentMeta, String> {
                if hid_t == "local" {
                    LocalBackend::new().read_file_meta(&fp)
                } else {
                    remote::call_remote(&ssh_t, |b| b.read_file_meta(&fp))
                }
            })
            .await;
            match res {
                Ok(Ok(meta)) => {
                    if meta.truncated {
                        st.open_chunk_tab(
                            pid,
                            full_path,
                            host_id,
                            ssh_target,
                            crate::state::file_types::ChunkViewMode::Text,
                            meta.size,
                            focus,
                        );
                        return;
                    }
                    let seq = st.next_seq();
                    let name = base_name(&full_path);
                    let md_mode = if crate::state::markdown::is_markdown_path(&full_path) {
                        if crate::state::markdown::has_latex_math(&meta.content)
                            || crate::state::markdown::has_yaml_frontmatter(&meta.content)
                            || crate::state::markdown::has_complex_raw_html(&meta.content)
                        {
                            crate::state::markdown::MarkdownMode::Reader
                        } else {
                            crate::state::markdown::MarkdownMode::Live
                        }
                    } else {
                        crate::state::markdown::MarkdownMode::Source
                    };
                    let is_svg = crate::state::image::is_svg_path(&full_path);
                    let lang_label =
                        crate::state::file_types::language_label_for_path(&full_path).to_owned();
                    let tab = TabItem {
                        id: format!("t-{seq}"),
                        project_id: pid.clone(),
                        kind: TabKind::Editor,
                        title: name.clone(),
                        path: Some(full_path),
                        agent_id: None,
                        shell: None,
                        ext_id: None,
                        ext_panel_id: None,
                        size: crate::state::image::format_bytes(meta.size),
                        live_session_id: None,
                        hc_address: None,
                        hc_on_host: None,
                        pinned: false,
                        named: false,
                        md_mode,
                        image_mode: if is_svg {
                            crate::state::image::ImageMode::Preview
                        } else {
                            crate::state::image::ImageMode::Source
                        },
                        view_mode: crate::state::file_types::FileViewMode::Preview,
                        chunk_mode: crate::state::file_types::ChunkViewMode::Hex,
                        is_image: false,
                        is_hex: false,
                        is_pdf: false,
                        image_uri: None,
                        binary_b64: None,
                        image_size: meta.size,
                        image_dims: None,
                        language_override: None,
                        content: Some(meta.content.clone()),
                        saved_content: Some(meta.content),
                        encoding: meta.encoding,
                        eol: Eol::from_lossy(&meta.eol),
                        bom: meta.bom,
                        truncated: meta.truncated,
                        dirty: false,
                        language: Some(lang_label),
                        reload_seq: 0,
                        diff_old: None,
                        diff_new: None,
                        diff_old_eol: None,
                        diff_new_eol: None,
                        diff_has_head: false,
                        diff_exists_working: true,
                        diff_binary: false,
                        diff_truncated: false,
                        diff_old_image_uri: None,
                        diff_new_image_uri: None,
                        diff_old_size: 0,
                        diff_new_size: 0,
                    };
                    let tid = tab.id.clone();
                    let target_gid = st.active_group_id.get_untracked();
                    st.tabs.update(|list| list.push(tab));
                    st.groups.update(|gs| {
                        if let Some(g) = gs.iter_mut().find(|g| g.id == target_gid) {
                            g.tab_ids.push(tid.clone());
                            if focus {
                                g.active_tab_id = tid.clone();
                            }
                        }
                    });
                    if focus {
                        st.active_project_id.set(pid);
                        st.flash_status(st.tf("msg.openedFile", &[("file", &name)]));
                    }
                    if let Some(ln) = line {
                        st.reveal_line(&tid, ln);
                    }
                }
                Ok(Err(e)) if e.contains("appears to be a binary file") => {
                    st.open_chunk_tab(
                        pid,
                        full_path,
                        host_id,
                        ssh_target,
                        crate::state::file_types::ChunkViewMode::Hex,
                        0,
                        focus,
                    );
                }
                Ok(Err(e)) => st.notify(st.t("msg.openFileFailed"), Some(e)),
                Err(e) => st.notify(st.t("msg.openFileFailed"), Some(e.to_string())),
            }
        });
    }

    pub fn reveal_line(&self, tab_id: &str, line: usize) {
        let seq = self.editor_reveal.get_untracked().map(|r| r.seq).unwrap_or(0) + 1;
        self.editor_reveal.set(Some(EditorReveal {
            tab_id: tab_id.to_owned(),
            line: line.max(1),
            seq,
        }));
    }

    fn open_chunk_tab(
        &self,
        pid: String,
        full_path: String,
        _host_id: String,
        _ssh_target: String,
        chunk_mode: crate::state::file_types::ChunkViewMode,
        known_size: u64,
        focus: bool,
    ) {
        let seq = self.next_seq();
        let name = base_name(&full_path);
        let tab = TabItem {
            id: format!("t-{seq}"),
            project_id: pid.clone(),
            kind: TabKind::Editor,
            title: name.clone(),
            path: Some(full_path),
            agent_id: None,
            shell: None,
            ext_id: None,
            ext_panel_id: None,
            size: crate::state::image::format_bytes(known_size),
            live_session_id: None,
            hc_address: None,
            hc_on_host: None,
            pinned: false,
            named: false,
            md_mode: crate::state::markdown::MarkdownMode::Source,
            image_mode: crate::state::image::ImageMode::Preview,
            view_mode: crate::state::file_types::FileViewMode::Preview,
            chunk_mode,
            is_image: false,
            is_hex: true,
            is_pdf: false,
            image_uri: None,
            binary_b64: None,
            image_size: known_size,
            image_dims: None,
            language_override: None,
            content: None,
            saved_content: None,
            encoding: if chunk_mode == crate::state::file_types::ChunkViewMode::Text {
                "UTF-8".to_owned()
            } else {
                "BINARY".to_owned()
            },
            eol: Eol::Lf,
            bom: false,
            truncated: true,
            dirty: false,
            language: Some(
                if chunk_mode == crate::state::file_types::ChunkViewMode::Text {
                    "Large Text".to_owned()
                } else {
                    "Hex".to_owned()
                },
            ),
            reload_seq: 0,
            diff_old: None,
            diff_new: None,
            diff_old_eol: None,
            diff_new_eol: None,
            diff_has_head: false,
            diff_exists_working: true,
            diff_binary: false,
            diff_truncated: false,
            diff_old_image_uri: None,
            diff_new_image_uri: None,
            diff_old_size: 0,
            diff_new_size: 0,
        };
        let tid = tab.id.clone();
        let target_gid = self.active_group_id.get_untracked();
        self.tabs.update(|list| list.push(tab));
        self.groups.update(|gs| {
            if let Some(g) = gs.iter_mut().find(|g| g.id == target_gid) {
                g.tab_ids.push(tid.clone());
                if focus {
                    g.active_tab_id = tid.clone();
                }
            }
        });
        if focus {
            self.active_project_id.set(pid);
            self.flash_status(self.tf("msg.openedFile", &[("file", &name)]));
        }
    }

    pub fn set_file_view_mode(&self, tab_id: &str, mode: crate::state::file_types::FileViewMode) {
        let Some(tab) = self.tab_by_id(tab_id) else {
            return;
        };
        if tab.kind != TabKind::Editor || tab.view_mode == mode {
            return;
        }
        let latest = self.tab_content(tab_id);
        self.tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                if let Some(c) = latest {
                    t.content = Some(c);
                }
                t.view_mode = mode;
            }
        });
        TAB_BUFFERS.with(|m| {
            m.borrow_mut().remove(tab_id);
        });
    }

    pub fn reopen_tab_with_encoding(&self, tab_id: &str, encoding: &str) {
        let Some(tab) = self.tab_by_id(tab_id) else {
            return;
        };
        let Some(path) = tab.path.clone() else {
            return;
        };
        let Some(proj) = self.project_by_id(&tab.project_id) else {
            return;
        };
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let enc_req = encoding.to_owned();
        let tid = tab.id.clone();
        let title = tab.title.clone();
        let st = *self;
        spawn(async move {
            let p = path.clone();
            let enc = enc_req.clone();
            let res = blocking(move || -> Result<FileContentMeta, String> {
                if host_id == "local" {
                    LocalBackend::new().read_file_meta_with_encoding(&p, Some(&enc))
                } else {
                    remote::call_remote(&ssh_target, |b| {
                        b.read_file_meta_with_encoding(&p, Some(&enc))
                    })
                }
            })
            .await;
            match res {
                Ok(Ok(meta)) => {
                    let lang_label =
                        crate::state::file_types::language_label_for_path(&path).to_owned();
                    TAB_BUFFERS.with(|m| {
                        m.borrow_mut().remove(&tid);
                    });
                    let eol = Eol::from_lossy(&meta.eol);
                    let enc_disp = meta.encoding.clone();
                    st.tabs.update(|list| {
                        if let Some(t) = list.iter_mut().find(|t| t.id == tid) {
                            t.is_hex = false;
                            t.is_image = false;
                            t.is_pdf = false;
                            t.content = Some(meta.content.clone());
                            t.saved_content = Some(meta.content);
                            t.encoding = meta.encoding;
                            t.bom = meta.bom;
                            t.eol = eol;
                            t.truncated = meta.truncated;
                            t.dirty = false;
                            if t.language_override.is_none() {
                                t.language = Some(lang_label);
                            }
                            t.reload_seq += 1;
                        }
                    });
                    st.flash_status(st.tf(
                        "msg.reopenedEncoding",
                        &[("file", &title), ("encoding", &enc_disp)],
                    ));
                }
                Ok(Err(e)) => st.notify(st.t("msg.openFileFailed"), Some(e)),
                Err(e) => st.notify(st.t("msg.openFileFailed"), Some(e.to_string())),
            }
        });
    }

    pub fn set_tab_save_encoding(&self, tab_id: &str, encoding: &str, bom: bool) {
        let enc_owned = encoding.to_owned();
        let mut changed = false;
        self.tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                if t.encoding != enc_owned || t.bom != bom {
                    t.encoding = enc_owned.clone();
                    t.bom = bom;
                    t.dirty = true;
                    changed = true;
                }
            }
        });
        if changed {
            let label = if bom && encoding == "UTF-8" {
                "UTF-8 BOM"
            } else {
                encoding
            };
            self.flash_status(self.tf("msg.encodingSet", &[("encoding", label)]));
        }
    }

    pub fn set_tab_eol(&self, tab_id: &str, eol: Eol) {
        let mut changed = false;
        self.tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                if t.eol != eol {
                    t.eol = eol;
                    t.dirty = true;
                    changed = true;
                }
            }
        });
        if changed {
            self.flash_status(self.tf("msg.eolSet", &[("eol", eol.as_str())]));
        }
    }

    pub fn set_tab_language(&self, tab_id: &str, label: &str, hint: &str) {
        let label_s = label.to_owned();
        let hint_s = hint.to_owned();
        self.tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                t.language = Some(label_s.clone());
                t.language_override = Some(hint_s.clone());
            }
        });
        self.flash_status(self.tf("msg.languageSet", &[("lang", label)]));
    }

    pub fn switch_tab_to_hex(&self, tab_id: &str) {
        self.tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                t.is_pdf = false;
                t.is_hex = true;
                t.chunk_mode = crate::state::file_types::ChunkViewMode::Hex;
                t.binary_b64 = None;
                t.language = Some("Hex".to_owned());
                t.encoding = "BINARY".to_owned();
            }
        });
    }

    pub fn open_tab_externally(&self, tab_id: &str) {
        let Some(tab) = self.tab_by_id(tab_id) else {
            return;
        };
        let Some(path) = tab.path.clone() else {
            return;
        };
        let Some(proj) = self.project_by_id(&tab.project_id) else {
            return;
        };
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let title = tab.title.clone();
        let st = *self;
        spawn(async move {
            let p_clone = path.clone();
            let t_clone = title.clone();
            let res = blocking(move || -> Result<(), String> {
                let target_path = if host_id == "local" {
                    std::path::PathBuf::from(&p_clone)
                } else {
                    let meta = remote::call_remote(&ssh_target, |b| {
                        b.read_file_bytes(&p_clone, yard_backend::files::MAX_IMAGE_BYTES)
                    })?;
                    if meta.truncated {
                        return Err("remote file exceeds 32 MiB external-open cache cap".to_owned());
                    }
                    let raw = yard_backend::decode_base64_standard(&meta.content_base64)?;
                    crate::views::web_preview::write_preview_cache_file(&p_clone, &t_clone, &raw)?
                };
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    std::process::Command::new("explorer.exe")
                        .arg(&target_path)
                        .creation_flags(0x0800_0000)
                        .spawn()
                        .map_err(|e| format!("launch failed: {e}"))?;
                }
                #[cfg(target_os = "macos")]
                {
                    std::process::Command::new("open")
                        .arg(&target_path)
                        .spawn()
                        .map_err(|e| format!("launch failed: {e}"))?;
                }
                #[cfg(all(unix, not(target_os = "macos")))]
                {
                    std::process::Command::new("xdg-open")
                        .arg(&target_path)
                        .spawn()
                        .map_err(|e| format!("launch failed: {e}"))?;
                }
                Ok(())
            })
            .await;
            match res {
                Ok(Ok(())) => st.flash_status(st.tf("msg.openedExternal", &[("file", &title)])),
                Ok(Err(e)) => st.notify(st.t("msg.openExternalFailed"), Some(e)),
                Err(e) => st.notify(st.t("msg.openExternalFailed"), Some(e.to_string())),
            }
        });
    }

    pub fn set_image_mode(&self, tab_id: &str, mode: crate::state::image::ImageMode) {
        let Some(tab) = self.tab_by_id(tab_id) else {
            return;
        };
        if tab.kind != TabKind::Editor || tab.is_image {
            return;
        }
        let is_svg = tab
            .path
            .as_deref()
            .or(Some(tab.title.as_str()))
            .is_some_and(crate::state::image::is_svg_path);
        if !is_svg || tab.image_mode == mode {
            return;
        }
        let latest = self.tab_content(tab_id);
        self.tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                if let Some(c) = latest {
                    t.content = Some(c);
                }
                t.image_mode = mode;
            }
        });
        TAB_BUFFERS.with(|m| {
            m.borrow_mut().remove(tab_id);
        });
    }

    pub fn set_tab_image_dims(&self, tab_id: &str, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        let same = self
            .tabs
            .get_untracked()
            .iter()
            .find(|t| t.id == tab_id)
            .is_some_and(|t| t.image_dims == Some((width, height)));
        if same {
            return;
        }
        self.tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                t.image_dims = Some((width, height));
            }
        });
    }

    pub fn set_md_mode(&self, tab_id: &str, mode: crate::state::markdown::MarkdownMode) {
        let Some(tab) = self.tab_by_id(tab_id) else {
            return;
        };
        if tab.kind != TabKind::Editor {
            return;
        }
        let is_md = tab
            .path
            .as_deref()
            .or(Some(tab.title.as_str()))
            .is_some_and(crate::state::markdown::is_markdown_path);
        if !is_md || tab.md_mode == mode {
            return;
        }
        if mode == crate::state::markdown::MarkdownMode::Live {
            let content = self.tab_content(tab_id).unwrap_or_default();
            if let Some(reason_key) =
                crate::state::markdown::force_source_reason(&content, tab.truncated)
            {
                self.flash_status(self.t(reason_key));
                return;
            }
        }
        let latest = self.tab_content(tab_id);
        self.tabs.update(|list| {
            if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                if let Some(c) = latest {
                    t.dirty = t.saved_content.as_deref() != Some(c.as_str());
                    t.content = Some(c);
                }
                t.md_mode = mode;
            }
        });
        TAB_BUFFERS.with(|m| {
            m.borrow_mut().remove(tab_id);
        });
    }

    pub fn toggle_md_mode(&self) {
        let Some(tab) = self.active_tab.get_untracked() else {
            return;
        };
        let next = match tab.md_mode {
            crate::state::markdown::MarkdownMode::Live => {
                crate::state::markdown::MarkdownMode::Source
            }
            crate::state::markdown::MarkdownMode::Source => {
                crate::state::markdown::MarkdownMode::Reader
            }
            crate::state::markdown::MarkdownMode::Reader => {
                crate::state::markdown::MarkdownMode::Live
            }
        };
        self.set_md_mode(&tab.id, next);
    }

    pub fn tab_content(&self, tab_id: &str) -> Option<String> {
        // A mounted Live-mode Markdown editor serializes its latest document on
        // demand so saves / mode switches / tab switches see the edits still
        // waiting behind the 200 ms debounce.
        if let Some(live) = crate::views::markdown_editor::live_markdown_snapshot(tab_id) {
            return Some(live);
        }
        if let Some(cached) = TAB_BUFFERS.with(|m| m.borrow().get(tab_id).cloned()) {
            return Some(cached);
        }
        self.tab_by_id(tab_id).and_then(|t| t.content)
    }

    pub fn update_tab_content(&self, tab_id: &str, value: String) {
        let Some((truncated, prev_dirty, saved_eq)) = self
            .tabs
            .get_untracked()
            .into_iter()
            .find(|t| t.id == tab_id)
            .map(|t| {
                (
                    t.truncated,
                    t.dirty,
                    t.saved_content.as_deref() == Some(value.as_str()),
                )
            })
        else {
            return;
        };
        if truncated {
            return;
        }
        TAB_BUFFERS.with(|m| {
            m.borrow_mut().insert(tab_id.to_owned(), value);
        });
        let next_dirty = !saved_eq;
        if prev_dirty != next_dirty {
            self.tabs.update(|list| {
                if let Some(t) = list.iter_mut().find(|t| t.id == tab_id) {
                    t.dirty = next_dirty;
                }
            });
        }
        if self.outline_expanded.get_untracked() {
            let my_gen = OUTLINE_GEN.with(|c| {
                let g = c.get().wrapping_add(1);
                c.set(g);
                g
            });
            let outline_rev = self.outline_rev;
            spawn(async move {
                timer(Duration::from_millis(240)).await;
                if OUTLINE_GEN.with(|c| c.get()) == my_gen {
                    outline_rev.set(outline_rev.get_untracked().wrapping_add(1));
                }
            });
        }
    }

    pub fn save_tab(&self) {
        let Some(tab) = self.active_tab.get_untracked() else {
            return;
        };
        let tid = tab.id;
        let st = *self;
        spawn(async move {
            let _ = st.save_tab_by_id_async(&tid).await;
        });
    }

    pub async fn save_tab_by_id_async(&self, tab_id: &str) -> bool {
        let Some(tab) = self.tab_by_id(tab_id) else {
            return false;
        };
        if tab.kind != TabKind::Editor || tab.is_image || tab.is_hex || tab.is_pdf {
            return false;
        }
        if tab.truncated {
            self.flash_status(self.t("msg.saveBlockedTruncated"));
            return false;
        }
        let (Some(path), Some(content)) = (tab.path.clone(), self.tab_content(tab_id)) else {
            return false;
        };
        let Some(proj) = self.project_by_id(&tab.project_id) else {
            return false;
        };
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let eol = tab.eol;
        let encoding = tab.encoding.clone();
        let bom = tab.bom;
        let tid = tab.id.clone();
        let title = tab.title.clone();
        let pid = tab.project_id.clone();
        let (p, c, enc) = (path.clone(), content.clone(), encoding.clone());
        let res = blocking(move || {
            if host_id == "local" {
                LocalBackend::new().write_file(&p, &c, eol.as_str(), &enc, bom)
            } else {
                remote::call_remote_once(&ssh_target, |b| {
                    b.write_file(&p, &c, eol.as_str(), &enc, bom)
                })
            }
        })
        .await;
        match res {
            Ok(Ok(_)) => {
                self.tabs.update(|list| {
                    if let Some(t) = list.iter_mut().find(|t| t.id == tid) {
                        t.content = Some(content.clone());
                        t.saved_content = Some(content);
                        t.dirty = false;
                    }
                });
                TAB_BUFFERS.with(|m| {
                    m.borrow_mut().remove(&tid);
                });
                self.refresh_git_status(&pid);
                self.flash_status(self.tf(
                    "msg.savedFile",
                    &[("file", &title), ("encoding", &encoding), ("eol", eol.as_str())],
                ));
                true
            }
            Ok(Err(e)) => {
                self.notify(self.t("msg.saveFailed"), Some(e));
                false
            }
            Err(e) => {
                self.notify(self.t("msg.saveFailed"), Some(e.to_string()));
                false
            }
        }
    }

    pub fn open_diff(&self, rel_path: &str, project_id: Option<String>) {
        let pid = project_id.unwrap_or_else(|| self.active_project_id.get_untracked());
        let Some(proj) = self.project_by_id(&pid) else {
            return;
        };
        let rel = rel_path.to_owned();
        let cwd = proj.cwd.clone();
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let st = *self;
        spawn(async move {
            let (c, r) = (cwd.clone(), rel.clone());
            if crate::state::image::is_raster_image_path(&rel) {
                let res = blocking(move || -> Result<yard_core::GitBinaryDiff, String> {
                    if host_id == "local" {
                        LocalBackend::new().git_diff_binary_file(
                            &c,
                            &r,
                            yard_backend::files::MAX_IMAGE_BYTES,
                        )
                    } else {
                        remote::call_remote(&ssh_target, |b| {
                            b.git_diff_binary_file(&c, &r, yard_backend::files::MAX_IMAGE_BYTES)
                        })
                    }
                })
                .await;
                match res {
                    Ok(Ok(diff)) => {
                        let mime = crate::state::image::mime_for_image_path(&rel)
                            .unwrap_or("application/octet-stream");
                        let old_uri = diff
                            .old_base64
                            .as_deref()
                            .map(|b64| crate::state::image::build_data_uri(mime, b64));
                        let new_uri = diff
                            .new_base64
                            .as_deref()
                            .map(|b64| crate::state::image::build_data_uri(mime, b64));
                        let norm_rel = paths::normalize_slashes(&rel);
                        if let Some(existing) = st.tabs.get_untracked().into_iter().find(|t| {
                            t.kind == TabKind::Diff
                                && t.project_id == pid
                                && t.path.as_deref().map(paths::normalize_slashes).as_deref()
                                    == Some(norm_rel.as_str())
                        }) {
                            let eid = existing.id.clone();
                            st.tabs.update(|list| {
                                if let Some(t) = list.iter_mut().find(|t| t.id == eid) {
                                    t.diff_old = None;
                                    t.diff_new = None;
                                    t.diff_old_image_uri = old_uri;
                                    t.diff_new_image_uri = new_uri;
                                    t.diff_old_size = diff.old_size;
                                    t.diff_new_size = diff.new_size;
                                    t.diff_has_head = diff.has_head;
                                    t.diff_exists_working = diff.exists_working;
                                    t.diff_binary = true;
                                    t.diff_truncated = diff.truncated;
                                    t.reload_seq += 1;
                                }
                            });
                            st.focus_or_attach_tab(&eid);
                            return;
                        }
                        let seq = st.next_seq();
                        let name = base_name(&rel);
                        let tab = TabItem {
                            id: format!("t-{seq}"),
                            project_id: pid.clone(),
                            kind: TabKind::Diff,
                            title: format!("{name} (Diff)"),
                            path: Some(rel.clone()),
                            agent_id: None,
                            shell: None,
                            ext_id: None,
                            ext_panel_id: None,
                            size: "diff".to_owned(),
                            live_session_id: None,
                            hc_address: None,
                            hc_on_host: None,
                            pinned: false,
                            named: false,
                            md_mode: crate::state::markdown::MarkdownMode::Source,
                            image_mode: crate::state::image::ImageMode::Preview,
                            view_mode: crate::state::file_types::FileViewMode::Preview,
                            chunk_mode: crate::state::file_types::ChunkViewMode::Hex,
                            is_image: true,
                            is_hex: false,
                            is_pdf: false,
                            image_uri: None,
                            binary_b64: None,
                            image_size: diff.new_size,
                            image_dims: None,
                            language_override: None,
                            content: None,
                            saved_content: None,
                            encoding: "BINARY".to_owned(),
                            eol: Eol::Lf,
                            bom: false,
                            truncated: false,
                            dirty: false,
                            language: Some(crate::state::image::image_format_label(&rel).to_owned()),
                            reload_seq: 0,
                            diff_old: None,
                            diff_new: None,
                            diff_old_eol: None,
                            diff_new_eol: None,
                            diff_has_head: diff.has_head,
                            diff_exists_working: diff.exists_working,
                            diff_binary: true,
                            diff_truncated: diff.truncated,
                            diff_old_image_uri: old_uri,
                            diff_new_image_uri: new_uri,
                            diff_old_size: diff.old_size,
                            diff_new_size: diff.new_size,
                        };
                        let tid = tab.id.clone();
                        let gid = st.active_group_id.get_untracked();
                        st.tabs.update(|list| list.push(tab));
                        st.groups.update(|gs| {
                            if let Some(g) = gs.iter_mut().find(|g| g.id == gid) {
                                g.tab_ids.push(tid.clone());
                                g.active_tab_id = tid;
                            }
                        });
                        st.active_project_id.set(pid);
                    }
                    Ok(Err(e)) => st.notify(st.t("msg.diffFailed"), Some(e)),
                    Err(e) => st.notify(st.t("msg.diffFailed"), Some(e.to_string())),
                }
                return;
            }
            let res = blocking(move || -> Result<GitFileDiff, String> {
                if host_id == "local" {
                    LocalBackend::new().git_diff_file(&c, &r)
                } else {
                    remote::call_remote(&ssh_target, |b| b.git_diff_file(&c, &r))
                }
            })
            .await;
            match res {
                Ok(Ok(diff)) => {
                    let is_svg = crate::state::image::is_svg_path(&rel);
                    let svg_old_uri = if is_svg && diff.has_head && !diff.binary {
                        Some(crate::state::image::svg_data_uri(&diff.old_value))
                    } else {
                        None
                    };
                    let svg_new_uri = if is_svg && diff.exists_working && !diff.binary {
                        Some(crate::state::image::svg_data_uri(&diff.new_value))
                    } else {
                        None
                    };
                    let svg_old_sz = if is_svg && diff.has_head {
                        diff.old_value.len() as u64
                    } else {
                        0
                    };
                    let svg_new_sz = if is_svg && diff.exists_working {
                        diff.new_value.len() as u64
                    } else {
                        0
                    };
                    let norm_rel = paths::normalize_slashes(&rel);
                    if let Some(existing) = st.tabs.get_untracked().into_iter().find(|t| {
                        t.kind == TabKind::Diff
                            && t.project_id == pid
                            && t.path.as_deref().map(paths::normalize_slashes).as_deref()
                                == Some(norm_rel.as_str())
                    }) {
                        let eid = existing.id.clone();
                        st.tabs.update(|list| {
                            if let Some(t) = list.iter_mut().find(|t| t.id == eid) {
                                t.diff_old = Some(diff.old_value);
                                t.diff_new = Some(diff.new_value);
                                t.diff_old_eol = Some(diff.old_eol);
                                t.diff_new_eol = Some(diff.new_eol);
                                t.diff_has_head = diff.has_head;
                                t.diff_exists_working = diff.exists_working;
                                t.diff_binary = diff.binary;
                                t.diff_truncated = diff.truncated;
                                t.diff_old_image_uri = svg_old_uri;
                                t.diff_new_image_uri = svg_new_uri;
                                t.diff_old_size = svg_old_sz;
                                t.diff_new_size = svg_new_sz;
                                t.reload_seq += 1;
                            }
                        });
                        st.focus_or_attach_tab(&eid);
                        return;
                    }
                    let seq = st.next_seq();
                    let name = base_name(&rel);
                    let tab = TabItem {
                        id: format!("t-{seq}"),
                        project_id: pid.clone(),
                        kind: TabKind::Diff,
                        title: format!("{name} (Diff)"),
                        path: Some(rel),
                        agent_id: None,
                        shell: None,
                        ext_id: None,
                        ext_panel_id: None,
                        size: "diff".to_owned(),
                        live_session_id: None,
                        hc_address: None,
                        hc_on_host: None,
                        pinned: false,
                        named: false,
                        md_mode: crate::state::markdown::MarkdownMode::Source,
                        image_mode: crate::state::image::ImageMode::Preview,
                        view_mode: crate::state::file_types::FileViewMode::Preview,
                        chunk_mode: crate::state::file_types::ChunkViewMode::Hex,
                        is_image: false,
                        is_hex: false,
                        is_pdf: false,
                        image_uri: None,
                        binary_b64: None,
                        image_size: svg_new_sz,
                        image_dims: None,
                        language_override: None,
                        content: None,
                        saved_content: None,
                        encoding: "UTF-8".to_owned(),
                        eol: Eol::Lf,
                        bom: false,
                        truncated: false,
                        dirty: false,
                        language: Some(name),
                        reload_seq: 0,
                        diff_old: Some(diff.old_value),
                        diff_new: Some(diff.new_value),
                        diff_old_eol: Some(diff.old_eol),
                        diff_new_eol: Some(diff.new_eol),
                        diff_has_head: diff.has_head,
                        diff_exists_working: diff.exists_working,
                        diff_binary: diff.binary,
                        diff_truncated: diff.truncated,
                        diff_old_image_uri: svg_old_uri,
                        diff_new_image_uri: svg_new_uri,
                        diff_old_size: svg_old_sz,
                        diff_new_size: svg_new_sz,
                    };
                    let tid = tab.id.clone();
                    let gid = st.active_group_id.get_untracked();
                    st.tabs.update(|list| list.push(tab));
                    st.groups.update(|gs| {
                        if let Some(g) = gs.iter_mut().find(|g| g.id == gid) {
                            g.tab_ids.push(tid.clone());
                            g.active_tab_id = tid;
                        }
                    });
                    st.active_project_id.set(pid);
                }
                Ok(Err(e)) => st.notify(st.t("msg.diffFailed"), Some(e)),
                Err(e) => st.notify(st.t("msg.diffFailed"), Some(e.to_string())),
            }
        });
    }

    pub fn run_workspace_search(&self, immediate: bool) {
        let seq = self.ws_search_seq.get_untracked() + 1;
        self.ws_search_seq.set(seq);
        let q = self.ws_search_query.get_untracked();
        if q.trim().is_empty() {
            self.ws_search_running.set(false);
            self.ws_search_error.set(None);
            self.ws_search_result.set(None);
            return;
        }
        let Some(proj) = self.active_project.get_untracked() else {
            return;
        };
        let case_s = self.ws_search_case.get_untracked();
        let use_re = self.ws_search_regex.get_untracked();
        let glob = {
            let g = self.ws_search_glob.get_untracked().trim().to_owned();
            if g.is_empty() { None } else { Some(g) }
        };
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let root = proj.cwd.clone();
        let st = *self;
        spawn(async move {
            if !immediate {
                timer(Duration::from_millis(180)).await;
                if st.ws_search_seq.get_untracked() != seq {
                    return;
                }
            }
            st.ws_search_running.set(true);
            st.ws_search_error.set(None);
            let res = blocking(move || {
                if host_id == "local" {
                    LocalBackend::new().search(&root, &q, case_s, use_re, glob.as_deref(), Some(500))
                } else {
                    remote::call_remote(&ssh_target, |b| {
                        b.search(&root, &q, case_s, use_re, glob.as_deref(), Some(500))
                    })
                }
            })
            .await;
            if st.ws_search_seq.get_untracked() != seq {
                return;
            }
            st.ws_search_running.set(false);
            match res {
                Ok(Ok(r)) => st.ws_search_result.set(Some(r)),
                Ok(Err(e)) => st.ws_search_error.set(Some(e)),
                Err(e) => st.ws_search_error.set(Some(e.to_string())),
            }
        });
    }

    pub fn push_nav(&self, entry: NavEntry) {
        self.nav_back_stack.update(|s| {
            if s.last() == Some(&entry) {
                return;
            }
            s.push(entry);
            if s.len() > MAX_NAV_HISTORY {
                s.remove(0);
            }
        });
        self.nav_forward_stack.set(Vec::new());
    }

    pub fn nav_back(&self) {
        let popped = {
            let mut p = None;
            self.nav_back_stack.update(|s| p = s.pop());
            p
        };
        let Some(target) = popped else {
            self.flash_status(self.t("msg.noBackHistory"));
            return;
        };
        if let Some(cur) = self.current_nav_entry() {
            self.nav_forward_stack.update(|s| s.push(cur));
        }
        self.open_file(&target.path, Some(target.line), Some(target.project_id), true);
    }

    pub fn nav_forward(&self) {
        let popped = {
            let mut p = None;
            self.nav_forward_stack.update(|s| p = s.pop());
            p
        };
        let Some(target) = popped else {
            self.flash_status(self.t("msg.noForwardHistory"));
            return;
        };
        if let Some(cur) = self.current_nav_entry() {
            self.nav_back_stack.update(|s| s.push(cur));
        }
        self.open_file(&target.path, Some(target.line), Some(target.project_id), true);
    }

    fn current_nav_entry(&self) -> Option<NavEntry> {
        let t = self.active_tab.get_untracked()?;
        if t.kind != TabKind::Editor {
            return None;
        }
        let path = t.path?;
        let c = self.editor_cursor.get_untracked();
        Some(NavEntry {
            project_id: t.project_id,
            path,
            line: c.line,
            col: c.col,
        })
    }

    pub fn jump_to_outline_symbol(&self, sym: &OutlineSymbol) {
        let Some(tab) = self.active_tab.get_untracked() else {
            return;
        };
        if let Some(cur) = self.current_nav_entry() {
            self.push_nav(cur);
        }
        self.reveal_line(&tab.id, sym.line);
        self.overlay.set(OverlayKind::None);
        self.flash_status(self.tf(
            "msg.jumpToSym",
            &[("name", &sym.name), ("line", &sym.line.to_string())],
        ));
    }

    pub fn jump_to_candidate(&self, cand: &JumpCandidate, project_id: &str) {
        if let Some(cur) = self.current_nav_entry() {
            self.push_nav(cur);
        }
        self.overlay.set(OverlayKind::None);
        self.open_file(&cand.path, Some(cand.line), Some(project_id.to_owned()), true);
        self.flash_status(self.tf(
            "msg.jumpToSym",
            &[("name", &base_name(&cand.path)), ("line", &cand.line.to_string())],
        ));
    }

    pub fn jump_to_symbol_at_cursor(&self, mode: JumpRole) {
        let Some(tab) = self.active_tab.get_untracked() else {
            self.flash_status(self.t("msg.noWordAtCursor"));
            return;
        };
        if tab.kind != TabKind::Editor {
            self.flash_status(self.t("msg.noWordAtCursor"));
            return;
        }
        let cur = self.editor_cursor.get_untracked();
        let src = self.tab_content(&tab.id).unwrap_or_default();
        let word = extract_word_at(&src, cur.line, cur.col);
        self.jump_to_symbol(word, mode, Some(tab.project_id));
    }

    pub fn jump_to_symbol(&self, sym: String, mode: JumpRole, project_id: Option<String>) {
        let sym = sym.trim().to_owned();
        if sym.is_empty() {
            self.flash_status(self.t("msg.noWordAtCursor"));
            return;
        }
        let pid = project_id.unwrap_or_else(|| self.active_project_id.get_untracked());
        let Some(proj) = self.project_by_id(&pid) else {
            return;
        };
        let active_tab = self.active_tab.get_untracked();
        let active_rel = active_tab
            .as_ref()
            .filter(|t| t.kind == TabKind::Editor && t.project_id == pid)
            .and_then(|t| t.path.as_deref())
            .map(|p| paths::relative_path_in_root(&proj.cwd, p));
        let local_hits = match (&active_tab, &active_rel) {
            (Some(t), Some(rel)) if t.kind == TabKind::Editor => {
                let src = self.tab_content(&t.id).unwrap_or_default();
                find_symbol_in_text(&src, &sym, rel)
            }
            _ => Vec::new(),
        };
        let seq = self.symbol_jump_seq.get_untracked() + 1;
        self.symbol_jump_seq.set(seq);
        let initial = merge_symbol_hits(local_hits.clone(), Vec::new(), &sym, active_rel.as_deref());
        self.overlay.set(OverlayKind::SymbolHits {
            symbol: sym.clone(),
            mode,
            hits: initial.clone(),
            loading: true,
            project_id: pid.clone(),
            error: None,
        });

        let pattern = build_symbol_search_regex(&sym);
        let root = proj.cwd.clone();
        let host_id = proj.host_id.clone();
        let ssh_target = self.ssh_target_for_host(&host_id);
        let st = *self;
        spawn(async move {
            let res = blocking(move || {
                if host_id == "local" {
                    LocalBackend::new().search(&root, &pattern, true, true, None, Some(200))
                } else {
                    remote::call_remote(&ssh_target, |b| {
                        b.search(&root, &pattern, true, true, None, Some(200))
                    })
                }
            })
            .await;
            if st.symbol_jump_seq.get_untracked() != seq {
                return;
            }
            match res {
                Ok(Ok(sr)) => {
                    let files: Vec<SearchHitFile> = sr
                        .files
                        .into_iter()
                        .map(|f| SearchHitFile {
                            path: f.path,
                            matches: f
                                .matches
                                .into_iter()
                                .map(|m| yard_backend::symbols::SearchHitMatch {
                                    line: m.line,
                                    col: m.col,
                                    before: m.before,
                                    hit: m.hit,
                                    after: m.after,
                                })
                                .collect(),
                        })
                        .collect();
                    let merged =
                        merge_symbol_hits(local_hits, files, &sym, active_rel.as_deref());
                    if merged.is_empty() {
                        st.overlay.set(OverlayKind::None);
                        st.flash_status(st.tf("msg.symbolNotFound", &[("sym", &sym)]));
                        return;
                    }
                    let defs: Vec<_> = merged.iter().filter(|h| h.role == JumpRole::Def).collect();
                    let impls: Vec<_> = merged.iter().filter(|h| h.role == JumpRole::Impl).collect();
                    if mode == JumpRole::Def && defs.len() == 1 {
                        st.jump_to_candidate(defs[0], &pid);
                        return;
                    }
                    if mode == JumpRole::Impl && impls.len() == 1 {
                        st.jump_to_candidate(impls[0], &pid);
                        return;
                    }
                    if merged.len() == 1 {
                        st.jump_to_candidate(&merged[0], &pid);
                        return;
                    }
                    st.overlay.set(OverlayKind::SymbolHits {
                        symbol: sym,
                        mode,
                        hits: merged,
                        loading: false,
                        project_id: pid,
                        error: None,
                    });
                }
                Ok(Err(e)) => st.overlay.set(OverlayKind::SymbolHits {
                    symbol: sym,
                    mode,
                    hits: initial,
                    loading: false,
                    project_id: pid,
                    error: Some(e),
                }),
                Err(e) => st.overlay.set(OverlayKind::SymbolHits {
                    symbol: sym,
                    mode,
                    hits: initial,
                    loading: false,
                    project_id: pid,
                    error: Some(e.to_string()),
                }),
            }
        });
    }

    pub fn trigger_find_next(&self) {
        let seq = self.find_nav.get_untracked().seq + 1;
        self.find_nav.set(FindNav { dir: "next", seq });
    }

    pub fn trigger_find_prev(&self) {
        let seq = self.find_nav.get_untracked().seq + 1;
        self.find_nav.set(FindNav { dir: "prev", seq });
    }
}

enum GitOp {
    Stage,
    Unstage,
    Discard,
}

thread_local! {
    static PORT_MGR: std::cell::RefCell<PortManager> =
        std::cell::RefCell::new(PortManager::new());
}

fn is_abs_path(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/')
        || p.starts_with('\\')
        || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

pub fn base_name(p: &str) -> String {
    let norm = paths::normalize_slashes(p);
    norm.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(p)
        .to_owned()
}

/// Directory name of a remote project's working directory, or `None` when the
/// path is empty or a placeholder (`""`, `"."`, `"~"`, a bare root).
pub fn remote_dir_name(cwd: &str) -> Option<String> {
    let c = cwd.trim();
    if c.is_empty() || c == "." || c == ".." || c == "~" {
        return None;
    }
    let name = base_name(c);
    if name.is_empty() || name == "." || name == ".." || name == "/" {
        None
    } else {
        Some(name)
    }
}

fn make_code(name_or_path: &str, idx: usize) -> String {
    let base = base_name(name_or_path);
    let parts: Vec<&str> = base
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() >= 2 {
        let c1 = parts[0].chars().next().unwrap_or('N');
        let c2 = parts[1].chars().next().unwrap_or('Y');
        format!("{}{}", c1.to_ascii_uppercase(), c2.to_ascii_uppercase())
    } else if let Some(p) = parts.first() {
        p.chars()
            .take(2)
            .collect::<String>()
            .to_ascii_uppercase()
    } else {
        format!("P{}", idx + 1)
    }
}

fn make_local_project(cwd: &str, idx: usize) -> Project {
    let accents = [
        ProjectAccent::Blue,
        ProjectAccent::Amber,
        ProjectAccent::Green,
        ProjectAccent::Violet,
    ];
    let norm = paths::normalize_slashes(cwd);
    let id = format!("local:{}", norm.trim_end_matches('/'));
    let name = base_name(cwd);
    Project {
        id,
        code: make_code(&name, idx),
        name,
        accent: accents[idx % accents.len()],
        host_id: "local".to_owned(),
        cwd: cwd.to_owned(),
        branch: String::new(),
        ahead: 0,
        files: read_local_nodes(cwd),
        git_changes: Vec::new(),
    }
}

fn read_local_nodes(dir: &str) -> Vec<FileNode> {
    LocalBackend::new()
        .list_dir(dir)
        .map(entries_to_nodes)
        .unwrap_or_default()
}

fn entries_to_nodes(entries: Vec<DirEntry>) -> Vec<FileNode> {
    entries
        .into_iter()
        .map(|e| FileNode {
            id: e.path.clone(),
            name: e.name.clone(),
            path: e.path,
            kind: if e.is_dir {
                FileKind::Dir
            } else {
                FileKind::File
            },
            git_badge: None,
            children: None,
            language: if e.is_dir { None } else { Some(e.name) },
        })
        .collect()
}

fn git_map_for(changes: &[GitChange]) -> HashMap<String, GitBadge> {
    let mut m = HashMap::new();
    for c in changes {
        let key = paths::normalize_slashes(&c.path);
        m.insert(key, c.status);
    }
    m
}

fn apply_git_badges(
    nodes: Vec<FileNode>,
    cwd: &str,
    git_map: &HashMap<String, GitBadge>,
) -> Vec<FileNode> {
    nodes
        .into_iter()
        .map(|mut n| {
            let rel = paths::relative_path_in_root(cwd, &n.path);
            if n.kind == FileKind::File {
                n.git_badge = git_map.get(&rel).copied();
            }
            if let Some(ch) = n.children {
                n.children = Some(apply_git_badges(ch, cwd, git_map));
            }
            n
        })
        .collect()
}

pub fn dir_key(path: &str) -> String {
    let norm = paths::normalize_slashes(path);
    let trimmed = norm.trim_end_matches('/');
    if trimmed.is_empty() {
        if norm.starts_with('/') {
            "/".to_owned()
        } else {
            String::new()
        }
    } else if trimmed.len() == 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
    {
        format!("{trimmed}/")
    } else {
        trimmed.to_owned()
    }
}

fn has_loaded_children(nodes: &[FileNode], target_path: &str) -> bool {
    let target = dir_key(target_path);
    for n in nodes {
        if n.kind != FileKind::Dir {
            continue;
        }
        if dir_key(&n.path) == target {
            return n.children.is_some();
        }
        if let Some(ch) = n.children.as_deref()
            && has_loaded_children(ch, target_path)
        {
            return true;
        }
    }
    false
}

fn merge_dir_children(prev: &[FileNode], next: Vec<FileNode>) -> Vec<FileNode> {
    let prev_map: HashMap<String, &Vec<FileNode>> = prev
        .iter()
        .filter(|n| n.kind == FileKind::Dir)
        .filter_map(|n| n.children.as_ref().map(|ch| (dir_key(&n.path), ch)))
        .collect();
    next.into_iter()
        .map(|mut n| {
            if n.kind == FileKind::Dir
                && let Some(old_ch) = prev_map.get(&dir_key(&n.path))
            {
                n.children = Some(match n.children.take() {
                    Some(new_ch) => merge_dir_children(old_ch, new_ch),
                    None => (*old_ch).clone(),
                });
            }
            n
        })
        .collect()
}

fn set_node_children(nodes: &mut [FileNode], target_path: &str, children: Vec<FileNode>) -> bool {
    let target_norm = dir_key(target_path);
    for n in nodes.iter_mut() {
        if n.kind != FileKind::Dir {
            continue;
        }
        if dir_key(&n.path) == target_norm {
            let merged = match n.children.as_deref() {
                Some(old_ch) => merge_dir_children(old_ch, children),
                None => children,
            };
            n.children = Some(merged);
            return true;
        }
        if let Some(ch) = n.children.as_mut()
            && set_node_children(ch, target_path, children.clone())
        {
            return true;
        }
    }
    false
}

pub fn format_elapsed_ms(elapsed_ms: u64) -> String {
    let secs = elapsed_ms / 1000;
    if secs < 60 {
        return "<1m".to_owned();
    }
    let mins = secs / 60;
    if mins < 60 {
        return format!("{mins}m");
    }
    let hrs = mins / 60;
    if hrs < 24 {
        format!("{hrs}h")
    } else {
        format!("{}d", hrs / 24)
    }
}

fn sort_group_pinned(tab_ids: &mut Vec<String>, all_tabs: &[TabItem]) {
    let is_pinned = |id: &str| all_tabs.iter().any(|t| t.id == id && t.pinned);
    let mut pinned = Vec::new();
    let mut normal = Vec::new();
    for id in tab_ids.drain(..) {
        if is_pinned(&id) {
            pinned.push(id);
        } else {
            normal.push(id);
        }
    }
    tab_ids.extend(pinned);
    tab_ids.extend(normal);
}

#[derive(Clone, Copy)]
enum CloseScope<'a> {
    Others(&'a str),
    RightOf(&'a str),
    Saved,
    All { keep_last: bool },
}

fn compute_close_targets(
    tab_ids: &[String],
    all_tabs: &[TabItem],
    scope: CloseScope<'_>,
) -> Vec<String> {
    let tab_of = |id: &str| all_tabs.iter().find(|t| t.id == id);
    let mut targets: Vec<String> = match scope {
        CloseScope::Others(keep) => tab_ids
            .iter()
            .filter(|id| id.as_str() != keep && !tab_of(id).is_some_and(|t| t.pinned))
            .cloned()
            .collect(),
        CloseScope::RightOf(pivot) => {
            let Some(idx) = tab_ids.iter().position(|id| id == pivot) else {
                return Vec::new();
            };
            tab_ids[idx + 1..]
                .iter()
                .filter(|id| !tab_of(id).is_some_and(|t| t.pinned))
                .cloned()
                .collect()
        }
        CloseScope::Saved => tab_ids
            .iter()
            .filter(|id| {
                tab_of(id).is_some_and(|t| !t.pinned && !t.dirty)
            })
            .cloned()
            .collect(),
        CloseScope::All { .. } => tab_ids
            .iter()
            .filter(|id| !tab_of(id).is_some_and(|t| t.pinned))
            .cloned()
            .collect(),
    };
    if let CloseScope::All { keep_last: true } = scope
        && targets.len() == tab_ids.len()
        && !targets.is_empty()
    {
        targets.pop();
    }
    targets
}

fn move_tab_in_groups(
    groups: &mut Vec<PaneGroup>,
    all_tabs: &[TabItem],
    from_group_id: &str,
    tab_id: &str,
    to_group_id: &str,
    target_index: usize,
) -> bool {
    let Some(src_idx) = groups.iter().position(|g| g.id == from_group_id) else {
        return false;
    };
    let Some(dst_idx) = groups.iter().position(|g| g.id == to_group_id) else {
        return false;
    };
    let Some(old_pos) = groups[src_idx].tab_ids.iter().position(|id| id == tab_id) else {
        return false;
    };
    let moving_pinned = all_tabs.iter().any(|t| t.id == tab_id && t.pinned);
    if src_idx == dst_idx {
        let mut ids = groups[src_idx].tab_ids.clone();
        ids.remove(old_pos);
        let pinned_len = ids
            .iter()
            .filter(|id| all_tabs.iter().any(|t| &t.id == *id && t.pinned))
            .count();
        let clamped = if moving_pinned {
            target_index.min(pinned_len)
        } else {
            target_index.max(pinned_len).min(ids.len())
        };
        ids.insert(clamped, tab_id.to_owned());
        if ids == groups[src_idx].tab_ids {
            return false;
        }
        groups[src_idx].tab_ids = ids;
        return true;
    }

    let moved = groups[src_idx].tab_ids.remove(old_pos);
    if groups[src_idx].active_tab_id == tab_id {
        groups[src_idx].active_tab_id = groups[src_idx].tab_ids.last().cloned().unwrap_or_default();
    }
    let dst = &mut groups[dst_idx];
    let pinned_len = dst
        .tab_ids
        .iter()
        .filter(|id| all_tabs.iter().any(|t| &t.id == *id && t.pinned))
        .count();
    let clamped = if moving_pinned {
        target_index.min(pinned_len)
    } else {
        target_index.max(pinned_len).min(dst.tab_ids.len())
    };
    dst.tab_ids.insert(clamped, moved.clone());
    dst.active_tab_id = moved;
    if groups.len() > 1 {
        groups.retain(|g| !g.tab_ids.is_empty());
    }
    true
}

pub(crate) fn find_extension_tab_id(
    tabs: &[TabItem],
    project_id: &str,
    ext_id: &str,
    panel_id: &str,
) -> Option<String> {
    tabs.iter()
        .find(|t| {
            t.kind == TabKind::Extension
                && t.project_id == project_id
                && t.ext_id.as_deref() == Some(ext_id)
                && t.ext_panel_id.as_deref() == Some(panel_id)
        })
        .map(|t| t.id.clone())
}

pub(crate) fn extension_tab_ids_to_close(
    tabs: &[TabItem],
    ext_id: &str,
    panel_id: Option<&str>,
) -> Vec<String> {
    tabs.iter()
        .filter(|t| {
            t.kind == TabKind::Extension
                && t.ext_id.as_deref() == Some(ext_id)
                && panel_id.is_none_or(|p| t.ext_panel_id.as_deref() == Some(p))
        })
        .map(|t| t.id.clone())
        .collect()
}

#[cfg(test)]
mod tab_tests {
    use super::*;

    fn mk_tab(id: &str, pinned: bool, dirty: bool) -> TabItem {
        let mut t = TabItem::new_terminal(
            id.to_owned(),
            "p1".to_owned(),
            id.to_owned(),
            "pwsh",
            format!("s-{id}"),
            None,
        );
        t.pinned = pinned;
        t.dirty = dirty;
        t
    }

    #[test]
    fn close_targets_respect_pinned_and_dirty() {
        let tabs = vec![
            mk_tab("p1", true, false),
            mk_tab("t1", false, false),
            mk_tab("t2", false, true),
            mk_tab("t3", false, false),
        ];
        let ids: Vec<String> = tabs.iter().map(|t| t.id.clone()).collect();
        assert_eq!(
            compute_close_targets(&ids, &tabs, CloseScope::Others("t2")),
            vec!["t1", "t3"]
        );
        assert_eq!(
            compute_close_targets(&ids, &tabs, CloseScope::RightOf("t1")),
            vec!["t2", "t3"]
        );
        assert_eq!(
            compute_close_targets(&ids, &tabs, CloseScope::Saved),
            vec!["t1", "t3"]
        );
        assert_eq!(
            compute_close_targets(&ids, &tabs, CloseScope::All { keep_last: true }),
            vec!["t1", "t2", "t3"]
        );
    }

    #[test]
    fn move_tab_clamps_pin_boundary_and_transfers_across_groups() {
        let tabs = vec![
            mk_tab("a", true, false),
            mk_tab("b", true, false),
            mk_tab("c", false, false),
            mk_tab("d", false, false),
        ];
        let mut groups = vec![
            PaneGroup {
                id: "g1".to_owned(),
                tab_ids: vec!["a".into(), "b".into(), "c".into(), "d".into()],
                active_tab_id: "c".into(),
            },
            PaneGroup {
                id: "g2".to_owned(),
                tab_ids: vec!["d".into()],
                active_tab_id: "d".into(),
            },
        ];
        groups[0].tab_ids.pop(); // g1: [a, b, c], g2: [d]

        // Trying to drag unpinned "c" before pinned "a" clamps to index 2.
        assert!(!move_tab_in_groups(&mut groups, &tabs, "g1", "c", "g1", 0));
        // Pinned "b" can move to index 0.
        assert!(move_tab_in_groups(&mut groups, &tabs, "g1", "b", "g1", 0));
        assert_eq!(groups[0].tab_ids, vec!["b", "a", "c"]);
        // Cross-pane move transfers "c" to g2.
        assert!(move_tab_in_groups(&mut groups, &tabs, "g1", "c", "g2", 1));
        assert_eq!(groups[0].tab_ids, vec!["b", "a"]);
        assert_eq!(groups[1].tab_ids, vec!["d", "c"]);
        assert_eq!(groups[1].active_tab_id, "c");
    }

    #[test]
    fn elapsed_formatting() {
        assert_eq!(format_elapsed_ms(12_000), "<1m");
        assert_eq!(format_elapsed_ms(125_000), "2m");
        assert_eq!(format_elapsed_ms(7_200_000), "2h");
        assert_eq!(format_elapsed_ms(172_800_000), "2d");
    }

    fn mk_dir(path: &str, children: Option<Vec<FileNode>>) -> FileNode {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
        FileNode {
            id: path.to_owned(),
            name,
            path: path.to_owned(),
            kind: FileKind::Dir,
            git_badge: None,
            children,
            language: None,
        }
    }

    fn mk_file(path: &str) -> FileNode {
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned();
        FileNode {
            id: path.to_owned(),
            name: name.clone(),
            path: path.to_owned(),
            kind: FileKind::File,
            git_badge: None,
            children: None,
            language: Some(name),
        }
    }

    #[test]
    fn extension_tabs_match_project_ext_and_panel() {
        let ext_tab = TabItem::new_extension(
            "t-1".to_owned(),
            "p-1".to_owned(),
            "Yard".to_owned(),
            "com.skyland.neoyard.yard".to_owned(),
            "board".to_owned(),
        );
        let other_ext = TabItem::new_extension(
            "t-2".to_owned(),
            "p-2".to_owned(),
            "Yard".to_owned(),
            "com.skyland.neoyard.yard".to_owned(),
            "board".to_owned(),
        );
        let other_panel = TabItem::new_extension(
            "t-3".to_owned(),
            "p-1".to_owned(),
            "Other".to_owned(),
            "com.skyland.neoyard.yard".to_owned(),
            "other".to_owned(),
        );
        let tabs = vec![ext_tab, other_ext, other_panel];
        assert_eq!(
            find_extension_tab_id(&tabs, "p-1", "com.skyland.neoyard.yard", "board").as_deref(),
            Some("t-1")
        );
        assert_eq!(
            find_extension_tab_id(&tabs, "p-1", "com.skyland.neoyard.yard", "missing"),
            None
        );
        assert_eq!(
            extension_tab_ids_to_close(&tabs, "com.skyland.neoyard.yard", Some("board")),
            vec!["t-1".to_owned(), "t-2".to_owned()]
        );
        assert_eq!(
            extension_tab_ids_to_close(&tabs, "com.skyland.neoyard.yard", None),
            vec!["t-1".to_owned(), "t-2".to_owned(), "t-3".to_owned()]
        );
        assert!(
            extension_tab_ids_to_close(&tabs, "other.ext", None).is_empty()
        );
    }

    #[test]
    fn dir_key_normalizes_slashes_trailing_sep_and_roots() {
        assert_eq!(dir_key(r"D:\repo\neo-yard\src\"), "D:/repo/neo-yard/src");
        assert_eq!(dir_key("D:/repo/neo-yard/src"), "D:/repo/neo-yard/src");
        assert_eq!(dir_key(r"C:\"), "C:/");
        assert_eq!(dir_key("/"), "/");
    }

    #[test]
    fn nested_four_level_children_survive_root_and_parent_refresh() {
        let mut root = vec![mk_dir(r"D:\repo\crates", None)];
        assert!(set_node_children(
            &mut root,
            "D:/repo/crates",
            vec![mk_dir(r"D:\repo\crates\vendor", None)]
        ));
        assert!(set_node_children(
            &mut root,
            r"D:\repo\crates\vendor",
            vec![mk_dir(r"D:\repo\crates\vendor\ghostty-vt", None)]
        ));
        assert!(set_node_children(
            &mut root,
            "D:/repo/crates/vendor/ghostty-vt/",
            vec![mk_dir(r"D:\repo\crates\vendor\ghostty-vt\src", None)]
        ));
        assert!(set_node_children(
            &mut root,
            r"D:\repo\crates\vendor\ghostty-vt\src",
            vec![mk_file(r"D:\repo\crates\vendor\ghostty-vt\src\lib.rs")]
        ));
        assert!(has_loaded_children(&root, "D:/repo/crates/vendor/ghostty-vt/src"));

        // Root refresh must preserve every nested expanded subtree.
        let fresh_root = vec![mk_dir(r"D:\repo\crates", None), mk_file(r"D:\repo\Cargo.toml")];
        let merged_root = merge_dir_children(&root, fresh_root);
        assert!(has_loaded_children(&merged_root, r"D:\repo\crates\vendor\ghostty-vt\src"));

        // Parent refresh must also keep grandchildren intact.
        let mut tree = merged_root;
        assert!(set_node_children(
            &mut tree,
            "D:/repo/crates",
            vec![mk_dir(r"D:\repo\crates\vendor", None)]
        ));
        assert!(has_loaded_children(&tree, "D:/repo/crates/vendor/ghostty-vt/src"));
        let leaf = tree[0]
            .children
            .as_ref()
            .unwrap()[0]
            .children
            .as_ref()
            .unwrap()[0]
            .children
            .as_ref()
            .unwrap()[0]
            .children
            .as_ref()
            .unwrap();
        assert_eq!(leaf[0].name, "lib.rs");
    }
}

#[cfg(test)]
mod remote_dir_name_tests {
    use super::remote_dir_name;

    #[test]
    fn extracts_directory_name_and_skips_placeholders() {
        assert_eq!(
            remote_dir_name("/home/dev/neo-yard").as_deref(),
            Some("neo-yard")
        );
        assert_eq!(
            remote_dir_name("/home/dev/neo-yard/").as_deref(),
            Some("neo-yard")
        );
        assert_eq!(remote_dir_name(r"C:\work\app").as_deref(), Some("app"));
        assert_eq!(remote_dir_name("."), None);
        assert_eq!(remote_dir_name("  "), None);
        assert_eq!(remote_dir_name("/"), None);
    }
}
