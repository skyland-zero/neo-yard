//! Native bridge exposed to verified `.nshpkg` extensions as the `neo-yard`
//! module (`YardHost`).
//!
//! The bridge is deliberately narrow: project context, restricted `.yard/`
//! file IO routed through `yard-backend` (local or SSH), Agent launch/status
//! helpers, theme tokens, notifications, clipboard, and command/panel
//! registration that feeds the Rust `+` menu, command palette and Settings.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use nsh_core::prelude::*;
use serde_json::{Map, Value as JsonValue};
use yard_backend::{HostBackend, LocalBackend};

use crate::native::remote;
use crate::native::store::hc_hub;
use crate::state::store::AppState;
use crate::state::types::{AgentItem, AgentStatus, Project};
use crate::ui::tokens::tok_hex;

struct BridgeState {
    app: AppState,
}

thread_local! {
    static STATE: RefCell<Option<BridgeState>> = const { RefCell::new(None) };
    static COMMAND_CALLBACKS: RefCell<HashMap<String, Callback<()>>> =
        RefCell::new(HashMap::new());
    static ACTION_HANDLER: RefCell<Option<Callback<String>>> = const { RefCell::new(None) };
}

fn project_sig() -> Signal<Option<ProjectInfo>> {
    global::<Option<ProjectInfo>>()
}

fn slot_sig() -> Signal<Option<ExtSlotInfo>> {
    global::<Option<ExtSlotInfo>>()
}

fn theme_sig() -> Signal<ThemeInfo> {
    global::<ThemeInfo>()
}

fn statuses_sig() -> Signal<Vec<AgentStatusEntry>> {
    global::<Vec<AgentStatusEntry>>()
}

fn extensions_sig() -> Signal<Vec<ExtensionInfo>> {
    global::<Vec<ExtensionInfo>>()
}

fn panels_sig() -> Signal<Vec<ExtensionPanelInfo>> {
    global::<Vec<ExtensionPanelInfo>>()
}

fn commands_sig() -> Signal<Vec<ExtensionCommandInfo>> {
    global::<Vec<ExtensionCommandInfo>>()
}

/// Writes a global signal outside any component body/effect so debug builds do
/// not report a write from inside a reactive run.
fn write_global<T: Clone + PartialEq + 'static>(sig: Signal<T>, value: T) {
    if sig.get_untracked() != value {
        nsh_core::element::Owner::detached().run(|| sig.set(value));
    }
}

fn with_state<R>(f: impl FnOnce(&BridgeState) -> R) -> Option<R> {
    STATE.with(|slot| slot.borrow().as_ref().map(f))
}

fn current_app() -> Option<AppState> {
    STATE.with(|slot| slot.borrow().as_ref().map(|st| st.app))
}

/// Project context handed to extensions (`YardHost.activeProject()`).
#[derive(Debug, Clone, PartialEq, Eq, Default, JsObject)]
pub struct ProjectInfo {
    /// Project id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Short project badge code (e.g. `NY`).
    pub code: String,
    /// Project working directory.
    pub cwd: String,
    /// Host id (`local` or an `hc` machine name).
    pub host_id: String,
    /// Whether the project lives on an SSH host.
    pub is_remote: bool,
}

/// Geometry and identity of the active extension pane slot.
#[derive(Debug, Clone, PartialEq, Default, JsObject)]
pub struct ExtSlotInfo {
    /// Tab owning the extension pane.
    pub tab_id: String,
    /// Extension id.
    pub ext_id: String,
    /// Registered panel id.
    pub panel_id: String,
    /// Project id of the tab.
    pub project_id: String,
    /// Left edge in window points.
    pub x: f32,
    /// Top edge in window points.
    pub y: f32,
    /// Pane width in points.
    pub width: f32,
    /// Pane height in points.
    pub height: f32,
    /// True while a Rust overlay/menu/drag covers the pane.
    pub occluded: bool,
}

/// Live theme snapshot and color tokens for extensions.
#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct ThemeInfo {
    /// Whether dark mode is active.
    pub dark: bool,
    /// Whether Liquid Glass material is enabled.
    pub glass_on: bool,
    /// Motion mode: `fluid`, `snappy` or `off`.
    pub motion_mode: String,
    /// Hex color tokens keyed by theme token name.
    pub tokens: JsonValue,
}

impl Default for ThemeInfo {
    fn default() -> Self {
        Self {
            dark: true,
            glass_on: true,
            motion_mode: "fluid".to_owned(),
            tokens: JsonValue::Object(Map::new()),
        }
    }
}

/// One Agent terminal status entry (`YardHost.agentStatuses()`).
#[derive(Debug, Clone, PartialEq, Eq, Default, JsObject)]
pub struct AgentStatusEntry {
    /// `hc` terminal address.
    pub address: String,
    /// `blocked`, `working`, `done`, `idle` or `error`.
    pub state: String,
    /// Latest status message / task summary.
    pub msg: String,
}

/// One installed Agent CLI (`YardHost.listInstalledAgents()`).
#[derive(Debug, Clone, PartialEq, Eq, Default, JsObject)]
pub struct AgentCliInfo {
    /// Stable program key (`claude`, `codex`, `opencode`, ...).
    pub key: String,
    /// Display name.
    pub name: String,
    /// Icon glyph / key.
    pub icon: String,
    /// Tile color.
    pub tile: String,
    /// Glyph color.
    pub color: String,
    /// Launch argv.
    pub run: Vec<String>,
    /// Whether the CLI is installed on the project host.
    pub installed: bool,
}

/// Result of `YardHost.launchAgent()`.
#[derive(Debug, Clone, PartialEq, Eq, Default, JsObject)]
pub struct AgentLaunchInfo {
    /// Terminal tab id.
    pub tab_id: String,
    /// Bound `hc` terminal address, when it became ready in time.
    pub terminal_address: Option<String>,
}

/// An installed extension shown in Settings (`YardHost.syncExtensions()`).
#[derive(Debug, Clone, PartialEq, Eq, Default, JsObject)]
pub struct ExtensionInfo {
    /// Extension id.
    pub id: String,
    /// Version string.
    pub version: String,
    /// Build number.
    pub build: u32,
    /// Host API version it targets.
    pub api: String,
    /// `running`, `trial`, `incompatible`, `failed` or `disabled`.
    pub state: String,
}

/// A panel registered by an extension.
#[derive(Debug, Clone, PartialEq, Eq, Default, JsObject)]
pub struct ExtensionPanelInfo {
    /// Owning extension id.
    pub ext_id: String,
    /// Panel id.
    pub panel_id: String,
    /// Panel title shown in the `+` menu and tab.
    pub title: String,
}

/// A command registered by an extension for the command palette.
#[derive(Debug, Clone, PartialEq, Eq, Default, JsObject)]
pub struct ExtensionCommandInfo {
    /// Command id.
    pub id: String,
    /// Palette label.
    pub title: String,
}

const THEME_TOKENS: &[&str] = &[
    "background",
    "foreground",
    "card",
    "popover",
    "primary",
    "primary-foreground",
    "secondary",
    "muted",
    "muted-foreground",
    "accent",
    "destructive",
    "border",
    "input",
    "chrome",
    "sidebar",
    "pane",
    "pane-inactive",
    "panel",
    "panel-border",
    "fg-secondary",
    "fg-muted",
    "fg-dim",
    "status-working",
    "status-blocked",
    "status-done",
    "status-idle",
    "status-error",
    "git-add",
    "git-mod",
    "git-del",
    "scrim",
    "selection-row",
    "selection",
];

fn project_info(p: &Project) -> ProjectInfo {
    ProjectInfo {
        id: p.id.clone(),
        name: p.name.clone(),
        code: p.code.clone(),
        cwd: p.cwd.clone(),
        host_id: p.host_id.clone(),
        is_remote: p.host_id != "local",
    }
}

fn build_theme_info(
    app: crate::state::types::AppearanceMode,
    glass_on: bool,
    motion: crate::state::types::MotionMode,
) -> ThemeInfo {
    let mut map = Map::new();
    for name in THEME_TOKENS {
        map.insert(
            (*name).to_owned(),
            JsonValue::String(tok_hex(app, name)),
        );
    }
    ThemeInfo {
        dark: app == crate::state::types::AppearanceMode::Dark,
        glass_on,
        motion_mode: match motion {
            crate::state::types::MotionMode::Fluid => "fluid",
            crate::state::types::MotionMode::Snappy => "snappy",
            crate::state::types::MotionMode::Off => "off",
        }
        .to_owned(),
        tokens: JsonValue::Object(map),
    }
}

fn build_agent_statuses(
    agents: &[AgentItem],
    snap: &crate::native::store::HcSnapshot,
) -> Vec<AgentStatusEntry> {
    let mut errors: HashSet<String> = HashSet::new();
    for term in &snap.terminals {
        let Some(addr) = term.get("address").and_then(|v| v.as_str()) else {
            continue;
        };
        if yard_hc::status_word(&term["status"]) == Some("error") {
            errors.insert(addr.to_owned());
        }
    }
    let mut out = Vec::new();
    for a in agents {
        let Some(addr) = a.hc_address.as_ref() else {
            continue;
        };
        let state = if errors.contains(addr) {
            "error"
        } else {
            match a.status {
                AgentStatus::Working => "working",
                AgentStatus::Blocked => "blocked",
                AgentStatus::Done => "done",
                AgentStatus::Idle => "idle",
            }
        };
        out.push(AgentStatusEntry {
            address: addr.clone(),
            state: state.to_owned(),
            msg: a.task.clone(),
        });
    }
    out
}

/// Installs the Rust app state into the extension bridge and keeps the
/// reactive globals synchronized. Call once from the Rust `App` component.
pub fn install_state(state: AppState) {
    STATE.with(|slot| {
        *slot.borrow_mut() = Some(BridgeState { app: state });
    });

    let init_project = state
        .active_project
        .get_untracked()
        .as_ref()
        .map(project_info);
    let init_theme = build_theme_info(
        state.appearance.get_untracked(),
        state.glass_on.get_untracked(),
        state.motion_mode.get_untracked(),
    );
    let init_statuses =
        build_agent_statuses(&state.agents.get_untracked(), &hc_hub().state.get_untracked());
    spawn(async move {
        write_global(project_sig(), init_project);
        write_global(theme_sig(), init_theme);
        write_global(statuses_sig(), init_statuses);
    });

    effect(move || {
        let info = state.active_project.get().as_ref().map(project_info);
        spawn(async move {
            write_global(project_sig(), info);
        });
    });
    effect(move || {
        let app = state.appearance.get();
        let glass = state.glass_on.get();
        let motion = state.motion_mode.get();
        let info = build_theme_info(app, glass, motion);
        spawn(async move {
            write_global(theme_sig(), info);
        });
    });
    effect(move || {
        let list = build_agent_statuses(&state.agents.get(), &hc_hub().state.get());
        spawn(async move {
            write_global(statuses_sig(), list);
        });
    });
}

/// Updates the active extension slot geometry (called from the Rust pane body).
pub fn set_slot(info: Option<ExtSlotInfo>) {
    if let Some(sig) = nsh_core::element::try_global::<Option<ExtSlotInfo>>() {
        write_global(sig, info);
    }
}

/// Clears the active slot if it belongs to one of the closed tab ids.
pub fn clear_slot_if_removed(removed_tab_ids: &[String]) {
    let Some(sig) = nsh_core::element::try_global::<Option<ExtSlotInfo>>() else {
        return;
    };
    let should_clear = sig
        .get_untracked()
        .is_some_and(|slot| removed_tab_ids.iter().any(|id| id == &slot.tab_id));
    if should_clear {
        write_global(sig, None);
    }
}

/// Clears the active slot when it belongs to `tab_id` (pane unmount cleanup).
pub fn clear_slot_for_tab(tab_id: &str) {
    let Some(sig) = nsh_core::element::try_global::<Option<ExtSlotInfo>>() else {
        return;
    };
    let should_clear = sig
        .get_untracked()
        .is_some_and(|slot| slot.tab_id == tab_id);
    if should_clear {
        write_global(sig, None);
    }
}

/// Installed extension list (read by Settings).
pub fn extensions() -> Signal<Vec<ExtensionInfo>> {
    extensions_sig()
}

/// Registered extension panels (read by the `+` menu).
pub fn panels() -> Signal<Vec<ExtensionPanelInfo>> {
    panels_sig()
}

/// Registered extension commands (read by the command palette).
pub fn commands() -> Signal<Vec<ExtensionCommandInfo>> {
    commands_sig()
}

/// Runs a registered extension command from the Rust command palette.
pub fn run_command(id: &str) {
    let cb = COMMAND_CALLBACKS.with(|slot| slot.borrow().get(id).cloned());
    if let Some(cb) = cb {
        cb.post(());
    }
}

/// Forwards a Settings extension action (`disable:<id>`, `enable:<id>`,
/// `uninstall:<id>`) to the JS host.
pub fn request_extension_action(action: &str) {
    let cb = ACTION_HANDLER.with(|slot| slot.borrow().clone());
    if let Some(cb) = cb {
        cb.post(action.to_owned());
    }
}

/// Validates a project-relative path restricted to the `.yard/` subtree.
///
/// Rejects empty paths, NUL, `:` (drive / ADS), absolute paths, `.`/`..`,
/// empty segments, `.git` segments (case-insensitive) and anything outside
/// `.yard/`. Backslashes are normalized to `/`.
pub fn validate_rel_path(rel: &str, allow_root: bool) -> Result<String, String> {
    if rel.is_empty() {
        return Err("path is empty".to_owned());
    }
    if rel.contains('\0') {
        return Err("path contains NUL".to_owned());
    }
    if rel.contains(':') {
        return Err("path must not contain ':'".to_owned());
    }
    let norm = rel.replace('\\', "/");
    if norm.starts_with('/') {
        return Err("absolute paths are not allowed".to_owned());
    }
    let segs: Vec<&str> = norm.split('/').collect();
    if segs.iter().any(|s| s.is_empty()) {
        return Err("path has an empty segment".to_owned());
    }
    for seg in &segs {
        if *seg == "." || *seg == ".." {
            return Err("path traversal is not allowed".to_owned());
        }
        if seg.eq_ignore_ascii_case(".git") {
            return Err("access to .git is not allowed".to_owned());
        }
    }
    if segs[0] != ".yard" {
        return Err("only .yard/ paths are allowed".to_owned());
    }
    if !allow_root && segs.len() == 1 {
        return Err("path must name a file inside .yard/".to_owned());
    }
    Ok(norm)
}

fn join_project_path(cwd: &str, rel: &str, local_windows: bool) -> String {
    let mut out = cwd.to_owned();
    for seg in rel.split('/') {
        out = yard_backend::paths::join_child_path(&out, seg, local_windows);
    }
    out
}

struct IoTarget {
    full: String,
    ssh_target: Option<String>,
}

fn resolve_io(project_id: &str, rel: &str, allow_root: bool) -> Result<IoTarget, String> {
    let norm = validate_rel_path(rel, allow_root)?;
    with_state(|st| {
        let proj = st
            .app
            .project_by_id(project_id)
            .ok_or_else(|| format!("unknown project: {project_id}"))?;
        let full = join_project_path(&proj.cwd, &norm, proj.host_id == "local" && cfg!(windows));
        let ssh_target = if proj.host_id == "local" {
            None
        } else {
            Some(st.app.ssh_target_for_host(&proj.host_id))
        };
        Ok(IoTarget { full, ssh_target })
    })
    .unwrap_or_else(|| Err("extension host is not ready".to_owned()))
}

fn is_not_found(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("no such file")
        || lower.contains("cannot find")
        || lower.contains("not found")
        || lower.contains("os error 2")
        || lower.contains("os error 3")
        || lower.contains("does not exist")
}

/// Validates a safe Git branch name (`feat/y-001`, etc.).
pub fn validate_branch_name(branch: &str) -> Result<String, String> {
    let b = branch.trim();
    if b.is_empty() {
        return Err("branch name is empty".to_owned());
    }
    if b.len() > 120 {
        return Err("branch name is too long".to_owned());
    }
    if b.starts_with('-') || b.starts_with('/') || b.ends_with('/') || b.ends_with('.') {
        return Err("invalid branch name boundary".to_owned());
    }
    if b.contains("..") || b.contains("//") || b.contains("@{") || b.ends_with(".lock") {
        return Err("invalid branch name sequence".to_owned());
    }
    if !b
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'/' | b'-'))
    {
        return Err("branch name contains invalid characters".to_owned());
    }
    Ok(b.to_owned())
}

fn posix_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn run_git_branch_local(cwd: &str, branch: &str) -> Result<(), String> {
    let mut exists_cmd = std::process::Command::new("git");
    exists_cmd.args([
        "-C",
        cwd,
        "show-ref",
        "--verify",
        "--quiet",
        &format!("refs/heads/{branch}"),
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        exists_cmd.creation_flags(0x0800_0000);
    }
    let exists = exists_cmd
        .status()
        .map_err(|e| format!("failed to run git: {e}"))?
        .success();

    let mut checkout = std::process::Command::new("git");
    checkout.args(["-C", cwd, "checkout"]);
    if !exists {
        checkout.arg("-b");
    }
    checkout.arg(branch);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        checkout.creation_flags(0x0800_0000);
    }
    let out = checkout
        .output()
        .map_err(|e| format!("failed to run git checkout: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(if detail.is_empty() {
            format!("git checkout failed ({})", out.status)
        } else {
            detail
        });
    }
    Ok(())
}

fn run_git_branch_remote(
    client: &yard_hc::HcClient,
    machine: &str,
    cwd: &str,
    branch: &str,
) -> Result<(), String> {
    let script = format!(
        "if git -C {cwd} show-ref --verify --quiet {ref_name}; then git -C {cwd} checkout {br}; else git -C {cwd} checkout -b {br}; fi",
        cwd = posix_quote(cwd),
        ref_name = posix_quote(&format!("refs/heads/{branch}")),
        br = posix_quote(branch),
    );
    let exec = client.call(
        "machine.exec",
        serde_json::json!({
            "on": machine,
            "argv": ["sh", "-c", script],
        }),
        Duration::from_secs(15),
    )?;
    if exec.get("code").and_then(|v| v.as_i64()) != Some(0) {
        let stderr = exec
            .get("stderr")
            .and_then(|v| v.as_str())
            .and_then(|s| yard_backend::decode_base64_standard(s).ok())
            .map(|b| String::from_utf8_lossy(&b).trim().to_owned())
            .unwrap_or_default();
        return Err(if stderr.is_empty() {
            "remote git checkout failed".to_owned()
        } else {
            stderr
        });
    }
    Ok(())
}

/// Native bridge for verified extensions (`neo-yard` module, `YardHost`).
#[module]
pub struct YardHost;

#[module]
impl YardHost {
    /// Active project context, reactive.
    pub fn active_project(_cx: &mut ModuleCx) -> Signal<Option<ProjectInfo>> {
        project_sig()
    }

    /// Active extension pane slot geometry and occlusion, reactive.
    pub fn active_ext_slot(_cx: &mut ModuleCx) -> Signal<Option<ExtSlotInfo>> {
        slot_sig()
    }

    /// Current theme, glass material, motion mode and color tokens, reactive.
    pub fn theme(_cx: &mut ModuleCx) -> Signal<ThemeInfo> {
        theme_sig()
    }

    /// Live Agent terminal statuses keyed by `hc` address, reactive.
    pub fn agent_statuses(_cx: &mut ModuleCx) -> Signal<Vec<AgentStatusEntry>> {
        statuses_sig()
    }

/// Lists direct child names of a `.yard/` directory on the project host.
    pub async fn list_dir(project_id: String, rel_path: String) -> Result<Vec<String>, String> {
        let target = resolve_io(&project_id, &rel_path, true)?;
        let res = blocking(move || -> Result<Vec<String>, String> {
            let entries = match &target.ssh_target {
                None => LocalBackend::new().list_dir(&target.full),
                Some(host) => {
                    let full = target.full.clone();
                    remote::call_remote(host, |b| b.list_dir(&full))
                }
            };
            match entries {
                Ok(list) => Ok(list.into_iter().map(|e| e.name).collect()),
                Err(err) if is_not_found(&err) => Ok(Vec::new()),
                Err(err) => Err(err),
            }
        })
        .await
        .map_err(|e| e.to_string())?;
        res
    }

    /// Reads a UTF-8 text file inside `.yard/` from the project host.
    pub async fn read_text(project_id: String, rel_path: String) -> Result<String, String> {
        let target = resolve_io(&project_id, &rel_path, false)?;
        let res = blocking(move || -> Result<String, String> {
            let meta = match &target.ssh_target {
                None => LocalBackend::new().read_file_meta(&target.full),
                Some(host) => {
                    let full = target.full.clone();
                    remote::call_remote(host, |b| b.read_file_meta(&full))
                }
            }?;
            Ok(meta.content)
        })
        .await
        .map_err(|e| e.to_string())?;
        res
    }

    /// Atomically writes a UTF-8 text file inside `.yard/` (creates parent
    /// directories) on the project host.
    pub async fn write_text(
        project_id: String,
        rel_path: String,
        content: String,
    ) -> Result<(), String> {
        let target = resolve_io(&project_id, &rel_path, false)?;
        let res = blocking(move || -> Result<(), String> {
            let _saved = match &target.ssh_target {
                None => LocalBackend::new().write_file(
                    &target.full,
                    &content,
                    "LF",
                    "UTF-8",
                    false,
                ),
                Some(host) => {
                    let full = target.full.clone();
                    let text = content.clone();
                    remote::call_remote_once(host, |b| {
                        b.write_file(&full, &text, "LF", "UTF-8", false)
                    })
                }
            }?;
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?;
        res
    }

    /// Deletes a file strictly inside `.yard/` on the project host.
    pub async fn delete_file(project_id: String, rel_path: String) -> Result<(), String> {
        let target = resolve_io(&project_id, &rel_path, false)?;
        let res = blocking(move || -> Result<(), String> {
            match &target.ssh_target {
                None => LocalBackend::new().delete_path(&target.full),
                Some(host) => {
                    let full = target.full.clone();
                    remote::call_remote_once(host, |b| b.delete_path(&full))
                }
            }
        })
        .await
        .map_err(|e| e.to_string())?;
        res
    }

    /// Creates or switches to a git branch on the project host.
    pub async fn ensure_git_branch(
        project_id: String,
        branch_name: String,
    ) -> Result<(), String> {
        let branch = validate_branch_name(&branch_name)?;
        let proj = with_state(|st| st.app.project_by_id(&project_id))
            .flatten()
            .ok_or_else(|| format!("unknown project: {project_id}"))?;
        let cwd = proj.cwd.clone();
        let host_id = proj.host_id.clone();
        let client = hc_hub().client();
        let res = blocking(move || -> Result<(), String> {
            if host_id == "local" {
                run_git_branch_local(&cwd, &branch)
            } else {
                let c = client.ok_or_else(|| "herdr-core is not connected".to_owned())?;
                run_git_branch_remote(&c, &host_id, &cwd, &branch)
            }
        })
        .await
        .map_err(|e| e.to_string())?;
        res?;
        if let Some(app) = current_app() {
            app.refresh_git_status(&project_id);
        }
        Ok(())
    }

    /// Returns the active terminal selection if non-empty, else system clipboard text.
    pub async fn capture_text() -> String {
        let from_term = current_app()
            .and_then(|app| {
                let gid = app.active_group_id.get_untracked();
                let tid = app
                    .groups
                    .get_untracked()
                    .into_iter()
                    .find(|g| g.id == gid)
                    .map(|g| g.active_tab_id)?;
                app.tab_by_id(&tid).and_then(|t| t.live_session_id)
            })
            .map(|sid| crate::native::terminal::session_selection_text(&sid))
            .unwrap_or_default();
        if !from_term.trim().is_empty() {
            return from_term;
        }
        clipboard_text().await
    }

    /// Opens a `.yard/` file in a Neo Yard Editor tab.
    pub fn open_file(
        project_id: String,
        rel_path: String,
        _cx: &mut ModuleCx,
    ) -> Result<(), String> {
        let norm = validate_rel_path(&rel_path, false)?;
        let app = current_app().ok_or_else(|| "extension host is not ready".to_owned())?;
        app.open_file(&norm, None, Some(project_id), true);
        Ok(())
    }

    /// Probes Agent CLIs installed on the project host.
    pub async fn list_installed_agents(project_id: String) -> Result<Vec<AgentCliInfo>, String> {
        let host_id = with_state(|st| st.app.project_by_id(&project_id).map(|p| p.host_id))
            .flatten()
            .ok_or_else(|| format!("unknown project: {project_id}"))?;
        let on_host = if host_id == "local" {
            None
        } else {
            Some(host_id)
        };
        let client = hc_hub().client();
        let res = blocking(move || {
            crate::native::agent_probe::probe_installed_agents(client, on_host.as_deref())
        })
        .await
        .map_err(|e| e.to_string())?;
        let list = res?;
        Ok(list
            .into_iter()
            .filter(|a| a.installed)
            .map(|a| AgentCliInfo {
                key: a.key,
                name: a.name,
                icon: a.icon,
                tile: a.tile,
                color: a.color,
                run: a.run,
                installed: a.installed,
            })
            .collect())
    }

    /// Launches an Agent CLI in a new terminal tab, waits briefly for its `hc`
    /// address to bind and sends `prompt` as the first input.
    pub async fn launch_agent(
        project_id: String,
        cli_key: String,
        title: String,
        prompt: String,
    ) -> Result<AgentLaunchInfo, String> {
        let agent = yard_core::programs::startable_agents()
            .into_iter()
            .find(|a| a.key == cli_key)
            .ok_or_else(|| format!("unknown agent CLI: {cli_key}"))?;
        let app = current_app().ok_or_else(|| "extension host is not ready".to_owned())?;
        let (tab_id, session_id) = app
            .launch_agent_tab(None, Some(&project_id), &title, agent.run.clone())
            .ok_or_else(|| format!("unknown project: {project_id}"))?;

        let mut bound = false;
        for _ in 0..80 {
            if let Some(term) = hc_hub().existing_session(&session_id) {
                let stats = term.stats.get_untracked();
                if stats.address.is_some() {
                    bound = true;
                    break;
                }
                if stats.state == "error" || stats.state == "closed" {
                    break;
                }
            }
            timer(Duration::from_millis(100)).await;
        }
        let terminal_address = hc_hub()
            .existing_session(&session_id)
            .and_then(|t| t.stats.get_untracked().address);
        if bound
            && let Some(term) = hc_hub().existing_session(&session_id)
        {
            timer(Duration::from_millis(550)).await;
            let text = prompt.trim_end_matches(['\r', '\n']);
            if !text.is_empty() {
                term.send_input(text.as_bytes());
                term.send_input(b"\r");
            }
        }
        Ok(AgentLaunchInfo {
            tab_id,
            terminal_address,
        })
    }

    /// Focuses the terminal tab bound to `address`, attaching when needed.
    pub fn focus_terminal(address: String, _cx: &mut ModuleCx) -> Result<(), String> {
        let app = current_app().ok_or_else(|| "extension host is not ready".to_owned())?;
        if app.focus_terminal_address(&address) {
            Ok(())
        } else {
            Err("terminal address is empty".to_owned())
        }
    }

    /// Shows a status-bar flash and toast notification.
    pub fn notify(message: String, _cx: &mut ModuleCx) {
        if let Some(app) = current_app() {
            app.flash_status(message.clone());
            app.notify("Yard", Some(message));
        }
    }

    /// Writes text to the system clipboard.
    pub async fn clipboard_write(text: String) {
        let _ = set_clipboard_text(text).await;
    }

    /// Registers a command in the command palette; `callback` runs when chosen.
    pub fn register_command(
        id: String,
        title: String,
        callback: Callback<()>,
        _cx: &mut ModuleCx,
    ) {
        COMMAND_CALLBACKS.with(|slot| {
            slot.borrow_mut().insert(id.clone(), callback);
        });
        let mut list = commands_sig().get_untracked();
        if let Some(existing) = list.iter_mut().find(|c| c.id == id) {
            existing.title = title;
        } else {
            list.push(ExtensionCommandInfo { id, title });
        }
        write_global(commands_sig(), list);
    }

    /// Removes a command from the command palette.
    pub fn unregister_command(id: String, _cx: &mut ModuleCx) {
        COMMAND_CALLBACKS.with(|slot| {
            slot.borrow_mut().remove(&id);
        });
        let list: Vec<_> = commands_sig()
            .get_untracked()
            .into_iter()
            .filter(|c| c.id != id)
            .collect();
        write_global(commands_sig(), list);
    }

    /// Registers an extension panel for the `+` menu and Settings.
    pub fn register_panel(
        ext_id: String,
        panel_id: String,
        title: String,
        _cx: &mut ModuleCx,
    ) {
        let mut list = panels_sig().get_untracked();
        if let Some(existing) = list
            .iter_mut()
            .find(|p| p.ext_id == ext_id && p.panel_id == panel_id)
        {
            existing.title = title;
        } else {
            list.push(ExtensionPanelInfo {
                ext_id,
                panel_id,
                title,
            });
        }
        write_global(panels_sig(), list);
    }

    /// Removes an extension panel and closes its open tabs.
    pub fn unregister_panel(ext_id: String, panel_id: String, _cx: &mut ModuleCx) {
        let list: Vec<_> = panels_sig()
            .get_untracked()
            .into_iter()
            .filter(|p| !(p.ext_id == ext_id && p.panel_id == panel_id))
            .collect();
        write_global(panels_sig(), list);
        if let Some(app) = current_app() {
            app.close_extension_tabs(&ext_id, Some(&panel_id));
        }
    }

    /// Opens a registered extension panel in a flat tab.
    pub fn open_panel(ext_id: String, panel_id: String, _cx: &mut ModuleCx) {
        let title = panels_sig()
            .get_untracked()
            .into_iter()
            .find(|p| p.ext_id == ext_id && p.panel_id == panel_id)
            .map(|p| p.title)
            .unwrap_or_else(|| panel_id.clone());
        if let Some(app) = current_app() {
            app.open_extension_panel(None, None, &ext_id, &panel_id, &title);
        }
    }

    /// Synchronizes the installed extension list; panels of extensions that
    /// are no longer active are removed and their tabs closed.
    pub fn sync_extensions(extensions: Vec<ExtensionInfo>, _cx: &mut ModuleCx) {
        let active: HashSet<&str> = extensions
            .iter()
            .filter(|e| e.state == "running" || e.state == "trial")
            .map(|e| e.id.as_str())
            .collect();
        let current = panels_sig().get_untracked();
        let (kept, removed): (Vec<_>, Vec<_>) = current
            .into_iter()
            .partition(|p| active.contains(p.ext_id.as_str()));
        if !removed.is_empty() {
            write_global(panels_sig(), kept);
            if let Some(app) = current_app() {
                for p in removed {
                    app.close_extension_tabs(&p.ext_id, Some(&p.panel_id));
                }
            }
        }
        write_global(extensions_sig(), extensions);
    }

    /// Sets the JS handler that receives Settings extension actions.
    pub fn set_extension_action_handler(handler: Callback<String>, _cx: &mut ModuleCx) {
        ACTION_HANDLER.with(|slot| {
            *slot.borrow_mut() = Some(handler);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::types::{TabItem, TabKind};

    #[test]
    fn rel_path_accepts_yard_subtree_and_normalizes_slashes() {
        assert_eq!(
            validate_rel_path(".yard/tasks/Y-001.md", false).unwrap(),
            ".yard/tasks/Y-001.md"
        );
        assert_eq!(
            validate_rel_path(r".yard\tasks\Y-001.md", false).unwrap(),
            ".yard/tasks/Y-001.md"
        );
        assert_eq!(validate_rel_path(".yard", true).unwrap(), ".yard");
        assert!(validate_rel_path(".yard", false).is_err());
    }

    #[test]
    fn rel_path_rejects_escape_absolute_and_git() {
        let bad = [
            "",
            ".",
            "..",
            ".yard/../secret",
            ".yard/tasks/../../secret",
            ".yard/./tasks",
            "/etc/passwd",
            r"C:\work\.yard\tasks\a.md",
            ".yard/a:b.md",
            ".yard//tasks",
            ".yard/",
            "src/main.rs",
            ".git/config",
            ".yard/.git/config",
            ".yard/tasks/.GIT/x",
            ".yard/tasks\0/a.md",
        ];
        for p in bad {
            assert!(
                validate_rel_path(p, true).is_err(),
                "expected rejection for {p:?}"
            );
        }
    }

    #[test]
    fn extension_tab_fields_and_kind() {
        let tab = TabItem::new_extension(
            "t-9".to_owned(),
            "p-1".to_owned(),
            "Yard".to_owned(),
            "com.skyland.neoyard.yard".to_owned(),
            "board".to_owned(),
        );
        assert_eq!(tab.kind, TabKind::Extension);
        assert_eq!(tab.title, "Yard");
        assert_eq!(tab.ext_id.as_deref(), Some("com.skyland.neoyard.yard"));
        assert_eq!(tab.ext_panel_id.as_deref(), Some("board"));
        assert_eq!(tab.size, "extension");
        assert!(tab.live_session_id.is_none());
    }

    #[test]
    fn validate_branch_name_accepts_and_rejects() {
        assert_eq!(validate_branch_name("feat/y-001").unwrap(), "feat/y-001");
        assert_eq!(validate_branch_name("fix_123.v2").unwrap(), "fix_123.v2");
        for bad in [
            "",
            "-flag",
            "/leading",
            "trailing/",
            "bad..name",
            "a//b",
            "ref@{0}",
            "x.lock",
            "has space",
            "a;rm -rf /",
            "a.",
        ] {
            assert!(
                validate_branch_name(bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
    }
}
