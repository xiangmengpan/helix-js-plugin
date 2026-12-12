# DAP / dapui 核心正确性与协议补全

> 状态：P1–P8 已完成（2026-12-12）。
> 验证：`cargo test -p helix-dap`（28 passed）、`cargo test -p helix-view`
> （89 passed）、`cargo test -p helix-term --lib`（354 passed）、
> `cargo test -p helix-js`（354 passed）、
> `node --test plugins/dapui/tests/dapui.test.js`（115 passed）、
> `cargo test -p helix-term --features integration --test integration plugin_dapui`
> （2 passed）、`cargo xtask api-check` 全绿。
> 本轮按要求**不再编译 release hx**（P8 用 `cargo check` 验证）。
>
> 基线：`hx 25.07.1 (e01f1e74)`。上一轮 P1–P7 已完成（见 `dap-next-backlog.md`）。
> 目标：先修多会话/停止路径上的**正确性与性能**，再补少量协议能力，最后做 UI 收口。
> 约束：每个逻辑项单独提交；全部完成后统一 `cargo build --release --locked`。

## 本轮范围

### P1（已完成）：多会话断点状态隔离

现状：`helix-dap/src/breakpoints.rs` 的 `Breakpoint` 只有一份 `id/verified/message`；
`apply_response` / `apply_changed` / `remove_by_id` 都按全局 id 查找。
两个会话（含 `startDebugging` 子会话）对同一文件设断点时：

- adapter A 回的 `id` 会被 B 的回包覆盖；
- 两个 adapter 都从 1 编号时，`changed` / `removed` 事件可能改到**另一个断点**；
- 任一会话结束，`invalidate_all()` 会把其它仍在运行会话的验证状态一起清掉。

设计：

- `Breakpoint` 增加按**会话 public id**（`u64`，registry 永不复用）隔离的
  `adapters: BTreeMap<u64, AdapterBreakpoint>`；
- `AdapterBreakpoint { id, verified, message }`；
- 保留 `id/verified/message` 作为展示聚合（优先已验证，否则取最小会话 id），
  插件快照/UI 不变；
- `apply_response(session, path, ...)`、`apply_changed(session, id, ...)`、
  `remove_by_id(session, id)`；
- 新 `invalidate_session(session)`：只清该会话的 adapter 状态；
- `set_enabled(false)` / 删除断点时同步清 adapter 状态；
- 编辑条件等 UI 定位改为“先按 path+line，找不到再按 id 回退”，避免聚合 id 冲突。

测试：两会话同 id 不同行；会话 A 的 `changed` 不影响 B；A 结束后 B 仍 verified。

### P2（已完成）：`stopped` 栈帧懒加载

现状：`allThreadsStopped` 时对**每个线程**串行 `fetch_stack_trace(...).await`，
随后 `select_thread_id` 又抓一次当前线程；线程多时明显延迟 `dap-stopped`。

设计：

- `stopped` 只为所有线程写 `thread_states`，不再预抓栈；
- 当前线程由 `select_thread_id` 抓（保留自动跳停止行）；
- 非当前线程由 `dapui` 展开时按需 `stack_frames(thread)` 拉取；
- 线程 Picker 的预览在未缓存时留空（选中后自动抓取）。

### P3（已完成）：`invalidated` / `capabilities` / `process` 事件

- `helix-dap-types` 恢复 `Invalidated` 事件（`areas`、`threadId`、`stackFrameId`）；
- `helix-dap::Event` 解析并处理：
  - `Invalidated` → 发 `dap-invalidated`（dapui 清变量缓存并重建树）；
  - `Capabilities` → 与现有 caps 做 JSON 级合并（不能整包替换，事件是增量）；
  - `Process` → 发 `dap-process`（dapui 写入 Output，记录进程名/PID）；
  - `Module` / `LoadedSource` / `Memory` 降级为 debug 日志，不再报 unhandled。
- `EVENT_WHITELIST` / `helix.dap.EVENTS` / `helix.d.ts` / `docs/plugin-api.md` 同步。

### P4（已完成）：栈帧列号与非源码帧

- `dap_pos_to_pos` 把 DAP 的 UTF-16 列换算成 char offset（行内有 CJK/emoji 时不再偏）；
- `jump_to_stack_frame` 在没有 `source.path` 时给出状态栏提示，而不是静默 return；
- 补单测。

### P5（已完成）：协议能力补齐（typed + JS + 命令）

- `helix-dap-types`：`SetExpression`、`ReverseContinue`、`TerminateThreads`；
- `Client` / `DapHandle`：`set_expression`、`reverse_continue`、`terminate_threads`；
- `helix-js`：`helix.dap.set_expression(expr, value, frame?, id?)`、
  `helix.dap.reverse_continue(id?)`、`helix.dap.terminate_threads(ids, id?)`；
- core：`:debug-reverse-continue`（`A-S-F10`）、`:debug-terminate-thread`（`A-T`）；
- dapui：树里对 **watch 节点**按 `e` 用 `setExpression` 改值（普通变量仍用 `setVariable`）。

### P6（已完成）：dapui 收口

- 主题 scope：`dap.stopped` / `dap.running` / `dap.breakpoint.disabled`，
  主题未定义时回退到 `error` / `ui.virtual` / `ui.text`；
- 配置化上限：`output_lines`（默认 500）、`var_page`（200）、`var_max_pages`（20）、
  `inline_count`（8）；
- 新事件处理：`dap-invalidated` 重建树、`dap-process` 写 Output；
  `statusline` 插件未加载时 dapui 状态栏段自己兜底（不再整个调试 HUD 消失）。

### P7（已完成）：文档与注释

- `docs/dap-usage.md` 失效的 `docs/api/dap.md` 引用改为 `docs/plugin-api.md`；
- 删除 `commands/dap.rs` 中已被 `breakpoint_remap` 实现的过期 TODO；
- 补新命令、新事件、新配置、主题 scope 文档；
- 更新 `debug-ui-polish.md` 的主题 scope 勾选。

## P8：断点位置 / adapter 源码 / 超时 / 终端兜底（已完成）

- `breakpointLocations`：typed 请求 + `:debug-breakpoint-locations`；同一行多处时用 Picker
  选列，列号写入断点并持久化（`Breakpoint.column` → 断点页 `path:line:col`）。
- `source`：typed 请求 + `:debug-source`；无本地文件的帧把 adapter 源码开进复用临时 buffer。
- 修正 `helix.dap.set_breakpoint` 漏传 `enabled` 的问题（之前禁用只改了本地显示）。
- DAP 单请求超时可用 `HELIX_DAP_TIMEOUT_SECS` 调整（默认仍 20s）。
- `runInTerminal`：`[terminal]` 缺失时依次尝试 `HELIX_TERMINAL`、`TERMINAL`、
  `xdg-terminal-exec`（tmux/wezterm 仍优先）。

## 本轮不做（后续单独立项）

- `cancel` 请求的 UI（目前只有超时；取消需要暴露请求 seq，收益低）
- `plugin.js` / `commands/dap.rs` 文件拆分（机械改动大，风险高于收益）

## 验证

```bash
node --test plugins/dapui/tests/dapui.test.js
cargo test -p helix-dap
cargo test -p helix-term --lib
cargo build --release --locked
cargo xtask install-plugins
```
