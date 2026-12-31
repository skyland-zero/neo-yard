# neo-yard 移动端（Android）技术方案 — 方案 1（零侵入混合双模）

> 状态：方案定稿（待进入 Phase 0 实现）
> 更新日期：2026-12-30
> 关联设计稿：[MOBILE_DESIGN.md](MOBILE_DESIGN.md)
> 核心原则：**不魔改 `herdr-core`、不侵入 Agent 本身、不用 ACP、SSH 直连无中转、同仓 TS/TSX UI + Rust 核心复用**

---

## 1. 架构总览

手机端与桌面端**完全共享同一批 `herdr-core` (`hc`) 终端会话**，不维护第二套 Agent 守护进程：

```text
┌─────────────────── Android（neo-yard/mobile）───────────────────┐
│  TS/TSX UI（NSH 0.11.1 · Liquid Glass）                         │
│   ├─ Inbox（收件箱）   ├─ 对话面板 [对话 | 终端]（默认对话）     │
│   ├─ 代码 / Git Diff   └─ 主机管理 + 添加 SSH 主机（Ed25519 公钥）│
├─────────────────────────────────────────────────────────────────┤
│  mobile/rust（薄 NSH Rust 模块，零序列化/类型化调用）             │
│   ├─ keys.rs        本机 Ed25519 密钥对（Android Keystore 加密） │
│   ├─ ssh.rs         russh 直连池 + TOFU 指纹校验 + 断线自动重连   │
│   ├─ hc_client.rs   复用 yard-hc（走 russh exec: hc connect）    │
│   ├─ backend.rs     复用 yard-backend（走 russh exec: yard-agent）│
│   └─ term_view.rs   复用 yard-vt（Phase 0 验证 Zig Android 编译）│
└──────────────┬────────────────────────────────┬─────────────────┘
               │ SSH exec 通道 1（PTY/状态/控制） │ SSH exec 通道 2（旁路 JSON-RPC）
               ▼                                ▼
┌──────────────────── 远端主机（Linux / Windows）──────────────────┐
│  herdr-core (`hc connect`)        yard-agent（单文件伴生后端）    │
│   ├─ 常驻终端与 Agent 进程         ├─ 文件树 / Git Diff / 搜索    │
│   ├─ OSC 7501 状态与 turn          ├─ 只读 tail 原生 .jsonl 日志  │
│   ├─ herdr.seen / herdr.pinned     ├─ 图片接收（或走 hc put）     │
│   └─ send / keys / interrupt / put └─（可选）Hooks 审批桥接       │
└─────────────────────────────────────────────────────────────────┘
```

### 为什么选方案 1？
1. **对 Agent 零侵入**：默认不改二进制、不包 wrapper、不改启动参数、不改环境变量、不改 Agent 配置文件。
2. **桌面与手机天然同会话**：电脑终端里跑着的 `claude` / `codex`，打开手机直接呈现干净的对话卡片流；遇到 TUI 交互菜单或 shell，右上角一键切回真实终端。
3. **不用 ACP**：保留各家原始输出细节（thinking、tool_use、tool_result、patch/diff、token usage），不被最低公分母协议拍平。
4. **复用最大化**：直接复用 [yard-core](file:///D:/Coding/neo-yard/crates/yard-core)、[yard-hc](file:///D:/Coding/neo-yard/crates/yard-hc)、[yard-backend](file:///D:/Coding/neo-yard/crates/yard-backend)、[yard-vt](file:///D:/Coding/neo-yard/crates/yard-vt) 与 [theme.json](file:///D:/Coding/neo-yard/theme.json)。

---

## 2. 零侵入「默认对话面板」实现机制

### 2.1 读链路（只读旁路 tail 原生会话日志）

在 [yard-agent](file:///D:/Coding/neo-yard/crates/yard-agent) / [yard-backend](file:///D:/Coding/neo-yard/crates/yard-backend) 新增 `transcript.*` 只读 RPC，把各家落盘的 `.jsonl` 实时归一化为统一事件流：

| Agent | 原生会话文件路径（只读） | 解析策略 |
| --- | --- | --- |
| **Claude Code** | `~/.claude/projects/<encoded-cwd>/*.jsonl` | 逐行解析 `user` / `assistant` / `system`，拆分文本、thinking、tool_use、tool_result、token usage |
| **Codex CLI** | `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl`（默认 `~/.codex/sessions/...`） | 解析 `session_meta`、回合消息、命令/文件变更（`apply_patch` / `FileChange`） |
| **OpenCode** | 内置存储 / 原生导出接口（二期接入） | 映射为同款结构化事件 |
| **其他任意 CLI** | 无 `.jsonl` 时自动降级 | 退回 `hc terminal.read` 纯文本卡片，或直接进入终端视图 |

### 2.2 统一归一化事件 Schema（稳定 ID，防流式闪烁）

```rust
pub struct ChatItem {
    pub id: String,              // 基于原生消息/tool_use id 生成，增量更新不闪烁
    pub seq: u64,                // 会话内单调递增序号，支持断线按 last_seq 补齐
    pub ts_ms: Option<u64>,
    pub kind: ChatItemKind,
}

pub enum ChatItemKind {
    UserMessage { text: String, attachments: Vec<String> },
    AssistantText { markdown: String, streaming: bool },
    Thought { text: String, duration_ms: Option<u64> },
    ToolCall {
        name: String,            // Read / Edit / Bash / ...
        summary: String,         // 文件路径或命令行摘要
        input_preview: Option<String>,
        output_preview: Option<String>,
        status: ToolStatus,      // Running / Done / Error
        diff_stats: Option<(u32, u32)>,
        file_path: Option<String>,
    },
    SystemNote { text: String },
    RawFallback { text: String }, // 未知 block 或无 jsonl 时的容错降级
}
```

### 2.3 终端 ↔ `.jsonl` 关联策略（纯外部只读探测）

当手机打开某个 `hc` 终端会话（已知 `address`、`cwd`、`pid`/前景进程、`app`、启动时间）：
1. **优先精确匹配**：Linux 上只读检查目标进程（或子进程）`/proc/<pid>/fd` 打开的 `.jsonl` 句柄（如有）。
2. **启发式匹配**：按编码后的 `cwd` 目录过滤候选 `.jsonl`，结合 `mtime` 紧邻终端启动/最近活动时间打分。
3. **唯一性兜底**：若同一目录同时运行 2 个同款 Agent 且无法唯一确定，顶栏提示用户手动切换候选会话文件，或直接切回 `终端` 视图。

### 2.4 写链路（100% 走 `herdr-core` 标准 API）

| 用户动作 | 底层调用 | 说明 |
| --- | --- | --- |
| 发送回复/新任务 | `hc terminal.send` | 自动粘贴 + 回车，遵循 `draft_wait`，保护未发送草稿 |
| 停止当前生成 | `hc terminal.interrupt` | 对报告状态的 Agent 发 `esc`，否则 `ctrl+c` |
| 上传照片/截图 | `hc terminal.put`（或 `yard-agent`） | 上传至远端临时目录，自动把路径插入输入框 |
| 响应 `blocked` 确认 | `hc terminal.keys` | 快捷按钮：`允许 (y)`、`拒绝 (n)`、`回车`、`切到终端` |
| 已读 / 置顶同步 | `hc terminal.label` | 写 `herdr.seen=<turn>`、`herdr.pinned=1`，与桌面及 Herdr 官方 App 同步 |

### 2.5 可选增强：Claude Code Hooks（默认关闭，用户显式开启）

- 默认 **不写入** 任何 Agent 配置文件，仅用 `OSC 7501` `blocked` + `y`/`n`/`切到终端` 快捷条即可完整工作。
- 若用户在设置中**手动开启**「结构化权限确认卡片」，才向 `~/.claude/settings.json` 追加带唯一标识的官方 `PermissionRequest` / `PreToolUse` hook，将审批请求发往 `yard-agent` 本地 Unix socket；关闭开关时完整移除该条配置。

### 2.6 解析容错约定
- 所有 `.jsonl` 反序列化必须容忍新增/缺失字段，绝不因 CLI 小版本变化 panic。
- 未知 content block 渲染为可折叠 `RawFallback`，保证关键信息不丢失。
- 仅增量读取文件末尾新增字节（跟踪 `offset` + `inode`/首行指纹以处理文件轮转/截断）。

---

## 3. SSH 直连与本机公钥配对设计

对齐 Herdr 官方 App 体验：**零账号、零中转服务器、设备专属 Ed25519 密钥对**。

1. **密钥生成与存储**（`mobile/rust/src/keys.rs`）：
   - 首次启动自动生成 Ed25519 密钥对，格式为标准 OpenSSH 公钥：`ssh-ed25519 AAAA... yard@android`。
   - 私钥通过 **Android Keystore**（硬件/系统级加密密钥包装）加密保存，永不明文落盘、永不离开设备。
   - UI 提供一键 `复制公钥`；`重新生成` 藏在「设置 → SSH 身份密钥」中并需要二次确认弹框。
2. **添加主机流程**（详见 [03-add-ssh-host-dark.jpg](assets/mobile/03-add-ssh-host-dark.jpg)）：
   - 必填：`SSH 地址`（IP / 域名 / Tailscale，自动识别粘贴 `user@host:port`）、`端口`（默认 `22`）、`用户名`（默认 `root`）。
   - 高级（默认折叠）：自定义显示别名、主机指纹（**TOFU**：首次连接记录 SHA-256 指纹，后续变更强警告阻断，支持手动重置信任）。
3. **验证与引导**：
   - 点击 `连接并验证主机` → `russh` 握手并鉴权 → 探测 `hc`（若缺失，提示一键推送随包/上游 `herdr-core`）→ 探测 `yard-agent`（缺失或版本不匹配时一键推送）→ 成功后写入主机列表并打开 `events.subscribe`。
4. **断线韧性**：
   - 监听网络变化与前后台切换（Wi-Fi ↔ 5G / 锁屏恢复），指数退避自动重连 `russh` → 重新订阅 `events.subscribe` → 对话面板按 `last_seq` 增量补齐 `.jsonl`、终端按 `terminal.attach` 重挂接，远端任务全程不断。

---

## 4. 共享 Rust crate 最小改造清单

| Crate | 改造内容 | 桌面影响 |
| --- | --- | --- |
| `crates/yard-hc` | 把 `HcClient` 底层 IO 抽为 `Box<dyn Read + Send>` / `Box<dyn Write + Send>`（或 `HcTransport` trait），桌面保留 `Command::new("hc") connect`，移动端新增 `from_io(...)` 接 `russh` channel | 零行为变化 |
| `crates/yard-backend` | 同样抽象 `StdioAgentBackend` 传输层；新增 `transcript` 模块（`list_candidates` / `tail_events` / 只读 JSONL 归一化解析器 + 单元测试） | 桌面以后也可直接复用对话面板 |
| `crates/yard-agent` | 暴露 `transcript.match`、`transcript.tail` 两个只读 JSON-RPC 方法；可选 `hook.bridge`（默认关闭） | 二进制体积增幅极小 |
| `crates/yard-vt` | Phase 0 验证 Zig 交叉编译 `aarch64-linux-android`；若受阻，移动端终端视图暂用 `nsh-base` 自带 `term`（`vte`）兜底 | 桌面零改动 |

---

## 5. 目录规划（同仓库）

```text
neo-yard/
├── crates/
│   ├── yard-core/               # 共享类型（补 ChatItem / Transcript 事件定义）
│   ├── yard-hc/                 # 抽象 transport trait（兼容 russh）
│   ├── yard-backend/            # 抽象 transport trait + transcript 只读解析
│   ├── yard-agent/              # 新增 transcript.* 只读 RPC
│   └── yard-vt/                 # Phase 0 验证 Android 目标交叉编译
├── src/                         # 桌面端纯 Rust 应用（零回归）
├── mobile/                      # 新增：Android 端（NSH TSX UI + Rust 桥接）
│   ├── nsh.json                 # android.minSdk=26, abi=arm64-v8a
│   ├── theme.json               # 复用根 theme.json 色彩与圆角
│   ├── rust/
│   │   ├── Cargo.toml           # 依赖 yard-* + russh + Keystore 桥接
│   │   └── src/
│   │       ├── keys.rs          # Ed25519 生成 / 读取 / 重新生成
│   │       ├── ssh.rs           # russh 连接池 / TOFU / 重连
│   │       ├── hc_client.rs     # yard-hc 桥接（events/send/keys/put/label/update）
│   │       ├── backend.rs       # yard-backend 桥接（files/git/diff/transcript）
│   │       └── lib.rs           # 暴露给 TS 的 NSH Rust 模块接口
│   └── src/
│       ├── app.tsx              # 路由、响应式断点（<700dp 手机 / ≥700dp 平板）
│       ├── theme/tokens.ts      # Liquid Glass 令牌、弹簧曲线、材质降级
│       ├── ui/                  # GlassCard / GlassPill / FloatingTabBar / KeyStrip / ComposeBar
│       └── screens/
│           ├── Inbox.tsx        # 收件箱
│           ├── AgentPanel.tsx   # 默认对话面板 + [对话 | 终端] 切换
│           ├── CodeDiff.tsx     # 文件浏览器 + Git DiffView
│           ├── Machines.tsx     # 主机列表、hc 版本与远程更新
│           └── AddHostSheet.tsx # 公钥配对 + SSH 地址/端口/用户名
└── docs/
    ├── DESIGN.md
    ├── PLAN.md
    ├── MOBILE_DESIGN.md
    ├── MOBILE_PLAN.md           # 本文档
    └── assets/mobile/
```

---

## 6. 分阶段实施路线与验收标准

### Phase 0 — 环境与关键 PoC（1–2 天）
- [ ] 安装 `nsh component add android`、Android SDK/NDK、`rustup target add aarch64-linux-android`。
- [ ] 搭建最小 `mobile/`（TSX + Rust 模块），完成 Ed25519 密钥生成与 Keystore 加密存储。
- [ ] 用 `russh` 从安卓真机/模拟器直连测试主机，跑通 `hc connect` 的 `hello` + `machine.list` + `events.subscribe`。
- [ ] 完成 `libghostty-vt` 的 `aarch64-linux-android` Zig 交叉编译 PoC（确定终端视图内核）。

### Phase 1 — MVP（收件箱 + 对话面板 + 终端逃生舱 + 主机配对）
- [ ] `yard-hc` / `yard-backend` 传输层抽象（确保桌面 `cargo check --lib` 与单测全绿）。
- [ ] `yard-backend::transcript` + `yard-agent` `transcript.*` 只读解析（**Claude Code `.jsonl` + Codex `rollout-*.jsonl`** + 单测覆盖流式增量、未知块降级、文件截断轮转）。
- [ ] 实现 **05 主机管理** + **03 添加 SSH 主机**（公钥展示/复制/重新生成、TOFU、地址/端口/用户名）。
- [ ] 实现 **01 收件箱**（4 态分组、置顶、`herdr.seen` 跨端同步）。
- [ ] 实现 **默认对话面板**（用户气泡、Markdown、折叠思考/工具卡、Diff 统计胶囊、`blocked` 快捷条 `允许/拒绝/切到终端`、Compose 输入栏）+ 顶部 **`[对话 | 终端]`** 一键切换与 **02 实时终端**（快捷键条 + `hc terminal.put` 传图）。

### Phase 2 — 代码审查与体验增强（对标 Paseo）
- [ ] 实现 **04 代码与 Git Diff 审查**（复用 `yard-backend` + `nsh-base` `DiffView`，支持暂存 / 提交 / 丢弃）。
- [ ] 接入 OpenCode 会话读取、相册/拍照传图自动插入远端路径、语音听写输入。
- [ ] 主机管理接入 `hc` 远程更新与一键引导安装缺失的 `hc` / `yard-agent`。
- [ ] 实现 **06 平板/折叠屏双栏自适应**（`≥ 700dp`）与亮色 `yard-day` 模式。

### Phase 3 — 可选增强（按需开启）
- [ ] 设置中提供默认关闭的 **Claude Code Hooks 开关**（结构化权限确认卡）。
- [ ] 薄 Kotlin Foreground Service + 通知渠道（`blocked` / `done` 后台提醒）。
- [ ] 如有无公网 IP / 无 Tailscale 需求，再评估可选自托管 E2EE Relay。

---

## 7. 已知风险与缓解措施

| 风险 | 影响 | 缓解措施 |
| --- | --- | --- |
| 原生 `.jsonl` 字段随 CLI 升级微调 | 个别消息块无法解析 | 宽松反序列化 + 未知块 `RawFallback` + 顶部一键切真实终端 |
| 同目录双开同款 Agent 导致 `.jsonl` 归属歧义 | 显示错会话 | `/proc/<pid>/fd` 优先匹配 + 候选切换胶囊 + 必要时退回 `terminal.read` |
| `libghostty-vt` 安卓交叉编译遇阻 | 终端视图延期 | Phase 0 先验证；兜底采用 `nsh-base` 内置 `term`（`vte`） |
| 移动网络频繁切网 / 后台被杀 | 连接断开 | 指数退避自动重连 + `last_seq` 增量续读，任务常驻远端 `hc` |
| Android 8–12 无 runtime-shader 玻璃 | 材质视觉差异 | 统一走主题令牌自动降级为高可读性半透明纯色卡片 |
| 远端 SSH 安全 | 主机劫持 / 密钥泄露 | 私钥入 Android Keystore + TOFU 指纹校验，拒绝无校验明文私钥 |
