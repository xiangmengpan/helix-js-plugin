[English](README.md) · [中文](README.zh-CN.md)

<div align="center">

<h1>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="logo_dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="logo_light.svg">
  <img alt="Helix" height="128" src="logo_light.svg">
</picture>
</h1>

**Helix + JS 插件系统 + 窗口模式(zellij 化)**

</div>

## 这是什么

基于 [Helix 编辑器](https://github.com/helix-editor/helix) 的分支，提供 JavaScript 插件系统、
zellij 式平级窗格模式、增强终端和核心 DAP 调试界面。

- **JS 插件系统**：内置 Boa 引擎与契约 v2 声明式 `definePlugin` SDK；内置插件走 `inprocess`，
  第三方插件默认 `process` 隔离；能力检查受 manifest 约束；支持声明式命令/事件/键位、原生 picker
  与内置插件集合。
- **zellij 式平级模式**：`C-w` Pane / `C-g` Locked，内建 resize/scroll 子前缀；
  compositor 布局树中每个窗口都是叶子。
- **终端**：核心 `:term [cmd...]` 打开基于 `alacritty_terminal` 的原生终端 pane，使用 Helix
  Normal/Insert 语义（`Esc` 回 Normal；`C-w`/`:` 保持 Helix 全局键），支持 reflow、鼠标上报、
  括号粘贴、滚动缓冲与 host PTY 桥接；布局/隐藏/关闭复用 pane 命令。
- **DAP 调试**：核心持有调试状态与 `:debug-*` 命令；界面使用原生 picker 与只读 scratch buffer
  （`*debug-output*`、`*debug-variables*`、`*debug-disassembly*`、`*debug-memory*`、
  `*debug-exceptions*`），状态栏提供核心 `dap` 段。
- **Markdown 预览**：`:markdown-preview-float` 与 `:markdown-preview-pane`。
- **内置插件**：`tutor`、`plugin-manager`、`dashboard`、`picker`、`statusline`、
  `filetree`、`commandline`、`which-key`、`arsenal` 与 `widgets` 库。

原版 Helix 文档：[官网](https://helix-editor.com) · [文档](https://docs.helix-editor.com/) · [键位表](https://docs.helix-editor.com/keymap.html)

## 构建

```bash
cargo build --release
# 需要 nerd font 终端字体以显示图标
```

## 核心依赖

- [boa](https://github.com/boa-dev/boa) — 嵌入式 JavaScript 引擎（插件系统）
- [vte](https://github.com/alacritty/vte) — 终端模拟器转义序列解析器
- [notify](https://github.com/notify-rs/notify) — 文件系统事件监听

## 文档

- **全部文档**：[`docs/README.md`](docs/README.md)
- **插件 API**：[`docs/plugin-api.md`](docs/plugin-api.md)（契约 v2 `definePlugin` SDK）
- **插件布局与命名**：[`docs/plugin-layout.md`](docs/plugin-layout.md)
- **插件迁移**：[`docs/plugin-migration-v2.md`](docs/plugin-migration-v2.md)
- **DAP 使用**：[`docs/dap-usage.md`](docs/dap-usage.md)
- **架构**：[`docs/architecture.md`](docs/architecture.md)
- **类型定义**：[`plugins/helix.d.ts`](plugins/helix.d.ts)
- **设计记录**：[`docs/design/`](docs/design/)
- **生成的命令/语言文档**：[`book/src/generated/`](book/src/generated/)

## 致谢

上游 [Helix 编辑器](https://github.com/helix-editor/helix)（Kakoune/Neovim 灵感，Rust 编写）——
本项目所有基础能力来自它，本分支仅在其上增加 JS 插件系统、窗口模式、终端与调试增强。
