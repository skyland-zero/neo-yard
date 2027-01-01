//! Core UI state types for Neo Yard (mirrors the TSX data model 1:1).

use serde::{Deserialize, Serialize};
use yard_backend::symbols::{JumpCandidate, JumpRole};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppearanceMode {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InterfaceStyle {
    Glass,
    Classic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileIconStyle {
    #[default]
    Color,
    Mono,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    Auto,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MotionMode {
    Fluid,
    Snappy,
    Off,
}

/// Default shell used for new local terminal tabs and splits (Settings → Terminal).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DefaultShell {
    #[default]
    Auto,
    Pwsh,
    Powershell,
    Nu,
    Cmd,
    Bash,
    Zsh,
    Sh,
    Fish,
}

impl DefaultShell {
    /// Shells offered in settings on this platform.
    pub fn platform_options() -> &'static [DefaultShell] {
        #[cfg(windows)]
        {
            &[
                DefaultShell::Auto,
                DefaultShell::Pwsh,
                DefaultShell::Powershell,
                DefaultShell::Nu,
                DefaultShell::Cmd,
            ]
        }
        #[cfg(not(windows))]
        {
            &[
                DefaultShell::Auto,
                DefaultShell::Bash,
                DefaultShell::Zsh,
                DefaultShell::Sh,
                DefaultShell::Fish,
                DefaultShell::Nu,
            ]
        }
    }

    /// Executable passed to the terminal backend for new local tabs.
    pub fn command(self) -> &'static str {
        match self {
            DefaultShell::Auto => {
                if cfg!(windows) {
                    "pwsh.exe"
                } else {
                    "sh"
                }
            }
            DefaultShell::Pwsh => {
                if cfg!(windows) {
                    "pwsh.exe"
                } else {
                    "pwsh"
                }
            }
            DefaultShell::Powershell => {
                if cfg!(windows) {
                    "powershell.exe"
                } else {
                    "powershell"
                }
            }
            DefaultShell::Nu => {
                if cfg!(windows) {
                    "nu.exe"
                } else {
                    "nu"
                }
            }
            DefaultShell::Cmd => {
                if cfg!(windows) {
                    "cmd.exe"
                } else {
                    "sh"
                }
            }
            DefaultShell::Bash => "bash",
            DefaultShell::Zsh => "zsh",
            DefaultShell::Sh => "sh",
            DefaultShell::Fish => "fish",
        }
    }

    /// Short name shown on tab titles and settings pills.
    pub fn display_name(self) -> &'static str {
        match self {
            DefaultShell::Auto => {
                if cfg!(windows) {
                    "pwsh"
                } else {
                    "sh"
                }
            }
            DefaultShell::Pwsh => "pwsh",
            DefaultShell::Powershell => "powershell",
            DefaultShell::Nu => "nu",
            DefaultShell::Cmd => "cmd",
            DefaultShell::Bash => "bash",
            DefaultShell::Zsh => "zsh",
            DefaultShell::Sh => "sh",
            DefaultShell::Fish => "fish",
        }
    }
}

/// Working-agent activity animation style (Settings → Agent activity animation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentAnim {
    /// Rotating arc spinner (fastest, clearest "running" read).
    #[default]
    Arc,
    /// Three bouncing dots with staggered phases.
    Dots,
    /// Fast breathing pulse.
    Pulse,
    /// Soft breathing dot with an expanding halo.
    Halo,
    /// Fast orbiting arc with a pulsing center dot.
    Orbit,
    /// Two liquid dots that merge and separate.
    Liquid,
    /// Two fast chasing dots orbiting the center.
    Chase,
    /// High-frequency double-beat pulse.
    Beat,
    /// Radar-style expanding ripple rings.
    Ripple,
    /// Two counter-rotating arcs forming a turbo.
    Turbo,
    /// Fast scanning arc sweep.
    Scan,
    /// Mini solar system: a pulsing sun with two orbiting planets and a moon.
    Solar,
}

impl AgentAnim {
    pub const ALL: [Self; 12] = [
        Self::Arc,
        Self::Orbit,
        Self::Halo,
        Self::Liquid,
        Self::Chase,
        Self::Beat,
        Self::Ripple,
        Self::Turbo,
        Self::Scan,
        Self::Solar,
        Self::Dots,
        Self::Pulse,
    ];

    pub fn next(self) -> Self {
        let all = Self::ALL;
        let idx = all.iter().position(|item| *item == self).unwrap_or(0);
        all[(idx + 1) % all.len()]
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::Arc => "settings.agentAnimArc",
            Self::Dots => "settings.agentAnimDots",
            Self::Pulse => "settings.agentAnimPulse",
            Self::Halo => "settings.agentAnimHalo",
            Self::Orbit => "settings.agentAnimOrbit",
            Self::Liquid => "settings.agentAnimLiquid",
            Self::Chase => "settings.agentAnimChase",
            Self::Beat => "settings.agentAnimBeat",
            Self::Ripple => "settings.agentAnimRipple",
            Self::Turbo => "settings.agentAnimTurbo",
            Self::Scan => "settings.agentAnimScan",
            Self::Solar => "settings.agentAnimSolar",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PhaseMode {
    Phase1,
    Phase2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarView {
    Files,
    Projects,
    Agents,
    Ports,
    Search,
    Git,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SplitDir {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentStatus {
    Working,
    Blocked,
    Done,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectAccent {
    Blue,
    Amber,
    Green,
    Violet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    Local,
    Ssh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostStatus {
    Connected,
    Connecting,
    NeedsLogin,
    Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostItem {
    pub id: String,
    pub label: String,
    pub kind: HostKind,
    pub status: HostStatus,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HcMachine {
    pub name: String,
    /// User-assigned friendly name (falls back to `name`).
    pub display_name: String,
    pub target: String,
    pub state: String,
    pub why: Option<String>,
    pub via: bool,
    pub temporary: bool,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortPhase {
    Stopped,
    Starting,
    Waiting,
    Up,
    Failed,
}

fn default_loopback() -> String {
    "127.0.0.1".to_owned()
}

fn default_true_flag() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortRule {
    pub id: String,
    pub machine: String,
    #[serde(default = "default_loopback")]
    pub host: String,
    pub remote: u16,
    pub local: u16,
    #[serde(default = "default_loopback")]
    pub bind: String,
    #[serde(default = "default_true_flag")]
    pub auto: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortRuntime {
    pub phase: PortPhase,
    pub address: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Dir,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileNode {
    pub id: String,
    pub name: String,
    pub path: String,
    pub kind: FileKind,
    pub git_badge: Option<GitBadge>,
    pub children: Option<Vec<FileNode>>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitBadge {
    M,
    A,
    D,
    U,
}

impl GitBadge {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::M => "M",
            Self::A => "A",
            Self::D => "D",
            Self::U => "U",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitChange {
    pub path: String,
    pub status: GitBadge,
    pub staged: bool,
    pub additions: u32,
    pub deletions: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub code: String,
    pub accent: ProjectAccent,
    pub host_id: String,
    pub cwd: String,
    pub branch: String,
    pub ahead: u32,
    pub files: Vec<FileNode>,
    pub git_changes: Vec<GitChange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKind {
    Terminal,
    Editor,
    Diff,
    Extension,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eol {
    Lf,
    Crlf,
    Cr,
}

impl Eol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::Crlf => "CRLF",
            Self::Cr => "CR",
        }
    }

    pub fn from_lossy(s: &str) -> Self {
        match s {
            "CRLF" => Self::Crlf,
            "CR" => Self::Cr,
            _ => Self::Lf,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabItem {
    pub id: String,
    pub project_id: String,
    pub kind: TabKind,
    pub title: String,
    pub path: Option<String>,
    pub agent_id: Option<String>,
    pub shell: Option<String>,
    pub ext_id: Option<String>,
    pub ext_panel_id: Option<String>,
    pub size: String,
    pub live_session_id: Option<String>,
    pub hc_address: Option<String>,
    pub hc_on_host: Option<String>,
    pub pinned: bool,
    pub named: bool,
    pub md_mode: crate::state::markdown::MarkdownMode,
    pub image_mode: crate::state::image::ImageMode,
    pub view_mode: crate::state::file_types::FileViewMode,
    pub chunk_mode: crate::state::file_types::ChunkViewMode,
    pub is_image: bool,
    pub is_hex: bool,
    pub is_pdf: bool,
    pub image_uri: Option<String>,
    pub binary_b64: Option<String>,
    pub image_size: u64,
    pub image_dims: Option<(u32, u32)>,
    pub language_override: Option<String>,
    pub content: Option<String>,
    pub saved_content: Option<String>,
    pub encoding: String,
    pub eol: Eol,
    pub bom: bool,
    pub truncated: bool,
    pub dirty: bool,
    pub language: Option<String>,
    pub reload_seq: u64,
    // Diff fields
    pub diff_old: Option<String>,
    pub diff_new: Option<String>,
    pub diff_old_eol: Option<String>,
    pub diff_new_eol: Option<String>,
    pub diff_has_head: bool,
    pub diff_exists_working: bool,
    pub diff_binary: bool,
    pub diff_truncated: bool,
    pub diff_old_image_uri: Option<String>,
    pub diff_new_image_uri: Option<String>,
    pub diff_old_size: u64,
    pub diff_new_size: u64,
}

impl TabItem {
    pub fn new_terminal(
        id: String,
        project_id: String,
        title: String,
        shell: &str,
        live_session_id: String,
        hc_on_host: Option<String>,
    ) -> Self {
        Self {
            id,
            project_id,
            kind: TabKind::Terminal,
            title,
            path: None,
            agent_id: None,
            shell: Some(shell.to_owned()),
            ext_id: None,
            ext_panel_id: None,
            size: "live".to_owned(),
            live_session_id: Some(live_session_id),
            hc_address: None,
            hc_on_host,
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
        }
    }

    pub fn new_extension(
        id: String,
        project_id: String,
        title: String,
        ext_id: String,
        panel_id: String,
    ) -> Self {
        Self {
            id,
            project_id,
            kind: TabKind::Extension,
            title,
            path: None,
            agent_id: None,
            shell: None,
            ext_id: Some(ext_id),
            ext_panel_id: Some(panel_id),
            size: "extension".to_owned(),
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
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneGroup {
    pub id: String,
    pub tab_ids: Vec<String>,
    pub active_tab_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentItem {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub program_key: String,
    pub program_name: String,
    pub session_title: String,
    pub status: AgentStatus,
    pub blocked_kind: Option<String>,
    pub progress: Option<u8>,
    pub task: String,
    pub elapsed: String,
    pub since_ms: Option<u64>,
    pub turn: u64,
    pub seen_turn: Option<u64>,
    pub pinned: bool,
    pub tab_id: Option<String>,
    pub hc_address: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TabDragState {
    pub from_group_id: String,
    pub tab_id: String,
    pub start_x: f32,
    pub start_y: f32,
    pub cur_x: f32,
    pub cur_y: f32,
    pub active: bool,
    pub drop_group_id: Option<String>,
    pub drop_index: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastItem {
    pub id: u64,
    pub title: String,
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavEntry {
    pub project_id: String,
    pub path: String,
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeCreateState {
    pub project_id: String,
    pub parent_dir: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRenameState {
    pub project_id: String,
    pub node: FileNode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeDeleteState {
    pub project_id: String,
    pub node: FileNode,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileHoverState {
    pub path: String,
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub bg: String,
    pub pad_right: f32,
    pub badge: Option<GitBadge>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OverlayKind {
    None,
    Palette,
    QuickOpen,
    Symbols,
    SymbolHits {
        symbol: String,
        mode: JumpRole,
        hits: Vec<JumpCandidate>,
        loading: bool,
        project_id: String,
        error: Option<String>,
    },
    Agents,
    Hosts,
    Settings,
    AddProject,
    AddPort {
        machine: String,
    },
    RenameHost {
        machine: String,
    },
    ConfirmCloseTabs {
        group_id: String,
        tab_ids: Vec<String>,
        dirty_titles: Vec<String>,
        record_closed: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosedTabEntry {
    pub tab: TabItem,
    pub group_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorCursor {
    pub line: usize,
    pub col: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorReveal {
    pub tab_id: String,
    pub line: usize,
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindState {
    pub count: usize,
    pub current: Option<usize>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindNav {
    pub dir: &'static str,
    pub seq: u64,
}

/// Self-update status shown in Settings (NSH built-in updater, `nsh-updater`).
#[derive(Clone, Debug, PartialEq)]
pub enum UpdateState {
    /// Development run (`nsh dev` / `cargo run`): no packaged update config.
    Unavailable,
    Idle,
    Checking,
    UpToDate,
    Available {
        version: String,
        notes: String,
    },
    Downloading {
        version: String,
        received: u64,
        total: u64,
    },
    Ready {
        version: String,
    },
    Installing {
        version: String,
    },
    Failed(String),
}

/// Independent updater status for the shared `herdr-core` (`hc`) binary.
#[derive(Clone, Debug, PartialEq)]
pub enum HcUpdateState {
    Idle {
        current: Option<String>,
        path: Option<String>,
    },
    Checking {
        current: Option<String>,
        path: Option<String>,
    },
    UpToDate {
        current: Option<String>,
        path: Option<String>,
    },
    Available {
        current: Option<String>,
        latest: String,
        notes: String,
        path: Option<String>,
    },
    Updating {
        current: Option<String>,
        target: Option<String>,
        path: Option<String>,
    },
    Failed {
        current: Option<String>,
        path: Option<String>,
        error: String,
    },
}

/// Per-machine remote `hc machine update` status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HcMachineUpdateState {
    Updating,
    Updated(String),
    Failed(String),
}
