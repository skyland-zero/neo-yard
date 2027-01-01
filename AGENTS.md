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

## 4. Liquid Glass 材质用法（NSH 设计指南）

依据 NSH 官方设计指南（[longbridge/nsh#9376](https://github.com/longbridge/nsh/pull/9376)，即 `nsh-design-guides` skill），所有 `glassEffect` / 玻璃材质（桌面端与 `mobile/` 手机端）必须遵守：

- **颜色是着色，不是背景**：
  - 玻璃上的 `backgroundColor` 必须保持**透明**（`transparent_black()` / `"transparent"`）；半透明填充也会画在玻璃之上，把材质盖成平灰；
  - 颜色与文字对比度统一放进 `glassTintColor`（Rust：`.glass_tint_color(Some(...))`，配合 `AdaptiveColor` 区分深浅色）；
  - 起始 tint 透明度（超过约 0.8 会退化成平色，只有小块主操作可到 0.88）：

    | 玻璃上的内容 | 浅色 | 深色 |
    | --- | --- | --- |
    | 菜单、通知（行短、点击区大） | 白色 0.34 | 深色表面色 0.42 |
    | 输入框或带弱化文字的工具条 | 白色 0.32（打字时 0.50） | 0.58（打字时 0.64） |
    | 次要按钮 | 白色 0.56 | 白色 0.08 |
    | 文字与着色同色的彩色按钮 | 0.20 | 0.26 |
    | 白字彩色胶囊 | 0.78 | 0.72 |
    | 纯黑主操作（深色模式为纯白） | 0.88 | 0.88 |

- **文字下面用 `"regular"`，不用 `"clear"`**：开启「降低透明度」后 macOS 会把 `"clear"` 画成不透明深灰（浅色模式也是）；`"clear"` 只留给 iOS 上浮在照片/视频上的胶囊。
- **玻璃表面自己画边**：一条 `0.5px` 细边 + 一层柔和阴影（`0 6px 20px`，浅色约 0.10、深色约 0.42），不要实线边框；**深色模式的浅色边线用 `inset`**（外描边会被玻璃折射成内部亮斑）。Android 的 `Glass.java` 自带 rim 与内高光，只需补 tint 与轻阴影，不要叠多层阴影。
- **玻璃只给小块浮动界面**：输入框、菜单、胶囊、工具条按钮、选中标签、Toast、Sheet/抽屉。**页面、卡片、设置分组用纯色填充**；阅读/编辑区（终端、编辑器、Diff、文档正文）保持 100% 不透明。**禁止做和窗口或面板一样大的玻璃**（M3 MacBook 120Hz 实测：窗口材质 + 窗口大小玻璃 + 面板玻璃滚动约 55fps，换纯色后约 115fps）。整页都是行的手机侧边栏，要在模糊之上铺约 `0.8` 的 wash。
- **单层玻璃**：严禁在 `glassEffect` 内再嵌套 `glassEffect`（玻璃侧栏里放玻璃标签、玻璃顶栏里再放玻璃胶囊等）；唯一例外是表面上唯一的主操作（发送钮等）可用重着色玻璃（0.88）。
- **交互玻璃**：`GlassEffect::Regular.interactive()` / `"regular interactive"` 必须放在**可点击视图本身**（iOS/macOS 上交互玻璃会接走落在它上面的触摸）；禁用态用普通 `"regular"`，按下不鼓起。玻璃上的 hover/按下态用低透明度前景 wash，不要用不透明色块或重投影。
- **圆角曲线统一**：卡片/菜单/对话框/Sheet 用 `BorderCurve::Continuous`（`"continuous"`），胶囊/药丸用 `BorderCurve::Circular`（`"circular"`），玻璃内行圆角保持同心（外圆角 − 内边距）。
- **平台与版本回退**（必须同时给出回退，不能只写 `glassEffect`）：
  - **Android 13+（API ≥ 33）**：`glassEffect` + `glassTintColor` + `backdropFilter`（NSH 自带 AGSL 材质，含边缘折射）；
  - **Android 12（API 31–32）**：仅 `backdropFilter` 模糊（`glassEffect` 不生效，**必须保留 blur 回退**）；
  - **Android < 12（API < 31）与 Linux**：不透明填充，绝不铺 50% 半透明底；
  - **iOS 26+ / macOS 26+**：原生玻璃；macOS 14–15 用 `behindWindow` 的 `macos.backdrop`，macOS 26+ 留空（显式 `backdrop` 会覆盖 `glassEffect`）；macOS 26+ 默认用不透明纯色窗口，除非确实要透出桌面（`backdrop: "sidebar"`）；
  - **Windows**：弹层保持接近不透明（约 0.96），独立弹层背后无法可靠模糊；
  - 版本判断用 `nsh_core::element::os_version()`（Android 返回 API level），不要只按 OS 名判断。
- **验收与测试**：无界面测试不画材质、iOS `app.screenshot` 不含模糊、锁屏的 Mac 会画成平灰——必须用 `xcrun simctl io booted screenshot` 或正在使用的窗口、真机核对（背景有文字/图片滚动、浅色/深色、静止/打字、按下/禁用、开启「降低透明度」）。把规则写进测试：`liquid` 的 `backgroundColor` 透明、tint ≤ 0.8（主操作 ≤ 0.9）；`blur` 必须有 `backdropFilter` 且填充 ≤ 0.8；菜单保留细边与阴影。
- **Rust API 提示**：`use nsh_core::prelude::*;`（含 `BorderCurve`）+ `use nsh_core::{Glass, GlassEffect, ...};`，链式调用 `.glass_effect(Glass { effect: GlassEffect::Regular, interactive }).glass_tint_color(Some(tint))`、`.backdrop_blur(px(24.0)).backdrop_saturate(1.6)`。`mobile/` 手机端玻璃实现集中在 `mobile/src/ui.rs::glass_surface`，改动时必须同步检查其回退分支。
