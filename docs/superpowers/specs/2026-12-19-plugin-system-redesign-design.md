# 插件系统重设计规格：单一契约与双传输

> 状态：**已批准**（用户 2026-12-19 以“按你推荐”确认：内置插件走统一契约、垂直切片 `filetree`、破坏性更新不做 v1 适配层）。
> 计划：`docs/superpowers/plans/2026-12-19-plugin-system-redesign.md`
> 前置：阶段 0–6 完成（`docs/superpowers/plans/2026-12-14-helix-redesign-from-scratch.md`）。

## 1. 目标与非目标

**目标：** 一份版本化插件契约；内置插件经同进程传输、第三方插件经子进程传输，消息语义完全相同；核心独占布局、焦点、输入路由、撤销与锚点；迁移完删除旧直接 API 与旧加载路径。

**非目标：** 不换 JS 引擎（仍 Boa）；不引第二语言；不做市场/签名/自动更新；不做 VS Code Extension Host 全量 API；不保留 v1 兼容适配层。

## 2. 契约设计

### 2.1 层与传输

```text
Core / Session（状态、布局、输入路由、撤销、锚点）
        │  只收发契约消息
        ▼
Plugin Host（契约校验、能力代做、注册所有权）
        ├─ Transport::InProcess  （内置插件；零 IPC，消息调用同一实现）
        └─ Transport::Process    （第三方默认；helix-plugin-host worker/stdio）
        ▼
Plugin Runtime（Boa realm；不持有宿主引用）
```

- 插件代码不能直接读写宿主状态；两种传输走同一 `HostCall` / `PluginMsg` 类型与同一能力检查。
- 引擎类型不出现在契约里；未来换引擎只换 Runtime 实现。
- `runtime` 解析沿用 `effective_runtime`：内置根缺省 `inprocess`，第三方缺省 `process`；显式声明可覆盖，但语义不变。

### 2.2 Manifest v2（`plugin.json`，启动唯一事实来源）

```json
{
  "name": "filetree",
  "version": "1.0.0",
  "schema_version": 2,
  "min_editor": "25.7",
  "main": "plugin.js",
  "deps": [],
  "runtime": "inprocess",
  "permissions": { "process": true, "fs_read": true, "fs_write": true, "editor": false },
  "activationEvents": ["onCommand:filetree", "onEvent:save"],
  "contributes": {
    "commands": [{ "name": "filetree", "doc": "打开文件树" }],
    "events": ["save"],
    "keymaps": [{ "mode": "normal", "key": "space e", "command": "filetree" }],
    "statusline": { "zones": ["left", "right"] },
    "settings": [{ "key": "show_hidden", "type": "boolean", "default": false, "startup": false }]
  }
}
```

校验规则：

- `schema_version` 必须为 2；缺失或为 1 ⇒ 加载失败，错误指向破坏性迁移指南。
- `name` 必须等于插件目录名；`main` 为相对路径、无 `..`、canonicalize 后仍在插件目录内；缺省 `plugin.js`；声明了 `main` 但不存在 ⇒ 报错不回退。
- 过渡迁移标记：内置插件 manifest 可设 `"contract": true`，`helix.load(name)` 将其交给协议运行时（`runtime` 指定传输：inprocess 或 process），不再走旧直接 JS 宿主；行 7 删除该标记与旧路径。
- `activationEvents` 只接受 `onStartup` / `onCommand:<name>` / `onEvent:<name>`，重复/未知前缀报错；每个 `contributes.commands` 至少有 `onCommand:` 或 `onStartup` 激活路径。
- `contributes.keymaps` 是静态键位来源（绑定冲突由宿主诊断，不阻断加载）；动态 `keymap.bind` 走契约消息并在宿主侧登记。
- 运行期 `helix.plugin(name, opts)` 降级为**校验**：核对 `name` 与 manifest 一致，不符合报错；不再提供贡献/能力声明，忽略声明字段并给出一次警告。没有 manifest 的插件不允许加载。
- `deps` 仍为加载期拓扑依赖（同目录 `<root>/<name>`），循环报错；加载失败只影响依赖它的插件。

### 2.2.1 声明式 JS SDK（用户 2026-12-19 决定：重写插件到新声明式 SDK）

- 契约 v2 的插件作者入口是全局 `definePlugin(spec)`（由 contract 运行时注入，内联在 worker/同一进程传输的脚本作用域内）；新插件不再直接用 `helix.*` 注册 UI/命令。
- `spec` 形状：`{ name, state?, subscriptions?, commands?: { name: fn | { doc, run } }, events?: { event: fn }, surfaces?: { key: { kind: "panel"|"popup", options?, render(state, plugin) -> Node, onInput(key, state, plugin) -> outcome|{outcome, effects} } } }`。
- 表面可开关多个实例：`openSurface(key, { state })` 每次返回独立 id（`state` 为该实例状态，默认 `plugin.state`）；`render(state, plugin, view)` 收到 `view = { focus, width, height }`；`closeSurface(keyOrId)` 按 key 或 id 关闭。
- `render` 返回纯数据节点：`text` / `row` / `col` / `box` / `scroll` / `button`（`key`, `label`, `onPress`）/ `input`（`key`, `value`, `onChange`）；SDK 在 worker 内转成 keyed 节点树，宿主持有布局/命中/焦点。
- 处理函数（命令、事件、节点回调、onInput）可返回 `effects` 数组：`echo`、`open_file`（可选 `scratch`）、`runtime_file`（`name`/`scratch`/`missing`，打开 runtime 内容）、`run_command`（默认走插件命令；`native: true` 走宿主原生命令队列）、`open_surface`、`close_surface`、`log`（后续按需扩展编辑提案/状态栏等）；`onInput` 返回 `{outcome: "handled"|"pass"|"close", effects?}`。
- `plugin.state` 是该插件实例的声明式状态对象；`plugin.openSurface(key, options?)` / `plugin.closeSurface(key?)` 管理声明式表面。
- 声明式贡献：`spec.keymapScopes`（作用域名 → 键位表/透传/Esc 语义）加载时注册并镜像到主宿主按属主回收；`spec.contentProviders`（`id`/`title`/`kind`/`default_key`/`command`）在加载时注册，由协议运行时镜像到主宿主并按属主回收。
- 声明式设置：`spec.settings` 在加载时经 `helix.define_config` 注册，`plugin.config()` 读取当前合并配置。
- 只读数据面：`plugin.buffers()` / `plugin.currentBuffer()` / `plugin.cwd()` / `plugin.diagnostics()` / `plugin.layout()` / `plugin.viewport()` / `plugin.icons.{file,dir,diagnostic}` / `plugin.path.{join,parent,name}`；`surfaces.<key>.onClose` 在表面关闭时调用并清句柄。
- 能力封装：`plugin.fs.{readDir,readTree,readFile,writeFile,mkdir,writePluginFile}` 与 `plugin.process.{run,runAsync}`（沿用 manifest 能力检查）；文件/进程操作在契约 v2 中仍由宿主侧能力规则约束。
- SDK 内置 `plugin.prompt({ title, value?, onSubmit, onCancel? })` 与 `plugin.confirm({ message, onConfirm, onCancel? })`：用声明式 popup + input/button 实现，不依赖旧 `helix.dialog.*` 宿主原生弹窗。
- 迁移策略：行 4 的 `filetree` 垂直切片首先重写到该 SDK（双传输），6a–6d 的内置插件逐批重写；首个已迁移：`tutor`（`runtime_file` effect，行为由 `tutor_plugin_opens_unbound_doc` 与 `plugin_entry` 集成测试覆盖）；旧 `helix.*` 直接 API 与无 manifest 路径在行 7 删除。SDK 本身不暴露宿主内存，只通过契约效果与消息与宿主交互；测试插件在 `helix-plugin-host` 的 `declarative_sdk_define_plugin_runs_on_both_transports` 中同时跑 inprocess 与 process。

### 2.3 激活

- `onStartup` ⇒ 立即加载；否则启动只注册命令桩与事件索引，`plugin.js` 等首个匹配命令/事件触发再执行。
- 桩的 doc 取自 manifest，`:commands` / which-key / 补全在未加载时可见。
- 一次激活失败：记日志 + 状态栏，后续触发不重试直到 `:plugin-reload <name>`；不阻塞其它插件。
- 启动期不执行插件顶层代码（`onStartup` 插件除外）。

### 2.4 宿主 ↔ 插件消息（v2）

线格式：newline-delimited JSON；`PROTOCOL_VERSION = 2`；单帧上限 8 MiB；未知消息变体返回 `Unsupported`；结构不符返回 `InvalidParams`。类型定义落在 `helix-protocol`，JSON schema 与 TS 由 `schemars` 生成。

宿主 → 插件：

| 消息 | 语义 |
|---|---|
| `init` | 传 `PluginDescriptor`（v2 manifest 投影）、只读配置、宿主支持的 `api_version`；成功后才可收其它消息 |
| `activate` | `reason: startup | command{name} | event{name}`；返回贡献声明与初始订阅 |
| `command` | 命令名、参数、只读上下文快照（按订阅/请求附带 revision） |
| `event` | 已订阅事件名与载荷（按订阅过滤，不广播全量） |
| `snapshot_delta` | 订阅资源的增量更新 `{kind, key, base_revision, revision, delta}` |
| `surface_input` | 声明式表面的输入事件（按键/粘贴/节点事件，按帧合并） |
| `statusline` | 求值状态栏分段请求（带上下文） |
| `deactivate` | 超时 2000 ms；超时后宿主丢弃实例（进程 kill / 丢弃 realm） |

插件 → 宿主（响应中携带请求批次，或异步请求）：

| 消息 | 语义 / 能力 |
|---|---|
| `cap.request` | 请求能力；宿主按已授权/待授权 fail-closed 处理 |
| `subscribe` / `unsubscribe` | 订阅资源种类与键（资源白名单由宿主定义） |
| `edit.propose` | 事务提案（见 2.7） |
| `surface.declare` / `surface.update` | 声明或更新 keyed 表面树（见 2.6） |
| `keymap.bind` | 动态键位声明（宿主登记 + 冲突诊断） |
| `fs.read` / `fs.write` | 文件读写（`fs_read` / `fs_write`） |
| `process.run` | 子进程/终端（`process`） |
| `config.get` | 只读配置（宿主策略面） |
| `log` | 插件日志（级别 + 文本；进 `:js-log` 与 helix.log） |

- 返回值必须过 schema；插件不能把任意对象塞回宿主。
- 每个请求带单调递增 `id`；超时/取消返回 `Timeout` 并把实例标记死亡（后续返回 `NotRunning`）。

### 2.5 资源订阅与快照

- 资源种类：`buffer`（某文档文本/选区/版本）、`layout`（窗格几何摘要）、`diagnostics`、`config`、`registry`（命令/键位/主题名）。
- 每个资源有单调 `revision`；宿主只向订阅者发 `snapshot_delta`，绝不每帧全量序列化。
- 插件读/写的任何文档操作都带其看到的 `revision`；过期 ⇒ `StaleRevision`，不部分应用。
- 大列表/大结构一律走会话句柄（沿用 `helix.fuzzy.session/run/drop`）：条目一次搬运，按键只传 query；单次跨边界数据量不得随每次按键增长。
- 首帧前需要的值（主题初值等）由 `init` 配置提供，不读快照。

### 2.6 声明式表面与输入

- 插件只返回 **keyed UiNode 树**（复用并扩展 `helix-protocol::ui`）：每个节点带显式稳定 `key`；宿主 diff 后只应用增量 patch。
- 渲染/布局/命中测试/焦点全部由核心完成；插件**不参与每帧路径**。`render` 回调只在 `surface_input`/`snapshot_delta`/`activate` 后由宿主请求一次新树，缓存在宿主。
- 输入由核心路由（Scene/焦点路径），按帧打包为 `surface_input` 给所属插件；响应 `outcome ∈ {handled, pass, close}`，宿主据此冒泡/关闭/消费。插件不能自算几何或复制 CJK 宽度/换行规则。
- 焦点节点由宿主维护；插件只声明 `focusable` 与节点 key。

### 2.7 编辑事务提案

- `edit.propose { doc_id, base_revision, selection, edits: [{range, text}], metadata }`；坐标基于插件所持快照。
- 宿主校验文档 `revision` 与范围，以核心 `Transaction` 一次应用（一次撤销）；锚定装饰经 `AnnotationStore` 自动重映射。
- 过期 revision ⇒ `StaleRevision` + 新快照；越界/非法编辑 ⇒ `InvalidParams`；均不部分应用。
- 插件不持有可变文本引用。

### 2.8 能力模型

- 能力：`process`、`fs_read`、`fs_write`、`editor`（沿用现有语义与 API 覆盖表）；`ui`/`config`/`state` 由宿主策略控制。
- 检查在**宿主边界**完成（`CapabilityBroker` 对两种传输共用），插件代码不能自报权限；未声明/未授权 fail-closed。
- 内置插件按 manifest `permissions` 预授权；第三方首次请求进入待授权，用户决定后记住；`deny` 后不再询问。
- 持久化：`<config_dir>/permissions.json`（即 `helix_loader::config_dir().join("permissions.json")`），格式 `{"version":1,"plugins":{"<name>":{"<cap>":"allow"|"deny"}}}`；键为 `(插件名, 能力)` 且仅对非内置来源生效（用户目录覆盖内置同名插件按第三方处理）；原子写（临时文件 + rename）；文件损坏 ⇒ 视为空 + 警告，不阻止启动。
- `:js-permission list|allow|deny` 读写同一存储；内置插件显示“预授权”。

### 2.9 生命周期与注册所有权

- 每个插件实例持有一份注册集合：命令、事件订阅、键位、表面、状态栏、设置项、异步任务句柄、资源订阅。
- 注册是事务性的：`init`/`activate` 失败时回滚该实例所有注册并返回错误；无残留。
- 卸载/重载 = 停止异步任务 → `deactivate`（≤2000 ms）→ 丢弃实例（kill 进程或丢弃 realm）→ 清空注册 → 广播诊断。
- 同一 realm 不再承载多个插件实例（内置插件也每实例独立 realm）；卸载后旧闭包不再可达。
- 同进程内置插件按可信代码对待：**不承诺**死循环/崩溃隔离；process 传输承诺超时/崩溃隔离且编辑器继续响应。

### 2.10 错误与超时

- 错误码沿用并扩展：`CapabilityDenied`、`Timeout`、`ScriptError`、`InvalidParams`、`Unsupported`、`StaleRevision`、`NotRunning`。
- 默认请求超时 2000 ms（`deactivate` 2000 ms；状态栏求值 250 ms 沿用现预算）；超时标记实例死亡。
- 未授权能力只拒绝并记录，不 panic、不影响其它插件。

### 2.11 性能与契约阈值

- 无 UI `command` RPC 往返 p95 ≤ 25 ms（现状 p95≈0.37 ms）。
- `HostRequest` 帧编解码 p95 ≤ 5 ms（现状 p95≈17 µs）。
- 帧渲染路径不调用 JS；插件渲染回退基准 ≤ 0.5 ms/帧（现有 release 0.125 ms/帧）。
- 大列表过滤在到达阈值后走核心会话句柄，5000 行场景 ≤ 2 ms（现状 1.96 ms）。
- 阈值测量沿用 `docs/architecture-plugin-engine-bench.md` 与 `helix-plugin-host` 延迟单测；`cd tools/engine-bench && cargo run --release -- run` checksum 必须一致。

### 2.12 版本与破坏性切换

- `PROTOCOL_VERSION` 升为 2；manifest `schema_version` 升为 2。收到 v1 帧或 v1 manifest ⇒ 明确错误并指向迁移指南，不尝试兼容。
- 行 4–6 迁移过程中新旧路径可暂时并存，但**同一功能不得新增第二份实现**；迁移完一个插件即删除该插件旧 API 调用，旧注册/API 在行 7 全部删除。
- 行 7 删除无 manifest 的裸 JS 加载（`:plugin-load /abs/x.js`、`helix.load("legacy")` 等），错误信息给出“补 plugin.json 并升 schema_version:2”的迁移提示；任何豁免必须在 `docs/plugin-redesign-inventory.md` 逐条列明，默认豁免清单为空。
- 迁移指南放 `docs/plugin-isolation.md` 或独立文档，并在 `docs/plugin-api.md` 顶部给出 breaking-change 提示。

## 3. 批次与每插件验证方式（固定）

每批 ≤3 个插件；有 node 测试的逐个文件运行，无 node 测试的按下列集成过滤或用例名运行（不新增 runner）：

| 批次 | 插件 | node 测试 | 集成测试（`cargo test -p helix-term --features integration --test integration -- <过滤名>`） |
|---|---|---|---|
| 6a | `statusline` | `node --test plugins/statusline/tests/statusline.test.js` | `plugin_statusline` |
| 6a | `which-key` | `node --test plugins/which-key/tests/which-key.test.js` | `which_key_auto`、`which_key_popup` |
| 6a | `plugin-manager` | 无 | `plugin_manager` |
| 6b | `filetree` | `node --test plugins/filetree/tests/filetree.test.js` | `filetree`、`plugin_contract_slice` |
| 6b | `terminal` | `node --test plugins/terminal/tests/terminal.test.js` | `plugin_terminal_hooks`、`plugin_terminal_modes`、`plugin_terminal_view`（unix） |
| 6b | `tutor` | 无 | `tutor_plugin_opens_unbound_doc` |
| 6c | `picker` | `node --test plugins/picker/tests/picker.test.js`、`node --test plugins/picker/tests/picker-render.test.js` | `picker_plugin_render`、`plugin_picker` |
| 6c | `commandline` | `node --test plugins/commandline/tests/commandline.test.js` | `commandline_plugin_render`、`plugin_palette` |
| 6c | `arsenal` | `node --test plugins/arsenal/tests/arsenal.test.js` | `server_manager`（`server_arsenal` 相关用例；`#[ignore]` 项保持既有状态并注明） |
| 6d | `dashboard` | 无 | `dashboard_popup_opens_and_closes` |
| 6d | `widgets` | 无 | `builtin_manifests_align_and_load_inprocess` |

所有批次共同验证：`cargo xtask api-check`、`cargo xtask api-idl --check`（删 API 后重新生成）、`cargo integration-test` 全绿；按 `docs/plugin-redesign-inventory.md` 固定的符号清单扫描 `plugins/<name>` 旧 API 调用，输出为 0 并留档。

## 4. 行 4 与行 5 的固定验收面

- 行 4 新集成模块：`helix-term/tests/test/plugin_contract_slice.rs`，在 `integration.rs` 注册 `mod plugin_contract_slice;`；过滤名 `plugin_contract_slice`。同一测试函数参数化跑 `InProcess` 与 `Process` 两种传输，断言：激活、命令、渲染输出、按键/输入、文件读取、卸载清理；其中至少一个用例经编辑器真实输入路径（pump 按键）交互。
- 行 5 测试名：
  - `helix-protocol`：`protocol_v2_rejects_v1_frames`、`manifest_schema_v1_rejected`、`stale_revision_edit_rejected`、`roundtrip_all_v2_messages`。
  - `helix-plugin-host`：`capability_denied_on_unified_path`（未授权 `fs.read`/`process.run` 在宿主侧拒绝且不执行）、`unified_timeout_marks_instance_dead`（复用 250 ms 睡桩，超时上界 2000 ms + 500 ms 余量；之后请求返回 `NotRunning`）。
  - `helix-term`：`plugin_contract_unload_clears_owned_registrations`（卸载后注册/回调计数为 0）。

## 5. 风险与停止条件

- 契约缺消息类型或切片超预算 ⇒ 停在当前行，写回本规格并等用户确认。
- 任一插件迁移需要核心新能力 ⇒ 移出该批记入待办，不临时扩协议。
- 旧路径删除引起现有集成测试红且无法在不删弱断言的前提下修复 ⇒ 停下报告。
- 清理回执：每行记录临时文件（`/tmp/opencode` 下删除）、生成物路径、无 commit/tag/push/publish/version bump。

## 6. 完成判据（对照计划 Final verification）

1. `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --lib`、`cargo integration-test`、`cargo xtask api-check`、`cargo xtask protocol-schema --check`、`cargo xtask api-idl --check`、`tsc --noEmit -p plugins/jsconfig.json`、`contrib/ci/check_global_state.sh` 全部退出 0。
2. 除 `dapui` 外的 11 个内置插件全部经契约 v2 加载（`dapui` 不参与、待用户删除）；插件 realm 不暴露旧直接 API；`helix-js`/`helix-term` 无第二套插件消息/注册类型。
3. 权限、卸载、process 容错测试通过；性能阈值不回退。
4. `docs/plugin-redesign-inventory.md` 全部条目标记完成/删除/豁免；旧符号扫描清零。
