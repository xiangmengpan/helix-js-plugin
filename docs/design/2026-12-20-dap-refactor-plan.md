# DAP 重构计划

> 状态：已完成（2026-12-20）：阶段 0 基线锁定、阶段 1 mock DAP 生命周期测试、阶段 2 断点入口统一、阶段 3 DapAction 强类型化、阶段 4 `commands/dap.rs` 拆分、阶段 5 快照 DTO、阶段 6a 终端复用、阶段 6b `:debug-layout` 预设与阶段 6c 文档与清理全部完成
> 基线：`master`，包含 `177a77922 fix(keymap): move DAP bindings under space G and drop F-key defaults`
> 范围：`helix-term` / `helix-view` / `helix-js` 的核心 DAP 实现；不改 `helix-dap` 传输协议
> Orchestration: single lane — 所有阶段在主会话中串行执行，不使用 task subagent，也不交给用户 handoff。

## 1. 目标

在不改变现有调试行为、插件 API、`:debug-*` 命令和默认 `space G` 键位的前提下，把 DAP 实现从“大文件 + 字符串分发 + 多处状态变更”整理成可测试、可扩展的分层结构：

1. DAP 请求在边界解析为强类型动作，内部不再反复匹配 `kind: String`。
2. 断点本地状态变更与 adapter 同步只有一条实现路径。
3. DAP 变量、Picker、会话、输出、反汇编等视图按职责从 `commands/dap.rs` 拆出。
4. 对外 JSON 快照使用明确的序列化结构，减少字段名漂移。
5. 用 `mock_dap` 补全生命周期回归测试，为上述重构提供安全网。
6. `:debug-layout` 预设 + 单一可复用 DAP 终端槽位；每个调试会话首次 start/stop 自动应用一次最近使用的预设（默认 `full`），后续 stop 只刷新/复用固定槽位，绝不累积分屏。

## 2. 非目标

- 不修改 `helix-dap` 的传输、协议解析和 `helix-dap-types` 类型。
- 除新增 `:debug-layout` 命令及其预设的每会话首次自动应用外，不改变现有用户可见行为：既有命令名、`space G` 键位、Picker 行为、只读 buffer 名称、状态栏格式。旧文档中“stop 不改变布局”等表述将同步更新（见阶段 6c）。
- 不改变 `helix.dap.*` JS API 的参数/返回值契约；如果内部需要调整，先保持兼容层。
- 不新增调试 UI 插件，不恢复 `dapui` 相关概念。
- 不顺手改动插件系统、终端实现、`init.js` 加载机制。
- 不做纯格式化或无行为收益的大规模 rename。

## 3. 现有问题与证据

### 3.1 字符串分发分散在三处

- `helix-js/src/dap.rs:25-34` 的 `DapRequest` 使用 `kind: String` + `params: Value`。
- `helix-view/src/editor.rs:1442-1463` 的 `DapIntent::Request` 也保存 `kind: String` + `params: Value`。
- `helix-term/src/commands/dap.rs:3467` 的 `dispatch_dap_request` 按字符串分派。
- `helix-term/src/commands/dap.rs:3808` 的 `run_dap_request` 再按字符串分派。
- `helix-term/src/commands/dap.rs:3742` 的 `apply_dap_side_effects` 第三次按字符串判断。

新增或改名一个动作时，编译器无法提醒所有分支同步更新；少量动作已经依赖 `kind` 字符串在三四层之间传递。

### 3.2 断点有两套以上更新路径

- `dispatch_dap_request` 在 `helix-term/src/commands/dap.rs:3614-3672` 直接改 `editor.breakpoints`、发 `emit_breakpoints_changed`、构造 `breakpoint_push`。
- `dispatch_one` 的 `DapIntent::SyncBreakpoints` 在 `helix-term/src/commands/dap.rs:177-213` 单独调用 `set_breakpoints` 并回填 `apply_response`。
- `helix-view/src/handlers/dap.rs` 还会因断点位置变化入队 `SyncBreakpoints`。

结果是本地表、adapter 同步、verified/id/message 回填散落在几处，新增断点能力或修改刷新策略时容易遗漏某条路径。

### 3.3 `commands/dap.rs` 单文件职责过多

`helix-term/src/commands/dap.rs` 超过 5300 行，混合了：

- 会话启动/构建/attach/重启/终止
- DAP 请求派发与异步回调
- 断点本地表与同步
- 变量树采集和 buffer 渲染
- Picker、Output、反汇编、内存、模块视图
- JSON 快照
- `runInTerminal` 回退逻辑
- typed command 包装

其中还有“注释在另一处重复表示同一项状态”的痕迹，说明状态与展示没有完全分层。

### 3.4 快照手拼 JSON

- `helix-term/src/commands/dap.rs:2946` `dap_sessions_json`
- `helix-term/src/commands/dap.rs:3057` `dap_breakpoints_json`
- `helix-term/src/commands/dap.rs:3276` `dap_configs_json`

字段名由手写 `json!` 决定，JS 侧再按约定读字段；字段改名或遗漏时只能在运行期或集成测试里发现。

### 3.5 异步请求样板重复

`run_dap_request`（`helix-term/src/commands/dap.rs:3808` 起）中大量重复：

```rust
match handle.call::<...>(...).await {
    Ok(_) => DapOutcome::unit(),
    Err(e) => DapOutcome::err(format!("{kind} 失败: {e}")),
}
```

线程缺失、错误前缀、JSON 转换等逻辑重复，修改统一错误策略时需要逐段改。

### 3.6 回归测试覆盖仍偏局部

现有测试已经覆盖：

- `debug_ui`：变量 buffer、输出、断点 Picker、launch 期间 `runInTerminal`
- `debug_launch`：launch 阶段反向请求
- `plugin_dap_config`：配置合并、启动 Picker

但缺少一个由 `mock_dap` 驱动的完整协议生命周期测试，作为拆分 dispatcher 和状态层的总保护。

## 4. 重构设计

### 4.1 强类型 DAP 内部动作

在保持外部 `helix.dap.*` 兼容的前提下，把请求在进入核心 dispatch 前解析成一个强类型枚举，例如放在 `helix-term/src/commands/dap/action.rs`（或先从 `commands/dap.rs` 内模块起步）：

```rust
pub enum DapAction {
    Continue { thread: Option<i64> },
    ReverseContinue { thread: Option<i64> },
    Pause { thread: Option<i64> },
    StepIn { thread: Option<i64>, target: Option<i64>, granularity: Option<String> },
    StepOut { thread: Option<i64> },
    StepBack { thread: Option<i64> },
    Next { thread: Option<i64> },
    Terminate,
    Restart,
    Evaluate { expression: String, frame: Option<i64> },
    SetVariable { reference: usize, name: String, value: String },
    SetBreakpoint { path: PathBuf, row: usize, opts: BreakpointOptions },
    RemoveBreakpoint { path: PathBuf, row: usize },
    ClearBreakpoints { path: Option<PathBuf> },
    SwitchSession { id: u64 },
    SwitchFrame { frame: u64 },
    // ...其余动作按现有 run_dap_request 分支逐一迁移
}
```

设计约束：

- `DapAction::parse(kind, params)` 是唯一的字符串入口，负责字段校验和默认值处理。
- `dispatch_dap_request`、`run_dap_request`、`apply_dap_side_effects` 改为接收 `&DapAction` 或 `DapAction`。
- `DapIntent::Request` 可以暂时保留字符串以控制改动面，但进入 `dispatch_dap_request` 后立即解析为 `DapAction`，避免把字符串带到深层。
- 如果后续证明 `helix-view` 的 `DapIntent` 需要类型化，再把动作类型下沉到共享 crate；本阶段先不改变 crate 依赖方向。
- `reply_run_in_terminal`、`launch` / `attach` 等特殊入口同样在边界显式分派，不混进普通动作表。

收益：编译期可发现漏处理分支；错误信息集中；`run_dap_request` 可按动作语义拆分；`apply_dap_side_effects` 的覆盖关系一目了然。

### 4.2 统一断点操作入口

目标结构：由 `dap/breakpoints.rs` 负责断点域操作，其他地方不再直接拼装推送逻辑。

建议 API 形态：

```rust
pub(crate) struct BreakpointChange {
    pub path: Option<PathBuf>,
    pub snapshot: Vec<dap::SourceBreakpoint>,
}

pub(crate) fn apply_set(
    editor: &mut Editor,
    path: PathBuf,
    row: usize,
    opts: &BreakpointOptions,
) -> BreakpointChange;

pub(crate) fn apply_remove(
    editor: &mut Editor,
    path: PathBuf,
    row: usize,
) -> BreakpointChange;

pub(crate) fn apply_clear(
    editor: &mut Editor,
    path: Option<PathBuf>,
) -> Vec<BreakpointChange>;

pub(crate) fn sync_to_active(
    editor: &Editor,
    jobs: &mut Jobs,
    path: PathBuf,
);
```

要求：

- `set_breakpoint` / `remove_breakpoint` / `clear_breakpoints` 的 JS API 和 `DapIntent::SyncBreakpoints` 复用同一套 local mutation 与 push 逻辑。
- `dispatch_dap_request` 的断点分支只调用领域函数，不直接访问 `editor.breakpoints`。
- `emit_breakpoints_changed`、`refresh_dap_snapshots` 在统一入口中按一次顺序执行，避免中间状态被读到。
- 保留现有 `BreakpointStore` 和 `helix-dap` 的 `SourceBreakpoint` 类型，不重写存储格式。

### 4.3 按职责拆分 `commands/dap.rs`

拆分后的建议目录：

```text
helix-term/src/commands/dap/
  mod.rs           公共入口、re-export、模块常量
  action.rs        DapAction 与 parse/规范化
  start.rs         启动、构建、attach、restart、start_or_continue
  dispatch.rs      dispatch_dap_request、run_dap_request、side effects
  breakpoints.rs   断点本地表、同步、回填
  sessions.rs      会话注册表交互、sessions/configs 快照
  views.rs         variables/output/disassemble/memory/exception buffer
  pickers.rs       breakpoints/threads/frames/modules/sessions 等 Picker
  snapshots.rs     Serialize DTO 与 JSON 快照生成
  terminal.rs      runInTerminal 默认行为与外部终端回退
```

执行策略：

- 每次只移动一个职责，同时保持 `commands/dap.rs` 或 `commands/dap/mod.rs` 的公开函数签名不变。
- 先移动纯函数、无状态渲染和 Picker 构造，再移动需要 `Jobs` / 异步回调的部分。
- 不把 `run_dap_request` 的大 match 和 `DapAction` 解析放在同一个提交里，分两步降低审查难度。
- 完成后用 `rg` 确认没有重复的断点 push / session snapshot 实现。

### 4.4 快照 DTO

在 `snapshots.rs` 中定义可序列化结构，替代关键的手拼 JSON：

```rust
#[derive(serde::Serialize)]
pub(crate) struct SessionSnapshot {
    pub id: u64,
    pub name: String,
    pub language: Option<String>,
    pub program: Option<String>,
    pub state: &'static str,
    pub active: bool,
    pub thread: Option<i64>,
    pub frame: Option<FrameSnapshot>,
    pub filters: Vec<FilterSnapshot>,
    pub caps: Option<CapabilitySnapshot>,
}
```

迁移顺序：

1. `dap_breakpoints_json`（结构最简单，风险最低）
2. `dap_configs_json`（配置字段多，先补序列化等价测试）
3. `dap_sessions_json`（包含 capability 矩阵和 filters，最大）

要求：迁移前后用测试比较 JSON 字段集合与示例值，避免无意改变键名或省略字段。

### 4.5 异步请求样板收敛

在动作强类型化后，为 `run_dap_request` 增加局部 helper：

- `thread_required(&DapAction) -> Result<ThreadId, DapOutcome>`
- `unit_from(result, label) -> DapOutcome`
- `json_from(result, label, map_fn) -> DapOutcome`
- 统一的 `call_typed` / 错误前缀逻辑

不要为了几行代码引入过度泛化的 trait；helper 只在 `dap` 模块内可见。

### 4.6 调试布局预设与终端槽位

#### 4.6.1 固定槽位与终端复用

调试 UI 只保留两个固定可复用槽位，任何调试事件都不应新增分屏：

- `inspect` 槽位：单个叶子，承载变量、输出、反汇编、内存、异常等只读调试 buffer；同一时刻只显示一个 buffer，切换预设时在同一个叶子内替换 buffer。
- `terminal` 槽位：单个叶子，承载 DAP `runInTerminal` 启动的内嵌终端。

终端复用约束：

- `TerminalOpenOptions`、`OpenTerminalReq`、`PluginTerminal` 增加可选 `reuse_key`（DAP 使用固定 key），`PluginTerminal` 实例保存该 key；应用处理 `OpenTerminal` 请求时先按 key 查找已有 `PluginTerminal` 叶子。
- 在 layout tree 上新增公开 helper：按 terminal key 查找 leaf，并在同一个 leaf 内替换 component，保留 leaf id、split ratio 与焦点。
- 命中 `reuse_key` 时在同一个叶子内替换为新进程并更新 `view_id`/`pty_id` 与标题，不切分新叶子。替换顺序固定：先构建/启动新 terminal，再在同一 leaf 内替换 component；旧 component 被 drop 时终止旧 pty，旧 `term_feed` 路由随之停止。若新 terminal spawn 失败，不销毁既有 leaf，也不泄漏 pty。
- 用户关闭或 detach 终端叶子后清除槽位记录，下一次 `runInTerminal` 再创建终端叶子；`terminate` 后再次 launch 仍优先复用现存 terminal 叶子。detach 时清除该终端的 `reuse_key`，保留 detached terminal 继续运行。

#### 4.6.2 `:debug-layout` 布局预设与固定槽位

调试面板由固定、可记忆的布局预设管理；不再由每次启动/停止反复自动打开或累积分屏，仅每调试会话首次 start/stop 自动应用一次最近使用的预设。所有预设只操作固定 `inspect` 与 `terminal` 槽位，不隐藏调试模式、不改变普通键位，也不写入项目或用户配置文件。

| 预设 | `inspect` 槽位 | `terminal` 槽位 |
|---|---|---|
| `full`（默认） | 主源码区 + 确保/复用 `inspect` 槽位，显示 `*debug-variables*` | 确保/复用底部唯一 `terminal` 槽位 |
| `variables` | 主源码区 + `inspect` 显示变量 | 已有 terminal 叶子保持原样可见，不重建；不存在则不新建 |
| `output` | 主源码区 + `inspect` 显示输出 | 已有 terminal 叶子保持原样可见，不重建；不存在则不新建 |
| `assembly` | 主源码区 + `inspect` 显示反汇编 | 已有 terminal 叶子保持原样可见，不重建；不存在则不新建 |
| `memory` | 主源码区 + `inspect` 显示内存 | 已有 terminal 叶子保持原样可见，不重建；不存在则不新建 |
| `exceptions` | 主源码区 + `inspect` 显示异常 | 已有 terminal 叶子保持原样可见，不重建；不存在则不新建 |
| `none` / `default` | 关闭调试管理的 `inspect` 槽位 | 关闭 DAP terminal 叶子（component Drop 终止 pty）；若会话已 detach，则保留 terminal 叶子并清除 DAP `reuse_key`；绝不删除用户创建的分屏 |

行为约束：

- 切换预设复用同一个 `inspect` 叶子（只替换 buffer）和同一个 `terminal` 叶子；若 terminal 叶子已存在，切换预设不重建、不复制，永不新增超过固定槽位的叶子。
- `full` 复用同一 `inspect` 叶子显示变量，并确保/复用唯一的 `terminal` 叶子；再次切换预设不会增加分屏数量。
- `none`（别名 `default`）关闭调试管理的 `inspect` 槽位与 DAP terminal 叶子（Drop 终止 pty）；会话已 detach 时保留 terminal 叶子并清除 DAP `reuse_key`；只关闭调试自有叶子，不删除用户自行创建的分屏。
- `terminate` 保留 terminal 叶子可复用；`detach` 让 terminal 继续运行并清除 `reuse_key`。
- 命令为 `:debug-layout [preset]`：带参数直接应用对应预设，无参数打开预设 Picker。它是普通可重映射命令，不建立隐藏调试模式、不改变现有 `space G` 默认绑定。
- 最近使用的预设与槽位状态仅保存在内存（`DebugPanelSlots`），不写入项目文件、配置文件或持久化布局文件。
- 自动行为：每个调试会话首次 start/stop 触发时，若本会话尚未自动应用过且未被 `:debug-layout none` 抑制，则应用最近一次使用的预设（默认 `full`），只执行一次；本会话执行 `:debug-layout none` 后不再自动弹出。后续 stop 只刷新/复用固定槽位与已有调试 buffer 内容，不再改布局或新建槽位。线程、栈帧、断点、模块、帮助等 Picker 仍由用户显式命令手动打开。

实现钩子：

- 新增 `helix-term/src/commands/dap/layout.rs`：
  - `DebugLayoutPreset`：枚举、`parse`/`ALL`，对应 `full`、`variables`、`output`、`assembly`、`memory`、`exceptions`、`none`（`default` 解析为 `None`）。
  - `DebugPanelSlots`：记录 `inspect: Option<ViewId>`、`terminal: Option<ViewId>`、`last_preset`、`auto_applied`，作为 `Editor` 扩展仅驻留内存。
  - `apply_debug_layout`：按预设打开/复用/关闭固定槽位，负责 buffer 交换与 terminal 叶子定位。
- 延迟布局意图：在 `helix-view` 的 start/stop 状态转换处排队 `DapIntent::ApplyLayout { preset }`（或等价类型），由 `helix-term` 消费 intent 时结合 compositor/layout tree 应用，不在 view 层直接操作 UI。`auto_applied` 标志每个调试会话重置，每个会话首次 start/stop 自动应用一次；`:debug-layout none` 标记本会话不再自动弹出。
- `helix-term/src/debug_ui.rs` 的 `open_debug_view` 用打开模式替代 `focus: bool`：`RefreshOnly`（只刷新已有 buffer）、`Focus`（显式聚焦）、`OpenInInspectSlot`（在固定 `inspect` 叶子内打开或替换 buffer，不新增叶子）。
- `TerminalOpenOptions` / `OpenTerminalReq` / `PluginTerminal` 增加 `reuse_key`；处理终端打开请求时按 key 命中已有 terminal 叶子并在同一叶子替换进程。
- `docs/plugin-api.md:3237` 与 `docs/dap-usage.md` 为必改文档（非可选）：需说明 `:debug-layout`、每会话首次自动应用、固定槽位与 terminal 复用/detach 语义。

测试：

- 单元/集成测试覆盖：重复切换 `full`/`variables`/`output`/`assembly`/`memory`/`exceptions` 后总叶子数与 `inspect` 叶子 id 不变，仅 buffer 替换。
- `none` / `default` 关闭调试槽位且不关闭用户手动创建的分屏；`none` 后再选 `full` 仍复用固定槽位。
- 首次 start/stop 自动应用预设一次（默认 `full`），后续 stop 只刷新/复用固定槽位、不新增叶子；`auto_applied` 按调试会话重置；`:debug-layout none` 后本会话不再自动弹出。
- 重复 `runInTerminal` 与 terminate/relaunch 复用同一 terminal 叶子，不重复创建叶子与 `PluginTerminal`；detach 保留终端运行并清除 `reuse_key`；新 spawn 失败不销毁旧 leaf、不泄漏 pty。
- `:debug-layout` 无参数打开 Picker、带参数直达；命令可重映射，不写入项目或配置文件。
- 更新既有 `helix-term/tests/test/debug_ui.rs:273` 的 `debug_session_does_not_change_layout_or_steal_normal_keys`：适配首次 start/stop 自动应用行为，并继续断言焦点不被抢占、无多余分屏增长。

### 4.7 测试安全网

先扩展现有 `mock_dap`，支持通过 argv 选择场景或脚本化请求序列：

```text
initialize -> launch -> setBreakpoints -> stopped
-> threads -> stackTrace -> scopes -> variables -> evaluate
-> next -> stopped -> terminate
```

新增测试：

1. `mock_dap` 完整生命周期：从 launch 到 stop、变量、单步、terminate 全部成功，且事件顺序稳定。
2. 断点路径回归：JS API `set_breakpoint` 与 `DapIntent::SyncBreakpoints` 两种入口得到相同的 adapter 请求和回填结果。
3. `run_dap_request` 各动作参数校验：缺 thread、缺 frame、坏参数返回清晰错误，不 panic。
4. 快照字段回归：`dap_sessions_json` / `dap_breakpoints_json` / `dap_configs_json` 的字段名与类型固定。
5. `commands/dap` 拆分后的公开命令 smoke test：`:debug-start`、`:debug-variables`、`:debug-next`、`:debug-output`、`:debug-terminate` 路径不变。

## 5. 执行顺序与验收

按以下顺序执行，每一步独立通过测试后再进行下一步：

- [x] **阶段 0：基线锁定** — 记录当前 `master` 基线；运行现有 DAP 测试并保存结果；确认工作区无关改动不被触碰。验证：`cargo fmt -- --check`、`cargo test -p helix-term --lib keymap`、`cargo test -p helix-term --lib dap`、`cargo test -p helix-term --features integration --test integration debug_` 全部通过。
  - 基线记录（HEAD `8afaf3852`，2026-12-20）：`cargo fmt -- --check` 通过（无既有漂移）；`keymap` 24 passed；`dap` lib 46 passed；`integration debug_` 12 passed。工作区无关未跟踪目录（`.handoff/`、`.litopencode/`、`docs/superpowers/`）保持未触碰。
- [x] **阶段 1：mock DAP 生命周期测试** — 扩展 `helix-term/src/bin/mock_dap.rs` 与 `helix-term/tests/test/`，新增完整生命周期与错误路径测试。产出：重构前的行为基线。验证：新测试先对当前实现通过；对没实现的分支先写预期失败用例，再实现。
  - 实现记录：`mock_dap` 支持 argv 场景选择（默认 `launch-reverse` 保持兼容；`lifecycle` 覆盖 initialize/initialized/launch/configurationDone/setBreakpoints/threads/stackTrace/scopes/variables/evaluate/next/continue/terminate，并可通过 argv[2] 落请求流水）；新增 `helix-term/tests/test/debug_lifecycle.rs` 覆盖完整生命周期、事件/请求顺序与缺会话/坏 thread/frame/variablesReference/switch_frame 错误路径。新测试对当前实现通过（连续重复 5 轮通过）。
- [x] **阶段 2：断点入口统一** — 新增断点领域模块，把 `set/remove/clear/sync` 的本地修改与推送集中；更新 `dispatch_dap_request` 和 `dispatch_one`。产出：两条断点入口共享实现。验证：断点相关单元/集成测试通过，`rg` 无重复的 `set_breakpoints(` 状态更新路径。
  - 实现记录：新增 `helix-term/src/commands/dap/breakpoints.rs`，集中 `apply_set`/`apply_remove`/`apply_clear` 与共享 `sync_to_active`；`dispatch_dap_request` 断点分支和 `DapIntent::SyncBreakpoints` 均走该路径并回填 `verified/id/message`；`toggle`/`edit`/`run-to-cursor`/`breakpointLocations` 也收口到领域函数。新增 `debug_lifecycle::set_breakpoint_js_and_intent_sync_share_adapter_behavior`（`mock_dap` trace 支持 JSON 请求流水）验证两条入口的 `setBreakpoints` 载荷与回填一致。验证：`cargo fmt --all -- --check` 通过；`cargo test -p helix-term --lib dap` 46 passed；`cargo test -p helix-term --features integration --test integration debug_` 15 passed；`plugin_dap_config::` 5 passed；`helix-term` 内 `rg "set_breakpoints\\("` 仅剩 `breakpoints.rs` 一处（`helix-view/src/handlers/dap.rs` 的 `initialized` 重放保持既有 helper）。
- [x] **阶段 3：DapAction 强类型化** — 引入 `DapAction` 及 `parse`，改造 `dispatch_dap_request`、`run_dap_request`、`apply_dap_side_effects` 使用强类型分支。产出：字符串只在边界出现。验证：完整测试通过；新增动作漏侧效应时编译期可发现（代码审阅确认 match 穷举）。
  - 实现记录：新增 `helix-term/src/commands/dap/action.rs`，`DapAction::parse(kind, params)` 集中解析全部 `helix.dap.*` 普通动作（含 `request` 逃生口、本地断点/会话切换动作）并保留原默认值与校验错误；`dispatch_dap_request` 在保留 `reply_run_in_terminal`/`launch`/`attach` 与本地动作前置分派、线程缺省注入、Promise 时序的前提下解析一次并传递 `DapAction`；`run_dap_request` 与 `apply_dap_side_effects` 改为穷举匹配 `DapAction`；新增 `unit_from`/`json_from`/`thread_required` 局部 helper 收敛异步样板。新增 `action::tests` 从 `helix_js::api::API` 派生并遍历全部导出普通动作名、未知 kind、默认值/校验错误与 `request` 逃生口测试。验证：`cargo fmt -- --check` 通过；`cargo test -p helix-term --lib dap` 50 passed；`cargo test -p helix-term --features integration --test integration debug_` 15 passed；`plugin_dap_config::` 5 passed。
- [x] **阶段 4：拆分 `commands/dap.rs`** — 按 `action/start/dispatch/breakpoints/sessions/views/pickers/snapshots/terminal` 逐块迁移，保留公开 re-export。产出：单文件明显缩小，职责清晰。验证：每迁移一块运行对应测试；公开命令路径不变；无行为 diff（通过生命周期测试）。
  - 实现记录：删除 `helix-term/src/commands/dap.rs`，改为 `commands/dap/mod.rs` 声明并按职责拆分 `action.rs`、`breakpoints.rs`、`dispatch.rs`、`pickers.rs`、`sessions.rs`、`snapshots.rs`、`start.rs`、`terminal.rs`、`views.rs`；`mod.rs` 用 `pub use <module>::*` 保留原 `commands::dap::*` 公开路径，测试随所属模块迁移；快照仍为手拼 JSON（DTO 留待阶段 5）。验证：`cargo fmt --all -- --check` 通过；`cargo test -p helix-term --lib dap` 50 passed；`cargo test -p helix-term --features integration --test integration debug_` 15 passed；`plugin_dap_config::` 5 passed；原公开项 63/63 保持 `pub`，全部顶层项无缺失。
- [x] **阶段 5：快照 DTO** — 迁移三个 JSON 快照到 `Serialize` 结构，保留字段名和值形状。产出：字段由类型驱动。验证：快照字段回归测试通过；插件侧 `sessions/configs/list_breakpoints` 集成测试通过。
  - 实现记录：`helix-term/src/commands/dap/snapshots.rs` 新增 `SessionSnapshot`/`FrameSnapshot`/`FilterSnapshot`/`CapabilitySnapshot`/`BreakpointSnapshot`/`ConfigSnapshot` 六个 `Serialize` DTO，三个公开快照函数签名不变且保留原配置缓存、会话排序、active/program/frame 换算、capability 默认 false 与字段 null 行为；字段声明顺序匹配旧手拼 JSON（key 排序）以保持字符串逐字节稳定，配置快照保持原 `name/request/language/source/adapter` 契约。新增 `snapshots::tests` 三个 DTO 字段/类型/null/key 顺序回归测试，以及 `debug_ui`（sessions/breakpoints）与 `plugin_dap_config`（configs）端到端快照字段回归测试。验证：`cargo fmt -- --check` 通过；`cargo test -p helix-term --lib dap` 53 passed；`cargo test -p helix-term --features integration --test integration debug_` 16 passed；`plugin_dap_config::` 6 passed；`snapshots.rs` 业务代码无 `json!`/`Value` 手拼构建。
- [x] **阶段 6a：终端复用** — 为 `TerminalOpenOptions`/`OpenTerminalReq`/`PluginTerminal` 增加 `reuse_key`；在 layout tree 上新增按 terminal key 查找 leaf 与同 leaf 替换 component 的公开 helper（保留 leaf id、split ratio、焦点）；实现“先构建/启动新 terminal，再同 leaf 替换，旧 component Drop 终止旧 pty 并停止旧 `term_feed` 路由”的顺序，新 spawn 失败不销毁旧 leaf、不泄漏 pty；detach 清除 reuse key 并保留终端运行。产出：重复 `runInTerminal` 与 terminate/relaunch 复用同一 terminal 叶子。验证：测试覆盖重复 `runInTerminal`、terminate/relaunch、手动关闭后重开、detach、leaf id/ratio 稳定、旧 pty 被清理。
  - 实现记录：`LayoutTree::find_terminal_leaf_by_reuse_key` 与 `replace_leaf_component` 复用 `attach_content`/`remove_content_of`，同叶替换保留 leaf id、split ratio/位置与焦点，旧组件 Drop 终止旧 pty 并注销旧 view_id 路由；`Compositor::replace_terminal_leaf_component` 同步布局缓存，`clear_terminal_reuse_key` 只清布局叶子终端（嵌入面板终端不参与槽位复用）；`handle_open_terminal` 命中 `reuse_key` 时先构造新 terminal 再同叶替换，未命中或用户已关闭时保持原切分，`ensure_terminal_pty_in` 失败在布局修改前 bail；`dap_detach_impl` 通过 `dispatch_blocking` 清 `"dap"` key 而不 Drop 终端，`terminate` 保留叶子与 key。新增 `debug_ui` 四个 unix 集成测试覆盖连续 `runInTerminal`（leaf id/比例/焦点稳定、旧 pty 清理）、terminate 后 relaunch、手动关闭后重建、detach 清 key 保留运行且下一次会话另开终端。验证：`cargo fmt -- --check` 通过；`cargo test -p helix-term --lib dap` 53 passed；`cargo test -p helix-term --features integration --test integration debug_` 20 passed；`cargo test -p helix-term --features integration --test integration plugin_terminal_view::` 4 passed。
- [x] **阶段 6b：`:debug-layout` 预设** — 实现 `commands/dap/layout.rs` 的 `DebugLayoutPreset`/`DebugPanelSlots`/`apply_debug_layout`；新增延迟 `DapIntent::ApplyLayout` 并从 `helix-view` start/stop 状态转换入队、在 `helix-term` 结合 compositor/layout tree 消费；`debug_ui.rs` 接入 `RefreshOnly`/`Focus`/`OpenInInspectSlot`；实现 typed command `:debug-layout` 与预设 Picker、每调试会话首次 start/stop 自动应用一次（`auto_applied` 每会话重置，`none` 抑制本会话重弹）、预设 × terminal 状态矩阵（`terminate` 保留叶子可复用，`detach` 保留运行并清除 reuse key）。产出：固定 `inspect`/`terminal` 槽位可复用、无分屏增长。验证：测试覆盖反复切换预设后 inspect leaf id 与叶子总数不变、`none`/`default` 不删用户分屏、首次 stop 自动应用一次、不抢焦点、更新 `debug_session_does_not_change_layout_or_steal_normal_keys` 适配新行为。
  - 实现记录：`helix-view/src/editor.rs` 新增共享 `DebugLayoutPreset`（`ALL`/`parse`/别名 `default`→`None`）与 `DapIntent::ApplyLayout { preset: Option<..>, session }`，`handlers/dap.rs` 在 `Initialized`（start）与 `Stopped`（stop）状态转换处入队；`commands/dap/layout.rs` 新增 `DebugPanelSlots`（`inspect`/`terminal`/`last_preset`/`auto_applied`/`suppressed`/`session`，仅内存扩展）、`apply_debug_layout`、`handle_apply_layout_intent`、`on_detach_debug_session`、预设 Picker 与 `:debug-layout [preset]` typed command；固定 `inspect` 槽位贴整窗右侧单叶复用并只替换文档，`terminal` 槽位用 `DebugTerminalSlot` 占位并按 `reuse_key="dap"` 由 `runInTerminal` 原地替换；`none`/`default` 只关闭调试自有叶子（保留用户分屏与 detached 终端），`terminate` 保留终端复用键，`detach` 清键并保留运行；`debug_ui.rs` 新增 `DebugViewOpenMode`（`RefreshOnly`/`Focus`/`OpenInInspectSlot`，保留旧 `bool` 兼容）与 `ensure_debug_document`/`apply_debug_view_text`/`open_debug_view_in_inspect_slot`，显式命令在 inspect 槽位打开并聚焦；`:debug-output`/`:debug-disassemble`/`:debug-memory`/`:debug-exception-info` 收口到固定槽位；`application.rs::dispatch_dap_intents` 传入 compositor/js 消费布局意图；`docs/dap-usage.md`、`docs/plugin-api.md` 与生成的 `book/src/generated/typable-cmd.md` 同步更新。验证：`cargo fmt -- --check` 通过；`cargo test -p helix-term --lib dap` 54 passed；`cargo test -p helix-term --lib keymap` 24 passed；`cargo test -p helix-term --features integration --test integration debug_` 25 passed；`plugin_dap_config::` 6 passed；`plugin_terminal_view::` 4 passed。新增 `debug_ui` 布局测试覆盖预设切换复用 inspect 叶子/叶子数稳定、`none`/`default` 不删用户分屏且保留 detached 终端、每会话首次自动应用与 `none` 抑制、不抢焦点、`full` 复用 terminal 槽位并由 `none` Drop pty、无参数 Picker 与无效预设报错；更新 `debug_session_does_not_change_layout_or_steal_normal_keys`、`stop_jumps_to_source_and_variables_eval_reach_native_views` 与 `debug_lifecycle` 请求计数断言。
- [x] **阶段 6c：文档与清理** — 必改 `docs/dap-usage.md` 与 `docs/plugin-api.md`（含 `docs/plugin-api.md:3237`），说明 `:debug-layout`、每会话首次自动应用、固定槽位、terminal 复用与 detach 语义；删除重复 helper/过期注释；不改变用户键位和其余既有命令文档。产出：文档与实现一致、无死代码、无重复实现。验证：`cargo fmt -- --check`、相关 clippy/测试（含布局与终端复用测试）、`git diff --stat` 仅包含预期文件。
  - 实现记录：核对 `docs/dap-usage.md` 的预设表（`full/variables/output/assembly/memory/exceptions/none/default`）、无参数 Picker/带参数直达、每会话首次 start/stop 自动应用一次、`none` 抑制本会话重弹、固定 inspect/terminal 槽位、`reuse_key="dap"` 复用/`terminate`/`detach` 语义与 `space G` 键位，修正“普通分屏不变”和 `none`/detach 措辞；核对 `docs/plugin-api.md` 的 DAP 命令表、状态栏/只读 buffer、`:terminals` 选择器 owner（带 DAP 复用键标 `dap`，detach 清键后保留终端但不再标 `dap`）与 `none`/detach 语义；修复 `helix-view/src/editor.rs` 中错挂到 `DebugLayoutPreset` 的 `DapIntent` 文档注释，删除未使用的 `DapLayoutRequest`；清理 `commands/dap/layout.rs` 未用 `Preset`/`ALL` 别名、重复的 `existing_doc`/`suppressed` 赋值与游标判断，`dispatch.rs` 冗余 `let _ = id`，`debug_ui.rs` 旧 `focus: bool` 注释及多处 `needless_option_as_deref`；确认 `rg -n "F5|F9|F10|F11|S-F10|S-F11" ...` 仅剩 `keymap/default.rs` 负向断言与 `keymap.rs` F11 解析测试，断点同步仍单一入口、三份快照仍由 DTO 生成。验证：`cargo fmt -- --check` 通过；`cargo clippy -p helix-term --lib -- -D warnings` 通过；`cargo test -p helix-term --lib` 458 passed / 4 ignored；`cargo test -p helix-term --features integration --test integration debug_` 25 passed；`plugin_dap_config::` 6 passed；`plugin_terminal_view::` 4 passed；`git diff --stat` 仅包含计划文档、两份 DAP 文档与 DAP/布局清理相关源码。

## 6. 风险与回退

- **风险：大文件拆分的合并冲突与审查成本。** 控制：按职责拆成小提交，纯移动提交不夹杂行为修改；每步测试通过后再继续。
- **风险：字符串动作漏迁移导致某个 `helix.dap.*` API 走向错误分支。** 控制：先做 `DapAction::parse` 对未知 kind 返回明确错误，再加一个测试遍历所有已导出 API 名称确认可解析。
- **风险：断点入口统一改变回调时序，导致 Promise `.then` 看到旧快照。** 控制：保持“先改状态、刷新快照、再 resolve Promise”的现有顺序，并在生命周期测试中断言事件/快照时序。
- **风险：快照 DTO 改名导致插件读取字段失败。** 控制：字段逐个对比，保留现有 camelCase 键名；先加结构回归测试再迁移。
- **风险：拆分模块改变可见性导致测试或其它模块编译失败。** 控制：用 `pub(crate)` / re-export 保留原路径，先编译后提交；不顺手清理无关公开 API。
- **风险：自动应用布局与既有“stop 不改变布局”契约/测试冲突，且延迟布局意图（`DapIntent::ApplyLayout`）时序不当可能过早/过晚应用或丢失。** 控制：限定每调试会话首次 start/stop 只自动应用一次，`auto_applied` 每会话重置、`:debug-layout none` 抑制本会话后续自动应用；更新 `debug_session_does_not_change_layout_or_steal_normal_keys` 并保留“不抢焦点”断言；在 `helix-term` 消费 intent 时结合 compositor/layout tree 应用并测试重复 stop、会话重置与槽位复用，不在 view 层直接操作布局。
- **回退策略：** 每个阶段独立提交；如果某阶段引入回归，回退该阶段提交即可，不回退已通过的测试基线。不要在一个提交里混合“动作类型化 + 文件搬迁 + 快照改名”。

## 7. 完成标准

- DAP 请求内部主路径（除 JS/命令边界解析外）不再依赖 `kind: String` 做多次分派。
- 断点本地修改与 adapter 同步只有一个统一入口，所有入口测试通过。
- `commands/dap.rs` 按职责拆分，单文件规模明显下降，公开命令行为不变。
- 三个 JSON 快照由序列化结构生成，字段回归测试通过。
- 新增 `mock_dap` 全生命周期测试覆盖 launch/stop/variables/step/terminate，并作为后续 DAP 改动的回归门禁。
- 调试布局由 `:debug-layout` 预设管理：每调试会话首次 start/stop 自动应用一次最近预设（默认 `full`），`:debug-layout none` 抑制本会话后续自动弹出；`inspect` 与 `terminal` 为固定可复用槽位，切换只替换 inspect buffer/复用 terminal 叶子，不新增分屏；`none`/`default` 只关闭调试槽位，不删除用户创建的分屏。
- `runInTerminal` 终端按 `reuse_key` 复用同一 terminal 叶子；重复请求和 terminate/relaunch 不新增分屏；新 spawn 失败不销毁旧 leaf，detach 保留终端运行并清除 `reuse_key`。
- 调试 detach 保持现有语义：不误删用户分屏、不重复创建终端。
- `docs/dap-usage.md` 与 `docs/plugin-api.md`（含 `docs/plugin-api.md:3237`）已更新，覆盖 `:debug-layout`、每会话首次自动应用、固定槽位与 terminal 复用/detach 语义。
- `debug_session_does_not_change_layout_or_steal_normal_keys` 已更新，验证首次自动应用预设、焦点不被抢占且无多余分屏增长。
- 门禁命令通过：
  - `cargo fmt -- --check`
  - `cargo test -p helix-term --lib keymap`
  - `cargo test -p helix-term --lib dap`（含 `commands/dap/layout.rs` 单元测试）
  - `cargo test -p helix-term --features integration --test integration debug_`（覆盖 `debug_ui`、布局预设、首次自动应用与终端复用测试）
  - `cargo test -p helix-term --features integration --test integration plugin_dap_config::`
  - `cargo test -p helix-js --lib term_pty`（如修改终端回退相关模块时）
