<p align="center">
  <img src="assets/icon/icon.png" width="96" alt="Yard" />
</p>

<h1 align="center">Yard (neo-yard)</h1>

<p align="center">
  面向多 Agent、多终端与远程 SSH 主机的原生工作坞（桌面端 + 安卓端）
</p>

## 简介

Yard 是一款基于 Rust 原生构建的跨项目终端与代码工作坞，整合了实时多机终端会话、文件编辑与 Diff 审阅、Git 管理、工作区搜索与轻量扩展机制，同时提供配套的 Android 客户端。

- **多机与终端**：多终端标签与横/纵分屏、平滑滚动、IME 输入、选区与超链接识别、回滚搜索、实时 Agent 状态停靠栏，支持通过 SSH 接入远程 Linux / Windows 主机。
- **编辑与 Git**：多编码无损读写、语法高亮、分栏/行内 Diff 对比、文件大纲、轻量定义/实现跳转、工作区全文搜索，以及 Git 变更统计、暂存与提交。
- **界面与外观**：液态玻璃 / 经典纯色双外观与深浅色自适应，支持简体中文 / English 实时切换，提供完整动效风格设置（流畅 / 轻快 / 关闭）。
- **扩展与自动更新**：桌面端支持验签 `.nshpkg` 扩展插件；桌面端与安卓端均内置签名自动更新，支持主备双渠道切换。

## 快速开始

```powershell
# 开发启动桌面端
nsh dev

# 检查与定向单测
cargo check --lib
cargo test --lib -- <module>

# 后端单元测试
Set-Location crates
cargo test -p yard-core -p yard-backend -p yard-hc -p yard-vt

# 打包 Windows 安装包
pwsh -NoProfile -File dev/package_release.ps1
```

开发约定与 UI/动效规范见 [AGENTS.md](AGENTS.md)，设计与规划文档见 `docs/`。

## 仓库结构

```text
neo-yard/
├── Cargo.toml        # 桌面端 Rust 应用
├── nsh.json          # 桌面端应用配置与更新源
├── App.tsx           # 桌面端扩展宿主薄壳
├── src/              # 桌面端 UI、状态、终端与原生集成
├── crates/           # 共享 Rust 后端（core / backend / hc / vt / agent）
├── mobile/           # Android 客户端
├── ext-src/          # 扩展源码
├── infra/            # 分发镜像 Worker 配置
├── dev/              # 发布与打包脚本
└── docs/             # 设计与规划文档
```
