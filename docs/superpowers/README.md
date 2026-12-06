# 历史归档（不要当作当前文档）

这里记录的是**当时**的设计规格（`specs/`）、实现计划（`plans/`）与交接记录（`handoff/`）。

随仓库跟踪的只有 `specs/`（92 篇）与本 README；`plans/`（76）与 `handoff/`（23）是本机的
agent 工作产物，已被 `.gitignore` 忽略，不会随仓库分发（本机合计 192 个文件）。

**用途**：回答“为什么这么设计”。
**不是**当前 API / 路径 / 行为的依据 —— 其中的名字与路径**可能已过时**，例如：

- 扁平 API（`helix.focus` / `helix.get_layout` / `helix.buffers` / `helix.layout_fix` …）
  已在后续被命名空间取代（`helix.pane.*` / `helix.buffer.*` / `helix.layout.*`）
- 插件路径 `plugins/features/<name>.js` 已迁为 `plugins/<name>/plugin.js`
  （见 [`../plugin-layout.md`](../plugin-layout.md)）
- `helix.restore_layout` 曾标为“未接线”，后来已实现

## 按主题找

| 主题 | 去哪找 |
|---|---|
| JS 运行时 / 插件系统（2026-08 大迁移） | `specs/`、`plans/` 下的 `*js-*`（约 115 篇），可从 `2026-08-09-js-entry-design.md` 开始 |
| 插件管理器 / 安装 / 依赖 | `*plugin-manager*` · `*plugin-api*` · `*plugin-deps*` · `*plugin-git-install*` · `*plugin-update*` |
| 窗口 / 布局 / 焦点 | `*window-mode*` · `*layout*` · `*panel-focus*` · `*multipanel*` |
| 面板 / 键位 / which-key | `*panel-keybinding-scopes*` · `*which-key*` · `*keymap*` |
| LSP / DAP | `*lsp*` · `*dap*` |
| Arsenal / server-manager | `*arsenal*` · `*server-manager*` |
| 其他 | `*statusline*` · `*code-folding*` · `*cross-platform*` · `*filetree*` |

> 命名规则：`YYYY-MM-DD-<主题>(-design).md`；同一主题的 `specs/` 与 `plans/` 通常成对出现。

**当前文档的入口**：[`../README.md`](../README.md)（docs 索引）。
