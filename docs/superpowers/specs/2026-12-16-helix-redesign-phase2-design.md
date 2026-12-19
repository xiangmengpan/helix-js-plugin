# 阶段 2 规格：命令 / 事件 / 效果分层与按需快照

> **状态：** 已批准主计划的一部分（用户已批准全部 phase，2026-12-16 继续执行）。
> **母计划：** `docs/superpowers/plans/2026-12-14-helix-redesign-from-scratch.md` §7 阶段 2、§8 DoD。
> **前置：** 阶段 1 已完成并全门禁通过（584 条集成测试、所有权收口基线 23 条）。

## 1. 目标

1. 定义 `Command` / `Effect` / `Event` 协议类型与 reducer 分派骨架；先让 `pane` / `term` 两个低耦合请求族不再由 `apply_ui_requests` 直接 match 执行，而是经边界解码成类型化命令、reducer 返回效果、runtime 执行。
2. 把 `helix-js` 的异步 fs / process 发起从 JS API 函数体移到「效果队列 + runtime 执行 + 事件回灌」；保留现有 Promise/回调行为与线程模型。
3. 引入会话 `revision` 与按需快照同步：渲染路径不再每帧无条件序列化 buffers/windows/folds/layout-folds/diagnostics/panes；只有 revision 变化或首次订阅/读取时才同步，并暴露只读 revision 查询。
4. 明确同步阻塞 `helix.run` 的定位（显式同步调试后门），新增 API 文档说明与后续迁移条件，不破坏现有插件行为。

## 2. 非目标

- 不拆新 crate（类型先放在现有协议边界 `helix-js` 模块中，阶段 5/6 再抽 `helix-protocol`/`helix-session`）。
- 不迁布局树/输入路由/锚定注解（阶段 3/4）。
- 不改变编辑器默认键位、交互模型与 TUI 快速渲染路径。
- 不把 Boa 引擎或 `!Send` 状态跨线程；worker 只收 `Send` 数据。

## 3. 设计

### 3.1 协议类型（`helix-js/src/session_runtime.rs`）

```rust
pub enum Command {
    Pane(PaneCommand),
    Terminal(TerminalCommand),
}

pub enum Effect {
    Pane(PaneOp),              // 主线程 UI/session 效果（由 helix-term runtime 执行）
    Terminal(TerminalCommand), // 终端 UI 效果（沿用现有 job 边界）
    Fs(FsEffect),              // 异步文件系统效果（由 async runtime 执行）
    Process(ProcessEffect),    // 异步进程效果（由 async runtime 执行）
}

pub enum Event {
    Fs(AsyncEvent),            // 异步 fs 结果回灌
    Term(TermEvent),           // 进程结果回灌（保留现有 resolve 入口）
}
```

- `PaneOp` 从 `helix-term` 的 `UiOp` 上移到协议模块；`SplitDir`/`PanelSide`/`SplitAt` 采用中立枚举并在 `helix-term` 重导出，保持现有源码路径兼容。
- `Command` 载荷暂复用现有 `*Req` 数据结构（B-2 命名形状），边界解码只做所有权转移；参数校验仍在 reducer/既有 handler 中，错误时机与文案不变。
- `Effect` / `Event` 为后续 LSP/DAP/process 全部迁移留出扩展位；本轮至少让 fs 与 process (`run_async` / `spawn`) 走效果→事件链路。

### 3.2 reducer / runtime 边界

- `helix-term/src/session_runtime.rs`：
  - `route_request(UiRequest) -> Result<Command, UiRequest>`：只把 `pane` / `term` 请求解码成命令；其余请求仍走 legacy 分发。
  - `reduce_command(Command) -> anyhow::Result<Vec<Effect>>`：pane 命令经现有 handler 映射为 `PaneOp` 效果；term 命令包装为 `Effect::Terminal`。
  - `execute_effect(js, Effect)`：pane 效果继续 `job::dispatch_blocking` 执行 `apply_ui_op`；term 效果调用既有 handler；顺序与“一个请求一次 dispatch”保持一致。
- `helix-js`：
  - `HostState` 增加 `pending_effects: RefCell<Vec<Effect>>`。
  - JS API 只构造并 push 效果；`with_engine_in` 在引擎借用释放后调用 runtime 的 `run_pending_effects(st)` 执行效果（spawn worker / 发事件），保证命令体内不直接起线程。
  - 异步 fs 事件通道改为投递 `Event::Fs`，现有 `drain_async_events_in` 保持返回 `Vec<AsyncEvent>` 的兼容形状。
- **旧路径退出条件：** `UiRequest` 的 pane/term 变体仍作为 JS→term 线协议解码输入存在（阶段 5/6 引入 IDL 协议后删除）；`apply_ui_requests` 不再直接 match 执行这些族。`spawn_async_op` 直接起线程路径删除；process pty 路径若保留例外必须注明退出条件。

### 3.3 revision 与按需快照

- `HostState` 记录每类快照的已发布 revision（`buffers`/`windows`/`folds`/`layout_folds`/`diagnostics`）与读取兴趣位；新增 `SnapshotKind` 覆盖所有帧路径快照。
- `helix-term` 计算轻量结构 revision（文档列表/版本、窗口列表/焦点、当前文档折叠状态、布局树 dump 版本等）；`Application::render` 只对 `revision != published` 的快照做序列化，状态未变的帧零 JSON 序列化，同时保留“变更后下一帧立即对插件可见”的既有语义（不饿死首次读取）。diagnostics 快照仍叠加读取兴趣门控（较贵且原本就按需）。
- 插件读点继续用现有同步 API；新增只读 `helix.revision()`（会话与各类快照已发布修订号）作为后续增量订阅的前置暴露；订阅推送留到阶段 3/5 场景/协议层。
- `panes`/`layout` 变更路径本就在变更时写，不需每帧重序列化；`buffers`/`windows`/`folds`/`layout_folds` 从每帧无条件序列化改为 revision 门控。

### 3.4 `helix.run` 定位

- 保留现有同步 `helix.run` 行为与权限检查（兼容现有插件/测试），在 API 文档中标为显式同步后门；推荐异步路径 `helix.run_async`/`spawn`（已走 Effect/Event）；删除条件：阶段 5 插件进程化后仅保留调试能力或显式 opt-in。

## 4. 分片与完成判据

1. **2A 协议类型 + pane/term 命令迁移**：新增协议模块、移动 `PaneOp`/re-export、term 端 reducer/runtime、`apply_ui_requests` 边界路由。验收：现有 lib / integration 行为等价；新增 reducer/route 单测。
2. **2B 异步 fs/process Effect/Event**：HostState 效果队列、runtime 执行、fs/process API 改 push、事件通道回灌。验收：fs_async/term_pty 单测与集成等价；`spawn_async_op` 删除；无直接线程发起遗留（除明确记录例外）。
3. **2C revision 按需快照**：快照 revision/兴趣位、render 路径门控替换每帧全量序列化、只读 `helix.revision()` API 与 d.ts/docs 同步。验收：`plugin_snapshots` 及全部集成通过；每帧无变化时 snapshot 序列化计数不增。
4. **2D 验收与文档**：`helix.run` 定位文档更新、phase2 plan/ledger/handoff 更新、fmt/clippy/lib/api-check/headless/global/integration 全绿。

## 5. 风险

- `UiRequest` 变体仍在线路上存在，但 `apply_ui_requests` 的直接执行 arm 删除后需保持请求顺序与错误时机。
- Effect 延迟执行不能改变 Promise 兑现/线程可见性；runtime 必须在引擎借用释放后执行，且避免重入。
- 快照 revision 门控若漏算状态变化会饿死插件；保留首帧写入与读取兴趣兜底，并用现有 `plugin_snapshots` 与对象/布局测试覆盖。
- 所有 cargo 门禁串行；集成测试约 7 分钟。
