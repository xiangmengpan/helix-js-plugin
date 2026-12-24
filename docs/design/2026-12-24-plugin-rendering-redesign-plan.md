# 插件渲染重设计计划

> **状态：** 计划待批准（2026-12-24）。方向性决策已收口在 §2；允许破坏性更新与不兼容变更。
> **范围：** `helix-protocol`（UI IR、协议消息、schema、版本常量）、`helix-js`（SDK、渲染器、旧 UI API）、`helix-plugin-host`（双传输表面处理）、`helix-term`（布局/渲染/输入/命中、`ui_proxy`、`js_surface`、`plugin_popup`、`plugin_panel`、`picker`/`prompt`/`statusline`/`keymap` 钩子、`plugin_protocol`）、`plugins/` 全部内置插件、`xtask` 生成物与 `docs/`。
> **依据：** `docs/plugin-vs-core.md`、`docs/plugin-isolation.md`、`docs/plugin-api.md`、`docs/plugin-migration-v2.md`、`docs/design/2026-12-19-plugin-system-redesign-design.md`、`docs/design/2026-12-19-builtin-js-plugins-optimization-design.md`。
> **一句话：** 插件只拥有状态与决策，用一份带修订号的 keyed 声明式树表达“想显示什么”；核心独占布局、焦点、输入、命中与绘制，paint 路径不执行 JS，内置与第三方共用同一渲染契约。
> **Orchestration: single lane** — 所有阶段在主会话串行执行，不使用 task subagent，也不交给用户 handoff。
> **不触碰：** 主工作区已有的未跟踪 `.handoff/`、`.litopencode/`、`docs/superpowers/`；不 push、tag、publish、bump version；不修改用户 home 下配置与插件。

---

## 1. 目标与非目标

### 目标

1. **唯一 UI IR。** 只保留一份 keyed 声明式节点树（`helix-protocol::ui::UiNode`）；行数组、`CompNode`、`DrawOp` 显示列表与它们的并行渲染入口全部删除。
2. **事件驱动表面，paint 路径零 JS。** 插件在自身状态变化时推送完整树或补丁；核心缓存最近一次被接受的树并按帧布局/绘制。删除每帧 `render` 回调、宿主主动 `RenderSurface` 求值与输入后强制刷新。
3. **核心独占不变量。** 布局、几何、裁剪、滚动、主题解析、焦点环、Tab 顺序、鼠标命中、文本编辑（光标/选区/粘贴/多行）与按键路由归核心；插件只声明节点与处理语义事件。
4. **单一实现、双传输。** 内置 `inprocess` 与第三方 `process` 只在传输和隔离上不同；两者走同一套 `surface.declare` / `surface.update`、同一布局器、同一命中表与同一输入路由。删除内置专用的每帧 JS 渲染路径。
5. **核心标准界面回归核心。** `picker`/`prompt`/`statusline`/`keymap hint` 不再通过整块渲染回调替换核心绘制；插件改为提供数据/声明/样式策略，核心原生渲染。
6. **性能与失效可证明。** paint 线程只做纯 Rust 布局与脏格 diff；表面更新合并、限流、有节点数/深度/载荷上限；旧 revision、畸形 patch 与慢/崩溃 worker 不影响编辑器响应。
7. **一次破坏性契约 v3。** 删除旧 UI API、旧协议变体与旧测试，不保留兼容 shim；同步迁移文档、schema、IDL 与内置插件。

### 非目标

- 不提供 DOM/CSS、任意绝对坐标覆盖、braille/画布式立即模式绘制；`helix.draw` 直接删除，不为未用能力保留兼容层。
- 不保留 v2/v1 兼容适配层；旧 `plugin.json` 与旧插件源码按契约 v3 拒绝并提示迁移。
- 不改 JS 引擎（仍 Boa）、不换传输协议底层、不做插件市场/签名/依赖求解。
- 不把 `filetree`/`arsenal`/`dashboard` 的业务状态机搬进 Rust；只统一表面契约与核心渲染。
- 不改变核心默认 Normal/Insert/Select 键位与主题 scope 语义；不改 DAP/LSP/终端协议。
- 不在本计划内引入可视化图表/波形新节点；若未来需要，另立计划定义受控、可命中的叶子节点。

---

## 2. 已定决策

| # | 决策 | 理由 |
|---|---|---|
| **D1** | **唯一 UI IR 为 `helix-protocol::ui::UiNode` + `UiPatchBatch`**，扩展节点属性以覆盖现有布局能力（`width`/`flex`/`wrap`/`gap`/`height`/`offset`/`multiline`/`cursor`/`disabled` 等）；`CompNode`、`Content::{Lines,Tree,Ops}`、`DrawOp` 全部删除。 | `docs/plugin-vs-core.md` G2：布局/几何/焦点/命中是不变量，必须只有一份实现；现状四种表达必然漂移。 |
| **D2** | **表面更新由插件推送，不由宿主按帧拉取。** 协议只保留 `surface.declare`（形状/尺寸/位置/焦点策略/键位 scope）与 `surface.update`（带单调 revision 的完整 keyed 树；宿主负责 diff 成 patch 并原子应用）。删除 `render_surface`/`RenderSurface` 与每帧 `render` 回调。 | 主机 0.125 ms/帧的 JS 渲染只是简单场景；渲染回调与布局期求值仍把 UI 线程耦合到 JS，重回调/GC 直接阻塞帧与按键。 |
| **D3** | **输入走声明式作用域与语义事件。** 表面使用现有 `keymapScopes` 声明键位→动作映射；宿主解析按键并只向插件发送动作/节点事件（`activate`/`change`/`key` 目标节点），未绑定键按 scope 透传规则处理；删除 `UiKeyOutcome` 与同步 `onKey` 返回值。焦点环、Tab、文本编辑与粘贴由核心权威维护。 | Helix 是模式化编辑器；键位应由声明表驱动、`?`/which-key 同源。同步 `onKey` 往返既决定穿透又阻塞 UI，且与插件键位作用域形成两套路由。 |
| **D4** | **核心标准界面提供默认渲染 + 插件声明式模板覆盖（2026-12-25 按用户要求修正）。** 内置 `picker` / `commandline` / `statusline` / `which-key` 通过 `definePlugin` 的 `templates` / `plugin.setTemplate(...)` 提供完整外观模板（返回 keyed `UiNode` 树或状态栏分段数据；含自定义 box 边框/标题/选中行/底栏与主题 scope），核心保留默认渲染作为未加载/失败/`renderer="core"` 的回退；模板在上下文修订变化时求值并缓存，paint 阶段只读缓存树，不再每帧进 JS。 | 插件 UI 的意义就是提供可定制外观；不能把“paint 不执行 JS”变成“核心默认外观唯一”。保留模板返回完整组件树的能力，同时去掉每帧 render 回调。 |
| **D5** | **插件作者经 `definePlugin(spec)` 声明表面与核心界面模板。** 表面用 `surfaces.<key>.render(state) -> el(...)`，标准界面用 `templates.{prompt,picker,statusline,keymapHint}(ctx, plugin) -> UiNode/状态栏数据`（或 `plugin.setTemplate(kind, fn)`）；SDK 把它们注册为宿主缓存的声明式视图，`helix.draw` 立即模式绘制已移除，旧直接 `set_*_render` 保留为模板 API 的内部适配并逐步不再对外推荐。 | 旧直接 API 是第二套事实来源，且只能靠每帧回调工作；声明式 SDK 已有 `definePlugin`、effects 与双传输测试基础。 |
| **D6** | **契约版本升到 v3：** `PROTOCOL_VERSION = 3`、`MANIFEST_SCHEMA_VERSION = 3`；所有内置 `plugin.json` 同步；v2 及更早 manifest/帧按既有 fail-closed 语义拒绝并指向 v3 迁移文档。删除协议内已标注“v1 迁移诊断”的变体（`UiInput`、`UiPaste`、`RenderSurface`、`UiPopup`、`UiPanel`、`UiStatusline`、`StateSnapshot`）以及 `PromptRender`/`PickerRender`/`Statusline`/`KeymapHint` 请求。 | 仓库已有 v2 破坏性迁移先例；旧 manifest 必须在不执行旧 JS（会调用已删除 API）前被清晰拒绝，而不是运行期报错。 |
| **D7** | **更新有界且失败可回退。** 每个表面只接受最新 revision 的更新；节点数、深度、单帧字节与更新频率设上限；patch 应用失败原子回滚到上一棵树；慢/崩溃/超时 worker 保留最后好树并由宿主状态提示，不阻塞编辑与绘制；输入分发不等待 worker 往返。 | 隔离进程可能崩溃/卡死；插件状态与宿主缓存必须可判定失效，paint 路径不能有阻塞调用。 |
| **D8** | **一次删除，不保留双轨。** 新路径被测试覆盖后删除 `JsSurface` 非 proxy 渲染、`comp_layout` 旧三入口、`helix-js` 旧弹窗/绘制/钩子实现、插件端旧调用；旧测试改写为同一契约的新断言。 | 留双轨会让每帧 JS 路径与旧 API 以“兼容”名义复活，重演 R3/R4。 |

---

## 3. 现状证据

| 事实 | 位置 |
|---|---|
| 同一表面存在行数组、`CompNode` 树、`DrawOp` 显示列表三种返回形态 | `helix-js/src/types.rs:892-954`、`helix-js/src/popup.rs:1700-1756` |
| 每次渲染调用 JS `render` 回调（另有 `null` 脏协议缓存） | `helix-js/src/popup.rs:1842-1903` |
| 显示列表有绝对坐标、clip/scroll、braille，且不参与交互 | `helix-js/src/draw.rs:1-17,66-135`、`docs/plugin-api.md:1727-1823` |
| `JsSurface::refresh` 在渲染时调用 `cx.js_render_popup`，布局期 `refresh_global` 也调 JS | `helix-term/src/ui/js_surface.rs:325-365` |
| 渲染过程顺带改 `focusables`/`focus`，渲染与交互状态耦合 | `helix-term/src/ui/js_surface.rs:367-424` |
| 三入口布局器（Lines/Tree/Ops），`Box` 仍经光栅化粘贴 | `helix-term/src/ui/comp_layout.rs:7-17,56-118` |
| 内置 `picker`/`commandline`/`statusline`/`which-key` 通过每帧钩子替换核心渲染 | `helix-js/src/picker_render.rs:1-8`、`helix-term/src/ui/picker.rs:1164-1182`、`ui/prompt.rs:628-642`、`helix-js/src/popup.rs:2784-2798`、`ui/keymap.rs:144` |
| 协议路径已有 keyed `UiNode` + `UiPatchBatch`，proxy 表面绘制不调 JS | `helix-protocol/src/ui.rs:11-157`、`helix-term/src/ui/ui_proxy.rs:1-15,90-117,199-268` |
| proxy 布局仍把 `UiNode` 转成 `CompNode`，形成第二份布局树 | `helix-term/src/ui/ui_proxy.rs:199-220` |
| 打开表面与每次输入仍同步 `RenderSurface` 求值并强制刷新 | `helix-term/src/plugin_protocol.rs:1287-1364,1696-1732` |
| 输入仍走旧 `HostCall::UiInput`；旧 UI 请求/变体仍在协议中 | `helix-protocol/src/lib.rs:296-365,408-440` |
| SDK `openSurface` 仍包装旧 `helix.open_popup` 与 `render` 闭包 | `helix-js/src/sdk_prelude.js:456-499`、`helix-js/src/sdk_prelude.js:302-310,373-375` |
| 文档声称“插件代码不参与每帧渲染”，与内置钩子现状不一致 | `docs/plugin-vs-core.md:3-5`、`docs/plugin-isolation.md:7` |

---

## 4. 目标结构

```text
Plugin Runtime (Boa / worker)
  state + actions + effects
  view: state -> keyed UiNode（仅在状态变化时求值）
        │  surface.declare / surface.update{revision, tree} + effects
        ▼
Protocol v3 (同一消息面；inprocess 直调 / process IPC)
        │  宿主 → 插件：surface.input{action|node|paste|close|resize}
        ▼
Core Host
  SurfaceRegistry  每表面：decl + revision + last-good UiNode + pending queue
  UiLayout         直接布局 UiNode（文本/富文本/Row/Col/Box/Scroll/Button/Input）
  InputRouter      焦点环/Tab/键位 scope 解析/文本编辑/粘贴/IME
  HitMap           从同一布局树派生；节点 key → 矩形
  Paint            纯 Rust 布局 + DiffRenderer；无 JS、无 IPC、无阻塞锁
  Statusline/Picker/Prompt  核心原生组件；插件提供数据/样式策略/模型
```

- 表面类型：`popup`（锚点/center/bottom/layer/尺寸/不可穿透策略）、`panel`（side/size/focusable/rail/scope）。声明字段进入 `SurfaceDecl`，不再用 `Value` 隐式对象。
- 节点 key 是稳定身份；焦点、命中、patch 都以 key 寻址。焦点节点集合由核心从树中派生，插件不能写入焦点状态。
- `Input` 节点的 `value`/`cursor`/`focused` 由宿主权威维护；插件在 `change` 事件里收到新值并决定是否回推新树。其他节点事件为 `activate`/`change` 等语义动作。
- 插件状态变化后 SDK 重新求值 `view(state)` 得到完整树；协议层可发完整树（实现内先 diff 或宿主 diff 均可，但线上契约是带 revision 的完整树，宿主负责增量 patch 与原子回滚）。

---

## 5. 依赖与顺序

- 顺序：1 → 2 → 3 → 4 → 5 → 6。
- Row 1（IR 与 v3 消息）是其余所有行的基础。
- Row 2（宿主渲染管线单一化）依赖 Row 1，先让核心只认 `UiNode`，再切插件端。
- Row 3（事件驱动协议与 SDK）依赖 Row 1–2；此步删除宿主拉取式渲染与旧 JS API，内置插件在 Row 4 前可暂时由 SDK 适配层把旧 `render` 闭包转为状态变化时推送（仅作为 Row 3 到 Row 4 的过渡实现，Row 4 结束前必须删除）。
- Row 4（声明式模板 API 与内置插件迁移）依赖 Row 3，并逐一改写现有 node/集成测试。
- Row 5（模板推送化与删除直接 render 钩子适配）依赖 Row 4 的模板接口。
- Row 6（有界更新、隔离与性能验收）依赖 Row 3 的 pusher 模型；可在 Row 4 并行改代码但按单 lane 串行提交。
- Row 7（文档、生成物与残留清理）最后执行，必须在 Row 4/5/6 测试通过后。

---

## TODOs

- [x] 1. 建立契约 v3 的唯一 UI IR 与消息面 — Action: 在 `helix-protocol/src/lib.rs` 把 `PROTOCOL_VERSION` 与 `MANIFEST_SCHEMA_VERSION` 升到 3 并更新拒绝错误提示；在 `helix-protocol/src/ui.rs` 通过节点级 `UiNodeLayout` 覆盖通用布局语义（`width`/`flex`/`wrap`/`multiline`）并保留 `Box`/`Scroll`/`Input` 既有字段，扩展 `SurfaceDecl` 为强类型（popup/panel 几何、layer、底/居中、focusable、rail、scope），给 `PluginCall::SurfaceUpdate` 增加 monotonic `revision` 与形状校验；删除旧协议变体 `UiInput`/`UiPaste`/`RenderSurface`/`UiPopup`/`UiPanel`/`UiStatusline`/`StateSnapshot` 并移除 `UiKeyOutcome`（`Statusline`/`KeymapHint`/`PromptRender`/`PickerRender` 暂作为声明式模板的宿主适配保留，待模板推送通道落地后替换）；为节点数、深度、体积设常量上限并在反序列化/校验函数中拒绝；同步 `helix-protocol/src/schema.rs` 与 schema 测试; Output: v3 IR、强类型表面声明、补丁批次校验与生成 schema; Verification: `cargo test -p helix-protocol`、`cargo xtask protocol-schema --check`、`cargo xtask protocol-schema` 后无未提交生成物差异、新增 Round-trip/节点上限/畸形节点/stale revision/旧版本拒绝测试通过。
- [x] 2. 统一宿主布局、聚焦、命中与绘制管线到 UiNode — Action: 在 `helix-term/src/ui/comp_layout.rs` 直接把 `UiNode` 布局为 `StyledLine` 并派生命中表，删除 `CompNode`/`Content` 三入口与 `comp_layout::render(Content)` 分支；把 `Box` 边框、标题、宽字符、裁剪/滚动统一走这一个布局器；在 `helix-term/src/ui/ui_proxy.rs` 让 `PatchSurface` 直接持有并布局 `UiNode`，删除 `to_comp_node` 转换；在 `helix-term/src/ui/js_surface.rs` 删除非 proxy 的 `refresh`/`refresh_global`/`refresh_native` JS 渲染分支（`JsSurface` 仅保留表面缓存、焦点、命中、输入编辑与 proxy 渲染）；焦点集合、Tab 顺序、`Input` 编辑/粘贴/多行与 `Input` 状态全部由 `JsSurface`/`PatchSurface` 核心维护，渲染不再修改焦点；删除 `helix-js/src/draw.rs`、`CompNode`、`Content::{Lines,Tree,Ops}` 及 `content_from_value`/`parse_node` 旧解析; Output: 单一 UiNode 布局/命中/绘制实现与核心权威的输入/焦点状态; Verification: `cargo test -p helix-term --lib`、`cargo test -p helix-js --lib`、新增布局黄金测试（宽字符/Box/Scroll/flex/wrap/命中矩形）与焦点/输入编辑测试通过，`rg -n "CompNode|DrawOp|Content::(Lines|Tree|Ops)" helix-term/src helix-js/src` 零命中。
- [x] 3. 把表面改为事件驱动推送并删除旧 JS 渲染 API — Action: 在 `helix-term/src/plugin_protocol.rs` 用 `surface.declare`/`surface.update` 取代宿主 `render_surface` 拉取与 `take_pending_surface_opens` 同步求值，入站更新校验表面 id/revision/节点上限后入队给 `PatchSurface`；输入改为按表面键位 scope 解析后发送语义动作/节点事件，删除 `UiInput`/`UiPaste` 旧请求与同步 `UiKeyOutcome` 返回，未绑定键按透传策略直接交给编辑器，不等待 worker 往返；在 `helix-plugin-host/src/lib.rs` 让 inprocess/process 共享同一处理（插件在状态变化时经 `surface.update` 推送，或由 `open_surface` effect 触发首次 `surface.declare`）；在 `helix-js/src/sdk_prelude.js` 把 `definePlugin` 表面改为 `render(state)` 纯函数、由状态变化/动作处理后求值一次并推送，删除 `openSurface` 对 `helix.open_popup` 的包装；删除 `helix-js/src/popup.rs` 中 `open_popup`/`open_panel` 的 render 回调注册与 `render_popup`/`render_component`/`render_component_cached`/`popup_key`/`statusline_parts`/`keymap_hint_*` 旧实现，删除 `picker_render.rs`、`prompt_render.rs` 与 `sdk_prelude.js` 的 `setStatusline`/`setPromptRender`/`setPickerRender`/`setKeymapHint`/`draw` 包装；删除 `helix-js` 中旧 `UiRequest::OpenPopup`/`OpenPanel` 渲染路径（保留 effects 到表面 registry 的打开/关闭/焦点请求）；删除 `helix-term/src/commands/typed.rs` 中旧 UI 请求的 render 回调交付与 `application.rs` 相关分支; Output: v3 表面协议、双传输一致实现、精简后的 SDK 与删除旧 render 路径后的宿主; Verification: `cargo test -p helix-js --lib`、`cargo test -p helix-plugin-host`、`cargo test -p helix-term --lib`、`cargo xtask api-idl --check`、新增双传输测试（同一 `definePlugin` 表面在 inprocess/process 下产生相同 UiNode 与输入结果）、慢/挂起 worker 下宿主仍能继续绘制与处理按键的集成测试通过。
- [x] 4. 实现声明式模板 API 并迁移内置外观插件 — Action: 在 `definePlugin` 中实现 `templates` / `plugin.setTemplate(kind, fn)`（`prompt`/`picker`/`statusline`/`keymapHint`），把模板函数包装为宿主缓存的声明式视图（上下文修订变化时才求值，结果为 keyed 组件树 / 状态栏数据），核心默认外观保留为未加载、抛错、返回空或 `renderer = "core"` 的回退；把 `plugins/commandline`、`plugins/picker`、`plugins/statusline`、`plugins/which-key` 改为使用模板 API 并保留其完整自定义外观（圆角框/标题/选中行/底栏/自定义主题 scope），恢复 commandline 插件并保留 `renderer` 设置；补齐 `button`/`input` 节点的 `style` 主题 scope 属性并贯通 `CompNode`/`UiNodeKind`/布局渲染；同步更新插件 node 测试与 `commandline_plugin_render`、`picker_plugin_render`、`plugin_statusline`、`which_key_*`、`plugin_entry` 集成测试，断言模板仍能渲染自定义外观且无插件/`renderer="core"` 回退核心默认; Output: 声明式模板 API、迁移后的四个内置外观插件、按钮/输入容器样式与可回归的样式测试; Verification: `cargo xtask api-check`、`cargo xtask api-idl --check`、`tsc --noEmit -p plugins/jsconfig.json`、`node --test plugins/*/tests/*.test.js`、`cargo test -p helix-js --lib`、`cargo test -p helix-term --lib`、`cargo test -p helix-term --features integration --test integration commandline_plugin_render`、`picker_plugin_render`、`plugin_statusline`、`which_key_popup`、`which_key_auto`、`plugin_entry` 通过。
- [x] 5. 把模板求值移出 render 调用栈并删掉直接 render 钩子适配 — Action: 把 `prompt`/`picker`/`statusline` 模板的求值从渲染期查询改为事件驱动推送（`keymapHint` 本就在按键事件边界求值并写入 `editor.autoinfo`，paint 只读缓存）（宿主在状态修订变化时入队到 worker，模板结果经 `surface.update` / 等价模板更新消息推送并缓存，paint 阶段只读缓存树）；模板结果带 revision 校验并合并最新值；协议内 `Statusline`/`KeymapHint`/`PromptRender`/`PickerRender` 4 个拉取变体已收敛为单一 `TemplateRender { kind, state }` 内部通道（已提交）；删除公开的 `helix.set_picker_render`/`set_prompt_render`/`set_statusline`/`set_keymap_hint` 直接注册；同步 `sdk_prelude.js`、`helix-js` 钩子实现、`plugin_protocol.rs`、`helix-plugin-host` 与全部内置插件/测试; Output: 纯推送式模板求值与精简后的协议消息面; Verification: `cargo test -p helix-js --lib`、`cargo test -p helix-plugin-host`、`cargo test -p helix-term --lib`、`cargo test -p helix-term --features integration --test integration plugin_rendering`（新增挂起/模板不阻塞绘制用例）、`commandline_plugin_render`、`picker_plugin_render`、`plugin_statusline`、`which_key_popup` 通过，且协议/IDL/TS 生成物一致。
- [x] 6. 落实有界更新、隔离与真实性能验收 — Action: 在 `helix-term` 的表面 registry 与 `plugin_protocol` 增加每表面单飞更新/合并队列（只保留最新 revision）、节点数/深度/字节上限、过期 revision 丢弃、patch 原子回滚与错误状态机；输入事件入队不阻塞 UI 线程，worker 超时/崩溃/非法 JSON 时保留最后好树并记录诊断，inprocess 求值也在命令边界之外执行且有 panic 防护；在 `helix-term/src/application.rs` 的 pump 阶段只消费已到达的更新，paint 阶段只读缓存树；新增 `helix-term/tests/test/plugin_rendering.rs` 真实表面集成测试：打开表面后冻结/挂起 JS worker 仍持续出帧、键入不被阻塞、旧 revision 与畸形 patch 被拒绝并保留旧树、恢复后接受新树，断言 paint 路径无 JS 调用；在 `tools/engine-bench` 或现有基准记录插件表面渲染从“每帧 JS”改为纯 Rust 缓存的对比数字; Output: 有界异步表面更新机制与真实表面/基准证据; Verification: `cargo test -p helix-term --features integration --test integration plugin_rendering`、`cargo test -p helix-term --lib`、`cargo test -p helix-plugin-host`、挂起/崩溃/畸形输入负路径测试全部通过，基准记录可复现。
- [x] 7. 更新文档、生成物与残留清理 — Action: 更新 `docs/plugin-vs-core.md`（删除与实现矛盾的“内置插件每帧 override”条目，写入单一 IR/事件驱动/核心渲染边界）、`docs/plugin-api.md`（表面、节点属性、动作、状态栏模型、兼容删除说明、旧 API 移除表）、`docs/plugin-isolation.md`（协议 v3 消息与 paint 路径零 JS）、`docs/plugin-layout.md`、`plugins/README.md`；新建 `docs/plugin-migration-v3.md` 记录 v2→v3 的破坏性迁移（manifest `schema_version`、`definePlugin` 表面写法、删除的 `helix.*` UI API、picker/prompt/statusline 迁移方式），并更新 `docs/plugin-migration-v2.md` 指向 v3；重新生成并检查 `plugins/helix.d.ts`、API IDL、protocol schema；用 `rg` 清理所有旧符号与旧测试数据；保留 `.handoff/`、`.litopencode/`、`docs/superpowers/` 不动; Output: 与实现一致的文档、迁移指南、生成物与无残留代码; Verification: `cargo xtask api-check`、`cargo xtask api-idl --check`、`cargo xtask protocol-schema --check`、`rg -n "setPickerRender|set_prompt_render|set_statusline|set_keymap_hint|helix\\.draw|open_popup|RenderSurface|PromptRender|PickerRender|UiStatusline|CompNode|DrawOp|Content::(Lines|Tree|Ops)" helix-js/src helix-term/src helix-protocol/src plugins/` 仅剩迁移文档或新的 v3 名称且人工确认无旧路径，`git status --short` 只含本计划预期改动与原有未跟踪目录。

---

## Final verification

- [x] F1. 单一 IR 与版本闭环 — Verification: `UiNode`/`UiPatchBatch` 是唯一表面表示，`CompNode`/`Content`/`DrawOp`/`render_popup` 旧路径全部删除；`PROTOCOL_VERSION=3`、`MANIFEST_SCHEMA_VERSION=3`，v2 manifest/帧被明确拒绝并有测试；`cargo xtask protocol-schema --check`、`cargo xtask api-idl --check`、`cargo test -p helix-protocol`、`cargo test -p helix-js --lib` 通过。
- [x] F2. 宿主渲染与输入核心权威 — Verification: 布局/命中/焦点/文本编辑只基于 `UiNode` 一处实现；渲染不再修改焦点；鼠标命中与键盘路由测试覆盖按钮、输入、多行、粘贴、Tab、宽字符与滚动；`cargo test -p helix-term --lib` 通过。
- [x] F3. 内置插件与标准界面迁移 — Verification: 全部内置插件走 `definePlugin` 表面推送或核心原生组件策略，无 `setPickerRender`/`setPromptRender`/`setStatusline`/`setKeymapHint` 每帧回调；核心 picker/prompt/statusline/keymap hint 为唯一默认外观；各插件 node 测试与 `picker_plugin_render`、`commandline_plugin_render`、`plugin_statusline`、`which_key_popup`、`which_key_auto`、`filetree`、`server_manager`、`plugin_palette`、`plugin_entry` 集成测试通过。
- [x] F4. 有界、隔离与真实表面 — Verification: 挂起/崩溃/超时 worker 下编辑器持续响应并保留最后好树，stale/malformed/超限更新被拒并回滚，按键不等待往返；paint 路径无 JS/IPC；`cargo test -p helix-term --features integration --test integration plugin_rendering`、`cargo test -p helix-plugin-host` 与基准记录通过。
- [ ] F5. 全量门禁与清理 — Verification: `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --lib`、`cargo test -p helix-term --features integration --test integration plugin_rendering`、`cargo xtask api-check`、`cargo xtask api-idl --check`、`cargo xtask protocol-schema --check`、`tsc --noEmit -p plugins/jsconfig.json`、全部内置插件 node 测试与 `bash contrib/ci/check_global_state.sh` 全部退出 0；`git status --short` 仅含预期改动与原有 `.handoff/`、`.litopencode/`、`docs/superpowers/`。

---

## 6. 文件清单

| 操作 | 路径 |
|---|---|
| 修改 | `helix-protocol/src/lib.rs`、`helix-protocol/src/ui.rs`、`helix-protocol/src/schema.rs` |
| 修改 | `helix-js/src/popup.rs`、`helix-js/src/sdk_prelude.js`、`helix-js/src/types.rs`、`helix-js/src/input.rs`、`helix-js/src/state.rs`、`helix-js/src/host.rs`、其他引用旧 UI API 的模块与测试 |
| 删除 | `helix-js/src/draw.rs`、`helix-js/src/picker_render.rs`、`helix-js/src/prompt_render.rs`（或保留仅内部新模型文件并改名） |
| 修改 | `helix-plugin-host/src/lib.rs` 及其测试 |
| 修改 | `helix-term/src/ui/comp_layout.rs`、`ui_proxy.rs`、`js_surface.rs`、`plugin_popup.rs`、`plugin_panel.rs`、`picker.rs`、`prompt.rs`、`statusline.rs`、`keymap.rs`、`helix-term/src/plugin_protocol.rs`、`helix-term/src/application.rs`、`helix-term/src/commands/typed.rs` |
| 新建 | `helix-term/tests/test/plugin_rendering.rs` |
| 修改 | `plugins/{picker,commandline,statusline,which-key,filetree,arsenal,dashboard,plugin-manager,tutor,widgets}/` 与 `plugins/init.js`、各自 `plugin.json`/测试 |
| 修改 | 相关集成测试 `helix-term/tests/test/{plugin_draw,plugin_components,plugin_popup_edit,plugin_popup,plugin_panel,plugin_statusline,picker_plugin_render,commandline_plugin_render,plugin_palette,plugin.rs,...}` |
| 文档 | `docs/plugin-vs-core.md`、`docs/plugin-api.md`、`docs/plugin-isolation.md`、`docs/plugin-layout.md`、`docs/plugin-migration-v3.md`（新）、`docs/plugin-migration-v2.md`、`plugins/README.md`、`plugins/helix.d.ts` |

---

## 7. 风险与停止规则

- **一次性迁移面大：** Row 2–4 会删除大量既有渲染与测试代码。每完成一个 Row 先跑对应 crate 测试与受影响集成测试；旧路径测试必须按新契约改写，不允许通过保留旧入口让测试继续通过。
- **布局能力回退：** 迁移到 `UiNode` 时若发现当前 `CompNode` 的 `flex`/`wrap`/宽度补全/多行输入行为无法在 IR 中表达，回到 Row 1 补字段与黄金测试，再继续 Row 2–4；不允许在插件里另写排版。
- **状态栏/which-key 数据新鲜度：** 改为推送模型后，光标/模式/诊断等变化必须由宿主事件触发模型更新或受控 tick；若出现显示陈旧，先补事件源与修订号测试，不退回每帧 JS。
- **协议 v3 拒绝旧插件：** 若第三方测试夹具仍使用 `schema_version: 2` 或旧 `helix.*` UI API，按 v3 迁移指南改写；不增加兼容层。
- **输入不等待 worker 的语义：** 若某内置表面依赖同步 `onKey` 返回值决定穿透，必须在 Row 4 改为作用域键位声明或宿主侧语义路由；阻塞点无法解决时停止并报告，不在 UI 线程保留同步等待。
- **worker 隔离与超时：** 进程 worker 的慢/崩溃不得影响主循环；`plugin_rendering` 负路径测试必须真实覆盖挂起/异常退出，不以 sleep 假断言代替。
- **清理回执：** 删除临时证据与生成草稿，不触碰既有未跟踪目录；不 push/tag/publish/version bump；除非用户另行批准，否则不创建 commit。

**DoneClaim：** 插件渲染收敛为唯一 keyed `UiNode` 声明式树与事件驱动更新契约（协议 v3），paint 路径不执行 JS；核心统一拥有布局、焦点、命中、输入编辑与绘制，内置 picker/prompt/statusline/keymap hint 回归核心原生渲染，内置与第三方在 inprocess/process 上共用同一表面管线；旧 `CompNode`/`Content`/`DrawOp`/每帧 render 钩子/旧 UI API 全部删除；有界更新、stale/畸形拒绝、worker 挂起/崩溃隔离与真实表面性能测试通过；文档、迁移指南、schema、IDL、内置插件与全量门禁（F1–F5）通过，且未修改既有本地未跟踪目录。

## Done when

- check: `cargo test -p helix-term --features integration --test integration plugin_rendering`
