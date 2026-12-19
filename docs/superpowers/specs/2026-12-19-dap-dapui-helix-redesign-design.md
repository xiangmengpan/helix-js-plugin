# DAP / dapui Helix 式重设计规格

> 状态：已批准（2026-12-19，用户确认按推荐方向执行）
> 计划：`docs/superpowers/plans/2026-12-19-dap-dapui-helix-redesign.md`（本地 ignored）
> 基线：worktree `.worktrees/dap-redesign`，起始 commit `89e6779e1`；`cargo fmt --all --check` 0；`cargo test -p helix-dap` 28 passed；主工作区另有未提交的插件系统重设计改动，本 worktree 不触碰。

## 1. 目标与非目标

**目标：** 删除 `plugins/dapui`，把调试状态和动作收回核心；UI 只用原生 picker、只读 scratch buffer、gutter 与状态栏；普通键位不被调试接管；调试不改用户布局、不写项目内状态文件。

**非目标：** 不改 `helix-dap` 传输协议；不新增调试插件；不保留 `[keys.debug]`、debug 工作区、面板专属键位/hydra/动作菜单；不在本次重新实现 inline values；不顺手改插件系统重设计。

## 2. 能力盘点与映射

### 2.1 核心状态归属

- `Editor` 持有：断点表（已有 `BreakpointStore`）、`debug_watches`、`debug_output` 环形日志、调试 scratch buffer 文档 id、`debug_variables_ui` 行节点映射。
- `helix-dap::Client` 持有会话运行态（线程/栈帧/能力）；新增已启用异常过滤器集合。
- `helix.dap.*`、`dap_sessions_json` / `dap_breakpoints_json` / `dap_configs_json` 仅作外部调用/快照入口，不再承担 dapui UI 镜像。

### 2.2 `:dapui-*` 命令分类（全部删除，不保留别名）

| 组 | 命令（grep 集合） | 新入口 / 处置 |
|---|---|---|
| 面板/布局/焦点 | `dapui`, `dapui-focus`, `dapui-close`, `dapui-layout`, `dapui-resize`, `dapui-hydra`, `dapui-menu`, `dapui-help`, `dapui-inline-values`, `dapui-sort-variables`, `dapui-select-*`, `dapui-search`, `dapui-next-match`, `dapui-prev-match`, `dapui-collapse-all`, `dapui-expand-branch` | 删除；布局/焦点/hydra/菜单/inline values/多选排序不再是概念 |
| 底部 REPL/终端/输出 | `dapui-repl*`, `dapui-output*`, `dapui-terminal*` | REPL tab/终端 tab 删除；Output 改 `:debug-output` 只读 buffer；求值 `:debug-eval` 提示符；`runInTerminal` 走外部终端兜底/terminal 插件 |
| 断点页 | `dapui-breakpoints`, `dapui-breakpoint-*` | `:debug-breakpoints` picker + 源码 gutter；增删/条件/日志仍走核心 `:debug-toggle-breakpoint` / `:debug-edit-condition` / `:debug-edit-log` / `:debug-breakpoint-locations`；标记/批量/过滤/复制等面板专用操作删除 |
| 异常/函数/数据/指令断点 | `dapui-exception`, `dapui-exception-condition`, `dapui-exception-editor`, `dapui-exception-filters`, `dapui-function-breakpoint`, `dapui-data-breakpoint` | 异常过滤改 `:debug-exception-filters` picker + 现有 `:debug-enable-exceptions`/`:debug-disable-exceptions`；`:debug-exception-info` 输出异常详情；函数断点 `:debug-function-breakpoint`；data/instruction 断点保留 `helix.dap.*` API（无默认 UI，列入后续） |
| 变量/监视 | `dapui`, `dapui-watch`, `dapui-delete-watch`, `dapui-edit-watch`, `dapui-watches*`, `dapui-clear-watches`, `dapui-clear-failed-watches`, `dapui-copy-value`, `dapui-set-value`, `dapui-copy-subtree`, `dapui-session-*` | `:debug-variables` 只读 scratch buffer（Locals + Watches，行级节点）；`:debug-add-watch [expr]`、`:debug-clear-watches`、`:debug-set-value <value>`、`:debug-copy-value`、`:debug-expand`、`:debug-collapse`；会话切换用 `:debug-sessions` picker；重命名/固定/关闭会话删除 |
| 反汇编/内存/模块/源 | `dapui-disassemble`, `dapui-disassembly`, `dapui-memory`, `dapui-modules`, `dapui-loaded-sources` | `:debug-disassemble [address]`、`:debug-memory [address] [count]` 只读 buffer；`:debug-modules`、`:debug-loaded-sources` picker |
| 状态栏 | `dapui/lib/statusline.js` 的 `register_statusline_segment("dap")` | 核心 `dap` 状态栏段（native 状态栏）+ 核心状态导出给 statusline 插件；删除插件注册 |

### 2.3 核心 dapui 特判清单（删除/改造）

- `helix-term/src/application.rs`：`dapui_loaded`、`dap-run-in-terminal` 事件分支、`dap_terminal_pending`/`expire_dap_terminal_pending`、`ensure_debug_perspective`/`release_debug_perspective` 调用、流式输出只发事件（改为同时写入核心 `debug_output`）。
- `helix-term/src/compositor.rs`：`WorkspaceKind::Debug` / `inactive_workspace` 双工作区、`sync_debug_panel_focus`、调试键提示切换。
- `helix-term/src/input_router.rs` / `helix-term/src/ui/editor.rs` / `helix-term/src/ui/plugin_panel.rs`：`DebugPaused` 键层、`is_dapui_scope`、`debug_global_hints`、`debug_key`、`set_debug_keys` 面板调试键接管。
- `helix-term/src/keymap/default.rs` / `helix-term/src/config.rs`：`dap_keymap`、`keys_debug`、`[keys.debug]` 覆盖、`debug_workspace_toggle`、`space G w`、`debug_help` 的 dapui 文案。
- `helix-term/src/commands.rs` / `commands/typed.rs`：`debug-workspace`、`debug-help` 中的 dapui 面板说明、keys 帮助中的 debug 作用域。
- `helix-term/src/plugin_protocol.rs`、`helix-js/src/tests/plugin.rs`、`helix-term/tests/test/plugin_dapui.rs`、`debug_perspective.rs`：dapui 内置清单与旧测试。
- `plugins/init.js`：`safe_load("dapui")`。
- `helix-js`：`pane.set_debug_keys`、`OpenTerminalReq.top`（dapui tab 条）移除；`workspace-change` 事件保留为通用空事件或随双工作区删除。

### 2.4 原生视图与命令（核心新增）

- Picker：`:debug-breakpoints`、`:debug-sessions`（已有）、`:debug-switch-thread`、`:debug-switch-stack-frame`、`:debug-exception-filters`、`:debug-modules`、`:debug-loaded-sources`。
- 只读 scratch buffer（`descriptor` 名称 `*debug-output*`、`*debug-variables*`、`*debug-disassembly*`、`*debug-memory*`、`*debug-exceptions*`）：
  - `:debug-output`：从核心 `debug_output` 渲染；`:debug-output-clear` 清空。
  - `:debug-variables`：拉取当前帧 scopes/variables（递归到有限深度），行->节点映射存在核心扩展；命令按当前行解析。
  - `:debug-eval [expr]`：无参数打开提示符预填选区/光标词；结果写入 Output 并显示状态。
  - `:debug-disassemble [address]`：当前帧 IP/参数地址，经 DAP `disassemble` 写 buffer。
  - `:debug-memory [address] [count]`：经 `readMemory` 写十六进制/ASCII buffer。
  - `:debug-exception-info`：经 `exceptionInfo` 写只读 buffer。
- 键位：只保留普通 normal 键表的 F5/F9/F10/F11/S-F11/S-F10 与 `space G` 普通菜单；删除 F6/debug layer/keymap。`space G` 菜单更新为普通命令：launch、breakpoints、edit condition/log、exceptions、pause、restart、thread/frame pickers、variables、output、eval、run-to-cursor、sessions、terminate、detach、help。

## 3. 验收与边界

- 删除 `plugins/dapui/` 与全部 `:dapui-*` 命令；核心无 dapui 特判（`rg -n 'dapui|is_dapui_scope|dapui_loaded|set_debug_keys|terminal_top'` 只剩迁移文档/历史注释）。
- 暂停且任意 buffer 聚焦时，普通模式 `n/s/o/c/p/r` 保持 Helix 语义。
- 命中停止不改变分屏、不开面板、不切工作区、不写 `.helix/dapui-layout.json` 或 `.helix/breakpoints.json`。
- 新增集成测试：`:debug-output` 渲染、`:debug-variables` 只读 buffer 与行操作、断点 picker、`:debug-eval` 结果进 Output、停止不改布局、会话结束清理。
- 门禁：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`（允许既有项）、`cargo test -p helix-dap`、`cargo test -p helix-term --lib`、`cargo test -p helix-term --test integration`（相关过滤至少通过）。

## 4. 基线与回退

- 基线（row 0）：`git status --short` 干净；`cargo fmt --all --check` exit 0；`cargo test -p helix-dap` 28 passed；`cargo test -p helix-term --lib` 与 integration 结果见本行提交回执。
- 回退：每行独立 commit，只含该行文件；不修改主工作区其他 agent 的未提交改动。
