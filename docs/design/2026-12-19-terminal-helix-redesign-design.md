# Terminal Helix 式重设计规格

> 状态：已批准（2026-12-19，按推荐方案执行）
> 基线：`origin/slim` @ `ac699d928`；隔离 worktree `.worktrees/terminal-redesign`，分支 `terminal-redesign`
> 决策：D1=A（Normal 复用 Helix 输入路由/全局键 + 核心只读滚动/复制命令）、D2=Normal-first、D3=删除 `plugins/terminal` 并由核心持有命令、D4 删除终端专用模式/按键钩子/全局状态 API，保留 DAP 所需的 `open_terminal`/`term_write`/`term_kill`/`term_resize` 等基础 API。

## 1. 目标与非目标

**目标：** terminal 成为布局树里的普通内容 pane；使用 Helix 的 Normal/Insert 模态语义；删除 lazyvim 风格的 `C-\` 切换、四种显示模式（floating/fullscreen/minimized/dock）、终端专用按键决策钩子和全局状态文件；核心提供精简的 `:term [cmd...]` 命令。

**非目标：** 不改 pty/终端的 alacritty 引擎能力（reflow、鼠标上报、括号粘贴、宽字符、scrollback）；不实现 Windows ConPTY；不做完整只读 Helix buffer 的文本对象/搜索（D1-B 另一个规格）；不创建 PR。

## 2. 目标行为

### 2.1 核心命令与布局

- 删除 `plugins/terminal/` 与 `plugins/init.js` 中的加载；内置插件清单与文档同步为 10 个。
- 核心命令 `:term [cmd...]`：在底部分屏打开终端；无参数时使用 `$SHELL`（Unix，缺省回退 `sh`）；显式参数按 shell 命令字符串执行。
- 关闭/隐藏/缩放复用既有 pane 语义：`C-w x`/`:content-hide` 隐藏但保活 pty；`:content-close`/`:pane-close` 销毁内容并回收 pty；`:pane-zoom` 全屏。
- terminal 不再有独立显示模式；`TermMode`、`set_terminal_mode`、floating/minimized/fullscreen 分支全部删除。

### 2.2 模态语义

- 删除 `TermInputMode` 与 `C-\` 切换；终端聚焦时的 Insert/Normal 状态直接使用 Helix 的 `Editor::mode`。
- 打开 terminal 默认处于 Normal 模式。
- Insert：按键直通 pty；`Esc` 回到 Normal，不关闭/不最小化终端。
- Normal：`C-w` 走全局 Pane 模式；`:` 交给 Helix 打开命令提示符；`i`/`a` 进入 Insert。
  终端 Normal 键先经当前 `EditorView` 的 Helix Normal keymap 解析（用户 `[keys.normal]` 与插件 `helix.map("normal", …)` 可把键映射到核心终端命令 `term-scroll-*` / `term-yank`；默认 Normal 命令映射到只读终端动作），未识别命令消费，不落入隐藏的编辑器文档：
  - 滚动：`j/k`、`PageUp/PageDown`、`C-u/C-d`、`C-b/C-f`、`gg/G`。
  - 复制：`y` 把可视区或键盘选区写入 `"`/`+` 寄存器；鼠标本地拖选保留。
  - 键盘选区：`v` 起锚，`h/j/k/l` 扩展，`gg/G`/`home`/`end` 跳转，`y`/`:term-yank` 复制，`Esc` 取消。

### 2.3 清理的 API / 事件

- 删除 JS API：`set_terminal_mode`、`term_state`；删除 TS 类型 `TerminalMode`、`TermKeyResult`。
- 删除事件：`term-key`（按键决策钩子）、`term-mode-change`；保留生命周期通知 `term-open`/`term-activity`/`term-exit`/`term-close`/`term-resize`/`term-title`。
- 保留通用能力：`open_terminal`、`term_write`、`term_kill`、`term_resize`、`term_clear`、`term_feed`、`term_show`（嵌入面板可见性）、`term_list`/`term_close`/`term_save` 作为外部插件/协议调用面；不再有终端专用按键/模态决策钩子。

## 3. 验收与测试

- 新增 `helix-term/tests/test/terminal_helix.rs`：
  - `:term` 无需插件即可打开终端叶子；分屏存在且 `editor.mode() == Normal`。
  - Normal 下 `i`/`a` 进入 Insert，按键写入 pty（回显/网格可见）；`Esc` 回到 Normal，终端仍存在。
  - Normal 下 `C-w` 进入 Pane 模式（`C-p` 不再在 Insert 拦截；Normal 下有效）、`:` 打开命令提示符。
  - 关闭/隐藏语义：`C-w x`/`:content-hide` 保留 pty，`:content-close` 销毁终端。
  - 旧模式/API 不再出现（模式字段、term-key、term-mode-change、term_state）。
- 旧测试更新：删除/改写 `plugin_terminal_hooks.rs` 中 `term-key`/`term-mode-change`/模式字段断言，删除 `plugin_terminal_modes.rs` 中浮动/最小化/`C-\`/terminal 插件配置/契约测试，删除 `helix-js/src/tests/term_pty.rs` 中 `set_terminal_mode`/`term-key`/`term_state` 测试。
- 门禁：`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`（允许既有项）、`cargo test --workspace --lib`、集成测试、`cargo xtask api-check`、`cargo xtask api-idl --check`、`cargo xtask protocol-schema --check`、`tsc --noEmit -p plugins/jsconfig.json`、`cargo xtask docgen` 幂等。

## 4. 回退

- 每切片独立 commit，只含该切片文件；不修改主工作区未跟踪的 `.handoff/`/`.litopencode/`；不触碰 `slim` 分支。
- 若新模态语义导致无法满足既有集成测试且无法在范围内修正，回退到 `ac699d928` 并报告最小阻塞点。
