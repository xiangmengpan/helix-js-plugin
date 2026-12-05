# 第三方插件隔离：设计方案（未实现）

> 状态：**设计草稿，未实现**。当前所有插件仍在编辑器进程内、同一个 Boa 引擎里运行，
> 权限检查是**协作式**的（`helix-js/src/permissions.rs` 的 fail-closed 检查）。
>
> 本文只回答一个问题：**如果将来允许运行不可信的第三方插件，边界画在哪、代价是什么。**
> 不改变现有内置插件的加载方式。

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
└── 共享：JSON-RPC over stdin/stdout（长度前缀）
```

- 一个插件一个子进程：崩溃只影响自己；代价是内存与启动时间。
- 可选优化：同一作者的多个插件共用一个 host（需要信任分组，先不做）。
- 主进程维护 `plugin_id → child` 表；`:plugin-unload` 发送 `deactivate` 后 kill。

## 5. 消息协议（草案）

所有消息是 JSON，带 `{ "id", "method", "params" }` / `{ "id", "result" | "error" }`。

**宿主 → 插件**

| method | 说明 |
|---|---|
| `init` | 传 manifest、api_version、只读配置 |
| `activate` | 触发激活（命令/事件/启动） |
| `command` | 执行命令（带 CommandContext 快照） |
| `event` | 事件 payload（沿用现有具名 payload） |
| `deactivate` | 卸载前清理，超时后 kill |

**插件 → 宿主**

| method | 对应现有能力 | 权限 |
|---|---|---|
| `cap.request` | 首次使用某能力时询问 | — |
| `fs.read` / `fs.write` | `helix.read_file` / `write_file` | `fs_read` / `fs_write` |
| `process.run` | `helix.run` / `spawn` | `process` |
| `ui.popup` / `ui.panel` | `open_popup` / `open_panel` | 无（受 UI 策略限制） |
| `ui.statusline` | `set_statusline` | 无 |
| `keymap.bind` | `helix.map` | 无（冲突由宿主诊断） |
| `config.get` | `helix.get_config` | 无 |
| `state.snapshot` | buffers/windows/panes 只读快照 | 无 |

- 所有宿主侧实现仍是**同一份 Rust 函数**；RPC 只是多了一层权限与进程边界。
- 快照按需发送（沿用现有 `snapshot_wanted` 思路），避免每帧全量序列化。
- 事件/命令的返回值需要 schema 校验：第三方插件不能把任意 JS 对象塞回宿主。

## 6. 能力与权限映射

现有 `PluginPermissions { process, fs_read, fs_write }` 直接作为 RPC allowlist：

- 未声明 ⇒ 拒绝（与现在 fail-closed 一致）；
- 内置插件在宿主进程内，仍然走现有豁免；
- 第三方插件即使拿到 `fs_read`，也只能通过 `fs.read`（宿主可做路径限域/审计）。

后续可扩展：`net`、`clipboard`、`pty`——每项都必须有对应的 RPC method 与 UI 提示。

## 7. UI 与性能

- 插件绘制继续用 `helix.el` 树，但跨进程发送**差异**而不是整棵树；
- 按键路径：主进程把键事件发给 host，host 返回 `handled/close/pass`，主进程再决定是否继续；
- 输入框等高频交互需要批处理（每帧一次 flush），否则 RPC 往返会成为瓶颈；
- 终端插件（pty）留在主进程，插件只持有只读句柄/输出流。

## 8. 兼容与迁移

- `plugin.json` 增加可选字段：

```json
{ "runtime": "inprocess" }
```

  - 缺省 `inprocess`（现有插件零改动）；
  - 第三方插件安装时可标记 `process`，由 `:plugin` 管理器写入。
- `helix.*` API 在 host 侧由 RPC 客户端实现，插件代码尽量不改；
- 需要新增的诊断：`:plugin doctor` 显示 runtime / 隔离状态、host 是否存活。

## 9. 分阶段落地建议

1. **只做设计 + manifest 字段**（当前阶段）：不改变任何行为。
2. **RPC 骨架**：子进程 host、`init/activate/deactivate`、`command` 往返；
   先只支持无 UI 的命令插件。
3. **能力代理**：`fs` / `process` 走 RPC，内置插件仍走原路径。
4. **UI 代理**：popup/panel/statusline/keymap 的差异协议。
5. **默认策略**：第三方插件默认 `process`，内置默认 `inprocess`。

## 10. 开放问题

- 每个第三方插件一个进程的内存成本是否可接受？
- 快照/事件的高频路径能否批处理到“每帧一次”？
- 插件之间的依赖（`deps`）在跨进程时如何拓扑加载？
- 是否需要给插件 host 加 seccomp / rlimit（Linux）与 Job Object（Windows）？
- WASM 是否值得作为长期目标，还是子进程已经够用？
