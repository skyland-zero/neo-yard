//! Data model and mock preview data (1:1 port of `mobile/src/bridge/*`).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MobileTab {
    Inbox,
    Agent,
    Code,
    Machines,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MainTab {
    Inbox,
    Code,
    Machines,
}

impl MainTab {
    pub fn to_mobile(self) -> MobileTab {
        match self {
            MainTab::Inbox => MobileTab::Inbox,
            MainTab::Code => MobileTab::Code,
            MainTab::Machines => MobileTab::Machines,
        }
    }

    pub fn from_mobile(tab: MobileTab) -> Option<Self> {
        match tab {
            MobileTab::Inbox => Some(MainTab::Inbox),
            MobileTab::Code => Some(MainTab::Code),
            MobileTab::Machines => Some(MainTab::Machines),
            MobileTab::Agent => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelMode {
    Chat,
    Terminal,
}

/// Lifecycle of the active live terminal attachment (Terminal mode only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalStatus {
    Idle,
    Connecting,
    /// Transport lost while a terminal was attached: keep the last rendered
    /// screen and reattach silently when the host recovers.
    Reconnecting,
    Attached,
    Ended(String),
    Lost,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeMode {
    Diff,
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InboxFilter {
    All,
    Blocked,
    Done,
    Working,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum AgentStatus {
    Blocked,
    Done,
    Working,
    Idle,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ToolStatus {
    Running,
    Done,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ThemePref {
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalePref {
    System,
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "en")]
    En,
}

impl Default for LocalePref {
    fn default() -> Self {
        Self::System
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UpdateChannel {
    Mirror,
    GitHub,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UpdateFailureStage {
    Check,
    Download,
    Verify,
    Install,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    /// Dev build or non-Android host without packaged `nsh-updater.json`.
    Unavailable,
    Checking {
        used_fallback: bool,
    },
    UpToDate {
        channel: UpdateChannel,
    },
    Available {
        version: String,
        notes: String,
        size: Option<u64>,
        channel: UpdateChannel,
        can_install: bool,
        download_url: String,
    },
    Downloading {
        version: String,
        received: u64,
        total: u64,
        speed_bps: u64,
        channel: UpdateChannel,
        resuming: bool,
        fallback_to_github: bool,
    },
    Verifying {
        version: String,
    },
    ReadyToInstall {
        version: String,
        staged_path: String,
        size: Option<u64>,
        channel: UpdateChannel,
        notes: String,
    },
    PermissionRequired {
        version: String,
        staged_path: String,
        size: Option<u64>,
        channel: UpdateChannel,
        notes: String,
    },
    Installing {
        version: String,
    },
    InstallerLaunched {
        version: String,
        staged_path: String,
        size: Option<u64>,
        channel: UpdateChannel,
        notes: String,
    },
    Failed {
        stage: UpdateFailureStage,
        message: String,
        retryable: bool,
        download_url: Option<String>,
    },
}

impl Default for UpdateState {
    fn default() -> Self {
        Self::Idle
    }
}

impl UpdateState {
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking { .. }
                | Self::Downloading { .. }
                | Self::Verifying { .. }
                | Self::Installing { .. }
        )
    }

    pub fn has_attention_badge(&self) -> bool {
        matches!(
            self,
            Self::Available { .. }
                | Self::ReadyToInstall { .. }
                | Self::PermissionRequired { .. }
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InterfaceStyle {
    Glass,
    Classic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BgStyle {
    Native,
    Aurora,
    Ocean,
    Sunset,
    Graphite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MotionMode {
    Fluid,
    Snappy,
    Off,
}

/// Working-state indicator style (mirrors desktop `AgentAnim`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentAnim {
    Arc,
    Dots,
    Pulse,
    Halo,
    Orbit,
    Liquid,
    Chase,
    Beat,
    Ripple,
    Turbo,
    Scan,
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

    pub fn label(self) -> &'static str {
        match self {
            Self::Arc => "弧线",
            Self::Orbit => "流光",
            Self::Halo => "光晕",
            Self::Liquid => "液态",
            Self::Chase => "追逐",
            Self::Beat => "心跳",
            Self::Ripple => "涟漪",
            Self::Turbo => "涡轮",
            Self::Scan => "扫描",
            Self::Solar => "太阳系",
            Self::Dots => "三点",
            Self::Pulse => "呼吸",
        }
    }
}

/// Single source of truth for what the session UI should show: connection /
/// sync states take priority over the last-known agent status, so a stale
/// cached "working" never animates while the host is reconnecting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionDisplayState {
    Reconnecting {
        machine_id: String,
        host: String,
    },
    OfflineCached {
        machine_id: String,
        host: String,
        error: Option<String>,
    },
    LoadingCache,
    SyncingChat,
    WaitingTranscript,
    TranscriptError {
        title: String,
        detail: String,
    },
    Working,
    Blocked,
    Done,
    Idle,
    Error,
}

/// Transcript display density for the session page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionDisplayMode {
    /// Conversation only; thinking / tool steps collapse into a summary row.
    Minimal,
    /// Default: stable same-kind tool groups (capsule reads, compact tool cards).
    Balanced,
    /// Full trace: expanded thoughts and inline tool output previews.
    Detailed,
}

impl Default for SessionDisplayMode {
    fn default() -> Self {
        Self::Balanced
    }
}

/// Default action for sending while the agent is working (mirrors Paseo's
/// "Default send" / Codex's steer-vs-queue behavior).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComposeSendMode {
    /// Inject immediately into the running turn ("引导").
    Steer,
    /// Wait for the current turn to finish, then send automatically.
    Queue,
}

impl ComposeSendMode {
    pub fn alternate(self) -> Self {
        match self {
            Self::Steer => Self::Queue,
            Self::Queue => Self::Steer,
        }
    }
}

/// One locally queued follow-up prompt waiting for the current turn to end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPrompt {
    pub id: String,
    pub text: String,
}

impl SessionDisplayState {
    pub fn from_agent_status(status: AgentStatus) -> Self {
        match status {
            AgentStatus::Working => Self::Working,
            AgentStatus::Blocked => Self::Blocked,
            AgentStatus::Done => Self::Done,
            AgentStatus::Idle => Self::Idle,
            AgentStatus::Error => Self::Error,
        }
    }

    /// Whether the unified session status strip should be shown.
    pub fn show_strip(&self) -> bool {
        matches!(
            self,
            Self::Working
                | Self::Reconnecting { .. }
                | Self::OfflineCached { .. }
                | Self::LoadingCache
                | Self::SyncingChat
                | Self::WaitingTranscript
                | Self::TranscriptError { .. }
        )
    }

    /// Whether the compose bar must be read-only while this state is active.
    pub fn blocks_compose(&self) -> bool {
        matches!(self, Self::Reconnecting { .. } | Self::OfflineCached { .. })
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Machine {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub online: bool,
    pub hc_version: String,
    pub hc_outdated: bool,
    pub hc_updating: bool,
    pub agent_version: String,
    pub active_agents: u32,
    pub latency_ms: Option<u32>,
    pub last_error: Option<String>,
    pub last_seen: String,
    pub fingerprint: String,
    /// True when loaded from `yard-mobile-core` (persisted `hosts.json`).
    pub saved: bool,
    /// True while a background SSH handshake / probe / session sync is running.
    pub connecting: bool,
    /// TOFU mismatch details `(expected, actual)` when a host key changed.
    pub tofu_mismatch: Option<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ChatItem {
    User {
        id: String,
        text: String,
        time: String,
    },
    Thought {
        id: String,
        text: String,
        duration: String,
    },
    Tool {
        id: String,
        name: String,
        summary: String,
        output: Option<String>,
        status: ToolStatus,
        diff_stats: Option<(u32, u32)>,
        file_id: Option<String>,
        #[serde(default)]
        diff: Option<String>,
    },
    Assistant {
        id: String,
        text: String,
    },
    /// Normalized `SystemNote` transcript event (also used for local status notes).
    SystemNote {
        id: String,
        text: String,
    },
    /// Unknown/unparseable transcript block kept verbatim.
    RawFallback {
        id: String,
        text: String,
    },
}

impl ChatItem {
    pub fn id(&self) -> &str {
        match self {
            ChatItem::User { id, .. }
            | ChatItem::Thought { id, .. }
            | ChatItem::Tool { id, .. }
            | ChatItem::Assistant { id, .. }
            | ChatItem::SystemNote { id, .. }
            | ChatItem::RawFallback { id, .. } => id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum TermTone {
    Default,
    Green,
    Blue,
    Cyan,
    Amber,
    Muted,
    Red,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TermLine {
    pub text: String,
    pub tone: TermTone,
}

/// Agent CLI families with verified, non-invasive in-session model switch
/// commands (official slash commands only; never config file edits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentCliKind {
    Claude,
    Codex,
    Pi,
    OpenCode,
    Antigravity,
}

impl AgentCliKind {
    pub fn from_hint(hint: Option<&str>) -> Option<Self> {
        let lower = hint?.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return None;
        }
        if lower.starts_with("claude") {
            Some(Self::Claude)
        } else if lower.starts_with("codex") {
            Some(Self::Codex)
        } else if lower == "pi"
            || lower == "pi.exe"
            || lower.starts_with("pi ")
            || lower.contains("pi-coding")
        {
            Some(Self::Pi)
        } else if lower.starts_with("opencode") {
            Some(Self::OpenCode)
        } else if lower.starts_with("antigravity")
            || lower == "agy"
            || lower == "agy.exe"
            || lower.starts_with("agy ")
        {
            Some(Self::Antigravity)
        } else {
            None
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Pi => "Pi",
            Self::OpenCode => "OpenCode",
            Self::Antigravity => "Antigravity",
        }
    }

    /// Official in-session command that opens the CLI's own model picker.
    pub fn picker_command(self) -> &'static str {
        match self {
            Self::OpenCode => "/models",
            _ => "/model",
        }
    }

    /// Whether the CLI officially accepts an inline `/model <arg>` command.
    pub fn supports_direct_model(self) -> bool {
        !matches!(self, Self::OpenCode)
    }

    pub fn direct_placeholder(self) -> &'static str {
        match self {
            Self::Claude => "sonnet / opus / haiku / opusplan",
            Self::Codex => "模型 ID，可加 --reasoning=high",
            Self::Pi => "provider/model 或 provider/id:thinking",
            Self::Antigravity => "模型名 / slug / label",
            Self::OpenCode => "",
        }
    }

    pub fn direct_hint(self) -> &'static str {
        match self {
            Self::Claude => "例：/model sonnet（CLI 可能保存为新会话默认）",
            Self::Codex => "例：/model gpt-5.4 --reasoning=high（需较新 Codex）",
            Self::Pi => "例：/model openai/gpt-4o 或 anthropic/claude-sonnet-4-5:high",
            Self::Antigravity => "例：/model <name>（CLI 会保存为默认模型）",
            Self::OpenCode => "",
        }
    }

    pub fn behavior_note(self) -> &'static str {
        match self {
            Self::Claude => "选择器由 Claude Code 提供；按 s 仅当前会话，Enter 可能保存默认。",
            Self::Codex => "选择器由 Codex 提供；是否保存默认以 CLI 提示为准。",
            Self::Pi => "选择器由 Pi 提供；Ctrl+S 才保存默认。",
            Self::OpenCode => "仅作用于当前会话，不会改写 OpenCode 配置。",
            Self::Antigravity => "选择器由 Antigravity CLI 提供；切换会持久化为默认模型。",
        }
    }
}

/// Verified non-invasive slash command offered inside the Context & Compact
/// sheet for a given Agent CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CliCommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub command: &'static str,
    pub description: &'static str,
    /// When true, switches to Terminal mode so the CLI's TUI output is visible.
    pub reveals_terminal: bool,
    /// Whether the CLI officially accepts an inline argument (e.g. `/compact <focus>`).
    pub accepts_arg: bool,
    /// When true, the UI requires a second tap confirmation before sending.
    pub destructive: bool,
}

const CLAUDE_COMMANDS: &[CliCommandSpec] = &[
    CliCommandSpec {
        id: "context",
        label: "上下文详情",
        command: "/context",
        description: "在终端查看各类内容占用的 Token 明细",
        reveals_terminal: true,
        accepts_arg: false,
        destructive: false,
    },
    CliCommandSpec {
        id: "compact",
        label: "压缩会话",
        command: "/compact",
        description: "压缩历史对话以释放上下文空间",
        reveals_terminal: false,
        accepts_arg: true,
        destructive: false,
    },
    CliCommandSpec {
        id: "cost",
        label: "用量与费用",
        command: "/cost",
        description: "在终端查看本次会话 Token 与预估费用",
        reveals_terminal: true,
        accepts_arg: false,
        destructive: false,
    },
    CliCommandSpec {
        id: "clear",
        label: "清空会话",
        command: "/clear",
        description: "清空当前对话上下文并重新开始",
        reveals_terminal: false,
        accepts_arg: false,
        destructive: true,
    },
];

const CODEX_COMMANDS: &[CliCommandSpec] = &[
    CliCommandSpec {
        id: "status",
        label: "会话状态",
        command: "/status",
        description: "在终端查看当前模型、上下文与配置状态",
        reveals_terminal: true,
        accepts_arg: false,
        destructive: false,
    },
    CliCommandSpec {
        id: "compact",
        label: "压缩会话",
        command: "/compact",
        description: "压缩历史对话以释放上下文空间",
        reveals_terminal: false,
        accepts_arg: false,
        destructive: false,
    },
    CliCommandSpec {
        id: "new",
        label: "新建会话",
        command: "/new",
        description: "清空当前上下文并开启新对话",
        reveals_terminal: false,
        accepts_arg: false,
        destructive: true,
    },
];

const PI_COMMANDS: &[CliCommandSpec] = &[
    CliCommandSpec {
        id: "compact",
        label: "压缩会话",
        command: "/compact",
        description: "压缩历史对话以释放上下文空间",
        reveals_terminal: false,
        accepts_arg: true,
        destructive: false,
    },
    CliCommandSpec {
        id: "new",
        label: "新建会话",
        command: "/new",
        description: "清空当前上下文并开启新对话",
        reveals_terminal: false,
        accepts_arg: false,
        destructive: true,
    },
];

const OPENCODE_COMMANDS: &[CliCommandSpec] = &[
    CliCommandSpec {
        id: "compact",
        label: "压缩会话",
        command: "/compact",
        description: "压缩历史对话以释放上下文空间",
        reveals_terminal: false,
        accepts_arg: false,
        destructive: false,
    },
    CliCommandSpec {
        id: "new",
        label: "新建会话",
        command: "/new",
        description: "清空当前上下文并开启新对话",
        reveals_terminal: false,
        accepts_arg: false,
        destructive: true,
    },
];

impl AgentCliKind {
    pub fn quick_commands(self) -> &'static [CliCommandSpec] {
        match self {
            Self::Claude => CLAUDE_COMMANDS,
            Self::Codex => CODEX_COMMANDS,
            Self::Pi => PI_COMMANDS,
            Self::OpenCode => OPENCODE_COMMANDS,
            Self::Antigravity => &[],
        }
    }

    pub fn compact_command(self) -> Option<&'static CliCommandSpec> {
        self.quick_commands().iter().find(|c| c.id == "compact")
    }
}

fn picker_command_spec(kind: AgentCliKind) -> CliCommandSpec {
    let command = kind.picker_command();
    CliCommandSpec {
        id: "model",
        label: if kind == AgentCliKind::OpenCode {
            "模型列表"
        } else {
            "切换模型"
        },
        command,
        description: "打开 CLI 的模型选择器",
        reveals_terminal: true,
        accepts_arg: false,
        destructive: false,
    }
}

/// Inline slash-command suggestions for the current draft. Only the first
/// token is completed (`/com` -> `/compact`); once whitespace is typed the
/// CLI is in argument mode and suggestions hide.
pub fn slash_command_suggestions(
    kind: Option<AgentCliKind>,
    draft: &str,
) -> Vec<CliCommandSpec> {
    let Some(kind) = kind else {
        return Vec::new();
    };
    let trimmed = draft.trim_start();
    if !trimmed.starts_with('/') || trimmed.chars().any(char::is_whitespace) {
        return Vec::new();
    }
    let query = trimmed.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut push = |spec: CliCommandSpec| {
        if spec.command.to_ascii_lowercase().starts_with(&query)
            && !out
                .iter()
                .any(|s: &CliCommandSpec| s.command.eq_ignore_ascii_case(spec.command))
        {
            out.push(spec);
        }
    };
    for spec in kind.quick_commands() {
        push(*spec);
    }
    push(picker_command_spec(kind));
    out
}

/// Text inserted into a compose input when a slash-command suggestion is
/// tapped. Commands that accept an inline argument get a trailing space.
pub fn slash_command_fill_text(spec: &CliCommandSpec) -> String {
    if spec.accepts_arg {
        format!("{} ", spec.command)
    } else {
        spec.command.to_owned()
    }
}

/// Build a `/compact` (or `/compact <focus>`) command from a CLI spec.
pub fn build_compact_command(spec: &CliCommandSpec, focus: &str) -> Option<String> {
    let base = spec.command.trim();
    if !base.starts_with('/') {
        return None;
    }
    let trimmed = focus.trim();
    if !spec.accepts_arg || trimmed.is_empty() {
        return Some(base.to_owned());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    Some(format!("{base} {trimmed}"))
}

/// Compact human-readable token count (`84_200` -> `"84k"`, `1_250_000` -> `"1.3m"`).
pub fn format_tokens_compact(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        let tenths = (tokens + 50_000) / 100_000;
        let whole = tenths / 10;
        let frac = tenths % 10;
        if frac == 0 {
            format!("{whole}m")
        } else {
            format!("{whole}.{frac}m")
        }
    } else if tokens >= 10_000 {
        format!("{}k", (tokens + 500) / 1_000)
    } else if tokens >= 1_000 {
        let tenths = (tokens + 50) / 100;
        let whole = tenths / 10;
        let frac = tenths % 10;
        if frac == 0 {
            format!("{whole}k")
        } else {
            format!("{whole}.{frac}k")
        }
    } else {
        tokens.to_string()
    }
}

/// Build a CLI-native inline model switch command (`/model <arg>`). Returns
/// `None` for CLIs without a documented inline form or invalid input.
pub fn build_direct_model_command(kind: AgentCliKind, model: &str) -> Option<String> {
    if !kind.supports_direct_model() {
        return None;
    }
    let trimmed = model.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    Some(format!("/model {trimmed}"))
}

/// One selectable model reported by an Agent CLI's official list command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentModelOption {
    /// Value passed to `/model <id>` (or shown in the CLI picker).
    pub id: String,
    pub label: String,
    pub detail: String,
    /// Context window reported by the CLI model catalog, when available.
    pub context_tokens: Option<u64>,
}

/// Cached model list for the active session's Agent CLI.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelListState {
    pub agent_id: String,
    pub kind: Option<AgentCliKind>,
    pub loading: bool,
    pub loaded: bool,
    pub models: Vec<AgentModelOption>,
    pub error: Option<String>,
}

impl AgentCliKind {
    /// Official read-only CLI command that prints available models, if the
    /// CLI provides one. Claude Code has no documented list command, so its
    /// picker is the source of truth (aliases are offered as static shortcuts).
    pub fn models_command(self) -> Option<Vec<&'static str>> {
        match self {
            Self::Claude => None,
            Self::Codex => Some(vec!["codex", "debug", "models", "--bundled"]),
            Self::Pi => Some(vec!["pi", "--list-models"]),
            Self::OpenCode => Some(vec!["opencode", "models"]),
            Self::Antigravity => Some(vec!["agy", "models"]),
        }
    }
}

/// Official Claude Code model aliases documented by the CLI; account
/// availability is still resolved by Claude Code itself.
pub fn claude_alias_models() -> Vec<AgentModelOption> {
    [
        ("opus", "Opus", "官方别名 opus · 复杂任务"),
        ("sonnet", "Sonnet", "官方别名 sonnet · 日常编码"),
        ("haiku", "Haiku", "官方别名 haiku · 快速轻量"),
        ("fable", "Fable", "官方别名 fable · 长任务/高难"),
        ("opusplan", "Opus Plan", "官方别名 opusplan · 规划 Opus / 执行 Sonnet"),
        ("default", "默认模型", "官方别名 default · 恢复账号默认"),
    ]
    .into_iter()
    .map(|(id, label, detail)| AgentModelOption {
        id: id.to_owned(),
        label: label.to_owned(),
        detail: detail.to_owned(),
        context_tokens: None,
    })
    .collect()
}

pub fn parse_agent_models(kind: AgentCliKind, output: &str) -> Vec<AgentModelOption> {
    match kind {
        AgentCliKind::Claude => claude_alias_models(),
        AgentCliKind::Codex => parse_codex_models(output),
        AgentCliKind::Pi => parse_pi_models(output),
        AgentCliKind::OpenCode => parse_opencode_models(output),
        AgentCliKind::Antigravity => parse_agy_models(output),
    }
}

/// Parse a CLI-reported context window label such as `1.0M`, `262.1K` or
/// `200K` into tokens.
pub fn parse_context_window_label(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    let (number, multiplier) = if let Some(rest) = upper.strip_suffix('M') {
        (rest, 1_000_000f64)
    } else if let Some(rest) = upper.strip_suffix('K') {
        (rest, 1_000f64)
    } else if let Some(rest) = upper.strip_suffix('B') {
        (rest, 1_000_000_000f64)
    } else {
        (upper.as_str(), 1f64)
    };
    let value: f64 = number.trim().parse().ok()?;
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    Some((value * multiplier).round() as u64)
}

/// Resolve the context window for a transcript's model name from a parsed CLI
/// model catalog. Catalog ids often include a provider prefix
/// (`magpie/group/dsf4.1`) while transcript usage only carries the bare model
/// (`group/dsf4.1`), so suffix matching is required.
pub fn resolve_model_context_window(
    models: &[AgentModelOption],
    model: &str,
) -> Option<u64> {
    let target = model.trim();
    if target.is_empty() {
        return None;
    }
    let lower = target.to_ascii_lowercase();
    if let Some(found) = models.iter().find(|option| {
        option.context_tokens.is_some()
            && (option.id.eq_ignore_ascii_case(target)
                || option.label.eq_ignore_ascii_case(target))
    }) {
        return found.context_tokens;
    }
    let suffix = format!("/{lower}");
    models
        .iter()
        .find(|option| {
            option.context_tokens.is_some()
                && (option.id.to_ascii_lowercase().ends_with(&suffix)
                    || option.label.eq_ignore_ascii_case(target))
        })
        .and_then(|option| option.context_tokens)
}

fn parse_pi_models(output: &str) -> Vec<AgentModelOption> {
    let mut out: Vec<AgentModelOption> = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        // provider model context max-out thinking images
        if cols.len() < 6
            || !matches!(cols[4], "yes" | "no")
            || !matches!(cols[5], "yes" | "no")
        {
            continue;
        }
        let (provider, model) = (cols[0], cols[1]);
        if provider == "provider" || model == "model" {
            continue;
        }
        let id = format!("{provider}/{model}");
        if out.iter().any(|item| item.id == id) {
            continue;
        }
        out.push(AgentModelOption {
            id,
            label: model.to_owned(),
            detail: format!("{provider} · {} ctx", cols[2]),
            context_tokens: parse_context_window_label(cols[2]),
        });
    }
    out
}

fn parse_opencode_models(output: &str) -> Vec<AgentModelOption> {
    let mut out: Vec<AgentModelOption> = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.chars().any(char::is_whitespace)
            || !trimmed.contains('/')
            || trimmed.starts_with("Error")
        {
            continue;
        }
        if out.iter().any(|item| item.id == trimmed) {
            continue;
        }
        let provider = trimmed.split('/').next().unwrap_or("");
        out.push(AgentModelOption {
            id: trimmed.to_owned(),
            label: trimmed.to_owned(),
            detail: provider.to_owned(),
            context_tokens: None,
        });
    }
    out
}

fn parse_agy_models(output: &str) -> Vec<AgentModelOption> {
    let mut out: Vec<AgentModelOption> = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let Some((id, label)) = trimmed.split_once('\t') else {
            continue;
        };
        let id = id.trim();
        let label = label.trim();
        if id.is_empty() || id.chars().any(char::is_whitespace) || id.starts_with("Fetching") {
            continue;
        }
        if out.iter().any(|item| item.id == id) {
            continue;
        }
        out.push(AgentModelOption {
            id: id.to_owned(),
            label: if label.is_empty() {
                id.to_owned()
            } else {
                label.to_owned()
            },
            detail: "Antigravity".to_owned(),
            context_tokens: None,
        });
    }
    out
}

fn collect_codex_models(value: &serde_json::Value, out: &mut Vec<AgentModelOption>) {
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                collect_codex_models(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            let model_shaped = map.contains_key("slug")
                || map.contains_key("context_window")
                || map.contains_key("contextWindow")
                || map.contains_key("visibility")
                || map.contains_key("supported_reasoning_levels")
                || map.contains_key("reasoning_levels");
            if model_shaped
                && let Some(id) = map
                    .get("slug")
                    .or_else(|| map.get("id"))
                    .or_else(|| map.get("model"))
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
            {
                let hidden = map
                    .get("hidden")
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false)
                    || map
                        .get("visibility")
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|v| {
                            v.eq_ignore_ascii_case("hide") || v.eq_ignore_ascii_case("hidden")
                        });
                if !hidden && !out.iter().any(|item| item.id == id) {
                    let label = map
                        .get("display_name")
                        .or_else(|| map.get("displayName"))
                        .or_else(|| map.get("name"))
                        .or_else(|| map.get("title"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|label| !label.is_empty())
                        .unwrap_or(id);
                    let detail = map
                        .get("description")
                        .and_then(serde_json::Value::as_str)
                        .map(str::trim)
                        .filter(|d| !d.is_empty())
                        .unwrap_or("Codex");
                    let context_tokens = [
                        "context_window",
                        "contextWindow",
                        "context_window_tokens",
                        "model_context_window",
                    ]
                    .iter()
                    .find_map(|key| {
                        let value = map.get(*key)?;
                        value.as_u64().or_else(|| {
                            value.as_str().and_then(parse_context_window_label)
                        })
                    });
                    out.push(AgentModelOption {
                        id: id.to_owned(),
                        label: label.to_owned(),
                        detail: detail.to_owned(),
                        context_tokens,
                    });
                }
                return;
            }
            for child in map.values() {
                collect_codex_models(child, out);
            }
        }
        _ => {}
    }
}

fn parse_codex_models(output: &str) -> Vec<AgentModelOption> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(output) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect_codex_models(&value, &mut out);
    out
}

/// Sessions with no activity for longer than this are collapsed into the
/// "更多" archive section instead of being listed inline.
pub const SESSION_ARCHIVE_AFTER_MS: u64 = 7 * 24 * 60 * 60 * 1000;
/// Page size for the Inbox and session drawer lists.
pub const SESSION_PAGE_SIZE: usize = 20;

pub fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Whether the remote `.jsonl` transcript for a live session is currently
/// attached, or why it is not. Distinguishes a brand-new session that has not
/// written its first line yet from a transport failure or a missing agent.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TranscriptStatus {
    /// First match attempt has not completed yet.
    Pending,
    /// Match succeeded but no acceptable transcript file exists yet.
    Waiting,
    /// A transcript file is attached and being tailed.
    Found,
    /// `yard-agent` could not be attached or returned a non-transport error.
    Unavailable(String),
    /// The SSH / `hc` / `yard-agent` transport dropped; reconnect pending.
    TransportLost(String),
    /// A known transcript exists but the last tail/read attempt failed.
    ReadFailed(String),
}

impl TranscriptStatus {
    pub fn is_found(&self) -> bool {
        matches!(self, Self::Found)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AgentSession {
    pub id: String,
    pub project_badge: String,
    pub badge_color: String,
    pub title: String,
    pub machine_name: String,
    pub cwd: String,
    /// Owning project root synced via `neo-yard.project_cwd` (stable across `cd`).
    #[serde(default)]
    pub project_cwd: Option<String>,
    /// Owning project display name synced via `neo-yard.project_name`.
    #[serde(default)]
    pub project_name: Option<String>,
    /// Owning project accent name synced via `neo-yard.project_accent`.
    #[serde(default)]
    pub project_accent: Option<String>,
    /// Explicit user-renamed tab title synced via `neo-yard.tab_title`.
    #[serde(default)]
    pub custom_tab_title: Option<String>,
    pub status: AgentStatus,
    pub summary: String,
    pub updated_at: String,
    /// Epoch milliseconds of the last observed activity (status/creation/exit).
    pub last_activity_ms: u64,
    /// Epoch milliseconds when the remote terminal/session was created (0 when
    /// unknown). Used to disambiguate `.jsonl` logs in the same working dir.
    #[serde(default)]
    pub created_at_ms: u64,
    pub pinned: bool,
    pub progress: Option<f32>,
    pub blocked_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chat: Vec<ChatItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminal: Vec<TermLine>,
    pub turn: u32,
    pub seen_turn: u32,
    /// Shared active-session lamport clock parsed from `neo-yard.active`.
    #[serde(default)]
    pub active_seq: u64,
    #[serde(default)]
    pub active_client: String,
    /// True when this terminal is an explicitly open desktop/mobile Tab
    /// (`neo-yard.tab = "1"`). Only these stay in the active Inbox/session
    /// strip; other live sessions go to the archive section.
    #[serde(default)]
    pub is_synced_tab: bool,
    /// Origin fields. Demo preview sessions leave these empty / `is_live = false`.
    pub machine_id: Option<String>,
    pub terminal_address: Option<String>,
    pub is_live: bool,
    pub transcript_path: Option<String>,
    pub transcript_cursor: Option<yard_core::TranscriptCursor>,
    /// Start timestamp parsed from the bound transcript's first record, used
    /// to verify that a cached transcript still belongs to this terminal.
    #[serde(default)]
    pub transcript_started_ms: Option<u64>,
    pub app_hint: Option<String>,
    pub pid_hint: Option<u32>,
    /// True after the initial transcript.match attempt completed (found or not).
    pub transcript_checked: bool,
    /// Detailed transcript sync state used to choose honest UI copy.
    #[serde(default = "default_transcript_status")]
    pub transcript_status: TranscriptStatus,
    /// Latest observed context window usage from `yard-agent` transcript tail.
    pub context_usage: Option<yard_core::ContextUsage>,
    /// True when this session is shown from local cache while its host is not
    /// connected. Cached sessions remain browsable but read-only.
    #[serde(default)]
    pub stale: bool,
    /// False while the session's metadata came from `cache/index.json` but its
    /// chat/terminal blob has not been lazy-loaded yet.
    #[serde(skip)]
    pub cache_hydrated: bool,
}

impl AgentSession {
    /// Human-readable project name for session cards and headers: prefers
    /// synced `neo-yard.project_name`, falling back to the last meaningful
    /// directory segment of `project_cwd` or `cwd`.
    pub fn display_project_name(&self) -> Option<String> {
        if let Some(name) = self
            .project_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(name.to_owned());
        }
        let path = self
            .project_cwd
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.cwd.trim());
        let trimmed = path.trim_end_matches(['/', '\\']);
        if trimmed.is_empty() || trimmed == "~" {
            return None;
        }
        let seg = trimmed
            .rsplit(['/', '\\'])
            .find(|s| !s.is_empty() && *s != "~" && !s.ends_with(':'))?;
        Some(seg.to_owned())
    }

    /// Deduplicated `(card_title, card_project_name)` for list cards so a
    /// default `"claude · neo-yard"` title doesn't repeat `neo-yard` right
    /// above the project metadata line, and a directory-titled shell doesn't
    /// repeat its own name as a project subtitle.
    pub fn card_title_and_project(&self) -> (String, Option<String>) {
        let raw_title = self.title.trim();
        let proj = self.display_project_name();
        let Some(proj_name) = proj else {
            return (raw_title.to_owned(), None);
        };
        if raw_title.eq_ignore_ascii_case(&proj_name) {
            return (raw_title.to_owned(), None);
        }
        if let Some((prefix, suffix)) = raw_title.rsplit_once(" · ")
            && suffix.trim().eq_ignore_ascii_case(&proj_name)
            && !prefix.trim().is_empty()
        {
            return (prefix.trim().to_owned(), Some(proj_name));
        }
        (raw_title.to_owned(), Some(proj_name))
    }

    /// Returns `Some(summary)` only when `self.summary` adds real context
    /// beyond generic status placeholders (which already appear in the section
    /// header and status indicator) and does not duplicate the title/project.
    pub fn meaningful_summary(&self) -> Option<String> {
        let s = self.summary.trim();
        if s.is_empty()
            || matches!(
                s,
                "运行中"
                    | "正在工作"
                    | "已完成"
                    | "等待确认"
                    | "空闲"
                    | "出错"
                    | "Agent 正在执行任务"
            )
        {
            return None;
        }
        if s.eq_ignore_ascii_case(self.title.trim()) {
            return None;
        }
        if let Some(proj) = self.display_project_name()
            && s.eq_ignore_ascii_case(&proj)
        {
            return None;
        }
        Some(s.to_owned())
    }

    /// Copy only the lightweight metadata persisted in the cache index (no
    /// chat/terminal clone).
    pub fn metadata_clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            project_badge: self.project_badge.clone(),
            badge_color: self.badge_color.clone(),
            title: self.title.clone(),
            machine_name: self.machine_name.clone(),
            cwd: self.cwd.clone(),
            project_cwd: self.project_cwd.clone(),
            project_name: self.project_name.clone(),
            project_accent: self.project_accent.clone(),
            custom_tab_title: self.custom_tab_title.clone(),
            status: self.status,
            summary: self.summary.clone(),
            updated_at: self.updated_at.clone(),
            last_activity_ms: self.last_activity_ms,
            created_at_ms: self.created_at_ms,
            pinned: self.pinned,
            progress: self.progress,
            blocked_prompt: self.blocked_prompt.clone(),
            chat: Vec::new(),
            terminal: Vec::new(),
            turn: self.turn,
            seen_turn: self.seen_turn,
            active_seq: self.active_seq,
            active_client: self.active_client.clone(),
            is_synced_tab: self.is_synced_tab,
            machine_id: self.machine_id.clone(),
            terminal_address: self.terminal_address.clone(),
            is_live: self.is_live,
            transcript_path: self.transcript_path.clone(),
            transcript_cursor: self.transcript_cursor.clone(),
            transcript_started_ms: self.transcript_started_ms,
            app_hint: self.app_hint.clone(),
            pid_hint: self.pid_hint,
            transcript_checked: self.transcript_checked,
            transcript_status: self.transcript_status.clone(),
            context_usage: self.context_usage.clone(),
            stale: self.stale,
            cache_hydrated: false,
        }
    }

    /// Lightweight clone for live runtime consumers (active-session memo,
    /// list summaries): keeps every metadata field but drops the heavy
    /// chat/terminal transcripts, which are read per-session on demand.
    pub fn runtime_clone(&self) -> Self {
        let mut cloned = self.metadata_clone();
        cloned.cache_hydrated = self.cache_hydrated;
        cloned
    }
}

fn default_transcript_status() -> TranscriptStatus {
    TranscriptStatus::Pending
}

/// Canonical project key for grouping synced terminal/agent tabs.
/// Prefers `neo-yard.project_cwd` (stable across `cd`), falling back to `cwd`.
pub fn project_group_key(session: &AgentSession) -> Option<String> {
    let raw = session
        .project_cwd
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let c = session.cwd.trim();
            (!c.is_empty()).then_some(c)
        })?;
    let key = yard_core::tab_sync::project_key_for_compare(raw);
    (!key.is_empty()).then_some(key)
}

/// All sessions belonging to the same `(host, project)` as `active`, sorted
/// stably by creation order so tab chips never jump when activity changes.
pub fn project_tabs_for_session(
    all: &[AgentSession],
    active: &AgentSession,
) -> Vec<AgentSession> {
    let Some(active_key) = project_group_key(active) else {
        return vec![active.runtime_clone()];
    };
    let mut tabs: Vec<AgentSession> = all
        .iter()
        .filter(|a| {
            let same_host = if active.is_live {
                a.is_live && a.machine_id == active.machine_id
            } else {
                !a.is_live && a.machine_name == active.machine_name
            };
            same_host
                && a.is_synced_tab
                && project_group_key(a).as_deref() == Some(active_key.as_str())
        })
        .map(AgentSession::runtime_clone)
        .collect();
    if tabs.is_empty() {
        return vec![active.runtime_clone()];
    }
    tabs.sort_by(|a, b| {
        let a_ts = if a.created_at_ms == 0 {
            u64::MAX
        } else {
            a.created_at_ms
        };
        let b_ts = if b.created_at_ms == 0 {
            u64::MAX
        } else {
            b.created_at_ms
        };
        a_ts.cmp(&b_ts)
            .then_with(|| a.terminal_address.cmp(&b.terminal_address))
            .then_with(|| a.id.cmp(&b.id))
    });
    tabs
}

/// Concise single-line label rendered inside a quick tab chip.
pub fn short_tab_label(session: &AgentSession) -> String {
    if let Some(custom) = session
        .custom_tab_title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return custom.to_owned();
    }
    let title = session.title.trim();
    if let Some((_, tail)) = title.split_once(" · ") {
        let tail = tail.trim();
        if !tail.is_empty() {
            return tail.to_owned();
        }
    }
    if !title.is_empty() {
        return title.to_owned();
    }
    session
        .app_hint
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(session.terminal_address.as_deref())
        .unwrap_or("shell")
        .to_owned()
}

/// Single-line status text shown inside the docked pill above ComposeBar.
/// Derives a concise single-line activity label while the agent is `Working`.
/// Prefers an active running tool, then a trailing thought block ("思考中"),
/// then any non-generic session summary, falling back to "回复中…".
pub fn working_activity_text(chat: &[ChatItem], active_summary: Option<&str>) -> String {
    if let Some(ChatItem::Tool { name, .. }) = chat
        .iter()
        .rev()
        .find(|item| matches!(item, ChatItem::Tool { status: ToolStatus::Running, .. }))
    {
        let tool = name.trim();
        return if tool.is_empty() {
            "正在执行工具…".to_owned()
        } else {
            format!("正在执行 · {tool}")
        };
    }
    if let Some(ChatItem::Thought { duration, .. }) = chat.last() {
        let dur = duration.trim();
        return if dur.is_empty() || dur == "—" {
            "思考中…".to_owned()
        } else {
            format!("思考中 · {dur}")
        };
    }
    let detail = active_summary.map(str::trim).filter(|s| {
        !s.is_empty()
            && *s != "运行中"
            && *s != "正在工作"
            && *s != "Agent 正在执行任务"
    });
    match detail {
        Some(msg) => msg.to_owned(),
        None => "回复中…".to_owned(),
    }
}

/// Single-line text for the unified session status capsule, including
/// `Working` sub-states derived from the live transcript (`思考中`, active tool).
pub fn single_line_session_status_text(
    display: &SessionDisplayState,
    chat: &[ChatItem],
    active_summary: Option<&str>,
) -> String {
    match display {
        SessionDisplayState::Working => working_activity_text(chat, active_summary),
        _ => single_line_status_text(display, active_summary),
    }
}

pub fn single_line_status_text(
    display: &SessionDisplayState,
    active_summary: Option<&str>,
) -> String {
    match display {
        SessionDisplayState::Working => {
            let detail = active_summary
                .map(str::trim)
                .filter(|s| {
                    !s.is_empty()
                        && *s != "运行中"
                        && *s != "正在工作"
                        && *s != "Agent 正在执行任务"
                });
            match detail {
                Some(msg) => format!("正在工作 · {msg}"),
                None => "正在工作 · 执行中".to_owned(),
            }
        }
        SessionDisplayState::Reconnecting { host, .. } => {
            if host.trim().is_empty() {
                "正在重连…".to_owned()
            } else {
                format!("正在重连 {host}…")
            }
        }
        SessionDisplayState::OfflineCached { host, .. } => {
            if host.trim().is_empty() {
                "主机离线 · 只读缓存".to_owned()
            } else {
                format!("{host} 离线 · 只读缓存")
            }
        }
        SessionDisplayState::LoadingCache => "正在载入缓存…".to_owned(),
        SessionDisplayState::SyncingChat => "正在同步最新消息…".to_owned(),
        SessionDisplayState::WaitingTranscript => "等待对话日志 · 自动重试中".to_owned(),
        SessionDisplayState::TranscriptError { title, .. } => title.clone(),
        _ => String::new(),
    }
}

/// Sort sessions newest-activity first; live and pinned only break ties.
pub fn sort_agent_sessions(mut list: Vec<AgentSession>) -> Vec<AgentSession> {
    list.sort_by(|a, b| {
        b.last_activity_ms
            .cmp(&a.last_activity_ms)
            .then_with(|| b.is_live.cmp(&a.is_live))
            .then_with(|| b.pinned.cmp(&a.pinned))
    });
    list
}

pub fn is_archived_session(session: &AgentSession, now_ms: u64) -> bool {
    !session.is_synced_tab
        || now_ms.saturating_sub(session.last_activity_ms) > SESSION_ARCHIVE_AFTER_MS
}

/// Split sessions into the active synced-tab list and the archive (non-tab
/// sessions plus synced tabs inactive for >7 days), both sorted newest first.
pub fn split_sessions_active_archived(
    list: Vec<AgentSession>,
    now_ms: u64,
) -> (Vec<AgentSession>, Vec<AgentSession>) {
    let sorted = sort_agent_sessions(list);
    let (archived, active): (Vec<_>, Vec<_>) = sorted
        .into_iter()
        .partition(|session| is_archived_session(session, now_ms));
    (active, archived)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiffLineKind {
    Ctx,
    Add,
    Del,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiffLine {
    pub old_no: Option<u32>,
    pub new_no: Option<u32>,
    pub kind: DiffLineKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChangedFile {
    pub id: String,
    pub name: String,
    pub path: String,
    pub lang: String,
    pub status: char,
    pub added: u32,
    pub removed: u32,
    pub staged: bool,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RepoFileNode {
    pub path: String,
    pub name: String,
    pub depth: u32,
    pub is_dir: bool,
    pub status: Option<char>,
}

pub const INITIAL_PUBKEY: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJE9xK8vN2pQ7mR4tW1zY6cB5dF0hG3jL8nP2sV4uX9k yard@android";

/// Pseudo-random fallback public key for environments where `MobileCore`
/// cannot be initialized at all (normally the real core is always available).
pub fn make_mock_pubkey() -> String {
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9e3779b97f4a7c15);
    let mut body = String::with_capacity(40);
    for _ in 0..40 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let idx = ((seed >> 33) as usize) % alphabet.len();
        body.push(alphabet[idx] as char);
    }
    format!("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI{body} yard@android")
}

pub fn initial_machines() -> Vec<Machine> {
    vec![
        Machine {
            id: "devbox".into(),
            name: "devbox".into(),
            host: "devbox".into(),
            port: 22,
            user: "root".into(),
            online: true,
            hc_version: "0.1.23".into(),
            hc_outdated: false,
            hc_updating: false,
            agent_version: "v3".into(),
            active_agents: 2,
            latency_ms: Some(12),
            last_error: None,
            last_seen: "在线".into(),
            fingerprint: "SHA256:k8xQ2mN7rV4pL9tW1zY6cB5dF0hG3j".into(),
            saved: false,
            connecting: false,
            tofu_mismatch: None,
        },
        Machine {
            id: "server-vm".into(),
            name: "server-vm".into(),
            host: "server-vm".into(),
            port: 22,
            user: "root".into(),
            online: true,
            hc_version: "0.1.22".into(),
            hc_outdated: true,
            hc_updating: false,
            agent_version: "v3".into(),
            active_agents: 1,
            latency_ms: Some(28),
            last_error: None,
            last_seen: "在线".into(),
            fingerprint: "SHA256:p3mR8vN1xK5qT2wZ7cB4dF9hG6jL0n".into(),
            saved: false,
            connecting: false,
            tofu_mismatch: None,
        },
        Machine {
            id: "workpc".into(),
            name: "workpc".into(),
            host: "59.36.97.245".into(),
            port: 52333,
            user: "skyland".into(),
            online: false,
            hc_version: "0.1.22".into(),
            hc_outdated: true,
            hc_updating: false,
            agent_version: "v3".into(),
            active_agents: 0,
            latency_ms: None,
            last_error: Some("连接已重置 · 5 分钟前".into()),
            last_seen: "5m 前".into(),
            fingerprint: "SHA256:w9zY4cB2dF7hG1jL6nP3sV8uX0kE5m".into(),
            saved: false,
            connecting: false,
            tofu_mismatch: None,
        },
    ]
}

pub fn initial_agents() -> Vec<AgentSession> {
    let now = now_epoch_ms();
    vec![
        AgentSession {
            id: "a1".into(),
            project_badge: "NY".into(),
            badge_color: "#4d9bff".into(),
            title: "claude · yard-hc".into(),
            machine_name: "devbox".into(),
            cwd: "~/neo-yard".into(),
            project_cwd: Some("~/neo-yard".into()),
            project_name: Some("neo-yard".into()),
            project_accent: Some("blue".into()),
            custom_tab_title: None,
            status: AgentStatus::Blocked,
            summary: "需要确认执行 git push origin main".into(),
            updated_at: "2m".into(),
            last_activity_ms: now.saturating_sub(2 * 60 * 1000),
            pinned: false,
            progress: None,
            blocked_prompt: Some("执行 git push origin main？".into()),
            chat: vec![
                ChatItem::User {
                    id: "m1".into(),
                    text: "帮我把 hc_updater 拆成独立模块并跑定向单测".into(),
                    time: "19:19".into(),
                },
                ChatItem::Thought {
                    id: "m2".into(),
                    duration: "1.2s".into(),
                    text: "检查 src/native/updater.rs 的 http_get_bytes 复用性，新增 src/native/hc_updater.rs 负责拉取 releases.herdr.dev/core/latest.json 并调用共享 hc 的 update --json / machine update --json。".into(),
                },
                ChatItem::Tool {
                    id: "m3".into(),
                    name: "Read".into(),
                    summary: "src/native/updater.rs".into(),
                    output: Some("已读取 310 行，确认 http_get_bytes 可提取为 pub(crate)。".into()),
                    status: ToolStatus::Done,
                    diff_stats: None,
                    file_id: None,
                    diff: None,
                },
                ChatItem::Tool {
                    id: "m4".into(),
                    name: "Edit".into(),
                    summary: "src/native/hc_updater.rs".into(),
                    output: Some("新增 check_latest()、update_local()、update_remote_machine() 及 semver 对比单测。".into()),
                    status: ToolStatus::Done,
                    diff_stats: Some((186, 0)),
                    file_id: Some("hc_updater".into()),
                    diff: None,
                },
                ChatItem::Tool {
                    id: "m5".into(),
                    name: "Bash".into(),
                    summary: "cargo test --lib -- hc_updater".into(),
                    output: Some("test result: ok. 2 passed; 0 failed; 0 ignored; finished in 0.00s".into()),
                    status: ToolStatus::Done,
                    diff_stats: None,
                    file_id: None,
                    diff: None,
                },
                ChatItem::Assistant {
                    id: "m6".into(),
                    text: "已完成拆分，cargo check --lib 0 警告，2/2 定向单测通过。是否现在推送到 origin/main？".into(),
                },
            ],
            terminal: vec![
                TermLine { text: "$ cargo check --lib".into(), tone: TermTone::Green },
                TermLine { text: "Finished dev profile [unoptimized] in 5.89s".into(), tone: TermTone::Green },
                TermLine { text: "● Claude Code — analyzing src/native/hc_updater.rs".into(), tone: TermTone::Blue },
                TermLine { text: "> Checking herdr-core shared install path...".into(), tone: TermTone::Muted },
                TermLine { text: "  Found: ~/.local/bin/herdr-core (v0.1.23)".into(), tone: TermTone::Cyan },
                TermLine { text: "  Updated 2 files, 0 warnings".into(), tone: TermTone::Green },
                TermLine { text: String::new(), tone: TermTone::Default },
                TermLine { text: "? Allow: git push origin main? [y/n]".into(), tone: TermTone::Amber },
            ],
            turn: 5,
            seen_turn: 4,
            active_seq: 0,
            active_client: String::new(),
            is_synced_tab: true,
            machine_id: None,
            terminal_address: None,
            is_live: false,
            transcript_path: None,
            transcript_cursor: None,
            transcript_started_ms: None,
            app_hint: None,
            pid_hint: None,
            transcript_checked: false,
            transcript_status: TranscriptStatus::Pending,
            context_usage: None,
            stale: false,
            created_at_ms: 0,
            cache_hydrated: true,
        },
        AgentSession {
            id: "a2".into(),
            project_badge: "GW".into(),
            badge_color: "#34c772".into(),
            title: "codex · api-gateway".into(),
            machine_name: "server-vm".into(),
            cwd: "~/api-gateway".into(),
            project_cwd: Some("~/api-gateway".into()),
            project_name: Some("api-gateway".into()),
            project_accent: Some("green".into()),
            custom_tab_title: None,
            status: AgentStatus::Done,
            summary: "PR #142 已完成 · 4 个文件变更".into(),
            updated_at: "8m".into(),
            last_activity_ms: now.saturating_sub(8 * 60 * 1000),
            pinned: true,
            progress: None,
            blocked_prompt: None,
            chat: vec![
                ChatItem::User {
                    id: "g1".into(),
                    text: "修复限流中间件在 IPv6 前缀下的 key 冲突".into(),
                    time: "19:12".into(),
                },
                ChatItem::Tool {
                    id: "g2".into(),
                    name: "Edit".into(),
                    summary: "src/native/deploy.rs".into(),
                    output: Some("规范化 IPv6 /64 网段掩码计算并补充回归测试。".into()),
                    status: ToolStatus::Done,
                    diff_stats: Some((42, 11)),
                    file_id: Some("deploy".into()),
                    diff: None,
                },
                ChatItem::Assistant {
                    id: "g3".into(),
                    text: "PR #142 已完成修复与验证，共变更 4 个文件，所有单测通过。".into(),
                },
            ],
            terminal: vec![
                TermLine { text: "$ cargo test --lib -- ratelimit".into(), tone: TermTone::Green },
                TermLine { text: "running 6 tests ... ok".into(), tone: TermTone::Green },
                TermLine { text: "PR #142 ready for review (4 files changed).".into(), tone: TermTone::Cyan },
            ],
            turn: 3,
            seen_turn: 2,
            active_seq: 0,
            active_client: String::new(),
            is_synced_tab: true,
            machine_id: None,
            terminal_address: None,
            is_live: false,
            transcript_path: None,
            transcript_cursor: None,
            transcript_started_ms: None,
            app_hint: None,
            pid_hint: None,
            transcript_checked: false,
            transcript_status: TranscriptStatus::Pending,
            context_usage: None,
            stale: false,
            created_at_ms: 0,
            cache_hydrated: true,
        },
        AgentSession {
            id: "a3".into(),
            project_badge: "NY".into(),
            badge_color: "#4d9bff".into(),
            title: "claude · mobile-ui".into(),
            machine_name: "devbox".into(),
            cwd: "~/neo-yard/mobile".into(),
            project_cwd: Some("~/neo-yard".into()),
            project_name: Some("neo-yard".into()),
            project_accent: Some("blue".into()),
            custom_tab_title: None,
            status: AgentStatus::Working,
            summary: "正在编写 Liquid Glass 组件…".into(),
            updated_at: "now".into(),
            last_activity_ms: now,
            pinned: false,
            progress: Some(0.68),
            blocked_prompt: None,
            chat: vec![
                ChatItem::User {
                    id: "u1".into(),
                    text: "按 docs/MOBILE_DESIGN.md 搭一套 mock 预览 UI".into(),
                    time: "19:26".into(),
                },
                ChatItem::Thought {
                    id: "u2".into(),
                    duration: "0.8s".into(),
                    text: "先建立主题令牌、GlassSurface、FloatingTabBar 和 ComposeBar，确保暗色 yard-night 与浅色 yard-day 一致。".into(),
                },
                ChatItem::Tool {
                    id: "u3".into(),
                    name: "Edit".into(),
                    summary: "src/views/overlays.rs".into(),
                    output: Some("正在渲染悬浮玻璃胶囊导航与对话面板…".into()),
                    status: ToolStatus::Running,
                    diff_stats: Some((94, 8)),
                    file_id: Some("overlays".into()),
                    diff: None,
                },
            ],
            terminal: vec![
                TermLine { text: "$ nsh run mobile --target web".into(), tone: TermTone::Green },
                TermLine { text: "Building Liquid Glass components...".into(), tone: TermTone::Blue },
                TermLine { text: "✓ GlassSurface / FloatingTabBar ready".into(), tone: TermTone::Cyan },
                TermLine { text: "● Compiling AgentPanel.tsx...".into(), tone: TermTone::Muted },
            ],
            turn: 2,
            seen_turn: 2,
            active_seq: 0,
            active_client: String::new(),
            is_synced_tab: true,
            machine_id: None,
            terminal_address: None,
            is_live: false,
            transcript_path: None,
            transcript_cursor: None,
            transcript_started_ms: None,
            app_hint: None,
            pid_hint: None,
            transcript_checked: false,
            transcript_status: TranscriptStatus::Pending,
            context_usage: None,
            stale: false,
            created_at_ms: 0,
            cache_hydrated: true,
        },
        AgentSession {
            id: "a4".into(),
            project_badge: "AS".into(),
            badge_color: "#a78bfa".into(),
            title: "opencode · web-admin".into(),
            machine_name: "server-vm".into(),
            cwd: "~/web-admin".into(),
            project_cwd: Some("~/web-admin".into()),
            project_name: Some("web-admin".into()),
            project_accent: Some("violet".into()),
            custom_tab_title: None,
            status: AgentStatus::Working,
            summary: "运行 pnpm build 中…".into(),
            updated_at: "1m".into(),
            last_activity_ms: now.saturating_sub(60 * 1000),
            pinned: false,
            progress: Some(0.42),
            blocked_prompt: None,
            chat: vec![
                ChatItem::User {
                    id: "w1".into(),
                    text: "检查生产构建体积并优化首屏分包".into(),
                    time: "19:24".into(),
                },
                ChatItem::Tool {
                    id: "w2".into(),
                    name: "Bash".into(),
                    summary: "pnpm build --analyze".into(),
                    output: Some("正在打包 vendor chunks…".into()),
                    status: ToolStatus::Running,
                    diff_stats: None,
                    file_id: None,
                    diff: None,
                },
            ],
            terminal: vec![
                TermLine { text: "$ pnpm build --analyze".into(), tone: TermTone::Green },
                TermLine { text: "vite v6.2.1 building for production...".into(), tone: TermTone::Muted },
                TermLine { text: "transforming (1482 modules)".into(), tone: TermTone::Blue },
            ],
            turn: 1,
            seen_turn: 1,
            active_seq: 0,
            active_client: String::new(),
            is_synced_tab: true,
            machine_id: None,
            terminal_address: None,
            is_live: false,
            transcript_path: None,
            transcript_cursor: None,
            transcript_started_ms: None,
            app_hint: None,
            pid_hint: None,
            transcript_checked: false,
            transcript_status: TranscriptStatus::Pending,
            context_usage: None,
            stale: false,
            created_at_ms: 0,
            cache_hydrated: true,
        },
        AgentSession {
            id: "a5".into(),
            project_badge: "NY".into(),
            badge_color: "#6e7b8f".into(),
            title: "pwsh · local-dev".into(),
            machine_name: "devbox".into(),
            cwd: "~/neo-yard".into(),
            project_cwd: Some("~/neo-yard".into()),
            project_name: Some("neo-yard".into()),
            project_accent: Some("blue".into()),
            custom_tab_title: None,
            status: AgentStatus::Idle,
            summary: "idle".into(),
            updated_at: "18m".into(),
            last_activity_ms: now.saturating_sub(18 * 60 * 1000),
            pinned: false,
            progress: None,
            blocked_prompt: None,
            chat: vec![ChatItem::Assistant {
                id: "p1".into(),
                text: "当前终端空闲，可直接输入命令或切换至「终端」模式交互。".into(),
            }],
            terminal: vec![
                TermLine { text: "PS ~/neo-yard> git status --short".into(), tone: TermTone::Muted },
                TermLine { text: "clean working tree".into(), tone: TermTone::Green },
            ],
            turn: 0,
            seen_turn: 0,
            active_seq: 0,
            active_client: String::new(),
            is_synced_tab: true,
            machine_id: None,
            terminal_address: None,
            is_live: false,
            transcript_path: None,
            transcript_cursor: None,
            transcript_started_ms: None,
            app_hint: None,
            pid_hint: None,
            transcript_checked: false,
            transcript_status: TranscriptStatus::Pending,
            context_usage: None,
            stale: false,
            created_at_ms: 0,
            cache_hydrated: true,
        },
    ]
}

pub fn initial_changed_files() -> Vec<ChangedFile> {
    vec![
        ChangedFile {
            id: "hc_updater".into(),
            name: "hc_updater.rs".into(),
            path: "src/native/hc_updater.rs".into(),
            lang: "Rust".into(),
            status: 'A',
            added: 186,
            removed: 0,
            staged: false,
            lines: vec![
                DiffLine { old_no: Some(42), new_no: Some(42), kind: DiffLineKind::Ctx, text: "pub fn core_releases_url() -> String {".into() },
                DiffLine { old_no: Some(43), new_no: None, kind: DiffLineKind::Del, text: "    \"https://example.com\".to_owned()".into() },
                DiffLine { old_no: None, new_no: Some(43), kind: DiffLineKind::Add, text: "    std::env::var(\"HERDR_CORE_RELEASES_URL\")".into() },
                DiffLine { old_no: None, new_no: Some(44), kind: DiffLineKind::Add, text: "        .unwrap_or_else(|_| \"https://releases.herdr.dev\".into())".into() },
                DiffLine { old_no: Some(44), new_no: Some(45), kind: DiffLineKind::Ctx, text: "}".into() },
                DiffLine { old_no: Some(45), new_no: Some(46), kind: DiffLineKind::Ctx, text: String::new() },
                DiffLine { old_no: Some(46), new_no: Some(47), kind: DiffLineKind::Ctx, text: "pub fn update_remote_machine(name: &str) -> Result<String, String> {".into() },
                DiffLine { old_no: None, new_no: Some(48), kind: DiffLineKind::Add, text: "    hc_command(&bin).args([\"machine\", \"update\", name, \"--json\"])".into() },
                DiffLine { old_no: None, new_no: Some(49), kind: DiffLineKind::Add, text: "        .output().map_err(|e| format!(\"failed: {e}\"))".into() },
                DiffLine { old_no: Some(47), new_no: Some(50), kind: DiffLineKind::Ctx, text: "}".into() },
            ],
        },
        ChangedFile {
            id: "deploy".into(),
            name: "deploy.rs".into(),
            path: "src/native/deploy.rs".into(),
            lang: "Rust".into(),
            status: 'M',
            added: 42,
            removed: 11,
            staged: true,
            lines: vec![
                DiffLine { old_no: Some(370), new_no: Some(370), kind: DiffLineKind::Ctx, text: "pub fn verify_hc_binary(bin: &Path) -> Option<String> {".into() },
                DiffLine { old_no: Some(371), new_no: None, kind: DiffLineKind::Del, text: "    bin.is_file().then(|| \"unknown\".into())".into() },
                DiffLine { old_no: None, new_no: Some(371), kind: DiffLineKind::Add, text: "    let out = cmd.arg(\"--version\").output().ok()?;".into() },
                DiffLine { old_no: None, new_no: Some(372), kind: DiffLineKind::Add, text: "    let line = String::from_utf8_lossy(&out.stdout);".into() },
                DiffLine { old_no: None, new_no: Some(373), kind: DiffLineKind::Add, text: "    line.trim().strip_prefix(\"hc \").map(str::to_owned)".into() },
                DiffLine { old_no: Some(372), new_no: Some(374), kind: DiffLineKind::Ctx, text: "}".into() },
            ],
        },
        ChangedFile {
            id: "overlays".into(),
            name: "overlays.rs".into(),
            path: "src/views/overlays.rs".into(),
            lang: "Rust".into(),
            status: 'M',
            added: 94,
            removed: 8,
            staged: false,
            lines: vec![
                DiffLine { old_no: Some(1612), new_no: Some(1612), kind: DiffLineKind::Ctx, text: ".child(update_settings_card(state))".into() },
                DiffLine { old_no: None, new_no: Some(1613), kind: DiffLineKind::Add, text: ".child(herdr_core_settings_card(state))".into() },
                DiffLine { old_no: Some(1613), new_no: Some(1614), kind: DiffLineKind::Ctx, text: ".child(text(settings_path_string()))".into() },
            ],
        },
        ChangedFile {
            id: "fsops".into(),
            name: "fsops.zig".into(),
            path: "tools/common/fsops.zig".into(),
            lang: "Zig".into(),
            status: 'M',
            added: 4,
            removed: 0,
            staged: false,
            lines: vec![
                DiffLine { old_no: Some(64), new_no: Some(64), kind: DiffLineKind::Ctx, text: "pub fn isProgramRootFile(name: []const u8) bool {".into() },
                DiffLine { old_no: Some(65), new_no: Some(65), kind: DiffLineKind::Ctx, text: "    return std.mem.eql(u8, name, \"Yard.exe\") or".into() },
                DiffLine { old_no: None, new_no: Some(66), kind: DiffLineKind::Add, text: "        std.mem.eql(u8, name, \"dxcompiler.dll\") or".into() },
                DiffLine { old_no: None, new_no: Some(67), kind: DiffLineKind::Add, text: "        std.mem.eql(u8, name, \"dxcompiler.LICENSE-LLVM.txt\") or".into() },
                DiffLine { old_no: None, new_no: Some(68), kind: DiffLineKind::Add, text: "        std.mem.eql(u8, name, \"dxcompiler.LICENSE-MIT.txt\") or".into() },
                DiffLine { old_no: None, new_no: Some(69), kind: DiffLineKind::Add, text: "        std.mem.eql(u8, name, \"dxcompiler.LICENSE-MS.txt\") or".into() },
                DiffLine { old_no: Some(66), new_no: Some(70), kind: DiffLineKind::Ctx, text: "        std.mem.eql(u8, name, \"LICENSE\");".into() },
                DiffLine { old_no: Some(67), new_no: Some(71), kind: DiffLineKind::Ctx, text: "}".into() },
            ],
        },
    ]
}

pub fn repo_files() -> Vec<RepoFileNode> {
    vec![
        RepoFileNode { path: "crates".into(), name: "crates/".into(), depth: 0, is_dir: true, status: None },
        RepoFileNode { path: "crates/yard-core".into(), name: "yard-core/".into(), depth: 1, is_dir: true, status: None },
        RepoFileNode { path: "crates/yard-hc".into(), name: "yard-hc/".into(), depth: 1, is_dir: true, status: None },
        RepoFileNode { path: "crates/yard-backend".into(), name: "yard-backend/".into(), depth: 1, is_dir: true, status: None },
        RepoFileNode { path: "src".into(), name: "src/".into(), depth: 0, is_dir: true, status: None },
        RepoFileNode { path: "src/native/hc_updater.rs".into(), name: "hc_updater.rs".into(), depth: 1, is_dir: false, status: Some('A') },
        RepoFileNode { path: "src/native/deploy.rs".into(), name: "deploy.rs".into(), depth: 1, is_dir: false, status: Some('M') },
        RepoFileNode { path: "src/views/overlays.rs".into(), name: "overlays.rs".into(), depth: 1, is_dir: false, status: Some('M') },
        RepoFileNode { path: "tools/common/fsops.zig".into(), name: "fsops.zig".into(), depth: 0, is_dir: false, status: Some('M') },
        RepoFileNode { path: "docs/MOBILE_DESIGN.md".into(), name: "MOBILE_DESIGN.md".into(), depth: 0, is_dir: false, status: None },
        RepoFileNode { path: "docs/MOBILE_PLAN.md".into(), name: "MOBILE_PLAN.md".into(), depth: 0, is_dir: false, status: None },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_cli_kind_and_model_commands_match_official_cli_forms() {
        assert_eq!(AgentCliKind::from_hint(Some("claude")), Some(AgentCliKind::Claude));
        assert_eq!(
            AgentCliKind::from_hint(Some("claude-code")),
            Some(AgentCliKind::Claude)
        );
        assert_eq!(AgentCliKind::from_hint(Some("codex")), Some(AgentCliKind::Codex));
        assert_eq!(AgentCliKind::from_hint(Some("pi")), Some(AgentCliKind::Pi));
        assert_eq!(
            AgentCliKind::from_hint(Some("opencode")),
            Some(AgentCliKind::OpenCode)
        );
        assert_eq!(AgentCliKind::from_hint(Some("agy")), Some(AgentCliKind::Antigravity));
        assert_eq!(
            AgentCliKind::from_hint(Some("antigravity")),
            Some(AgentCliKind::Antigravity)
        );
        assert_eq!(AgentCliKind::from_hint(Some("pwsh.exe")), None);
        assert_eq!(AgentCliKind::from_hint(Some("pig")), None);

        assert_eq!(AgentCliKind::Claude.picker_command(), "/model");
        assert_eq!(AgentCliKind::Codex.picker_command(), "/model");
        assert_eq!(AgentCliKind::Pi.picker_command(), "/model");
        assert_eq!(AgentCliKind::Antigravity.picker_command(), "/model");
        assert_eq!(AgentCliKind::OpenCode.picker_command(), "/models");

        assert_eq!(
            build_direct_model_command(AgentCliKind::Claude, " sonnet "),
            Some("/model sonnet".to_owned())
        );
        assert_eq!(
            build_direct_model_command(AgentCliKind::Pi, "openai/gpt-4o:high"),
            Some("/model openai/gpt-4o:high".to_owned())
        );
        assert_eq!(
            build_direct_model_command(AgentCliKind::Codex, "gpt-5.4 --reasoning=high"),
            Some("/model gpt-5.4 --reasoning=high".to_owned())
        );
        assert_eq!(
            build_direct_model_command(AgentCliKind::OpenCode, "x/y"),
            None
        );
        assert_eq!(build_direct_model_command(AgentCliKind::Claude, "   "), None);
        assert_eq!(
            build_direct_model_command(AgentCliKind::Claude, "sonnet\nrm"),
            None
        );
    }

    #[test]
    fn agent_model_list_parsers_handle_official_cli_outputs() {
        let pi = "provider     model             context  max-out  thinking  images\n\
                  magpie       group/dsf4.1      1.0M     232K     yes       yes\n\
                  openai-codex gpt-5.4           272K     128K     yes       no\n\
                  Only showing models from configured providers.\n";
        let pi_models = parse_agent_models(AgentCliKind::Pi, pi);
        assert_eq!(pi_models.len(), 2);
        assert_eq!(pi_models[0].id, "magpie/group/dsf4.1");
        assert_eq!(pi_models[0].label, "group/dsf4.1");
        assert!(pi_models[0].detail.contains("magpie"));
        assert_eq!(pi_models[0].context_tokens, Some(1_000_000));
        assert_eq!(pi_models[1].id, "openai-codex/gpt-5.4");
        assert_eq!(pi_models[1].context_tokens, Some(272_000));
        assert_eq!(
            resolve_model_context_window(&pi_models, "group/dsf4.1"),
            Some(1_000_000)
        );
        assert_eq!(
            resolve_model_context_window(&pi_models, "gpt-5.4"),
            Some(272_000)
        );

        let opencode = "magpie-group/dsf4.1\nopencode/big-pickle\nError: no provider\n";
        let oc = parse_agent_models(AgentCliKind::OpenCode, opencode);
        assert_eq!(
            oc.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["magpie-group/dsf4.1", "opencode/big-pickle"]
        );

        let agy = "Fetching available models...\n\
                   gemini-4-neon-high\tGemini Neon (High)\n\
                   claude-opus-5-5-low\tClaude Opus 5.5 (Low)\n";
        let agy_models = parse_agent_models(AgentCliKind::Antigravity, agy);
        assert_eq!(agy_models.len(), 2);
        assert_eq!(agy_models[0].id, "gemini-4-neon-high");
        assert_eq!(agy_models[0].label, "Gemini Neon (High)");

        let codex = r#"{"models":[{"slug":"gpt-5.4","display_name":"GPT-5.4","context_window":272000},{"slug":"gpt-hidden","visibility":"hide"},{"slug":"gpt-6-sol"}]}"#;
        let cx = parse_agent_models(AgentCliKind::Codex, codex);
        assert_eq!(
            cx.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["gpt-5.4", "gpt-6-sol"]
        );
        assert_eq!(cx[0].label, "GPT-5.4");
        assert_eq!(cx[0].context_tokens, Some(272_000));
        assert_eq!(parse_context_window_label("262.1K"), Some(262_100));
        assert_eq!(parse_context_window_label("1M"), Some(1_000_000));
        assert_eq!(parse_context_window_label("bogus"), None);

        let claude = parse_agent_models(AgentCliKind::Claude, "");
        assert!(claude.iter().any(|m| m.id == "sonnet"));
        assert!(claude.iter().any(|m| m.id == "opus"));
    }

    #[test]
    fn context_token_formatting_and_cli_compact_commands() {
        assert_eq!(format_tokens_compact(850), "850");
        assert_eq!(format_tokens_compact(1_240), "1.2k");
        assert_eq!(format_tokens_compact(84_200), "84k");
        assert_eq!(format_tokens_compact(1_250_000), "1.3m");

        let claude_compact = AgentCliKind::Claude.compact_command().expect("claude compact");
        assert_eq!(build_compact_command(claude_compact, ""), Some("/compact".into()));
        assert_eq!(
            build_compact_command(claude_compact, "keep diff"),
            Some("/compact keep diff".into())
        );
        assert_eq!(build_compact_command(claude_compact, "bad\nline"), None);

        let codex_compact = AgentCliKind::Codex.compact_command().expect("codex compact");
        assert_eq!(build_compact_command(codex_compact, "ignored"), Some("/compact".into()));
        let claude_specs = slash_command_suggestions(Some(AgentCliKind::Claude), "/com");
        assert_eq!(claude_specs.len(), 1);
        assert_eq!(claude_specs[0].command, "/compact");
        assert_eq!(claude_specs[0].accepts_arg, true);
        assert_eq!(
            slash_command_fill_text(&claude_specs[0]),
            "/compact "
        );
        let codex_specs = slash_command_suggestions(Some(AgentCliKind::Codex), "/com");
        assert_eq!(codex_specs[0].command, "/compact");
        assert_eq!(slash_command_fill_text(&codex_specs[0]), "/compact");
        assert!(slash_command_suggestions(Some(AgentCliKind::Claude), "hello").is_empty());
        assert!(slash_command_suggestions(Some(AgentCliKind::Claude), "/compact focus").is_empty());
        assert!(slash_command_suggestions(None, "/com").is_empty());
        assert!(slash_command_suggestions(Some(AgentCliKind::Claude), "/").iter().any(|s| s.command == "/compact"));
        assert!(slash_command_suggestions(Some(AgentCliKind::Claude), "/").iter().any(|s| s.command == "/model"));
        assert!(AgentCliKind::Antigravity.compact_command().is_none());
    }

    #[test]
    fn synced_tabs_drive_quick_strip_and_other_sessions_archive() {
        let mut list = initial_agents();
        // a1/a3/a5 are synced neo-yard tabs; a2/a4 are other synced tabs.
        list[0].created_at_ms = 200;
        list[2].created_at_ms = 100;
        list[4].created_at_ms = 300;
        list[1].is_synced_tab = false;
        list[4].is_synced_tab = false;
        list[4].last_activity_ms = now_epoch_ms();
        let tabs = project_tabs_for_session(&list, &list[0]);
        let ids: Vec<&str> = tabs.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["a3", "a1"]);
        let now = now_epoch_ms();
        assert!(is_archived_session(&list[1], now));
        assert!(is_archived_session(&list[4], now));
        assert!(!is_archived_session(&list[0], now));
    }

    #[test]
    fn project_tabs_group_by_project_cwd_and_keep_stable_order() {
        let mut list = initial_agents();
        // Make a1/a3/a5 share neo-yard with different cwds (simulating `cd` into mobile/).
        list[0].created_at_ms = 200;
        list[2].created_at_ms = 100;
        list[4].created_at_ms = 300;
        let tabs = project_tabs_for_session(&list, &list[0]);
        let ids: Vec<&str> = tabs.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["a3", "a1", "a5"]);

        let mut renamed = list[0].clone();
        renamed.custom_tab_title = Some("修复同步".into());
        assert_eq!(short_tab_label(&renamed), "修复同步");
        assert_eq!(short_tab_label(&list[0]), "yard-hc");

        assert_eq!(
            single_line_status_text(&SessionDisplayState::Working, Some("运行中")),
            "正在工作 · 执行中"
        );
        assert_eq!(
            single_line_status_text(&SessionDisplayState::Working, Some("运行 cargo test")),
            "正在工作 · 运行 cargo test"
        );
        assert_eq!(
            single_line_status_text(
                &SessionDisplayState::Reconnecting {
                    machine_id: "vps".into(),
                    host: "vps".into()
                },
                None
            ),
            "正在重连 vps…"
        );
        assert_eq!(
            single_line_status_text(
                &SessionDisplayState::OfflineCached {
                    machine_id: "vps".into(),
                    host: "vps".into(),
                    error: None
                },
                None
            ),
            "vps 离线 · 只读缓存"
        );
    }

    #[test]
    fn working_activity_reports_running_tool_thought_and_fallbacks() {
        let thought_no_dur = vec![ChatItem::Thought {
            id: "t1".into(),
            text: "analyzing".into(),
            duration: String::new(),
        }];
        assert_eq!(working_activity_text(&thought_no_dur, Some("运行中")), "思考中…");

        let thought_with_dur = vec![ChatItem::Thought {
            id: "t2".into(),
            text: "analyzing".into(),
            duration: "2.4s".into(),
        }];
        assert_eq!(
            working_activity_text(&thought_with_dur, Some("运行中")),
            "思考中 · 2.4s"
        );

        let running_tool = vec![
            ChatItem::Tool {
                id: "c1".into(),
                name: "Bash".into(),
                summary: "cargo test".into(),
                output: None,
                status: ToolStatus::Running,
                diff_stats: None,
                file_id: None,
                diff: None,
            },
            ChatItem::Thought {
                id: "t3".into(),
                text: "waiting".into(),
                duration: String::new(),
            },
        ];
        assert_eq!(
            working_activity_text(&running_tool, Some("运行中")),
            "正在执行 · Bash"
        );

        let assistant_done = vec![ChatItem::Assistant {
            id: "a1".into(),
            text: "hi".into(),
        }];
        assert_eq!(
            working_activity_text(&assistant_done, Some("运行 cargo test")),
            "运行 cargo test"
        );
        assert_eq!(
            working_activity_text(&assistant_done, Some("运行中")),
            "回复中…"
        );
        assert_eq!(
            single_line_session_status_text(&SessionDisplayState::Working, &thought_no_dur, None),
            "思考中…"
        );
    }

    #[test]
    fn card_title_project_and_summary_deduplicate_cleanly() {
        let mut s = initial_agents().into_iter().next().expect("agent");
        s.project_name = Some("neo-yard".into());
        s.title = "claude · neo-yard".into();
        s.summary = "运行中".into();
        assert_eq!(
            s.card_title_and_project(),
            ("claude".to_owned(), Some("neo-yard".to_owned()))
        );
        assert_eq!(s.meaningful_summary(), None);

        s.title = "修复重连延迟".into();
        s.summary = "正在执行 cargo test".into();
        assert_eq!(
            s.card_title_and_project(),
            ("修复重连延迟".to_owned(), Some("neo-yard".to_owned()))
        );
        assert_eq!(
            s.meaningful_summary().as_deref(),
            Some("正在执行 cargo test")
        );

        s.project_name = None;
        s.project_cwd = None;
        s.cwd = "/Users/dev/api-gateway/".into();
        s.title = "api-gateway".into();
        s.summary = "api-gateway".into();
        assert_eq!(s.display_project_name().as_deref(), Some("api-gateway"));
        assert_eq!(s.card_title_and_project(), ("api-gateway".to_owned(), None));
        assert_eq!(s.meaningful_summary(), None);
    }
}
