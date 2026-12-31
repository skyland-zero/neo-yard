# neo-yard UI 与布局设计规范

> 状态：定稿草案（Phase 1 按此落地）
> 更新日期：2026-12-29

## 1. 设计理念

融合三者的优点，做到**克制、通透、低干扰、高效率**：

- **OpenCode 式跨项目扁平 Tab**：**项目是 Tab 的属性，不是挡在 Tab 外面的隔离层**。全窗口顶部只有唯一一层 `36px` 液态玻璃 Tab 栏，每个 Tab 自带微型项目徽章（`[NY]` / `[AS]` / `[WP]`）；点到哪个 Tab，左侧目录树、Git 与底栏主机自动跟着切换，**零下拉、零二层 Tab、零独立项目轨**。
- **Winc 式极简骨架与通用分屏**：无菜单栏、无大工具栏；侧栏顶行单行对齐 `[◫] [📁 ⊞ 🤖 🔍 🌿]`；工作区默认**单通栏**（文件与终端平等混排），随时可点 `◫` / `⊟` 拆成左右/上下分屏并自由拖拽比例；**所有状态与信息统一沉到底部状态栏**。
- **Apple Liquid Glass 材质语言**：**玻璃只用于导航、框架与浮层；终端与代码内容岛保持完全不透明**，保证文字绝对锐利。

---

## 2. 布局结构

### 2.1 主界面（默认单通栏 · Phase 2 完整态）

```text
╭─ L0 液态玻璃底材（Win11 Acrylic / macOS 26 Liquid Glass）──────────────────────────────────╮
│ ┌─ 侧栏玻璃卡片 ────────┐  ╭─ L1 内容岛（不透明+10px圆角+亮边，单层 36px 顶栏）──── ─ □ × ╮ │
│ │ [◫]  [📁 ⊞ 🤖 🔍 🌿] │  │ ([NY] lib.rs) ([NY] ● claude) ([AS] main.go) ([AS] ● codex)+◫⊟│ │ ← 顶行 36px 对齐
│ │ ───────────────────── │  │ ──────────────────────────────────────────────────────────── │ │   跨项目扁平 Tab
│ │ [NY] neo-yard local + │  │                                                              │ │
│ │ ▾ crates/             │  │            编辑器 / 终端 / Diff 完整内容区                   │ │
│ │   ▸ yard-core/        │  │                                                              │ │
│ │   ▾ yard-hc/          │  │    • 点 [AS] codex / [AS] main.go → 侧栏树与底栏秒切到 vps    │ │
│ │     lib.rs          M │  │    • 点右上角 ◫ / ⊟ 随时拆为左编右终 / 双终端 / 上下分屏      │ │
│ │ ▾ src/                │  │    • 多 Tab 时水平滚动裁剪，永不遮挡分屏与系统窗口三键        │ │
│ │ ───────────────────── │  │                                                              │ │
│ │ ▸ Outline             │  │                                                              │ │
│ └───────────────────────┘  ╰──────────────────────────────────────────────────────────────╯ │
│ ╭─ [NY] local·neo-yard │ ●2 ●1 ●1 │ main* △4 │     (静默提示)     │ Ln 25 · rust │Glass ⌘K⚙╮ │ ← 底栏 28px
╰────────────────────────────────────────────────────────────────────────────────────────────╯
```

### 2.2 Phase 1 态（UI + 终端 + `herdr-core`）

- **顶行（`36px`）**：跨项目终端 Tab（带 `[项目徽章]` + Agent 状态圆点 + `+` 新建终端 + `◫`/`⊟` 分屏 + 系统三键）。
- **左侧玻璃卡片**：默认停在 **`🤖 Agents`** 或 **`⊞ Projects`** 视图（`Files`/`Search`/`Git` 灰显提示 Phase 2 可用）。
- **内容岛**：`libghostty-vt` 逐行 `Canvas` 终端与横/纵分屏。
- **底栏**：`[NY] local · neo-yard` · `●2 ●1 ●1` · *（静默提示）* · `pwsh · 148×38` · `Glass` · `⌘K` · `⚙`。

### 2.3 超宽屏可选布局（借助 `nsh-base::DockArea`）

大屏用户可将 `🤖 Agents` 单独停靠到右侧玻璃卡片（`RightAgentsDock`），系统窗口按钮 `— □ ×` 自动移至右侧 Dock 顶行右端：

```text
┌─ 左玻璃栏 ───────┐  ╭─ 单通栏 / 分屏内容岛（跨项目 Tab）─╮  ┌─ 右玻璃栏 ───────┐
│ [◫][📁⊞🤖🔍🌿]  │  │  ([NY] lib.rs) ([AS] ● codex)  ◫⊟│  │ 🤖 Agents  × ─□× │
│  📁 Files / ⊞   │  │                                   │  │  跨项目全局巡检   │
└──────────────────┘  ╰──────────────────────────────────╯  └──────────────────┘
底栏（[徽章] 主机·项目 · Agents 聚合 · Git · 参数 · Glass · ⌘K · ⚙）
```

---

## 3. 区域职责边界

| 区域 | 尺寸 | 材质层 | 只放什么 | 不放什么 |
|---|---|---|---|---|
| **窗格顶栏（含标题栏）** | 顶行 `36px`（纵分下窗格 `30px`） | 融入 L1 顶边（`windowDrag: true`） | 侧栏折叠时左端固定 `[◫]`、**全窗口唯一一层跨项目液态玻璃胶囊 Tab**（水平滚动裁剪 + 共享弹簧滑动药丸 + 项目徽章 + Agent 圆点）、`+`、`◫`/`⊟` 分屏、右上角系统三键 `— □ ×`（接入 Win11 Snap Layouts） | 菜单栏、第二层 Tab、项目下拉菜单、Git/LSP 状态 |
| **左侧玻璃卡片** | 默认 `236px`（可拖宽 `176–460` / `Ctrl+B` 收起） | 独立圆角玻璃卡（L0 透出 + `1px` 高光边） | 单行 `36px` 头 `[◫]` + 5 个互斥单职责视图：**`📁 Files`**（当前 Tab 项目顶条 + 目录树 + 底部默认折叠可拖高 `Outline`）、**`⊞ Projects`**（项目/SSH 主机库、查看各项目已开 Tab、一键开新终端或添加项目/SSH）、**`🤖 Agents`**（全局 + 后台 Peek）、**`🔍 Search`**（P2）、**`🌿 Git`**（P2） | 不做项目下拉菜单；不在 `Files` 内常驻重复的 `Agents` 分区 |
| **L1 内容岛** | 占 90%+ 面积 | **不透明 `alpha = 1`**，`10px` 圆角，`6px` 缝隙（可拖宽高），`1px` `glass-rim` / `glass-highlight` | 通用面板容器（单通栏或横/纵分屏）：终端 / 编辑器 / Diff | 不做半透明文字区（防文字发灰与 Ghosting） |
| **底部状态栏** | `28px` | L0 同层轻 wash + 顶边 `1px` `glass-rim` | 左：`[徽章] 主机 · 项目`（随聚焦 Tab 同步，点击跳 `⊞ Projects`）、**Agents 聚合药丸**（点击弹浮层）、分支 & 变更数（P2）；中：临时操作提示；右：光标/终端尺寸、`Glass/Classic`、`⌘K`、`⚙` | 不塞大段常驻通知 |
| **按需浮层** | 动态 | L2 浮层（见第 4 节） | Command Palette（`Ctrl+K` / `Ctrl+Shift+P`）、Quick Open（`Ctrl+P`）、窗格 Find 条（`Ctrl+F`）、Agent 跳转浮层、后台 worker Peek、Settings、Toast | 平时零占位 |

### 为什么要把 `Agents` 与 `Projects` 独立成侧栏互斥视图？

既然**顶栏每个 Tab 已自带项目徽章与 Agent 状态点**、**点击 Tab 自动同步左侧目录树与底栏主机**、**底栏已有全局 Agent 聚合计数**，日常 95% 的跨项目切换都在顶栏一步完成。独立后的视图各自专注单一职责：
- **`⊞ Projects`**：只在需要添加本地目录、连接新 SSH 主机或找回已关会话时切入，日常零干扰；
- **`🤖 Agents`**：专注没有 pane 的后台 worker（点击进 Peek）、多 Tab 下定位卡住的 agent、跨项目按 `blocked` → `done` → `working` → `idle` 巡检。

---

## 4. Apple Liquid Glass 跨平台实现策略

> 基于 `nsh 0.11.1` 与 `refs/nex/src/ui/glass.ts` 源码核实。

### 技术现实

- **macOS 26+ / iOS 26+**：`nsh-core 0.11.1` 原生支持 `glassEffect`（`regular` / `clear` / `interactive` / `glassTintColor`），直通 `NSGlassEffectView`。
- **Windows（Phase 1 主平台）**：`nsh-platform-windows 0.11.1` 暂未原生实现 `glassEffect`，提供：
  - 窗口级系统材质 `DWMWA_SYSTEMBACKDROP_TYPE`（Acrylic / Mica Alt）；
  - 视图级 `windows={{ backdrop }}`（Windows 11 `DWMWA_USE_HOSTBACKDROPBRUSH`）；
  - WGSL 运行时着色器（`shader.rs` 支持 `ShaderInput::Backdrop`）。
- **已验证避坑（`refs/nex/src/ui/glass.ts` 第 142–145 行）**：Windows 上直接对浮层使用 `backdropFilter` 会**读不到终端 `Canvas` 内容，且在局部重绘时读取到自身上一帧，残留文字鬼影**。

### 三层材质对照表

| 层级 | Windows 11（Phase 1 主平台） | macOS 26+（后续） |
|---|---|---|
| **L0 环境底材 & 缝隙** | 主窗口 **Acrylic**（`"popover"`），辅助设置窗口 **Mica Alt**（`"sidebar"`），叠加主题 wash（`0.80–0.84`）；窗口失焦切回不透明 | `glassEffect: "regular"` + `glassTintColor` + 柔和 wash |
| **侧栏卡片 & 底部状态栏** | 较透的主题 wash 叠在 L0 Acrylic 上 + `1px` 高光边（不叠二次 blur，防性能损耗与鬼影） | `glassEffect: "regular"` 独立分层 |
| **L1 内容岛（终端 / 编辑器）** | **不透明 `alpha = 1`** + `10px` 圆角 + `1px` `glass-rim`（聚焦切 `glass-highlight`） | 同左 |
| **L2 浮层（Palette / Toast / Peek / Popover）** | 首版采用 `refs/nex` 稳妥方案（高不透明底色 + 三层高光边 + 大扩散阴影）；**Spike 0 另测 WGSL `ShaderInput::Backdrop` 折射/高光/磨砂 shader 压在终端上是否触发鬼影**，无鬼影则升级为真折射 | 原生 `glassEffect: "regular interactive"` |

> 设置中提供 **`interfaceStyle: "glass" | "classic"`** 一键切换，Classic 模式将 L0/侧栏/浮层全部恢复不透明主题色。

---

## 5. 视觉令牌与动效（参考 `refs/nex/theme.json` & `tokens.ts`）

- **同心圆角**：窗口/浮层 `panel: 12px`、内容岛与侧栏卡 `pane: 10px`（紧密布局 `8px`）、列表行 `row: 8px`、输入框/按键帽 `field: 6px`、项目 Tab / 开关 / 状态药丸 `full: 999px`。
- **光学边缘**：
  - 暗色参考 `glass-rim: #ffffff1f`、`glass-highlight: #ffffff38`、`glass-hover: #e6edf30b`、`glass-pressed: #e6edf313`（上亮下暗微渐变内高光优先于生硬纯色描边）；
  - 亮色对应极淡暗色外 hairline + 顶部白高光。
- **Agent 状态色语义**：
  - `working`：主色/青蓝（轻微呼吸或微旋指示）
  - `blocked`：琥珀色（高辨识度脉冲，同步点亮顶部项目 Tab 圆点与底栏聚合）
  - `done`：绿色（查看后回落 `idle`）
  - `idle`：低饱和静音色
- **动效规范（强制开发规范 — 必须按液态玻璃物理模型实现动画）**：
  - **总原则**：所有新增的交互控件、视图切换、面板开合、浮层进出、状态变化**必须带动画**，禁止瞬跳或硬切（唯一例外：终端正文与代码文本内容永不做动画；拖拽调整面板宽高期间必须 1:1 跟手、不叠加弹簧滞后）。
  - **统一令牌**（集中定义于 `src/ui/tokens.ts`，业务组件禁止硬编码曲线/时长）：
    - `liquidSpring`: `spring(480, 34, 1)` — 共享滑动药丸、浮层弹出、卡片出现
    - `snappySpring`: `spring(660, 40, 1)` — 按钮/胶囊按压微缩回弹（`scale(0.92–0.96)`）、微交互
    - `gentleSpring`: `spring(380, 32, 1)` — 侧栏、Dock、分屏等大面积布局伸缩
    - `morphEase`: `cubic-bezier(0.22, 1, 0.36, 1)` — 颜色、边框高光、遮罩淡入淡出
  - **必选动画清单**：
    1. **选中指示器**：顶部项目 Tab、分段控件、类似标签组优先使用共享液态玻璃滑动药丸（位移 + 宽度形变），用 `ViewRef.animateLayout({ type: "spring", stiffness: 460, damping: 34, mass: 1 })` 驱动。
    2. **布局与面板伸缩**：侧栏开合、分屏增删/换向、右侧 Dock 切换、目录树与 Outline 折叠统一调用 `animateLayout("panel" | "tree")`（`LayoutAnimation.configureNext` 物理弹簧）。
    3. **浮层与弹窗**：Command Palette、Quick Open、Popover、Find 药丸、Peek、Settings 弹窗首帧 `opacity: 0` + 轻度位移/`scale(0.93–0.95)`，下一帧经 `popTransition()` 展开；遮罩同步淡入；Toast 从右侧滑入。
    4. **按压触感（Liquid Tactility）**：胶囊、标签、图标按钮使用 `tactileTransition()` + `activeStyle={pressScale(...)}`。
    5. **状态指示**：`blocked` 使用克制的琥珀色 `ping` 扩散光环，`working` 使用柔和 `pulse` 呼吸，`done`/`idle` 保持静止（复用 `src/ui/status-dot.tsx`）。
    6. **溢出悬浮胶囊**：超长文件名悬浮胶囊以 `opacity` + `scale(0.975 → 1)` 快速凝结出现。
  - **NSH `0.11.1` 实现硬规则**：
    - 禁止使用无效 `transitionProperty`（如 `"transform, width"` 会触发 Windows host 警告）；仅用合法值（如 `"opacity, transform"`、`"colors"`、`"colors, transform, opacity"`、`"all"`），位置+宽高联动统一走 `ViewRef.animateLayout` / `LayoutAnimation.configureNext`。
    - 所有动画必须通过 `motionEnabled()` / `scaledMs()` 接入 **`reduceMotion()` 与 Settings `Motion: Fluid / Snappy / Off` 档位**，尊重无障碍偏好。

---

## 6. 核心交互与快捷键预留

- **跨项目切 Tab**：点击顶栏任意带 `[项目徽章]` 的文件或终端 Tab / `Ctrl+Tab`（轮切当前窗格 Tab）/ `Ctrl+1~9`（按项目直跳）→ 左侧目录树、`Outline`、Git、底栏主机与分支自动联动切换。
- **按需拆屏**：点击窗格右上角 `◫`（左右分屏）或 `⊟`（上下分屏），单通栏智能拆分为左编右终（或任意双终端/双代码），再次点击同向图标合回单通栏。
- **不漏 Agent 提醒**：任意项目出现 `blocked` / `done` → ① 对应顶栏终端 Tab 圆点变色；② 底栏聚合计数更新 → 点击底栏药丸弹出 Glass 快速列表一键跳转或 Peek。
- **沉浸模式**：`Ctrl+B` 一键收起侧栏，内容岛自动铺满，顶栏左端自动固定 `[◫]` 复原按钮。
- **上下文快捷键（`when` 语义）**：Phase 1 即区分 `terminalFocus` / `modalOpen` / `paletteOpen`，为 Phase 2 预留 `editorFocus` / `diffFocus`，避免 `Ctrl+A`、`Ctrl+W`、`Ctrl+P`、`Esc` 与 IME 冲突。
- **常用全局键（初拟，可在 `keys.json` 覆盖）**：
  - `Ctrl+K` / `Ctrl+Shift+P`：Command Palette
  - `Ctrl+P`：Quick Open（跨项目跳转 Tab / 文件 / 项目 / Agent）
  - `Ctrl+Shift+O`：打开侧栏 `⊞ Projects` 项目与主机库
  - `Ctrl+B`：收起/展开侧栏
  - `Ctrl+F`：当前窗格内查找条
  - `Ctrl+Shift+E`（P2）：切到侧栏 `Files` 目录树
