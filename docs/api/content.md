# 内容协议与 ContentProvider（Phase C）

Phase A 建立了 `Displayable` / `ContentKind` 影子协议；Phase B 把它变成真正的
`pane -> ContentId -> ContentEntry` 内容表：

- `LayoutTree` 不再持有 `components: HashMap<u64, Box<dyn Component>>`，
  内容本体与元数据都在 `ContentRegistry`，pane 只保存 `ContentId`。
- 内容可以没有 pane 指向（隐藏），例如关闭 pane 后的持久终端/面板。
- buffer 仍是 `BufferLeaf` 显示的一个 `View`，不是 `Document`；`Document` 的生死由
  `:bc` / `:bc!` 管理。

## Pane 内容键

| 键 | 作用 |
|---|---|
| `C-p b` | 把当前 buffer 放进活动 pane（替换内容；旧 buffer 只关 View） |
| `C-p c` | 内容菜单：隐藏内容 + 当前可见非 buffer 内容 + 已注册 provider |
| `C-p x` | 关闭 pane；buffer 只关 View，持久终端/面板隐藏 |
| `C-p X` | 销毁非 buffer 内容；buffer 拒绝并提示 `:bc` |

`:pane-close` 等价于 `C-p x`，`:content-close` 等价于 `C-p X`。
`C-p x` 不会杀掉 buffer：Document 仍在 bufferline 和 buffer picker 里，可用
`C-p b` 放回新 pane。

## ContentProvider

核心**不硬编码** `C-p g` / `C-p t`。terminal、filetree 等插件自己注册 provider：

```js
helix.content.register_provider({
  id: "filetree",
  title: "文件树",
  kind: "panel",       // terminal | panel | custom
  default_key: "g",    // 可选，单字符；不能占用核心 Pane 键
  command: "filetree", // 已注册的 JS 命令
});
```

- 只有插件加载后才存在对应默认键和菜单项；未加载 => 键不绑定、菜单不出现。
- `id` 重复、`default_key` 与其它 provider 冲突、占用核心 Pane 键都会 throw。
- `helix.content.unregister_provider(id)` 注销自己的 provider。
- `helix.content.providers()` 返回当前 provider 列表。
- 插件卸载按 owner 自动回收 provider；已打开的内容按内容 owner 清理。

## JS 查询/切换（Phase C）

```js
const paneId = helix.pane.list().find((p) => p.focused)?.id;
const current = helix.pane.content(paneId);
// { content_id, content_kind, title, caps, provider, owner, hidden:false } | null

const all = helix.content.list();                    // 默认排除 buffer/editor
const withBuffers = helix.content.list({ includeBuffers: true });
const one = helix.content.get(current.content_id);    // 不存在 → null
const info = helix.content.describe(current.content_id); // 不存在 → throw

// 把隐藏内容挂回 pane（v1 一个 content 只能挂一个 pane）
helix.pane.set_content(paneId, { id: hiddenId });

// 销毁非 buffer 内容；buffer/editor 会 throw
helix.content.close({ id: hiddenId });
```

写操作只入队 `UiRequest::ContentOp`，由主线程应用；JS 不直接改 `LayoutTree`。

## 同一 buffer 显示在多个 pane（`pane.set_buffer`）

`helix.pane.set_buffer(paneId, bufferRef)` 把指定的 **Document** 放进目标 pane：
pane 里新建一个 `BufferLeaf` / `View`，而两个 pane 的 View 指向**同一个 Document**。
这等价于 Emacs 的“同一 buffer 出现在多个窗口”，编辑、undo、光标位置的文档内状态
天然互通；`Document` 的生死仍由 `:bc` / `:bc!` 管理。

```js
// 先把当前 buffer 的稳定引用存下来（gen 会随关闭/复用变化）
const refA = helix.buffer.current_ref();

// 假设第二个 pane 当前显示 B；把它换成 A 的第二个 View
const target = helix.pane.list().find((p) => p.focused && p.id !== 0)?.id;
helix.pane.set_buffer(target, refA);
// 现在 pane0 与 target 都显示 A，但仍是两个独立 View / ContentId
```

语义与限制：

- `paneId` 不能是 `0`（主编辑器）、`rail` 或 `fixed` pane；目标 pane 的
  `editor` 内容不能替换。
- 若该 buffer 已在目标 pane 显示，只聚焦该 pane 并返回 `true`（no-op，不重建 View）。
- 旧内容处理与 `C-p b` 一致：旧 buffer 只关闭它的 View（Document 留在 bufferline）；
  旧持久终端/面板隐藏（可用 `C-p c` 恢复）；其余非持久内容销毁。
- 目标 pane 不存在 / buffer 引用过期（`gen` 不匹配）或不是 `kind:"buffer"` 时：
  JS 参数层直接 throw；主线程应用阶段失败则写状态栏错误。
- **不共享 `ContentId`**：每个 pane 仍拥有自己的内容对象，只是多个 View 指向同一
  Document。内容协议仍禁止一个 `ContentId` 跨 pane 挂载。
- 写操作只入队 `UiRequest::SetPaneBuffer`，JS 不直接持有 `Document` / `View`。
  成功后发 `content-open` / `pane-content-change`，并同步布局与 buffer 快照。

## 内容事件

`content-open` / `content-close` / `content-focus` / `content-blur` /
`pane-content-change`。焦点事件由主循环在**活动内容 id 变化**时统一触发：
旧内容一次 `content-blur`，新内容一次 `content-focus`；同一内容不变时不重复。
最后一个参数是具名 payload：

```js
helix.on("content-open", (doc, ev) => {
  // ev.content_id / ev.kind / ev.pane_id / ev.title
});
```

## 焦点/pane 快照

`helix.pane.list()` 在原有 `kind`（Rust 组件类型名）之外增加稳定字段：

- `content_id` / `content_kind`：`editor` / `buffer` / `terminal` / `panel` / `picker` / `custom`
- `title`
- `caps`：能力位
- `provider`：内容 owner（插件名）

旧 `kind` 保留，避免破坏现有插件；新代码应使用 `content_kind`。

## 生命周期

| 操作 | 结果 |
|---|---|
| `:bc` / `:bc!` | 关闭 Document；所有显示它的 View/pane 内容清理；bufferline 移除 |
| `C-p x` | 关闭 View/pane；buffer Document 保留，持久非 buffer 内容隐藏 |
| `C-p X` | 销毁活动 pane 的非 buffer 内容；buffer 拒绝 |
| provider 插件卸载 | 回收 provider；对应内容按 owner 销毁 |

隐藏内容可通过 `C-p c` 重新挂回活动 pane；活动 pane 是主编辑器时会先切一个新 pane。

## 隐藏内容跨重启：只恢复“入口”，不恢复现场

隐藏的 **provider 内容**（如 filetree / terminal）会把一个**描述符**写到
`<data_dir>/hidden-content.json`（通常 `~/.local/share/helix/hidden-content.json`）：

```json
{
  "version": 2,
  "sessions": {
    "12345-1760000000000-0": [
      { "provider": "filetree", "kind": "panel", "title": "panel 3" },
      { "provider": "terminal", "kind": "terminal", "title": "zsh" }
    ]
  }
}
```

每个进程只写自己的 session 分组，启动时合并所有分组；旧 v1 平表会作为
`legacy` 分组合并读取。读改写带短文件锁，避免两个 app 同时隐藏/恢复时后写覆盖前写。

**恢复的是什么：**

- 重启并加载插件后，`C-p c` 菜单里会出现 `恢复 <kind> · <title>` 项；
  选中它等价于重新执行该 provider 的命令（`:filetree` / `:hterm` 等）。
- 菜单入口保留上次隐藏时的 kind/标题用于辨认；provider 仍注册且命令存在时才会出现。

**明确不恢复什么：**

- 不恢复 `ContentId`、pane 位置/尺寸、焦点或布局。
- 不恢复终端屏幕、scrollback、pty 进程、shell 历史或工作目录。
- 不恢复面板内部状态（filetree 展开目录、滚动位置、过滤条件等）。
- 不恢复 buffer/editor/picker 内容；buffer 的 canonical 状态始终是 bufferline/Document。

**写入与清理：**

- 只在隐藏/显示/销毁等变更点写盘（不在渲染或每帧路径写）。
- 只有 owner 能匹配到“已注册 + 有命令”的 provider 的内容才写；
  `buffer` / `editor` / `picker` 永不写。
- 按 provider 去重：同一个 provider 的多个隐藏实例只保留第一个描述符。
- 内容被重新显示、`C-p X` 销毁或对应 provider 被打开后，本会话会标记为
  已消费，并从所有 session 分组移除；
  provider 插件卸载时也会清掉不再有恢复入口的描述符；空状态删除文件。
  没有 JS 宿主时跳过写盘。
- 未注册的 provider 在启动时记 warn 后跳过；不会崩溃。文件损坏/版本不认识时
  按空状态处理，同样只记 warn。

## 限制

- 内容不能跨 pane 共享；一个 `ContentId` 同一时间只挂一个 pane。
  需要“同一个 buffer 出现在多个 pane”时用 `helix.pane.set_buffer`：它建**独立
  View**，不是共享 `ContentId`。
- 跨重启只恢复 provider 菜单入口；终端/面板现场状态不跨会话。
- 同一个 provider 的多个隐藏实例跨重启后会收敛成一个恢复入口。
- `content` 已可通过统一对象模型取得稳定引用。
- 终端网格、编辑器文本区仍未暴露给 JS 绘制。


## Buffer 身份（Phase D v1）

`BufferLeaf` 实现最小 `BufferLike`：内容快照里的 `view_id` 指向它显示的
`View`。terminal / panel 没有文本视图，因此为 `null`。可以直接用
`helix.content.buffer(ref)` 拿到统一的 buffer 引用；它内部通过 window 快照把
`view_id` 映射为 `buffer_id`：

```js
const c = helix.content.list({ includeBuffers: true }).find(x => x.view_id);
const b = helix.content.buffer(c.id);
// b 是 { kind:"buffer", id, gen }，可直接传给 helix.buffer.describe(b)
// terminal / panel 内容返回 null
```

这一层只提供身份，不把 `Document` / `Rope` / 局部 keymap 暴露给 JS；
文本读写仍走已有 buffer API 和 `UiRequest`。

## 统一对象引用

`helix.objects.list("content")` / `get("content", id)` 返回统一的
`{ kind:"content", id, gen }` 引用，可用于生命周期检测；`describe()` 保留内容
种类在 `content_kind`。读取、切换、关闭仍使用 `helix.pane.content` /
`helix.content.*` / `helix.pane.set_content`。

这个引用也可以作为 `helix.var.*` 的作用域，保存内容自己的局部变量：

```js
const ref = helix.objects.get("content", 10);
helix.var.set("cwd", "/tmp", ref);
helix.var.get("cwd", ref);
// scope = "content:10"；内容从 pane 快照消失后变量被 prune
```

详见 [`var.md`](var.md)。
