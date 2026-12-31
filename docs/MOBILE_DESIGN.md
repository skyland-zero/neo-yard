# neo-yard 移动端（Android）UI 与交互设计规范

> 状态：视觉定稿草案（待评审后进入 `mobile/` 实现）
> 更新日期：2026-12-30
> 技术路线：同仓 `mobile/` · **NSH `0.11.1`（`nsh-platform-android`）** · **TS/TSX UI + Rust 核心复用**（详见 [MOBILE_PLAN.md](MOBILE_PLAN.md)：**方案 1 零侵入混合双模 — 默认对话面板 + 一键切真实终端**）

---

## 1. 设计目标与产品定位

融合 **Herdr 官方移动端**（轻快 Agent 收件箱、SSH 直连、本机公钥免密配对、Compose 输入与传图）与 **Paseo 安卓版**（移动端一线 Git Diff 代码审查、平板/折叠屏自适应）的优势，同时完全延续 `neo-yard` 桌面端的 **Apple Liquid Glass（液态玻璃）** 视觉语言与主题体系（暗色 `yard-night` / 亮色 `yard-day`）。

### 核心原则
1. **玻璃只用于导航、卡片框架与浮层；终端与代码内容岛保持 100% 不透明**，确保等宽字符绝对锐利、无透字鬼影。
2. **零中转服务器、零账号**：手机生成专属 Ed25519 SSH 密钥对，界面直接展示并一键复制公钥；用户输入 `SSH 地址 / 端口 / 用户名` 直连目标主机上的 `herdr-core`（`hc connect`）和 `yard-agent`。
3. **跨端状态互通**：读写 `herdr.seen=<turn>` 与 `herdr.pinned=1` 标签（与桌面版及 Herdr 官方 App 同步“已完成/待处理/置顶”状态）。
4. **单手拇指热区优先**：所有高频操作（4 Tab 浮动导航胶囊、快捷键条、Compose 输入栏、Git 暂存/提交）集中在屏幕下半部；高频弹窗采用可下滑关闭的底部抽屉（Bottom Sheet）。

---

## 2. 视觉预览稿（Liquid Glass）

| 页面 | 设计稿 | 说明 |
| --- | --- | --- |
| **01 · 收件箱（Inbox）** | [01-inbox-dark.jpg](assets/mobile/01-inbox-dark.jpg) | 默认首页，跨主机按 `需要处理 → 已完成 → 工作中 → 空闲` 聚合，悬浮玻璃胶囊底栏 |
| **02 · 实时终端 + Compose** | [02-terminal-dark.jpg](assets/mobile/02-terminal-dark.jpg) | 切到 `终端` 模式：不透明 `#10151e` 终端岛 + 悬浮快捷键条 + Compose 输入栏 |
| **02b · 默认 Agent 对话面板** | [07-chat-dark.jpg](assets/mobile/07-chat-dark.jpg) | 默认 `对话` 模式（方案 1）：用户气泡、折叠思考/工具卡、Diff 徽章、`blocked` 快捷条与 `[对话 \| 终端]` 切换 |
| **03 · 添加 SSH 主机弹窗** | [03-add-ssh-host-dark.jpg](assets/mobile/03-add-ssh-host-dark.jpg) | 本机 Ed25519 公钥展示与一键复制 + SSH 地址 / 端口 / 用户名 + TOFU 高级项 |
| **04 · 代码与 Git Diff 审查** | [04-code-diff-dark.jpg](assets/mobile/04-code-diff-dark.jpg) | 文件/Diff 切换 + 变更文件胶囊 + 不透明统一 Diff 岛 + 暂存/提交/丢弃操作条 |
| **05 · 主机管理（Machines）** | [05-machines-dark.jpg](assets/mobile/05-machines-dark.jpg) | 公钥快捷复制卡 + 在线状态、`hc` 版本与一键更新、`yard-agent` 版本与重连 |
| **06 · 平板浅色双栏（`yard-day`）** | [06-tablet-split-light.jpg](assets/mobile/06-tablet-split-light.jpg) | 折叠屏/平板宽屏自动切为「左玻璃侧栏 + 右不透明终端/Diff 岛」 |

> 注：以上视觉稿仅作界面布局与材质参考（其中 `03-add-ssh-host-dark.jpg` 示意了弹窗比例，实际开发按 Android 挖孔/手势导航栏安全区适配）。

---

## 3. Liquid Glass 三层材质与色彩令牌（与桌面 `theme.json` 对齐）

### 3.1 材质分层策略（Android 13+ 与 Android 8–12 降级）

| 层级 | 组件 | Android 13+（`glass` 模式） | Android 8–12 / `classic` 模式 |
| --- | --- | --- | --- |
| **L0 环境底材** | 页面底层背景 | 深邃蓝黑底 `#0d1118`（亮色 `#e9eef5`）叠加极柔低饱和径向光晕球 | 同色纯底（去光晕） |
| **L1 玻璃导航与卡片** | 顶栏、筛选胶囊、Agent/主机卡、底部悬浮导航、快捷键条、Compose 输入栏 | `nsh-platform-android` runtime-shader 磨砂玻璃 + `white/18%` 顶部 `1px` 内高光 + `white/6%` 极淡底 wash（亮色 `white/58%` + 纯白顶高光） | 高可读性半透明/不透明卡片色（暗 `#141923e8` / 亮 `#fffffff0`）+ `1px` 精细描边 |
| **L1 内容岛（绝对不透明）** | 实时终端、代码编辑器、Git Diff 视图 | **`#10151e`（亮 `#fcfdff`）`alpha = 1`** + `18px` 圆角 + `1px` 光学高光边框 | 同左（永远不透明） |
| **L2 浮层抽屉** | 添加 SSH 主机 Sheet、会话切换器、提交弹窗、Toast | 底部 `28px` 圆角磨砂玻璃抽屉 + 暗色遮罩（`#00000059`）+ 顶部拖拽指示条 + 顶部亮边 | 不透明 `popover` 底色 + 大扩散阴影 |

### 3.2 同心圆角与间距规范

- **页面水平安全边距**：`12px`（内容岛）/ `14px`（外层悬浮导航胶囊）
- **同心圆角阶梯**：
  - 底部抽屉（Sheet）顶角：`28px`
  - 玻璃卡片 / 不透明内容岛（终端、Diff）：`18px`
  - Compose 多行输入卡片：`22px`
  - 卡片内嵌输入框 / 公钥框：`12px`
  - 快捷键帽 / 行内操作按钮：`10px`
  - 顶栏、底栏导航、筛选标签、主机状态徽章：`999px`（全圆角胶囊）
- **触控热区下限**：所有可点击图标/按钮最小触控区域 `44×44dp`（视觉圆钮 `36px`，透明 padding 扩热区）。

### 3.3 核心色彩（复用桌面 `theme.json`）

| 语义 | 暗色（`yard-night`） | 亮色（`yard-day`） | 用途 |
| --- | --- | --- | --- |
| Ground / Chrome | `#0d1118` | `#e9eef5` | L0 环境底材 |
| Content Island | `#10151e` | `#fcfdff` | 终端 / 编辑器 / Diff（100% 不透明） |
| Primary | `#4d9bff` | `#0b66d4` | 激活导航胶囊、发送钮、主 CTA、光标 |
| Text / Muted | `#e4eaf2` / `#7d899d` | `#1a202c` / `#596578` | 正文 / 次级说明与时间 |
| `blocked`（待处理） | `#f0a43b` | `#a86200` | Amber 脉冲点、卡片微光、待更新 `hc` 胶囊 |
| `done`（已完成） | `#34c772` | `#15783c` | 翠绿圆点、完成提示 |
| `working`（工作中） | `#4d9bff` | `#0b66d4` | 蓝色呼吸点、进度条 |
| `idle`（空闲） | `#6e7b8f` | `#7c899c` | 低饱和静音 |
| Git Add / Mod / Del | `#48c074` / `#d9a13b` / `#f06464` | `#167b3c` / `#9e6200` / `#c62835` | Diff 增改删与文件徽章 |

---

## 4. 动效规范（对齐 `src/ui/tokens.rs` 与 `AGENTS.md`）

移动端复用同一套 **Apple Liquid Glass** 弹簧参数，并通过设置支持 **`动效风格: 流畅 / 轻快 / 关闭`** 及系统 `reduce_motion`：

- **弹簧令牌**：
  - `liquidSpring`（`480 / 34 / 1`）：底部悬浮导航选中胶囊滑动、Bottom Sheet 弹起与回落、筛选药丸切换。
  - `snappySpring`（`660 / 40 / 1`）：按钮/键帽按压微缩回弹（`scale(0.94)`）、`Ctrl`/`Alt` 锁存高亮。
  - `gentleSpring`（`380 / 32 / 1`）：平板/折叠屏分屏切换、键盘弹出时终端岛高度收敛。
- **Agent 状态点**：`blocked` = `ping` 扩散环、`working` = `pulse` 呼吸、`done` / `idle` = 静止。
- **例外边界**：终端输出正文与 Diff 代码正文永不做动画；手指拖拽 Bottom Sheet 与滚动期间 1:1 实时跟手，不叠弹簧延迟。

---

## 5. 五大核心界面规格

### 5.1 收件箱（Inbox · 默认首页）
- **顶部悬浮玻璃栏**：标题 `收件箱` + 副标 `{n} 台主机在线`；右侧圆钮 `搜索`、`+`（直接打开「添加 SSH 主机」弹窗）。
- **筛选胶囊条（水平滚动）**：`全部` / `待处理` / `已完成` / `工作中`（共享滑动药丸动画）。
- **分组列表**：严格按 `需要处理 (blocked/error)` → `已完成 (done)` → `工作中 (working)` → `空闲 (idle)` 排序；`herdr.pinned=1` 组内靠前并带图钉图标。
- **卡片信息密度**：状态点 + 等宽项目徽章（`[NY]`）+ `agent · task` + 主机胶囊（`devbox`）+ 一行关键摘要（待处理用琥珀色、完成用翠绿色、工作中可带 `2px` 进度细条）+ 相对时间。
- **手势交互**：点击进入实时终端并写回 `herdr.seen=<turn>`；左滑露出 `置顶 / 标为未读` 玻璃按钮。
- **空状态**：无已连接主机时直接居中展示「添加第一台 SSH 主机」玻璃卡片（含本机公钥预览与复制）。

### 5.2 Agent 面板（默认对话模式 + `[对话 | 终端]` 切换）
- **顶栏（紧凑悬浮胶囊）**：`< 返回` · 中央标题胶囊（状态点 + `[NY]` + `claude · yard-hc`）· 右侧分段切换 **`对话 | 终端`**。
- **默认「对话」模式**（底层零侵入只读 tail 原生 `.jsonl` + `hc` 发送，详见 [MOBILE_PLAN.md](MOBILE_PLAN.md)）：
  - **结构化消息流**：右对齐浅蓝玻璃用户气泡；左对齐 Markdown 回复、默认折叠的 `▸ 思考过程`、可展开的 `Read / Edit / Bash` 工具卡（`Edit` 带 `+186 -0` 胶囊，点开直跳 `DiffView`）。
  - **待确认快捷条（`OSC 7501 blocked`）**：位于 Compose 上方的琥珀边框玻璃条，提供 `拒绝 (n)` / `允许 (y)` / `切到终端`（可选开启 Claude Hooks 升级为完整结构化审批卡）。
  - **Compose 输入栏**：多行输入框 + 左下 `相册`、`拍照`、`语音输入` + 右下主色圆形发送钮（发消息走 `hc terminal.send`，停任务走 `terminal.interrupt`，传图走 `terminal.put`）。
- **「终端」模式**（一键逃生舱）：
  - **中间终端岛**：100% 不透明 `#10151e`（亮 `#fcfdff`），支持触摸滚屏、双指缩放字号、长按选区复制、点击 URL/`file:line`。
  - **特殊快捷键条（悬浮独立胶囊）**：`Esc`、`Ctrl`（单点锁存，双击常驻）、`Alt`、`Tab`、`↑`、`↓`、`←`、`→`、`^C`、`粘贴`；水平可滚动。
- **键盘避让**：进入面板默认隐藏底部 4-Tab 导航条；软键盘弹起时 `Compose` 条紧贴 IME 上沿，内容区高度平滑收缩。

### 5.3 主机管理 + 添加 SSH 主机抽屉（核心配对流程）
- **主视图**：
  - 顶部 `主机` + 在线/离线统计 + `+ 添加主机` 主色胶囊。
  - 常驻 **本机 SSH 公钥快捷卡**：展示 `ssh-ed25519 AAAAC3... yard@android` + 一键 `复制`。
  - 主机卡片：`devbox`、`server-vm`、`workstation`——显示连接状态点、`user@host:port`、`hc v0.1.23`（落后本机/上游时琥珀描边 + **`更新 hc`** 按钮）、`yard-agent v3`、活跃 Agent 数与延迟、`终端 / 重连` 按钮。
- **「添加 SSH 主机」Bottom Sheet**（按你的要求对齐 Herdr 官方 App）：
  1. **本机 SSH 公钥卡片（置顶）**：显示设备唯一生成的 Ed25519 公钥（私钥加密存于 Android Keystore，永不离开设备），提供 `复制公钥`。附提示：`复制到目标主机的 ~/.ssh/authorized_keys`。`重新生成` 已移至「设置 → SSH 身份密钥」，且必须经过二次确认弹框，避免误换密钥导致已添加主机无法连接。
  2. **必填输入**：
     - `SSH 地址`（支持 IP、域名、Tailscale 地址，自动识别 `user@host:port` 粘贴快捷填充）
     - `端口`（数字键盘，默认 `22`）
     - `用户名`（默认 `root`，自动记上次输入）
  3. **高级选项（默认折叠）**：自定义显示别名、主机指纹校验（TOFU 首次信任并保存，指纹变更强警告）。
  4. **主按钮**：`连接并验证主机` — 连接 → 校验 `hc` 是否存在（缺失时提示一键部署）→ 探测 `yard-agent` → 成功关闭抽屉并刷新主机列表。
  5. 底部安心提示：`直连目标主机，不经过第三方中转服务器`。

### 5.4 代码与 Git Diff 审查（吸收 Paseo 强项）
- **顶栏**：`[NY] 仓库名` + 分支/变更统计胶囊（`main*`、`+18 -6`）+ 右侧分段切换 **`文件` / `Diff`**。
- **变更文件胶囊条**：横向滚动的已修改文件药丸，带 `M / A / D` 色标。
- **内容岛**：100% 不透明 `#10151e`（亮 `#fcfdff`），复用 `nsh-base` 的 `DiffView` / `Editor`（语法高亮、统一 Diff、行号）。
- **悬浮 Git 操作条**（位于底部导航胶囊上方）：`暂存` / `提交`（弹简洁提交信息 Sheet）/ `丢弃`（二次确认）。

### 5.5 响应式断点（手机 vs 平板/折叠屏）
- **紧凑模式（宽度 `< 700dp`）**：单栏 + 底部 4-Tab 悬浮玻璃胶囊（`收件箱` / `终端` / `代码` / `主机`）；进入终端详情隐藏底栏让出键盘空间。
- **展开模式（宽度 `≥ 700dp`，横屏平板 / 折叠屏展开）**：左 `32%`（`260–340dp`）悬浮玻璃侧栏（顶部筛选 + Agent/代码/主机切换）+ 右 `68%` 不透明终端/Diff 内容岛，双栏同步联动。

---

## 6. `mobile/` 目录与 TS ↔ Rust 桥接规划

```text
neo-yard/
├── crates/                      # 桌面与安卓共享的纯 Rust 核心
│   ├── yard-core/               # 共享类型与协议
│   ├── yard-hc/                 # 抽象 Read+Write 传输层，新增 russh feature
│   ├── yard-backend/            # 抽象传输层，复用文件/Git/搜索/符号
│   └── yard-vt/                 # 终端引擎（Phase 0 验证 Zig 交叉编译 Android）
├── src/                         # 桌面纯 Rust UI（零改动、零回归）
├── mobile/                      # 新增：Android 移动端（NSH TSX + Rust 桥接 crate）
│   ├── nsh.json                 # android.minSdk=26, abi=arm64-v8a
│   ├── theme.json               # 复用根 theme.json 色彩与圆角令牌
│   ├── rust/                    # 薄 Rust NSH 模块（暴露给 TS 调用）
│   │   ├── Cargo.toml           # 依赖 yard-* + russh + android keystore
│   │   └── src/
│   │       ├── keys.rs          # Ed25519 密钥生成、读取、复制、重新生成
│   │       ├── ssh.rs           # russh 连接池、TOFU 指纹校验、断线自动重连
│   │       ├── hc_client.rs     # 驱动 yard-hc（events/attach/labels/update）
│   │       └── backend.rs       # 驱动 yard-backend（文件/Diff/Git/上传图片）
│   └── src/                     # TS/TSX UI（Liquid Glass）
│       ├── app.tsx              # 响应式路由 + 主题 + 安全区
│       ├── ui/                  # GlassCard / GlassPill / FloatingTabBar / KeyStrip / ComposeBar
│       └── screens/             # Inbox / Terminal / CodeDiff / Machines / AddHostSheet
└── docs/
    ├── DESIGN.md                # 桌面设计规范
    ├── MOBILE_DESIGN.md         # 本文档
    └── assets/mobile/           # 6 张视觉预览稿
```

### 下一步落地顺序
1. **确认本文档视觉与交互细节**（配色、底部 4-Tab 结构、公钥弹窗字段）。
2. **Phase 0（脚手架与连通性验证）**：安装 `nsh component add android` + NDK，搭好 `mobile/` 空壳和 `russh` + Ed25519 公钥生成，在真机/模拟器实测连上测试主机。
3. **Phase 1（MVP）**：按 `01/02/03/05` 四张设计稿落地收件箱、实时终端、主机管理与添加 SSH 主机弹窗。
4. **Phase 2**：按 `04` 落地代码/Git Diff 审查、传图上传与语音输入；按 `06` 落地平板/折叠屏双栏。
