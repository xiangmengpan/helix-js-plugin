# 第三方插件迁移指南：破坏性升级到契约 v3

> 适用版本：插件 manifest `schema_version: 3`、协议 `PROTOCOL_VERSION = 3`。
> 旧的 v1/v2 manifest 与旧协议帧会直接报错；v2 历史说明见 [`plugin-migration-v2.md`](plugin-migration-v2.md)。

## 1. 变更摘要

- **契约 v3**：`helix-protocol` 的 `PROTOCOL_VERSION` 与 `MANIFEST_SCHEMA_VERSION` 升到 `3`，所有内置 `plugin.json` 同步升到 `schema_version: 3`。
- **统一 UI IR 布局属性**：`UiNode` 新增通用 `UiNodeLayout`（`width` / `flex` / `wrap` / `multiline`），补丁 `UiPatch::Update` 同时携带节点属性与布局。
- **表面声明强类型化**：`SurfaceDecl` 补齐 popup/panel 的几何、锚点、层级、焦点与作用域字段；`surface.declare` 现在承载完整表面元数据。
- **表面更新带修订号**：`surface.update` 必须携带每表面单调递增的 `revision`；过期更新、畸形节点树与超限树（节点数/深度/key 长度/文本字节）会被拒绝。
- **推送式表面更新**：worker 在命令/事件/输入/视口变化后主动推送 `surface.update` 树；宿主不再发送 `render_surface` 拉取帧，也不再在每次输入后强制刷新表面。
- **输入统一走 `surface_input`**：宿主侧旧的 `ui_input` / `ui_paste` 协议调用已删除，统一走 `surface_input` 的 `key` / `paste` / `node` 事件；宿主解释 worker 返回的 `outcome` 字符串（`handled` / `ignored` / `close`）。
- **删除 `helix.draw.*` 绘制原语**：立即模式显示列表（`helix.draw.rect/fill/text/braille/push_clip/push_scroll/pop/done`）与 `Content::Ops` 已移除；界面/图表统一用声明式 `helix.el` 组件树（`text`/`rich text`/`row`/`col`/`box`/`scroll`/`button`/`input`）。
- **删除旧 UI 帧协议调用**：`ui.popup`、`ui.panel`、`ui.statusline`、`state.snapshot` 这些 v1/v2 过渡变体已从协议移除；状态快照通过 `snapshot_delta` 推送，表面通过 `surface.declare` / `surface.update` 管理。
- **宿主结果缓存**：statusline / prompt / picker / keymap hint 的渲染钩子按输入指纹复用上次结果，空闲帧不再重复跨边界求值；命令/事件/输入会清空缓存。

## 2. manifest v2 → v3

```json
{ "schema_version": 3 }
```

- 缺少 `schema_version`、值为 `1`/`2` 或高于宿主支持版本均拒绝加载。
- `contributes` / `permissions` / `runtime` 形状保持不变；v3 的破坏点主要在 UI 协议与表面更新语义。

## 3. 表面协议变化

| v2 | v3 |
|---|---|
| 宿主发送 `render_surface`，插件返回单帧节点树 | 插件经 `surface.update { surface_id, revision, tree }` 主动推送；宿主只接受更新 revision 并 diff 为增量 patch |
| 表面树仅含旧字段 | `UiNode` 可带 `layout`（`width` / `flex` / `wrap` / `multiline`）；`SurfaceDecl` 带完整 popup/panel 几何与路由字段 |
| 输入用单独的 `ui_input` / `ui_paste` 调用 | 统一 `surface_input { kind: "key" | "paste" | "node" }` |
| `ui.popup` / `ui.panel` / `ui.statusline` / `state.snapshot` | 已移除；使用 `surface.declare` / `surface.update` / `snapshot_delta` |
| `statusline` / `keymap_hint` / `prompt_render` / `picker_render` 四个拉取调用 | 已收敛为单一内部 `template_render { kind, state }` 通道（插件侧通过声明式模板注册） |

## 4. 校验与上限

- 单棵树最多 4096 个节点、深度最多 64；节点 key 1..=256 字节且同级唯一；总文本不超过 512 KiB。
- 同一 surface 的 `revision` 必须递增；重复或回退的 revision 返回 `StaleRevision`。
- 顶层帧仍受 8 MiB 帧上限约束。

## 5. 声明式界面模板（推荐的外观定制方式）

内置与第三方插件都可以通过 `definePlugin({ templates })` 或 `plugin.setTemplate(kind, fn)` 定制核心标准界面的完整外观。模板是纯视图 `(ctx, plugin) -> UiNode / 状态栏分段数据`，只在上下文修订变化时求值并由宿主缓存；核心负责布局、主题 scope 解析、命中与输入，paint 路径不执行 JS：

```js
definePlugin({
  name: "my-commandline",
  templates: {
    prompt(ctx, plugin) {
      return plugin.ui.box([
        plugin.el("text", [
          { text: "> ", style: "ui.virtual" },
          { text: ctx.line, style: "ui.text" },
        ]),
        plugin.ui.text("Tab complete · Enter run · Esc cancel", "ui.text.inactive"),
      ], {
        border: "round",
        style: "ui.popup",
        width: ctx.width,
        height: 4,
        title: " : command ",
      });
    },
  },
});
```

`templates` 支持 `prompt` / `picker` / `statusline` / `keymapHint`；运行时可用 `plugin.setTemplate("picker", fn)` 替换或 `null` 清空。`renderer = "core"`、未加载、抛错或返回空都回退核心默认外观。内置 `commandline` / `picker` / `statusline` / `which-key` 继续通过模板提供各自的圆角框、标题、选中行、底栏与自定义主题 scope 外观；`helix.draw` 立即模式绘制已删除，样式统一使用主题 scope（`helix.set_theme` 注册自定义 scope）。

## 6. 旧 API 移除表（v2 → v3）

v3 一次性删除旧 UI 中间表示与直接注册 API，不保留兼容层：

| v2 写法 | v3 写法 |
|---|---|
| `helix.open_popup({ render, onKey, ... })` | `definePlugin({ surfaces })` 的 `kind: "popup"` + `plugin.openSurface(key, opts)`；内置与第三方也可继续用 SDK 的 `plugin.openPopup` 包装 |
| `helix.open_panel({ side, size, render, ... })` | `definePlugin({ surfaces })` 的 `kind: "panel"` + `plugin.openSurface(key, opts)` |
| `helix.set_statusline(fn, opts)` | `definePlugin({ templates: { statusline } })` 或 `plugin.setTemplate("statusline", ...)` |
| `helix.set_keymap_hint(fn)` | `definePlugin({ templates: { keymapHint } })` 或 `plugin.setTemplate("keymapHint", ...)` |
| `helix.set_prompt_render(fn)` | `definePlugin({ templates: { prompt } })` 或 `plugin.setTemplate("prompt", ...)` |
| `helix.set_picker_render(fn)` | `definePlugin({ templates: { picker } })` 或 `plugin.setTemplate("picker", ...)` |
| `helix.draw.*` | 删除；使用 `helix.el` / `UiNode`（`text`/`rich text`/`row`/`col`/`box`/`scroll`/`button`/`input`） |
| `helix.set_component_render(id, fn)` / `TABBAR_ID` | 删除；组件外观改用声明式表面或核心界面模板，`helix.get_component_state(id)` 仅保留只读状态读取 |
| 行数组 / `CompNode` / `Content::{Lines,Tree,Ops}` / `DrawOp` | 唯一 IR：keyed `UiNode` 树 + `UiPatchBatch` |
| 宿主每帧 `render` 回调 / `RenderSurface` 拉取 | 插件在状态/动作/视口变化时推送 `surface.update`；模板按修订缓存，paint 只读缓存 |

已完成项（对照 [`docs/design/2026-12-24-plugin-rendering-redesign-plan.md`](design/2026-12-24-plugin-rendering-redesign-plan.md)）：

- 契约 v3 的 `UiNode` / `UiPatchBatch` 成为唯一表面表示；`CompNode` / `Content` / `DrawOp` /
  `render_popup` 旧路径全部删除，`draw.rs` 已移除。
- 表面改为事件驱动推送：状态/动作/视口边界求值一次并缓存，paint 路径零 JS；慢/挂起 worker 不阻塞
  UI，输入以 15ms 短等待异步派发，在途输入队列有界（32）。
- 核心标准界面（`prompt` / `picker` / `statusline` / `keymapHint`）改为声明式模板并由宿主缓存结果，
  核心默认渲染保留为 `renderer = "core"` / 卸载 / 失败回退。
- 旧直接注册 API（`helix.open_popup` / `open_panel` / `set_statusline` / `set_keymap_hint` /
  `set_prompt_render` / `set_picker_render` / `helix.draw.*`）已从公开 API 表移除；
  IDL、`helix.d.ts`、协议 schema 与内置插件同步到 v3。
- 真实表面回归覆盖：挂起模板/输入/粘贴 worker 仍持续绘制、慢响应在后续 pump 应用、stale/malformed
  patch 原子拒绝并保留旧树、渲染错误保留最后好树并在恢复后接受新树、paint 不重新执行 JS render。
