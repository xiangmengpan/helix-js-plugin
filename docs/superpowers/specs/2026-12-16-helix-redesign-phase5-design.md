# 阶段 5 规格：插件宿主外置与协议化

> **状态：** 5A/5B/5C 已完成；5D UI 代理（keyed 树/patch、输入路由、statusline、popup/panel 跨进程渲染与编辑/粘贴/面板 onKey、proxy 鼠标点击节点 onPress）已完成；5E manifest 默认隔离已强制（裸 JS 兼容路径保留），全部内置插件已带 `plugin.json`（显式 `runtime: "inprocess"`、permissions/deps/schema_version 与运行时声明对齐，permissions 漂移纳入告警；保持 inprocess 零开销路径）；协议 TS/schema 已由 schemars 生成（`docs/protocol/plugin-protocol.schema.json`、`plugins/helix.protocol.d.ts`，`cargo xtask protocol-schema --check` + 契约测试）；`helix.*` JS API IDL/`helix.d.ts` 已由阶段 6 生成并通过 `tsc`。
> **母计划：** `docs/superpowers/plans/2026-12-14-helix-redesign-from-scratch.md` §7 阶段 5。
> **前置：** 阶段 0–4 完成并全门禁通过。

## 1. 目标

1. 新增 `helix-protocol`：插件宿主与编辑器之间的类型化 JSON RPC（生命周期、能力请求、宿主调用），冻结为可版本化协议。
2. 独立插件宿主（优先线程/进程隔离）跑通无 UI 命令插件；能力检查移到宿主侧、fail-closed。
3. UI 代理由 keyed 节点树 + 每帧增量 patch 承载，插件作用域接入统一输入路由。
4. 第三方插件默认隔离运行，内置插件逐步对齐同一协议；崩溃/死循环/越权不损坏编辑器。

## 2. 非目标

- 本阶段不实现插件市场、签名/自动更新。
- 不改变内置插件的同步 `helix.*` API 形状，也不把内置插件立即迁出同进程路径。

## 3. 设计

### 3.1 `helix-protocol`（5A）

- `PROTOCOL_VERSION = 1`；newline-delimited JSON，`MAX_FRAME_BYTES = 8 MiB`。
- Host→plugin：`HostCall::{Init, Activate, Command, Event, Deactivate}`（`HostRequest { id, method, ... }`）。
  - `Init` 携带 `protocol_version`、`PluginDescriptor`（name/version/main/runtime/permissions）与只读配置。
  - `Activate.reason` 为 `startup | command{name} | event{name}`。
  - `Command` 带命令名/参数/快照上下文；`Event` 带事件名与 payload；`Deactivate` 默认 2000ms 超时。
- Plugin→host：`PluginCall::{cap.request, fs.read, fs.write, process.run, ui.popup, ui.panel, ui.statusline, keymap.bind, config.get, state.snapshot}`。
- `Response { id, result?, error? }`；`ErrorCode` 含 `capability_denied/timeout/script_error/...`。
- `PermissionSet { process, fs_read, fs_write, editor }`；`allows(cap)` 对 manifest 能力 fail-closed，UI/config/state 由宿主策略控制。
- 帧编解码：`encode_frame`/`decode_frame` 拒绝超长帧与非法 JSON。

### 3.2 manifest `runtime`（5A，仅解析）

- `plugin.json` 可选字段 `runtime: "inprocess" | "process"`；缺省 `None`（既有 inprocess 语义不变）。
- 目前只解析记录，不改变加载路径；后续 5B 据此选择宿主形态。

### 3.3 后续 5B–5E

- 5B（骨架完成）：`helix-plugin-host` 线程 worker 独占 `JsHost`，主线程经协议通道请求；stdio 二进制跑通 `init/activate/deactivate` 与无 UI `command` 往返；超时/panic 隔离；权限检查由 5C 宿主侧代理完成。
- 5C：宿主侧能力代理（fs/process）与 fail-closed 校验，沿用 `PermissionSet`/`Capability`。
- 5D（部分完成）：`helix-protocol::ui` keyed 节点树 + 每帧增量 patch（`diff_frame` 未变帧空 patch），`CapabilityBroker` ui.popup/ui.panel 返回增量 patch；term `ui::PatchSurface` 应用 patch/缓存树/经 `comp_layout` 渲染、焦点循环，并接入 `JsSurface` 可选 proxy 模式使 refresh 路径跳过 JS host；插件进程/编辑器实际接线与统一声明式输入路由待续；`UiInputEvent`/`UiKeyOutcome` 协议与 `PatchSurface::route_key` 已落地（焦点循环/按节点 key 路由模型）；`CapabilityBroker` 已实现 ui.statusline/keymap.bind/config.get/state.snapshot 宿主侧代理（statusline 缓存、keymap 去重更新、config 点路径、snapshot 注入）；`Compositor::apply_ui_patch_batch` 已把 patch batch 路由到 `PluginPanel`/`Popup<PluginPopup>` 的 proxy surface 并请求重绘；`Compositor::route_ui_key` 已把按键路由到 proxy surface（焦点循环/`UiInputEvent`）；`Compositor::protocol_snapshot` 生成真实 editor/compositor 快照，`Application` 暴露 patch/key/snapshot 会话入口；`ProtocolPluginRuntime` + `Application::pump_protocol_plugins` 完成 worker 命令结果 UI 帧 -> broker patch 队列 -> 帧边界 compositor 应用与快照注入；`:plugin-load <plugin.json>` 对 `runtime: "process"` 启动隔离 runtime，`Application::run_protocol_plugin_command` 可派发 worker 命令、`route_protocol_ui_input` 可路由输入事件；worker init/command/event 广告已注册命令，主命令回退路径（typed `run_plugin_command`）、命令面板/补全接入协议命令，manifest `contributes.keymaps` 在 `:plugin-load`/`helix.load` 启动隔离 runtime 时绑定静态键位；proxy popup/panel 的渲染与按键路径在 proxy 模式下跳过 JS 宿主检查/onKey，按键经 `PatchSurface::route_key` → `dispatch_surface_input` 进入所属 runtime，鼠标点击只改节点焦点、粘贴忽略；5E `effective_runtime` 与 `:plugin-load <plugin.json>` 第三方默认 process/显式 inprocess 解析已落地（`helix.load(name)` 对显式 process 或第三方缺省 manifest 入队启动隔离 runtime；内置根缺省 manifest 同进程；裸 JS/无 manifest 旧路径保留 inprocess 兼容）；manifest JSON 已暴露 runtime/effective_runtime 诊断。worker 内 `helix.map` 调用以声明式 keymap 请求随响应回传并由宿主绑定；`HostCall::UiInput` 响应携带 `outcome`（handler 返回 `close`/`pass`/`ignored`/其余或无 handler 的映射），proxy 输入路由据此冒泡、关闭 popup/panel 或消费；worker 内 `helix.set_statusline` 通过随响应报告的 hook 标志 + `HostCall::Statusline` 求值回传 `{parts, replace, zones}`，statusline 渲染在进程内 JS hook 未命中时查询隔离 runtime（250ms 超时）；worker 内 `open_popup`/`open_panel` 捕获为 `surfaces` 元数据，`HostCall::RenderSurface` 求值 render 回调并返回 keyed `UiNode` 树；宿主打开 proxy 表面、帧边界应用增量 patch（未就绪重试）、输入后重新渲染；worker 输入对已注册表面走 `popup_key` / `dispatch_node_event` / 输入节点编辑与 `UiPaste`，非聚焦面板按键也按 onKey 语义回流；proxy 鼠标点击命中可聚焦节点更新焦点并派发节点 onPress。
- 5E：第三方 manifest 默认隔离策略与 `docs/plugin-isolation.md` 落地；全部内置插件新增静态 `plugin.json`（显式 inprocess、permissions/deps/schema_version 对齐），共享同一 manifest/协议描述与类型生成，保持 inprocess 零开销路径（非目标：立即迁出内置插件）。

## 4. 验收

- 协议契约测试：所有 RPC 方法序列化往返、错误/结果形状、帧上限与非法输入拒绝。
- 隔离宿主：插件 crash/死循环/未授权访问不损坏编辑器；RPC 延迟预算达标：
  - 单次无 UI `command` worker 往返（空载本机）p95 ≤ 25ms，实测 p50≈0.21ms / p95≈0.37ms（200 次）；
  - `HostRequest` 帧 JSON 编码+解码 p95 ≤ 5ms，实测 p50≈14µs / p95≈17µs（200 次）；
  - 超时路径（`Activate`/`Command`）返回 `ErrorCode::Timeout` 并将宿主标记死亡，后续请求返回 `NotRunning`。
- TS 声明与 schema 由协议生成；全门禁通过。
