# dapui 内嵌原生终端（PluginPanel + PluginTerminal）

状态：已实现，待提交（核心 + dapui + 测试）

## 目标

- `PluginPanel` 可选嵌入一个原生 `PluginTerminal`，保留 alacritty 网格（ANSI、光标、Ctrl-C、粘贴、全屏程序）。
- 通过 `helix.open_terminal({ embed: panel_id, top: N })` 把已有 pty 终端挂到面板，而不是 split 新叶子。
- 新增 `helix.term_show(view_id, visible)`，隐藏时不杀 pty。
- `dapui` 底栏新增 `Terminal` 页；切走隐藏，切回显示；面板关闭时 drop 终端并杀 pty。
- 终端插入模式所有键直通 pty；Normal 模式下 `Tab`/`S-Tab` 交给 dapui 切页，`F6` 保留给焦点循环。

## 核心改动

1. `helix-js/src/types.rs`
   - `OpenTerminalReq` 增加 `embed: Option<u64>`、`top: u16`。
   - 新增 `TermShowReq { view_id, visible }` 与 `UiRequest::TermShow`。
2. `helix-js/src/popup.rs`
   - `js_open_terminal` 解析 `embed`（正整数）与 `top`（默认 0）。
   - 新增 `js_term_show`，入队 `UiRequest::TermShow`。
3. `helix-js/src/api.rs`
   - 注册 `term_show`。
4. `helix-term/src/ui/plugin_panel.rs`
   - 字段：`terminal: Option<PluginTerminal>`、`terminal_visible`、`terminal_top`。
   - 方法：`attach_terminal`、`terminal_mut`、`show_terminal`、`visible_terminal_mut`、`detach_terminal`。
   - `render`：先渲染 JS 面板，再在 `area.clip_top(terminal_top)` 上渲染可见终端。
   - `handle_event`：终端可见时优先转发 Key/Paste/Mouse；`F6` 保留；Normal 模式下 `Tab`/`S-Tab` 走 JS onKey。
   - `reset_render_state` 同时清理终端 diff。
5. `helix-term/src/ui/layout.rs` / `compositor.rs`
   - 按 view_id 查面板内终端：`find_terminal_mut` / `find_panel_with_terminal_mut`。
   - 活动叶子是 `PluginPanel` 时，`active_terminal_mut` 返回其可见终端，修正 `terminal_passthrough` 和 `pane_scroll`。
6. `helix-term/src/commands/typed/ui_requests/term.rs`
   - `handle_open_terminal`：`embed` 存在时 attach 到 panel；失败时 drop 终端（回收 pty）。
   - `handle_term_show`。
   - `term_feed` / `term_resize` / `term_clear` / `term_save` 改用 `find_terminal_mut`。
   - `term_close` 支持 detach 嵌入终端。
7. `helix-term/src/commands/typed.rs`
   - 分派 `UiRequest::TermShow`。

## dapui

- manifest 增加 `process: true`。
- 配置：`terminal_shell`（空 ⇒ `${SHELL:-bash}`）、`terminal_top`（默认 2）。
- 状态：`B.terminal_id`、`B.terminal_visible`。
- `bottom_tabs()` 增加 `terminal`（仅当宿主有 `open_terminal` + `term_show`）。
- 进入 Terminal：首次 `open_terminal({ cmd, side:"bottom", size, embed:B.panel_id, top })`；之后 `term_show(id, true)`。
- 离开：`term_show(id, false)`。
- 关闭面板：清空 id，终端随 panel drop 回收。
- 加 `:dapui-terminal` 命令、底栏菜单项、footer 提示。
- `render_bottom` 在 Terminal 页只画 tab 条；正文交给核心终端覆盖。

## 文档与测试

- `plugins/helix.d.ts`、`docs/plugin-api.md` 更新 API 与计数。
- dapui node tests：Terminal tab、首次 embed、切走/切回 show。
- Rust：`cargo test -p helix-view --lib`、`cargo test -p helix-term --lib`、`cargo xtask api-check`。
- 手工：dapui Terminal 页跑 shell、Ctrl-C、粘贴、resize、tab 切换。

## 追加：runInTerminal 路由到 dapui Terminal

状态：已实现，测试通过；release 构建并安装完成（未提交）

### 时序

`runInTerminal` 在 launch 阶段到达，早于第一次 stop；默认 `open_on=first_stop` 时
dapui 底部面板还不存在。因此由 dapui 收到事件后按需打开 Terminal 页并 spawn pty，
核心延迟回复 adapter。

### 步骤

1. `Editor` 增加 `DapTerminalRequest` 队列；`RunInTerminal` 只入队，不立即 reply。
2. `Application::pump_term_events` 发 `dap-run-in-terminal` 事件；dapui 未加载时走
   原有外部终端兜底。
3. `helix.open_terminal` 支持 `cmd: string|string[]`、`cwd`、`env`、`term_pid`。
4. dapui `dap-run-in-terminal` handler：打开 Terminal 页，spawn argv，回复
   `helix.dap.reply_run_in_terminal`；启动失败回 error。
5. dapui 配置 `terminal_auto_focus`（默认 false：只切页，不抢焦点）。
6. 单面板终端槽：已有终端时先 kill 再挂新 pty；后续可扩展多终端。
7. 测试：核心不提前 reply、fallback、event、dapui 只 spawn 一次、argv/cwd/env、错误回复。

### 已知修正点（待应用）

- `helix.term_kill(id)` 的 id 是 **pty_id**，dapui 只有 view_id；不能用它杀嵌入终端。
  已有 Terminal 时直接让新 `attach_terminal` 替换旧组件（Drop 会 kill pty），
  或调用 `helix.term_close(view_id)`。

## 追加实现

- `term_pid`：`open_terminal({onSpawn})` 由 pty worker 发 `TermEvent::Spawn`，dapui 在子进程起来后回复
  `runInTerminal` 的 `process_id`（spawn 失败通过 `onExit` 回 error）。
- 多终端：`PluginPanel` 从单槽改为 `Vec<PluginTerminal>` + active；dapui 用
  `B.terminal_ids`/`terminal_labels` 管理，`:dapui-terminal-switch` 选择。
- 自动切页：嵌入终端**隐藏**时有输出 → 核心发 `term-activity`（view_id），dapui 切回 Terminal；
  `terminal_auto_switch=false` 关闭。程序后来读 stdin/打印提示没有 DAP 事件，这是可用的 pty 活动启发式。

- 2026-12-13：process_id（onSpawn）、多终端槽 + 切换、term-activity 自动切页均已实现；API 300/43，等待 release 构建。

- release: `target/release/hx` 已安装到 `~/.local/bin/hx`；版本显示 HEAD `a8aacfa3`。

- 2026-12-13：定位 lldb-dap<=20 `runInTerminal` 会再起 lldb-dap helper，argv[0] 绕过 wrapper 导致 liblldb-20 找不到；已在 core 改为使用配置 adapter command，并补反向请求 transcript。自检脚本 `contrib/test-dap-run-in-terminal.sh`。hx release 已重编译安装。
