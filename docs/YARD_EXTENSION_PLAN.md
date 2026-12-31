# Yard 可插拔需求与任务扩展实施方案

## 0. 目标与边界

为 `neo-yard` 桌面端接入 **NSH `v0.12.0` 原生签名扩展体系（`.nshpkg`）**，并实现第一个独立可插拔扩展 **`Yard`**（扩展 ID：`com.skyland.neoyard.yard`）：

- **纯原创命名与数据目录**：唯一数据目录为项目根目录下的 **`.yard/tasks/*.md`**（如 `Y-001.md`）。代码、注释、文件名、UI 文案和测试中严禁出现其他任务工具名称。
- **架构最小改动原则**：现有桌面端 ~99% 的纯 Rust 工作台（侧栏、顶栏、底栏、编辑器、终端、Diff、SSH、`herdr-core`、动效与液态玻璃）保持不变；仅在最外层增加一层极薄的 `App.tsx` 壳用于加载 `.nshpkg` 扩展并渲染扩展 Tab 面板。
- **严格隔离**：
  - 不修改 `mobile/`、`crates/yard-agent`、`herdr-core`、`tools/`。
  - 不碰本地密钥目录（如 `<key-dir>\`）中的任何私钥内容（只读取公钥值 `AhrvWNzn6hJr9nLTIJzFl2kFVH9vMMc9XIqwOuRK2xA=` 写入 `nsh.json`）。
  - 源码放 **`ext-src/yard/`**，避免与 `nsh package` 自动扫描的预装扩展目录 **`extensions/`**（仅放签好名的 `.nshpkg`）冲突。
  - 不执行 `git commit` / `git push` / `gh release`。

---

## 1. 宿主侧改动清单

### 1.1 规范更新
- 更新 `AGENTS.md`：在“架构与许可证红线”中注明例外——桌面端最外层允许一层极薄 `App.tsx`（QuickJS-NG）壳仅用于加载受 `extensions.roots` 验签的 `.nshpkg` 扩展，核心 UI、终端、编辑器与文件数据面保持纯 Rust。

### 1.2 `nsh.json`（根桌面端）
- 移除 `"root": "App"`，改为 `"entry": "App.tsx"`（保留 `"rust": "."` 与现有 `"updater"`、`"windows"` 字段）。
- 新增：
  ```json
  "extensions": {
    "api": "1.0",
    "roots": ["AhrvWNzn6hJr9nLTIJzFl2kFVH9vMMc9XIqwOuRK2xA="]
  }
  ```
- 若 `nsh package` / `nsh run` 对桌面端 `App.tsx` 有额外 `tsconfig.json` 或 `capabilities` 要求，按 `nsh v0.12.0` 最小集合配置（扩展文件读写走 `YardHost` 桥，**不**给扩展开放裸 `fs/promises`）。

### 1.3 `TabKind::Extension`（单层扁平 Tab）
在 `src/state/types.rs`：
- `TabKind` 新增 `Extension` 变体（或在 `TabItem` 增加 `ext_id: Option<String>`、`ext_panel_id: Option<String>`，保持 `TabKind` 为 `Copy` 以最小化全仓改动！）。
- 在 `src/state/store.rs`、`src/views/content.rs`、`src/views/sidebar.rs`、`src/views/status_bar.rs`、`src/views/overlays.rs` 所有 `TabKind` 匹配处补全 `TabKind::Extension` 分支：
  - Tab 栏显示项目徽章（如 `[NY]`）+ 图标 + 面板标题；支持拖拽排序、关闭、固定、分屏（左看板右终端）。
  - 切换 Tab 时侧栏文件树、Git、底栏主机与分支照常同步所属项目。
  - `src/views/content.rs` 中 `TabKind::Extension` 的窗格体渲染一个占位容器，并用 `element_ref` / `on_layout` 或几何计算把当前激活扩展槽位 `{ tabId, extId, panelId, projectId, x, y, width, height, occluded }` 同步给 `YardHost`（任意 Rust 浮层/菜单/命令面板/拖拽活跃时置 `occluded = true`）。
  - **注意**：`App` 顶层若仍有 `on_key_down` / 全局快捷键 / `win.on_focus_change` / `win.on_mode_change` / `set_color_scheme`，必须验证在 `App.tsx` 壳模式下依然 100% 生效（参照 `nsh v0.12.0` 的 `examples/rust-exports`：`mount(() => <Window id="main">...</Window>)`）。

### 1.4 宿主原生桥 `src/native/ext_bridge.rs`（导出到 `neo-yard` native module）
通过 `#[native_module("neo-yard")]` 暴露 `YardHost` 模块（以及现有 `App` 组件），遵循“最小受限接口”：

1. **项目上下文**
   - `activeProject()` -> `{ id, name, code, cwd, hostId, isRemote } | null`
   - `onProjectChange(cb)` -> 取消函数（或供 `App.tsx` 订阅的 reactive accessor）
2. **受限文件 IO（全部复用现有 `yard-backend` / SSH 远端后端）**
   - `listDir(projectId, relPath)` -> `Promise<string[]>`
   - `readText(projectId, relPath)` -> `Promise<string>`
   - `writeText(projectId, relPath, content)` -> `Promise<void>`（原子写，自动创建父目录）
   - **安全校验**：严格规范化 `relPath`，拒绝绝对路径、`..` 越界、以及 `.git/` 等非法路径，且仅限 `.yard/` 子树（可在桥接层强制要求 `relPath` 以 `.yard/` 开头或等于 `.yard`）。
3. **入口与面板注册（装上才出现，卸掉就消失）**
   - `registerCommand(id, title)` / `unregisterCommand(id)`：注入现有 `Ctrl+K` / `Ctrl+Shift+P` 命令面板；执行时回调 JS 注册的处理函数。
   - `registerPanel(extId, panelId, title)` / `unregisterPanel(extId, panelId)`：
     - 自动出现在右上角 **`+` 新建菜单**底部分隔线后的 **「插件」分组**（`src/views/content.rs`），点击即在当前窗格打开 `TabKind::Extension`。
     - 自动同步到 **设置浮层（`Ctrl+,`）→ 「插件」栏**（展示已装扩展名称、版本、状态、启停/卸载入口）。
   - `openFile(projectId, relPath)`：复用现有 Editor Tab 打开对应 `.md` 文件。
4. **Agent 闭环**
   - `listInstalledAgents(projectId)`：复用 `probe_agents_for_host` / `agent_probe` 返回已安装 CLI 列表。
   - `launchAgent(projectId, cliKey, title, prompt)`：复用 `new_agent_tab` 启动终端 Tab，并在终端就绪后向其发送首条任务提示词（若无法保证即时就绪，返回 `{ tabId, terminalAddress }` 并用短异步等待 `hc_address` 绑定后调用 `terminal.send` / `send_text` 注入）。
   - `focusTerminal(address)`：聚焦已有终端 Tab。
   - `agentStatuses()`：返回 `{ [terminalAddress]: { state, msg } }`（映射 `blocked | working | done | idle | error`）。
5. **外观与工具**
   - `theme()` / `onThemeChange`：返回 `{ dark, glassOn, motionMode, tokens }`，保持扩展面板与液态玻璃深浅色/动效模式实时一致。
   - `notify(msg)`：走现有状态栏/Toast 通知。
   - `clipboardWrite(text)`：复用系统剪贴板。

### 1.5 薄壳 `App.tsx` + 类型定义 `yard-api.d.ts` + `tsconfig.json`
- `App.tsx`（约 50～100 行）：
  - 挂载 `<Window id="main" ...>`（保持 `frame="none"`、`backdrop="sidebar"`、`minWidth={680}`、`minHeight={420}`、`defaultWidth={1280}`、`defaultHeight={800}`、`defaultPosition="center"`，与原 `src/lib.rs` 一致）。
  - 构造 `api: YardApi`（把 `YardHost` 桥、命令/面板回调注册表封装干净），启动时调用 `Extensions.activate(api)`。
  - 在 `<App />` 同层按 `YardHost.activeExtSlot()` 的 `{ x, y, width, height, occluded }` 精确贴合渲染当前激活的扩展 `<View>`；当 `occluded` 为 true 或无扩展 Tab 激活时隐藏并禁用指针事件，确保 Rust 浮层/弹窗层级永远正确。
- 注意：`nsh-core` 中 `effect` 不能同步写信号；所有异步操作走 `spawn` / Promise。

---

## 2. 扩展包 `ext-src/yard/`（精简进阶版 MVP）

目录结构：
```text
ext-src/yard/
├── nsh.json          # id: com.skyland.neoyard.yard, version: 0.1.0, build: 1, entry: Yard.tsx
├── frontmatter.ts    # ~80 行纯 TS Frontmatter 与正文分段解析/序列化（保留未知字段）
├── store.ts          # 读写 .yard/tasks/Y-xxx.md、生成自增 ID、记录时间线、筛选逻辑
└── Yard.tsx          # 液态玻璃三列看板 + 台账视图 + 快速新建弹窗 + 右侧详情抽屉
```

### 2.1 数据格式（`.yard/tasks/Y-001.md`）
严格保留 **8 个核心 Frontmatter 字段** + **3 段正文**：

```markdown
---
id: Y-001
title: 修复移动端空标题尾随分隔点
status: doing               # todo | doing | done
priority: p1                # p0 | p1 | p2
requester: 小王             # 提出人
requested_at: 2026-12-31 00:25
source: 微信群              # 微信群 | 飞书 | 会议 | Issue | 口头 | 自提
terminal: t14               # 可选：绑定的 hc 终端地址
---

## 原话
原样粘贴聊天记录、会议要点或问题描述。

## 验收
- [x] 空标题自动回退到目录名或终端地址
- [ ] 补充对应单元测试并通过

## 记录
- 2026-12-31 00:30 创建（小王 · 微信群）
- 2026-12-31 00:42 派给 opencode（终端 t14）
```

*(不实现：其他工具目录兼容、`config.yml`、拖拽换列、草稿池、独立归档区、依赖图、周报导出。保持代码极简好维护！)*

### 2.2 UI 与交互（遵循 `AGENTS.md` Apple Liquid Glass 规范）
- **单行工具条**：
  - 搜索框（匹配 ID、标题、提出人、原话）
  - 筛选胶囊：优先级（`全部 / P0 / P1 / P2`）、提出人（自动汇总现有任务提出人）
  - 视图切换：**`看板 | 台账`**
  - 按钮：`↻` 刷新、`+ 新建`
- **空仓库引导**：当 `.yard/tasks/` 不存在或为空时，展示轻量玻璃引导卡（说明用途 + `+ 新建第一个需求` / `初始化 .yard/`）。
- **看板视图**：
  - `待办 (todo)` / `进行中 (doing)` / `已完成 (done)` 三列等宽（窄窗支持水平滚动）。
  - 卡片展示：`ID`（等宽）、优先级徽章、标题（最多 2 行）、`提出人 · 提出时间 · 来源`、验收进度（`1/2` + 细进度条）、绑定终端时的实时状态点（`blocked` 橙色、`working` 蓝色、`done` 绿色、`idle` 灰点）、快捷状态流转按钮（无需拖拽）。
- **台账视图**：
  - 紧凑列表：`ID | 标题 | 提出人 | 提出时间 | 来源 | 优先级 | 状态 | Agent 状态`。
  - 支持按提出时间倒序查看，一眼看清“谁什么时候提了什么需求”。
- **快速新建弹窗（Windows 下 100% 不透明）**：
  - 标题（必填）
  - 提出人（默认记忆上次输入，可点常用项或手输）
  - 提出时间（自动填当前 `YYYY-MM-DD HH:mm`，可手改回补历史需求）
  - 来源渠道（胶囊点选：`微信群 / 飞书 / 会议 / Issue / 口头 / 自提`）
  - 优先级（`P0 / P1 / P2`）
  - 原话 / 背景（多行文本框）
  - 验收项（可选，每行一条自动生成 `- [ ] ...`）
- **右侧详情抽屉（`360px`）**：
  - 顶部溯源卡（提出人、提出时间、来源）
  - 可交互验收清单（点击 `- [ ]` 即时写回 `.md` 并刷新进度）
  - 原话预览与进展记录时间线
  - 底部按钮：**`派给 Agent`**（选择已安装 CLI，自动启动终端投喂 `.yard/tasks/Y-xxx.md` 路径与验收标准，更新 `status: doing` 与 `terminal`）、**`打开 .md`**（调用 `openFile`）、**`待办/进行中/已完成` 快捷切换**。
- **动效**：遵循 `theme().motionMode`（`fluid / snappy / off`），抽屉开关、视图切换、按钮按压均带过渡动画（无瞬跳硬切），`off` 时立即到位。

---

## 3. 验证与验收标准

必须全部实测通过并给出清晰结果：

1. **单元测试**
   - Rust：`cargo check --all-targets`（0 warnings）+ `cargo test --lib`（新增 `ext_bridge` 路径越界校验与 `TabKind::Extension` 状态机单测）。
   - Extension：`frontmatter.ts` 与 `store.ts` 的往返解析/保留未知字段/自增 ID/勾选验收项/追加时间线单测（可用 node/bun 跑 TS 测试，或在仓库内加轻量测试脚本）。
2. **扩展构建与验签**
   - 用 `nsh publish ext-src/yard --extension --app . --key <key-dir>\yard-ext-dev.secret --cert <key-dir>\yard-ext-dev.cert -o extensions/com.skyland.neoyard.yard-1.nshpkg` 产出并执行 `nsh verify`。
3. **运行态验证**
   - `nsh check .` 零错误通过。
   - 使用 `nsh dev` 或 `nsh run . --port 8796 --extension ext-src/yard`（`RUST_LOG=warn`）验证不崩不报错、无 `warn`：
     - 顶栏 `+` 菜单出现 `插件 · Yard`；`Ctrl+K` 可搜索 `Yard`；设置 `Ctrl+,` 可见已安装扩展。
     - 打开 `Yard` Tab 后与现有文件/终端 Tab 平等混排，侧栏自动同步。
     - 可创建需求（记录提出人、时间、来源、原话）、切 `看板 | 台账`、在详情抽屉勾选验收项并写回真实 `.yard/tasks/Y-001.md`、点 `打开 .md` 正常在 Editor Tab 打开。
   - **实测内存**：记录 `nsh run` 进程的 `WS_MB` / `Priv_MB`（对比纯 Rust 版 `WS 98.6 MB / Priv 188 MB`）。
4. **打包检查**：`nsh package --target windows` 验证在 `App.tsx` 壳模式下仍能打包且正确校验内置 `extensions/com.skyland.neoyard.yard-1.nshpkg`（如耗时较长可先验证 `nsh check` + `nsh publish --extension` + `nsh verify`）。
5. **禁令**：不出现其他竞品任务工具名；不 `git commit` / `git push`；不泄露私钥。
