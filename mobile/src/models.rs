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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentStatus {
    Blocked,
    Done,
    Working,
    Idle,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolStatus {
    Running,
    Done,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThemePref {
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InterfaceStyle {
    Glass,
    Classic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BgStyle {
    Native,
    Aurora,
    Ocean,
    Sunset,
    Graphite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotionMode {
    Fluid,
    Snappy,
    Off,
}

#[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, PartialEq)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TermTone {
    Default,
    Green,
    Blue,
    Cyan,
    Amber,
    Muted,
    Red,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TermLine {
    pub text: String,
    pub tone: TermTone,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentSession {
    pub id: String,
    pub project_badge: String,
    pub badge_color: String,
    pub title: String,
    pub machine_name: String,
    pub cwd: String,
    pub status: AgentStatus,
    pub summary: String,
    pub updated_at: String,
    pub pinned: bool,
    pub progress: Option<f32>,
    pub blocked_prompt: Option<String>,
    pub chat: Vec<ChatItem>,
    pub terminal: Vec<TermLine>,
    pub turn: u32,
    pub seen_turn: u32,
    /// Origin fields. Demo preview sessions leave these empty / `is_live = false`.
    pub machine_id: Option<String>,
    pub terminal_address: Option<String>,
    pub is_live: bool,
    pub transcript_path: Option<String>,
    pub transcript_cursor: Option<yard_core::TranscriptCursor>,
    pub app_hint: Option<String>,
    pub pid_hint: Option<u32>,
    /// True after the initial transcript.match attempt completed (found or not).
    pub transcript_checked: bool,
}

/// Sort sessions for display: live remote sessions first, then pinned ones.
pub fn sort_agent_sessions(mut list: Vec<AgentSession>) -> Vec<AgentSession> {
    list.sort_by(|a, b| {
        b.is_live
            .cmp(&a.is_live)
            .then_with(|| b.pinned.cmp(&a.pinned))
    });
    list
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
    vec![
        AgentSession {
            id: "a1".into(),
            project_badge: "NY".into(),
            badge_color: "#4d9bff".into(),
            title: "claude · yard-hc".into(),
            machine_name: "devbox".into(),
            cwd: "~/neo-yard".into(),
            status: AgentStatus::Blocked,
            summary: "需要确认执行 git push origin main".into(),
            updated_at: "2m".into(),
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
                },
                ChatItem::Tool {
                    id: "m4".into(),
                    name: "Edit".into(),
                    summary: "src/native/hc_updater.rs".into(),
                    output: Some("新增 check_latest()、update_local()、update_remote_machine() 及 semver 对比单测。".into()),
                    status: ToolStatus::Done,
                    diff_stats: Some((186, 0)),
                    file_id: Some("hc_updater".into()),
                },
                ChatItem::Tool {
                    id: "m5".into(),
                    name: "Bash".into(),
                    summary: "cargo test --lib -- hc_updater".into(),
                    output: Some("test result: ok. 2 passed; 0 failed; 0 ignored; finished in 0.00s".into()),
                    status: ToolStatus::Done,
                    diff_stats: None,
                    file_id: None,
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
            machine_id: None,
            terminal_address: None,
            is_live: false,
            transcript_path: None,
            transcript_cursor: None,
            app_hint: None,
            pid_hint: None,
            transcript_checked: false,
        },
        AgentSession {
            id: "a2".into(),
            project_badge: "GW".into(),
            badge_color: "#34c772".into(),
            title: "codex · api-gateway".into(),
            machine_name: "server-vm".into(),
            cwd: "~/api-gateway".into(),
            status: AgentStatus::Done,
            summary: "PR #142 已完成 · 4 个文件变更".into(),
            updated_at: "8m".into(),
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
            machine_id: None,
            terminal_address: None,
            is_live: false,
            transcript_path: None,
            transcript_cursor: None,
            app_hint: None,
            pid_hint: None,
            transcript_checked: false,
        },
        AgentSession {
            id: "a3".into(),
            project_badge: "NY".into(),
            badge_color: "#4d9bff".into(),
            title: "claude · mobile-ui".into(),
            machine_name: "devbox".into(),
            cwd: "~/neo-yard/mobile".into(),
            status: AgentStatus::Working,
            summary: "正在编写 Liquid Glass 组件…".into(),
            updated_at: "now".into(),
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
            machine_id: None,
            terminal_address: None,
            is_live: false,
            transcript_path: None,
            transcript_cursor: None,
            app_hint: None,
            pid_hint: None,
            transcript_checked: false,
        },
        AgentSession {
            id: "a4".into(),
            project_badge: "AS".into(),
            badge_color: "#a78bfa".into(),
            title: "opencode · web-admin".into(),
            machine_name: "server-vm".into(),
            cwd: "~/web-admin".into(),
            status: AgentStatus::Working,
            summary: "运行 pnpm build 中…".into(),
            updated_at: "1m".into(),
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
                },
            ],
            terminal: vec![
                TermLine { text: "$ pnpm build --analyze".into(), tone: TermTone::Green },
                TermLine { text: "vite v6.2.1 building for production...".into(), tone: TermTone::Muted },
                TermLine { text: "transforming (1482 modules)".into(), tone: TermTone::Blue },
            ],
            turn: 1,
            seen_turn: 1,
            machine_id: None,
            terminal_address: None,
            is_live: false,
            transcript_path: None,
            transcript_cursor: None,
            app_hint: None,
            pid_hint: None,
            transcript_checked: false,
        },
        AgentSession {
            id: "a5".into(),
            project_badge: "NY".into(),
            badge_color: "#6e7b8f".into(),
            title: "pwsh · local-dev".into(),
            machine_name: "devbox".into(),
            cwd: "~/neo-yard".into(),
            status: AgentStatus::Idle,
            summary: "idle".into(),
            updated_at: "18m".into(),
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
            machine_id: None,
            terminal_address: None,
            is_live: false,
            transcript_path: None,
            transcript_cursor: None,
            app_hint: None,
            pid_hint: None,
            transcript_checked: false,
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
