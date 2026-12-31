# neo-yard 架构与实施规划

> 状态：Phase 1 与 Phase 2 核心已落地并通过实机验证（Windows + `remote-host`）
> 更新日期：2026-12-29

## 1. 已确认决策

| 决策项 | 结论 |
|---|---|
| 项目名称 | `neo-yard`（显示名 **Neo Yard**，系列延续 `neo-*` 命名） |
| 整体架构 | 类似 **VS Code / Winc**：核心基于 `herdr-core`，外侧叠加自研伴生后端支持远程 SSH 文件编辑/Git/LSP |
| UI 栈 | **Nex 式 `Rust + TSX`**（`nsh 0.11.1`，重逻辑/状态/渲染全留 Rust，外壳/浮层/主题/插件走 TSX） |
| UI 设计与布局 | **Apple Liquid Glass + Winc 极简骨架 + OpenCode 顶部项目 Tab**（详见 [DESIGN.md](DESIGN.md)） |
| 终端渲染方案 | 照搬 **`huacnlee/nex`** 的 `ext/nex-native` 路线：`libghostty-vt 1.1.0`（Zig 源码编译）+ 逐行脏区 `Canvas` + 光标/IME 独立浮层 |
| 目标平台 | **Phase 1：Windows 优先**（架构保持可扩至 macOS / Linux） |
| 分阶段范围 | **Phase 1（已完成）**：UI 壳层 + 终端 + `herdr-core` + SSH 主机模型与伴生握手；**Phase 2（核心已完成）**：无损编辑保存 + `DiffView` + `.gitignore` 搜索 + Git 操作 + 文件树 CRUD + 会话/设置持久化 + 远程 `yard-agent v3` + 轻量高亮/大纲/定义与实现跳转 |

---

## 2. 总体架构

```text
┌──────────────────────────────────────────────────────────────────┐
│ TSX 壳层 (src/, QuickJS-JIT, 热更新)                              │
│  App.tsx · workspace/ · overlays/ (Palette/Switcher/Find)        │
│  settings/ · themes/ · plugins/                                  │
└───────────────────────────────┬──────────────────────────────────┘
                                │ nshm 原生扩展边界 (Typed Props / Events)
┌───────────────────────────────▼──────────────────────────────────┐
│ ext/yard-native (Rust, nsh-core 0.11.1 / nsh-base 0.11.1)        │
│  YardTerminal (libghostty-vt + 逐行 Canvas + 隐藏 IME input)      │
│  YardDock / 焦点与上下文快捷键路由 · 窗口/性能指标桥接              │
│  Phase 2: 接入 nsh-base::Editor / DiffView / Tree 封装           │
└──────────────┬─────────────────────────────────┬─────────────────┘
               │                                 │
┌──────────────▼──────────────┐   ┌──────────────▼─────────────────┐
│ crates/yard-hc              │   │ crates/yard-backend            │
│  hc connect (JSON-RPC +     │   │  统一 HostId + WorkspaceUri     │
│  复用字节流) · 多机空间 ·    │   │  本地：进程内 FS/Search/Git/LSP │
│  Agent 状态 · 会话恢复       │   │  远程：独立 SSH stdio 通道拉起  │
│  (上游 herdr-core 保持原样)  │   │  crates/yard-agent (单文件)     │
└─────────────────────────────┘   └────────────────────────────────┘
```

### 核心边界原则

1. **不魔改 `herdr-core`**：`herdr-core`（`hc`）继续独占 PTY、会话后台常驻、断线重连、多机空间与 Agent 状态语义，保持与原版 `herdr-app` 及移动端互通。
2. **文件/Git/LSP 不走 PTY 通道**：伴生服务 `yard-agent` 通过独立 SSH stdio（或转发 socket）通信，复用 `hc` 机器清单中的 host/SSH 身份，不把文件读写和 LSP 塞进 `hc` 终端字节流。
3. **重数据面 100% 留 Rust**：`hc` 客户端、`libghostty-vt`、逐行 `Canvas` 绘制、文件缓冲、搜索、watch、Git、LSP 都运行在 Rust 线程，QuickJS/TSX 只负责轻量壳层状态与 UI 编排。
4. **许可证隔离**：`refs/nex`（MIT）与 `refs/herdr-app`（Apache-2.0）可直接参考/复用；`refs/winc`（GPL-3.0-or-later）**只参考架构设计与依赖选型经验，不复制代码**。

---

## 3. 目标仓库目录结构

遵循 `nsh`（参考 `refs/nex`）的工程约定：**根目录不放 `Cargo.toml`**，而是拆分为 `ext/yard-native`（`nshm` 独立 `[workspace]`）与 `crates/Cargo.toml`（纯后端独立 workspace）。

```text
neo-yard/
├── .cargo/
│   └── config.toml           # Windows: GHOSTTY_VT_PREBUILT_MSVC=1 + rust-lld（免 Zig）
├── .gitignore                # 忽略 /refs/、/target/、.nsh/、node_modules/
├── nsh.json                  # NSH 应用配置（通过 path 挂载 ext/yard-native）
├── nsh.lock
├── theme.json                # 液态玻璃 / 经典双模主题令牌（glass-rim 等）
├── tsconfig.json             # extends ./.nsh/tsconfig.json
├── App.tsx                   # 应用入口：窗口、隐藏标题栏、全局快捷键、浮层挂载
├── README.md
│
├── src/                      # TSX 壳层（QuickJS-JIT，热更新，仅轻状态与 UI 编排）
│   ├── ui/                   # 设计系统：glass.ts / tokens.ts / 胶囊 / 面板 / 按钮 / 图标
│   ├── state/                # 轻量 UI 状态、settings、themes、commands(when 上下文)、notices
│   ├── workspace/            # 极简顶栏(项目Tab)、左侧玻璃卡、DockArea 内容岛、底栏状态条
│   ├── overlays/             # Command Palette、Quick Open、Find、Agent 弹层、Peek、Toast
│   ├── settings/             # 设置窗口（Appearance/Glass、Machines/SSH、Keys、Themes）
│   └── bridge/               # 对 ext/yard-native 暴露的 typed API 封装
│
├── ext/
│   └── yard-native/          # nshm 原生 Rust 模块（独立 [workspace]，依赖 nsh-core/base 0.11.1）
│       ├── Cargo.toml
│       └── src/
│           ├── lib.rs        # #[native_module] 注册组件、命令、事件
│           ├── terminal.rs   # YardTerminal：逐行脏区 Canvas + 光标浮层 + 隐藏 IME input
│           ├── draw.rs       # 单元格、装饰线、矢量框线/块元素绘制
│           ├── paint.rs      # RowPaint、主题色、高亮差异比较
│           ├── fonts.rs      # 字体度量和 fallback
│           ├── keys.rs       # 键鼠编码（含 Kitty 键盘协议与选区手势）
│           ├── store.rs      # 终端与窗口的原生状态表
│           ├── dock.rs       # (预留/P2) 多态 DockArea、Editor / DiffView 原生桥接
│           ├── shaders/      # (Spike 0) Windows WGSL ShaderInput::Backdrop 液态玻璃折射测试
│           └── stats.rs      # 帧耗时 / 脏行统计
│
├── crates/                   # 纯 Rust 业务与后端 crate（零 UI 依赖，可独立 cargo test）
│   ├── Cargo.toml            # 独立的后端 workspace（不污染 nsh 构建）
│   ├── yard-core/            # 公共模型：HostId, WorkspaceUri, PaneKind, RPC 协议类型（零重依赖）
│   ├── yard-hc/              # herdr-core (hc connect) 客户端、事件流、多机、Agent 状态
│   ├── yard-vt/              # ghostty-vt 封装、帧快照与渲染状态（参考 nex-core::emu）
│   ├── yard-backend/         # 统一 HostBackend trait（local 进程内 + SSH stdio 拉起远端 agent）
│   ├── yard-agent/           # 远端单文件伴生 daemon（P1: ping/列目录；P2: FS/Watch/Search/Git/LSP）
│   ├── yard-editor/          # (Phase 2) 文档模型、原始 EOL/CRLF 与编码(encoding_rs)、保存
│   └── yard-lsp/             # (Phase 2) 异步 LSP 客户端、增量 didChange、位置映射
│
├── assets/
│   └── icon/                 # 应用图标
├── scripts/                  # 构建/打包/基准测试（含交叉编译静态 musl yard-agent）
├── tests/                    # TSX 行为测试与 Windows 视觉截图测试
├── docs/
│   ├── PLAN.md
│   └── DESIGN.md
└── refs/                     # 本地参考仓库（gitignored：herdr-app / nex / winc）
```

### 结构边界说明

1. **双 Rust 工程边界**：`ext/yard-native/Cargo.toml` 独立声明 `[workspace]` 供 `nsh check` / `nsh run` 使用；`crates/Cargo.toml` 不依赖 `nsh-core`/`nsh-base`，日常 `cargo test` 不受 UI 依赖拖慢。
2. **`yard-agent` 轻量独立**：仅依赖 `yard-core`（零 `ghostty-vt` / `nsh` 依赖），便于交叉编译为数 MB 的 Linux `x86_64`/`aarch64` 静态 `musl` 单文件并自动下发远端 SSH 主机。
3. **按阶段落地**：Phase 1 只创建 `ext/yard-native`、`crates/{yard-core,yard-hc,yard-vt,yard-backend,yard-agent}` 与 `src/` 骨架；Phase 2 再新增 `crates/{yard-editor,yard-lsp}`（及按需拆出的 `yard-git` / `yard-search`）。

---

## 4. 关键技术参考点（已从 `refs/` 核实）

### 来自 `refs/nex`（`a25a96f`, MIT）
- **依赖版本与免 Zig 构建**：`ext/nex-native/Cargo.toml` 使用 `nsh-core = "0.11.1"`、`nsh-base = "0.11.1"`（与本机 Cargo 缓存一致，需 Rust `1.97+`）；`crates/nex-core/Cargo.toml` 直接使用 `ghostty-vt = "0.9.0"`，配合 `.cargo/config.toml` 设置 `GHOSTTY_VT_PREBUILT_MSVC = "1"` 与 `linker = "rust-lld"`，**Windows 端无需安装 Zig 或维护 `vendor/ghostty` 子模块**（如需打补丁再切回 `ghostty-sys`）。
- **终端渲染细节**（`ext/nex-native/src/terminal.rs`、`draw.rs`）：
  - 每一行屏幕是独立 `Canvas`，绑定该行的 `RowPaint`；每显示帧最多同步一次 `libghostty` render state，仅重绘内容变化的脏行；
  - 光标、IME 组合文本与滚动条都是**覆盖在行上的独立视图**——光标闪烁/平滑移动（animated value）不触发任何文本重绘；
  - 隐藏的 `nsh_base::input` 贴在光标 cell 位置承接文本输入与 IME 候选窗；
  - 框线字符与块元素直接用矢量形状绘制（`draw.rs`），任意字体和行高下无缝拼接；
  - 按键由 `libghostty` 编码（支持传统序列与 Kitty 键盘协议），鼠标选区/双击选词/三击选行/Alt 矩形选区/超链接点击均复用 `libghostty` gesture；
  - 文件体积精简：`terminal.rs` ~2,170 行、`draw.rs` ~621 行（远轻于 `herdr-app/src/terminal.rs` 的 5,925 行）。
- **工程结构**：`nsh.json` 通过 `"dependencies": { "yard-native": { "path": "ext/yard-native" } }` 挂载原生模块；可选参考其 `ext/nex-native/src/plugins/` 的扩展思路。

### 来自 `refs/herdr-app`（`e24ec1e`, Apache-2.0）
- **`hc connect` 协议客户端**（`src/hc.rs`）：通道 0 JSON-RPC，其它通道复用字节流（`DATA`/`CREDIT`/`CLOSE`/`RESIZE`/`FOCUS`/`FACTS`/`AUTOMATIC_INPUT`）。
- **已验证的 `hc` RPC 集合**：`doc.get`、`events.subscribe`、`kickstart`、`machine.list`、`print`、`server.status`、`terminal.{attach,get,keep,kill,label,read,run}`（确认不含 FS/Git/LSP）。
- **构建与基准**：`crates/ghostty-sys/build.rs`（Zig 0.16 构建 `libghostty-vt`）、`scripts/bench.py`（固定负载输出基准）、`src/links.rs`（终端内 `file:line:col` 与 `t7` / `vps/t7` 地址识别）。

### 来自 `refs/winc`（`0c94a83`, GPL-3.0-or-later，仅参考设计与踩坑经验）
- **无 UI 核心拆分**：`core` / `syntax` / `editor` / `lsp` / `backend` / `server` / `search` / `watch` / `vim` 解耦。
- **Windows / 编辑器工程经验**（见 `refs/winc/Cargo.toml` 注释）：
  - `ropey` 关闭默认 `unicode_lines`，仅启用 `simd` + `cr_lines`（避免 `\x0C`/VT/U+2028/U+2029 导致行号与编译器/git/grep 不一致）；
  - Windows 文件监听需注意 `notify` 版本选择（v9 会上报缓冲区溢出丢失事件）；
  - 非 UTF-8 编码支持（GBK / Big5 / Shift JIS / UTF-16）需 `encoding_rs` + `chardetng`；
  - 全局搜索遵守 `.gitignore` / `.ignore`（`ignore` crate）。

---

## 5. Phase 1 必须预留的 4 个设计（防 Phase 2 返工）

1. **统一 `HostId` + `WorkspaceUri`**：Space、Tab、Pane、cwd、链接跳转一律带 `(machine_id, path)`，禁止在业务模型中散落裸 `PathBuf`。
2. **多态 Pane 容器**：叶子节点设计为 `PaneKind`（Phase 1 仅 `Terminal { address }`；Phase 2 无缝扩展 `Editor { uri }`、`Diff { uri, base }`、`Preview { uri }`），优先对齐 `nsh-base::DockArea` 数据模型。
3. **上下文快捷键与焦点路由（VS Code `when` 语义）**：Phase 1 即区分 `terminalFocus` / `modalOpen` / `paletteOpen`，预留 `editorFocus` / `diffFocus`，避免后期 `Ctrl+A`/`Ctrl+W`/`Ctrl+P`/`Esc` 与 IME 抢键。
4. **终端路径点击意图接口**：Ctrl-点击 `path:line:col` 统一派发 `open_location(machine_id, path, line, col)`（Phase 1 调外部编辑器或 toast，Phase 2 原地打开内置编辑器 Tab）。

---

## 6. 分阶段路线图

### Phase 1：Windows 优先，可用替代 `herdr-app`（已完成 ✅）
- ✅ 搭建 `nsh 0.11.1` + `yard-native` + `libghostty-vt 1.1.0`（Zig 本地构建 `ghostty-vt-static.lib`，支持 `GHOSTTY_VT_FROM_SOURCE=0` 复用缓存）。
- ✅ 逐行脏区 `Canvas` 终端、IME 组合输入、`win32-input-mode` 可选开关、平滑滚轮、右侧可拖拽滚动条、选区复制/Bracketed Paste、URL/`hc:`/`file:line:col` 超链接。
- ✅ `HcHub` 接入未修改的 `herdr-core`（`events.subscribe` 实时推送 + 周期性 `machine.list` 刷新 + `machine.connect`），关闭标签严格区分 `owned`（仅 kill 自建 shell，外部 `hc` 会话仅 detach）。
- ✅ Liquid Glass 外观（含壁纸折射实验室与经典纯色切换）、默认简体中文（`zh-CN` / `en`）、原子持久化（`settings.json` 与 `session.json`）。

### Phase 2：内置编辑器与远程 IDE 能力（核心已完成 ✅）
- ✅ **无损文件读写与 Diff**：`encoding_rs` 支持 `UTF-8`/`BOM`/`GBK`/`UTF-16` 与 `CRLF`/`LF`/`CR` 无损原子写回；接入 `nsh/base` `DiffView`（分栏/行内切换、新文件/删除/二进制/截断提示）。
- ✅ **轻量代码智能（零常驻内存）**：直接复用 `nsh-base` 内置 `syntect + two-face` 100+ 语言增量高亮；纯 TSX 实现文件大纲（`Outline`）、定义/实现跳转（`F12` / `Ctrl+Click` / `Ctrl+F12`）、`Alt+←`/`Alt+→` 导航历史（不常驻重型 LSP 进程）。
- ✅ **日常工作区与 Git 闭环**：编辑器 `Ctrl+F` 查找（`Aa` / `.*`）与 `libghostty-vt 1.1.0` 原生终端回滚搜索、`ignore` 感知工作区搜索、文件树右键菜单与增删改、Git `+add/-del` 统计与暂存/取消暂存/放弃修改/提交、项目移除与 `Ctrl+Shift+T` 恢复关闭标签、基于 `mtime` 指纹的轻量外部文件自动同步。
- ✅ **远程 SSH `yard-agent v3`**：`yard-core`/`yard-backend`/`yard-agent` 统一协议，通过 `rust-lld` 静态交叉编译 `x86_64-unknown-linux-musl`（~4.04 MB），支持弹窗内一键原子部署/升级并在 `remote-host` 全链路实测通过。

### 后续按需规划（Phase 2.5+）
- Windows Release 打包与启动耗时 / 内存 / 高刷终端帧率体检（将 `yard-agent-linux-x86_64` 打包至发布目录 `agents/`）。
- 跨平台（macOS / Linux）构建适配与 `aarch64-unknown-linux-musl` `yard-agent`。
- 按需手动开关的 `yard-lsp`（仅在需要跨 crate 精确语义消歧或跳入依赖库时启用）。
- 插件市场 / TSX Mod、大文件只读浏览优化、Vim 模式。

---

## 7. 已知风险与缓解

| 风险 | 影响 | 缓解策略 |
|---|---|---|
| `nsh 0.x` 版本演进快 | API 破坏性变更 | 锁死 `nsh-core`/`nsh-base` = `0.11.1`，必要时对 `nsh-base::Editor` 维护独立补丁分支 |
| 逐行 `Canvas` 在 4K/120Hz 全屏滚动下的性能 | TUI 重度场景掉帧或高 CPU | Spike 0 用固定高刷负载与 `herdr-app/scripts/bench.py` 实测；必要时局部或全屏切回 `nsh-gpu` (`GpuView`) |
| Windows 死键 / IME / DPI 缩放细节 | 输入错位或丢键 | 第一时间验证 `YardTerminal` 隐藏输入框 + 多 DPI 显示器切换 |
| 远端 `yard-agent` 跨架构分发 | SSH 机器 OS/CPU 多样 | Linux 优先静态 musl (`x86_64`/`aarch64`)，支持按版本自动部署到远端 `~/.local/share/neo-yard/` |
| GPL 传染 | 失去宽松许可证自由 | `refs/winc` 严格只读设计文档与架构，不拷贝实现代码 |
