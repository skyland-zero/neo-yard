# neo-yard 开发规范（AGENTS）

本文档是 `neo-yard` 仓库的强制开发约定，所有后续功能、组件与 PR（含 AI 辅助编写）必须遵守。

## 1. 动效规范（强制）

所有 UI 必须遵循 **Apple Liquid Glass 动效规范**（详见 [docs/DESIGN.md](docs/DESIGN.md)）：

- **必须加动画**：新增任何交互控件、状态切换、Tab/选中指示、面板开合、浮层/弹窗/Toast 进出，**禁止无过渡的瞬跳硬切**。
- **例外边界**：
  - 终端输出正文与代码编辑文本**永不做动画**（仅光标可平滑移动）；
  - **拖拽调整面板宽高期间**必须 1:1 实时跟手，不叠加弹簧延迟。
- **统一走 `src/ui/tokens.rs` 令牌**（禁止散落硬编码曲线与时长）：
  - 弹簧参数：`liquid_spring()`（`480 / 34 / 1`）、`snappy_spring()`（`660 / 40 / 1`）、`gentle_spring()`（`380 / 32 / 1`）
  - 全部动画必须经过 `motion_enabled(mode)` / `scaled_ms(mode, ms)`，同时支持系统 `reduce_motion()` 与设置项 **`动效风格: 流畅 / 轻快 / 关闭`**。
  - Agent 状态点：统一复用 `src/ui/status_dot.rs`（`blocked` = `animate_ping()`、`working` = `animate_pulse()`、`done`/`idle` = 静止）。
- **NSH 纯 Rust 避坑**：
  - `shadow(...)` 仅接受静态 `Vec<BoxShadow>`；需要随深浅色/材质响应的阴影统一走 `src/ui/glass.rs` 的 `shadow_overlay(...)`（仅绘制 `inset` 高光边缘，防止外阴影矩形盖住兄弟内容）或 `card_surface_layer(...)`（作为第 0 个底层子节点）。
  - Windows 下浮层弹窗（`overlay_bg`）保持 100% 不透明，避免终端 `Canvas` / `Editor` 图层穿透。
  - 必须在 `App()` 中通过 `set_color_scheme(...)` 同步 `ThemePref` 到 DWM Mica Alt 深浅色与 `nsh/base` Editor/DiffView 主题。
  - 全局快捷键需设置 `When::Always` 与 `OverFocused::Always`，确保在编辑器与终端聚焦时仍可响应。
  - 严禁在 `effect(...)` 内同步写入信号（触发 debug 警告）；计数/防抖用 `Rc<Cell<u64>>`，异步状态更新放进 `spawn(async move { ... })`。

## 2. UI 与布局红线

- **顶行固定 `36px`**（侧栏顶行与窗格 Tab 栏严格齐平在一条 `36px` 顶线上）、**底栏固定 `28px`**，均**不可拖拽改高**。
- **全窗口唯一一层 Tab（严禁双层套娃 Tab、严禁下拉切换项目）**：
  - 采用**跨项目扁平 Tab + 通用分屏面板**模型；
  - 默认以**单通栏**启动，文件 Tab 与终端 Tab 平等混排在同一行液态玻璃胶囊 Tab 栏内，每个 Tab 左侧带微型**项目徽章（如 `[NY]` / `[AS]` / `[WP]`）**，终端 Tab 同时带实时 Agent 状态点；
  - 点击任意 Tab 时，左侧文件目录树、`Outline`、Git 与底栏主机/分支**自动同步切换到该 Tab 所属项目**；
  - 右上角 `◫` / `⊟` 随时拆分为横/纵分屏，Tab 栏内部水平滚动裁剪，绝不遮挡分屏与系统窗口按钮。
- 侧栏顶行采用单行 `[◫]` + 互斥分段视图 **`[Files | Projects | Agents | Search | Git]`**；`Outline` **默认折叠**，展开后支持拖拽调高。
- 开启右侧 `Agents` 停靠栏时，Windows 11 系统窗口三键 `— □ ×` 自动迁移到其 `36px` 顶行右端；窗口最大化时顶部外边距归 `0`。
- 截断文件名的 Hover 效果统一使用**原位溢出圆角胶囊**，且 `FileRow` 内标签容器与 `text(...)` 保持 `PointerEvents::None`。
- 主窗口默认 `WindowPosition::Center`。

## 3. 架构与许可证红线

- **纯 Rust 原生架构（核心零 QuickJS、零 TSX）**：根 `Cargo.toml` + `nsh.json`（`"rust": "."`），重数据面与 UI 全在 Rust 内零序列化直连。
- **扩展宿主薄壳例外**：桌面端最外层允许一层极薄 `App.tsx`（QuickJS-NG）壳，仅用于加载经 `extensions.roots` 验签的 `.nshpkg` 扩展并渲染扩展 Tab 面板（`App.tsx` + `yard-api.d.ts`）；核心 UI、终端、编辑器与文件数据面保持纯 Rust。
- **不魔改 `herdr-core`**；文件/Git/LSP 流量走独立伴生后端（`yard-backend` + 轻量 `yard-agent`），不塞进 PTY 字节流。
- **合规与隔离**：仅参考通用设计与规范思路，严禁拷贝或引入不兼容许可证的第三方源码。
- 每次改动后运行增量类型检查与**改动相关的定向单元测试**（如 `cargo check --lib && cargo test --lib -- <module>`），**无需每次全量跑所有无关单元测试**；确认 **0 编译警告**。涉及发布前或跨模块大改时再跑 `cargo check --all-targets` 与全量单测；涉及视觉或交互改动时在 Windows 窗口核对 `RUST_LOG=warn` 下无 `warn`。
- **启动项目统一使用 `nsh` CLI**（如 `nsh dev` 或 `nsh run`，禁用 `cargo run --bin neo-yard` 直接拉起），确保走 NSH 开发宿主与热重载链路。
- 远程 SSH 验证仅在指定的测试主机上执行（避免误操作其他主机）。
