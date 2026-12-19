# 阶段 1 规格：所有权收口——从全局表到 Session 上下文

> **状态：** 已批准（用户已批准主计划全部 phase，2026-12-14）。
> **母计划：** `docs/superpowers/plans/2026-12-14-helix-redesign-from-scratch.md` §7 阶段 1、§8 DoD。
> **前置：** 阶段 0 已完成（基线文档、全局状态门禁、无头原型、`fmt`/`clippy`/`integration-test` 全绿）。

## 1. 目标

1. 引入显式 `Session` 壳，持有 `Editor` 与现有 JS host；应用层不再靠隐式裸指针找宿主。
2. 把 `helix-js` 的进程级状态（`OnceLock` / `thread_local!` / `ACTIVE` / 请求队列）逐项收进会话作用域，
   保留兼容 shim 并列出退出清单。
3. 多个无头实例并存时互不污染；跨线程通道只传 `Send` 类型，`!Send` 的 Boa 引擎只在会话线程。
4. 全局状态门禁计数下降或持平，不新增进程级编辑器状态。

## 2. 非目标

- 不改变任何编辑器/插件可见行为，不新增 CLI 命令或 UI。
- 不拆 `helix-kernel` / `helix-session` / `helix-runtime` crate（阶段 1 先用模块边界，稳定后阶段 2+ 再抽）。
- 不迁布局树、输入路由、锚定注解、插件宿主进程化（分别在阶段 3/4/5）。

## 3. 设计约束

- `Editor` 仍在 `helix-view`；`helix-view` 不依赖 `helix-js`。Session 壳可先放在 `helix-view/src/session.rs`，
  对宿主用泛型/关联句柄承载，避免反向依赖。
- `Application` 的公开字段行为保持兼容；如字段迁移到 `session`，一次性机械更新测试访问点，不保留双份所有权。
- 需要同时访问 `Editor` 与 `JsHost` 的地方通过 Session 的拆分方法（`split_mut()`）显式取得两把不相交借用，
  不把 `Option<&mut JsHost>` 层层透传。
- 跨线程队列保持 `Send`；会话内的 `JsHost` 仍只能在会话线程访问。
- 每步可单独回退；每步编译通过并跑相关测试；完成后删除对应旧路径或写清 shim 退出条件。

## 4. 分片与完成判据

### 1A · Session 壳落地（零行为变化）

- 新增 `helix-view/src/session.rs`：`Session<H = ()> { pub editor: Editor, pub js_host: H }`（或等价命名），
  提供 `editor_mut` / `host_mut` / `split_mut`。
- `Application` 持有 `session: Session<Option<Box<helix_js::host::JsHost>>>`，移除重复字段；
  事件循环、`Drop`、测试访问点机械迁移。
- 完成判据：`cargo test --workspace --lib`、`cargo integration-test` 等价全绿，无 `js_host: None` 新增双路径。

### 1B · 简单全局表迁入会话作用域

按依赖从低到高迁移并用现有访问器保留 shim：

1. `PICKER_STATE`、`VIEWPORT`（`helix-js/src/state.rs`）→ `HostState` 字段；term 写入点经显式宿主或会话 shim；
2. `KEY_FRECENCY_SOURCE`、`TERM_WAKE` → 会话字段/句柄；
3. `UI_REQUESTS` 的进程级 `OnceLock` → 会话拥有的队列句柄（保留按宿主分桶的消费签名）；
4. `TERM_EVENTS` / `ASYNC_EVENTS` / `LSP_RESULTS` 线程局部通道与 id 计数器 → 会话上下文（worker 侧仍只拿 `Send` 发送端）；
5. `watch` / `server_tasks` / `icons` / `log` / `frecency` / `plugins_watch` 等剩余 `OnceLock`/TLS 逐项处理。

每项完成判据：基线门禁计数下降，对应关键测试通过，shim 的调用点数量写进退出清单。

### 1C · 去掉 `ACTIVE` 与隐式宿主兜底

- 原生回调用 boa `Context::get_data::<HostState>()`/宿主句柄取状态，不再依赖 `ACTIVE` 裸指针。
- `with_host_ref_or_init` / `state_handle_or_init` / `*_current` 调用点按模块迁移到显式 `&mut JsHost` / `&HostState`；
  剩余仅测试或无宿主路径收进 `#[cfg(test)]`。
- 完成判据：生产代码 grep 无 `ACTIVE` 裸指针、无 `with_host_ref_or_init` 兜底；
  `docs/architecture-audit.md`/基线清单更新；多 session 并存测试通过。

## 5. 验收与风险

- 完成判据：`cargo fmt --all --check` 绿、`cargo clippy --workspace --all-targets -- -D warnings` 绿、
  `cargo test --workspace --lib` 与 `cargo integration-test` 全绿；新增「两个无头 session 并发互不污染」测试；
  `contrib/ci/check_global_state.sh` 计数不增且已列出每项旧表的删除/shim 退出清单。
- 风险：`Application` 字段迁移涉及大量测试访问点，必须纯机械替换并用编译错误驱动；
  `!Send` 引擎不能跨线程，会话内状态不可放进全局 `Mutex`；每步单独回退。
