# 第三方插件隔离与契约 v3 传输

> 状态：**契约 v3 已落地**。`helix-protocol` 定义唯一 `HostCall` / `PluginCall` 消息面（`PROTOCOL_VERSION = 3`、帧上限 8 MiB）；`helix-plugin-host` 提供 `inprocess` 与 `process` 两种传输、同一 `CapabilityBroker` 宿主边界检查与超时死亡语义（`Timeout` / `NotRunning`）；`process` 传输使用真实子进程（`hx` 以隐藏插件宿主模式重执行，或 `helix-plugin-host` 辅助二进制），超时/卸载会 kill 并 wait 回收子进程；`helix-js` 提供 `definePlugin(spec)` 声明式 SDK（命令 / 事件 / 表面 / 设置 / effects / fs / process / 只读数据面 / keymapScopes / contentProviders / exports / onUnload）。
>
> 内置插件与第三方插件走同一套契约消息与能力检查：内置缺省 `inprocess`，第三方缺省 `process`；只有 `process` 承诺超时/崩溃隔离。manifest `schema_version` 必须为 `3`（v1/v2 拒绝并提示迁移）；库插件（如 `widgets`）在 manifest 标记 `"library": true`，由调用方同 Realm 加载其 `exports`（同步函数不能跨协议边界）。
>
> 协议运行时的渲染路径：worker 在命令/事件/输入/视口变化后主动推送 `surface.update { surface_id, revision, tree }` 的 keyed `UiNode` 树（带节点/深度/体积上限与 revision 单调校验）；宿主经 `surface.declare` 记录表面元数据、diff 成增量 `UiPatchBatch` 并在 proxy 表面渲染，帧渲染路径不调用 JS。`ui_input`/`ui_paste`/`render_surface`、`ui.popup`/`ui.panel`/`ui.statusline`/`state.snapshot` 旧协议调用已删除，输入统一走 `surface_input`。原生 picker/preview/action、状态栏、keymap hint、prompt/picker render、服务器 `rows/task`、原生 `dialog.panel/select` 与终端（宿主侧 pty）均已桥接，渲染钩子按输入指纹缓存结果避免空闲帧重复求值。能力权限持久化在 `<config_dir>/permissions.json`（`:js-permission allow|deny|list` 同一存储）。
>
> 第三方迁移步骤、manifest/API 替换表见 [`plugin-migration-v3.md`](plugin-migration-v3.md)（v2 历史见 [`plugin-migration-v2.md`](plugin-migration-v2.md)）。
>
> 延迟基线（空载本机，debug 单测）：worker 无 UI `command` RPC 往返 p50≈0.21ms / p95≈0.37ms（预算 p95 ≤ 25ms），`HostRequest` 帧 JSON 编解码 p50≈14µs / p95≈17µs（预算 p95 ≤ 5ms）。
>
> 以下章节保留威胁模型、进程模型与协议案底，供实现/复核对照；与当前实现冲突处以本节和迁移指南为准。

## 1. 威胁模型

现在的信任边界是“插件代码 = 编辑器代码”：

- `helix.run` / `read_file` / `write_file` 等能力由 manifest 声明，未声明会被拒一次；
- 但插件仍在**同一进程、同一 JS Realm** 里，能访问全局对象、能改其他插件的状态；
- 一个死循环或 panic 会拖住整个编辑器。

这对随软件分发的内置插件是可接受的（它们和核心一起 review），对第三方插件不够。

## 2. 目标与非目标

**目标**

1. 第三方插件不能直接读写编辑器内存、不能绕过能力清单。
2. 插件崩溃/死循环不拖垮编辑器（可超时、可禁用）。
3. 现有 `helix.*` API 的形状尽量保持不变，插件迁移成本低。
4. 内置插件继续走零开销的同进程路径。

**非目标**

- 完整 VS Code Extension Host 的 API 面。
- JetBrains 式 ClassLoader / 依赖求解器。
- 插件市场、签名、自动更新（可后续叠加）。
- 把内置插件也迁到隔离进程。

## 3. 方案对比

| 方案 | 隔离强度 | 性能 | 迁移成本 | 结论 |
|---|---|---|---|---|
| **Worker/线程 + 独立 Boa 引擎** | 中：内存/引擎隔离，但同进程 fd/网络仍共享 | 高 | 中 | 可作为第一步 |
| **子进程插件宿主（推荐）** | 高：OS 进程边界，可加 rlimit/seccomp | 中 | 中高 | 推荐目标形态 |
| **WASM（Zed 式）** | 最高：无系统调用，只能走宿主 API | 高 | 高（要编译/重写） | 长期可选 |

### 为什么推荐子进程

- Boa `Context` 是 `!Send`，跨线程本来就要求“一个线程一份引擎”；子进程是这个约束的
  自然延伸，也顺手拿到崩溃隔离。
- 能力检查可以从“协作式”变成“**宿主代做**”：插件不再直接拿到 `read_file` 的 Rust 实现，
  只能发 RPC 请求，由宿主按 manifest 的 `permissions` 决定是否执行。
- 资源限制（CPU/内存/子进程）可以交给 OS，而不是在 JS 层做不完备的拦截。

## 4. 进程模型

```text
helix 主进程
├── 内置插件（Boa，同进程）        ← 保持现状
├── plugin-host（子进程，每个第三方插件一个）
│   └── Boa 引擎 + 插件脚本
└── 共享：换行分隔 JSON 帧 over stdin/stdout
```

- 一个插件一个子进程：崩溃只影响自己；代价是内存与启动时间。
- `hx` 默认通过 `HELIX_PLUGIN_HOST_MODE` 重执行自身作为插件宿主，不依赖额外安装的二进制；也可用 `HELIX_PLUGIN_HOST_BIN` 指定独立的 `helix-plugin-host` 可执行文件。
- 可选优化：同一作者的多个插件共用一个 host（需要信任分组，先不做）。
- 主进程维护 `plugin_id → child` 表；`:plugin-unload` 发送 `deactivate` 后 kill 并回收；超时也会立即 kill + wait，避免僵尸进程和泄漏线程。
- 没有可用插件宿主可执行文件的环境（例如部分测试执行器）会退化为线程传输并在 stderr 提示；测试 harness 下静默退化，生产 `hx` 始终走子进程。

## 5. 消息协议（契约 v3 已落地）

协议类型定义在 `helix-protocol/src/lib.rs`（`PROTOCOL_VERSION = 3`）；消息是带 `id` 的
`HostRequest` / `PluginRequest`，响应为 `Response { id, result | error }`，错误码包含
`InvalidParams` / `CapabilityDenied` / `Timeout` / `ScriptError` / `NotRunning` / `Unsupported` /
`StaleRevision` / `Internal`。

**宿主 → 插件（`HostCall`）**

| method | 说明 |
|---|---|
| `init` | manifest 描述、协议版本、脚本与配置、视图/根目录 |
| `activate` | 触发激活（命令/事件/启动） |
| `command` | 执行命令（带 CommandContext 快照）；响应附带 `surfaces`/`updates`/`actions` |
| `event` | 具名事件 payload |
| `snapshot_delta` | 带 base/revision 的只读快照增量（buffers/windows/panes/layout/config/diagnostics） |
| `surface_viewport` | 通知表面视口/焦点变化，worker 在响应中附带更新树 |
| `surface_input` | `key` / `paste` / `node` 语义输入事件；宿主短等待后异步应用 |
| `picker_action` / `picker_preview` | picker 源回调与预览元数据 |
| `template_render` | 按声明式 `prompt`/`picker`/`statusline`/`keymapHint` 模板求值（宿主缓存结果） |
| `pane_mode` / `close_surface` | 平级模式快照 / 通知 worker 表面已关闭 |
| `server_rows_result` / `server_task_event` | 宿主把 `helix.server.rows/task` 结果投回 worker |
| `deactivate` | 卸载前清理，超时后 kill |

**插件 → 宿主（`PluginCall`）**

| method | 对应现有能力 | 权限 |
|---|---|---|
| `cap.request` | 首次使用某能力时询问（`engine` 能力面） | — |
| `fs.read` / `fs.write` | `helix.read_file` / `write_file`（及异步 fs） | `fs_read` / `fs_write` |
| `process.run` | `helix.run` / `spawn` | `process` |
| `keymap.bind` | `helix.map` | 无（冲突由宿主诊断） |
| `config.get` | `helix.get_config` | 无 |
| `surface.declare` / `surface.update` | `definePlugin({ surfaces })` / `plugin.openSurface` | 无（受 UI 策略与上限校验） |
| `edit.propose` | 文档编辑提案（带 revision 校验） | `editor` |
| `subscribe` / `unsubscribe` | 快照/事件兴趣订阅 | 无 |
| `log` | 插件日志入宿主日志环 | 无 |

- 所有宿主侧实现仍是**同一份 Rust 函数**；进程内与进程传输共用同一 `PluginWorker` 处理逻辑与
  `CapabilityBroker` 校验，RPC 只多一层进程边界与超时隔离。
- 表面更新由 worker 主动推送带单调 `revision` 的 keyed `UiNode` 树；宿主编排器拒绝过期 revision、
  畸形节点和超限树（4096 节点 / 深度 64 / key 256B / 文本 512 KiB），把增量 `UiPatchBatch`
  应用到 proxy 表面。paint 路径只读缓存树，不执行 JS/IPC。
- 表面输入异步派发：宿主短等待 15ms 保留快速 worker 的 `handled`/`ignored`/`close` 语义；
  超时立即归还 UI 线程（`Queued` 按已消费处理），响应由后续 pump 应用，未决输入队列有界。

## 6. 能力与权限映射

现有 `PluginPermissions { process, fs_read, fs_write }` 直接作为 RPC allowlist：

- 未声明 ⇒ 拒绝（与现在 fail-closed 一致）；
- 内置插件在宿主进程内，仍然走现有豁免；
- 第三方插件即使拿到 `fs_read`，也只能通过 `fs.read`（宿主可做路径限域/审计）。

后续可扩展：`net`、`clipboard`、`pty`——每项都必须有对应的 RPC method 与 UI 提示。

## 7. UI 与性能

- 插件用声明式 `helix.el` / `UiNode` 组件树表达界面；表面更新走 `surface.update`（完整 keyed 树 +
  revision，宿主 diff 成增量 patch 并原子回滚），不再每帧拉取 JS。
- 键输入：宿主按表面/焦点路由并异步发 `surface_input`，快速 worker 保留三态结果；慢/挂起 worker
  不阻塞绘制或输入，保留最后好树并在超时后隔离。
- 每个表面单飞合并最新 revision；输入与视口在途请求有上限；模板按上下文指纹缓存。
- 终端插件（pty）留在宿主进程，插件只持有只读句柄/输出流。

## 8. 兼容与迁移

- `plugin.json` 增加可选字段：

```json
{ "runtime": "inprocess" }
```

  - 缺省策略：内置根 `inprocess`，第三方根 `process`（`effective_runtime`）；
  - 显式 `runtime` 可覆盖传输选择；库插件通过 manifest `"library": true` 保持调用方 Realm 加载。
- `helix.*` API 在 host 侧由 RPC 客户端实现，插件代码尽量不改；
- 需要新增的诊断：`:plugin doctor` 显示 runtime / 隔离状态、host 是否存活。

## 9. 落地状态与后续

1–5 阶段已落地：协议 v3 类型/schema/TS、worker/stdio 宿主、能力代理、声明式表面与输入/增量 patch、
状态栏/keymap/prompt/picker/server/dialog/terminal 桥接。
5 阶段默认策略已生效：第三方默认 `process`，内置默认 `inprocess`；v1/v2 manifest/协议帧明确拒绝。
渲染重设计已落地：唯一 keyed `UiNode` 树与 `UiPatchBatch`；表面在状态/视口边界求值并推送缓存帧；
核心界面模板由宿主缓存并在 paint 路径只读；旧 `CompNode`/`Content`/`DrawOp`/`render_popup` 与
`ui_input`/`ui_paste`/`render_surface` 旧调用已删除；挂起/慢 worker 与畸形/stale 更新由真实表面
集成测试覆盖。

## 10. 开放问题

- 每个第三方插件一个进程的内存成本是否可接受？
- 快照/事件的高频路径能否批处理到“每帧一次”？
- 插件之间的依赖（`deps`）在跨进程时如何拓扑加载？
- 是否需要给插件 host 加 seccomp / rlimit（Linux）与 Job Object（Windows）？
- WASM 是否值得作为长期目标，还是子进程已经够用？
