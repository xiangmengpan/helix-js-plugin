# API:统一对象模型（Phase 5 + content）

> 详细参考。总览见 [`docs/plugin-api.md`](../plugin-api.md)。
>
> **状态**：Phase 2 提供身份 + buffer/window 快照 + 受控写入 + 关系查询；
> Phase 3/4/5 分别把 command、keymap、var 接入同一套 `{kind,id,gen}` 引用。
> 终端网格与通用视图仍未接；不要把这个命名空间当成“所有 Rust 内部对象已动态化”。

## 目标

Emacs 的自由来自“编辑器主体和扩展代码共用一套对象模型”。这个 fork 不能把 Rust 内部
全部动态化，但可以先给 JS 一层**稳定引用**：

```text
{ kind, id, gen }
```

- `kind`：`buffer` / `window` / `pane` / `content` / `command` / `keymap` / `var`
- `id`：buffer/window/pane/content 是数字；command/keymap/var 以后可以是字符串
- `gen`：宿主分配的代次。对象关闭后旧引用的 `gen` 不再匹配，`describe()` 会明确报错，
  `alive()` 返回 `false`

这样插件可以安全地缓存引用，而不会在对象被关闭、槽位被复用后悄悄操作到“另一个对象”。

## 通用 API

```js
helix.objects.kinds()
// → ["buffer","window","pane","content","command","keymap","var"]

helix.objects.list("buffer")
// → [{ kind:"buffer", id:1, gen:3 }, ...]

helix.objects.get("window", 100)
// → { kind:"window", id:100, gen:1 } | null

helix.objects.current("buffer")
// → 当前文档引用 | null
helix.objects.current("window")
// → 焦点窗口引用 | null
helix.objects.current("pane")
// → focused=true 的布局叶子 | null

helix.objects.describe(ref)
// → 快照字段 + { kind, id, gen, alive:true }
// 过期/未知引用：throw Error（错误信息带当前 gen）

helix.objects.alive(ref)
// → true / false（过期不 throw）

helix.objects.relations(ref)
// → { buffer_ids:[], window_ids:[], pane_ids:[] }
```

### `describe` 返回什么

`describe` 是“对象快照 + 身份”的合并结果。例如 buffer：

```js
const ref = helix.buffer.current_ref();
const info = helix.buffer.describe(ref);
// {
//   id: 1, path: "/tmp/a.txt", name: "a.txt", dirty: false, readonly: false,
//   language: "rust", kind: "buffer", gen: 3, alive: true
// }
```

window 的快照字段：

```js
const w = helix.window.current();
const info = helix.window.describe(w);
// {
//   id: 4294967297, buffer_id: 1, pane_id: 5,
//   focused: true, area: { x:0, y:0, w:80, h:24 },
//   selection: {
//     anchor: { row:0, col:1 }, head: { row:0, col:4 },
//     ranges: [ { anchor:{row:0,col:1}, head:{row:0,col:4} } ],
//     primary: 0
//   },
//   scroll: { anchor:0, horizontal:0, vertical:0 },
//   kind:"window", gen:1, alive:true
// }
```

`pane` 有 `id/kind/place/focused/fixed/pinned/stack/area`，`BufferLeaf` 还会有
`view_id`。没有全文、终端 grid；这些是后续 Phase。

## Buffer 便捷 API

```js
const b = helix.buffer.current_ref(); // 当前 buffer 引用，拿不到为 null
const byId = helix.buffer.ref(1);     // 按数字 id 取引用，不存在为 null
const info = helix.buffer.describe(b); // 等价于 objects.describe，但要求 kind=buffer

helix.buffer.list(); // 原有快照；每项有 readonly（doc.readonly || doc.readonly_forced）
```

### Buffer 写操作

所有写操作先入队为 `UiRequest::ObjectOp`，再由主线程 `apply_ui_requests` 应用；
JS 不直接持有 `Document` / `Rope`。

```js
// 单选区；行/列都是 0-based，列按字符计
helix.buffer.set_selection(b, {
  anchor: { row: 0, col: 1 },
  head: { row: 0, col: 4 },
});

// 多选区：数组形态，Rust 侧按位置排序，primary = 排序后末位
helix.buffer.set_selection(b, [
  { anchor: { row: 0, col: 2 }, head: { row: 0, col: 4 } },
  { anchor: { row: 2, col: 1 }, head: { row: 2, col: 3 } },
]);

// 切换强制只读（编辑闸门，不是文件权限位）
helix.buffer.set_readonly(b, true);

// 保存：直接走 Editor::save 的异步保存队列
helix.buffer.save(b);

// 异步读取文本；默认整篇，也可以给 0-based 行列范围（列按字符计）
const all = await helix.buffer.text(b);
const part = await helix.buffer.text(b, {
  start: { row: 1, col: 0 },
  end: { row: 3, col: 0 },
});
```

`buffer.text` 在主线程取 Rope 快照后兑现 Promise，不把 `Rope` 暴露给 JS。
行/列越界或 `start > end` 会被 reject；范围是半开区间。

`buffer.set_selection` 应用到**第一个正在显示该 buffer 的 window**；要精确写某个窗口，
用 `helix.window.set_selection`。

## Window 便捷 API（Phase 2）

`window` 对应 Rust 的 `View`（编辑视口），不是 `LayoutTree` 的叶子。一个窗口可以被
`BufferLeaf` 承载，也可以由主 `EditorView` 渲染（未认领视图）；后者 `pane_id` 为 `null`。

```js
const wins = helix.window.list();      // 全部窗口引用
const w = helix.window.current();      // 焦点窗口 | null
const byId = helix.window.ref(100);    // 按数字 id 取引用
const same = helix.window.get(100);    // ref 的别名
const info = helix.window.describe(w); // 快照（见上）

const sel = helix.window.selection(w); // 主选区 + ranges | null

helix.window.focus(w);                 // 聚焦该窗口
helix.window.set_buffer(w, b);         // 把该窗口切到 b（也可传数字 id）
helix.window.set_selection(w, {
  anchor: { row: 0, col: 2 },
  head: { row: 0, col: 5 },
});
```

`window.set_buffer` 复用 `Editor::focus + Editor::switch(Action::Replace)` 的既有语义，
会正常处理历史、`ensure_view_init` 和滚动位置。`window.set_selection` 按 `ViewId`
精确落到那个窗口，不会像 `buffer.set_selection` 那样只找第一个显示者。

## Pane 便捷 API（Phase 2 补齐引用）

```js
const p = helix.pane.ref(5);        // 叶子/组 id → 引用 | null
const info = helix.pane.describe(p); // 快照；过期引用 throw
```

原有的 `helix.pane.list()` / `pane.info(id)` 和所有布局动作保持不变。

## 关系查询

`relations()` 用快照字段做 join，当前覆盖 buffer/window/pane：

```js
const b = helix.buffer.current_ref();
helix.objects.relations(b);
// → { buffer_ids:[1], window_ids:[100,101], pane_ids:[5,7] }

const w = helix.window.current();
helix.objects.relations(w);
// → { buffer_ids:[1], window_ids:[100], pane_ids:[5] }

const p = helix.pane.ref(5);
helix.objects.relations(p);
// → { buffer_ids:[1], window_ids:[100], pane_ids:[5] }
```

- `pane.view_id` 只有 `BufferLeaf` 有值；终端/panel/picker/EditorView 为 `null`。
- `window.pane_id` 对未认领窗口为 `null`；此时仍能通过 `buffer_id` 找到 buffer。
- 组（`kind:"group"`）的 `relations().pane_ids` 包含自身和 `leaves` 里的成员。
- command/keymap/var 的关系暂为空数组。

## 生命周期与代次

对象注册表不逐帧解析 JSON。它只在 **JS 调用** 时检查一个快照 epoch：

1. helix-term 写 `cache_buffers` / `cache_windows` / `cache_panes` 时递增 epoch；
2. 插件第一次调用 `helix.objects.*` / `helix.*.ref*` 时，注册表按 epoch 对账；
3. 同一 epoch 内后续调用直接读注册表。

对象消失时标记为 dead；同一 id 重新出现时分配**新的 `gen`**。所以：

```js
const ref = helix.objects.get("buffer", 1);
// ... 用户关闭了 buffer 1，又重新打开同一路径 ...
helix.objects.alive(ref);       // false
helix.objects.describe(ref);    // throw: buffer handle is stale
helix.objects.get("buffer", 1); // 新引用，gen 更大
```

## 映射关系（Phase 2 的边界）

| JS 对象 | Rust 侧 | 当前状态 |
|---|---|---|
| `buffer` | `Document` / `DocumentId` | 引用 + 快照 + selection/save/readonly 写入 |
| `window` | `View` / `ViewId` | 引用 + 快照 + selection/focus/set_buffer 写入 |
| `pane` | `LayoutTree` 叶子/组 id | 引用 + 只读快照（含浮窗/组/最小化） |
| `content` | `ContentRegistry` / `ContentId` | 引用 + 只读快照；查询/切换用 `helix.content.*` |
| `command` | `MappableCommand` + JS registry | 已接；见 [`commands.md`](commands.md) |
| `keymap` | `Keymaps` | 已接只读视图；见 [`keymap.md`](keymap.md) |
| `var` | 宿主侧 `VarStore` | 已接 global/buffer/window/pane/content；见 [`var.md`](var.md) |

`pane` 和 `window` **不是** 1:1：

- `BufferLeaf` 持有 `view_id`，最接近 Emacs 的 window；
- 主 `EditorView` 是 leaf 0，可以渲染多个未被 `claimed_views` 认领的 `View`；
- 终端 / panel / picker 是 `Component`，不是 `Document`；
- 所以 `window.pane_id` 允许是 `null`，`pane.view_id` 也只对 `BufferLeaf` 有值。

### content 对象

`helix.objects.list("content")` 读取 `sync_panes_cache` 里的 `contents` 数组。
`describe()` 会把快照自己的内容种类保留在 `content_kind`：

```js
const ref = helix.objects.list("content")[0];
const info = helix.objects.describe(ref);
// { kind:"content", id:10, gen:1, content_kind:"terminal",
//   title:"term", pane_id:3, hidden:false, alive:true }
```

`relations(ref)` 目前从 `pane_id` 反推 `pane_ids`。读取/切换/关闭内容仍用
[`content.md`](content.md) 的专用 API；对象层只负责稳定引用和生命周期检测。

## 快照时机

- buffers：helix-term **每帧**写 `serialize_buffers`（保证 JS 同步读不空）。
- windows：helix-term **每帧**写 `serialize_windows`（只含元数据，不复制文本）。
- panes：布局树 `rects_dirty` 后写（现有 `sync_panes_cache`）。
- 对象注册表：**不**在每帧路径上；只在 JS 读时按 epoch 对账。

因此刚 split 出来、还没渲染过的窗口/pane 可能暂时没有准确 `area`；这与现有
`helix.pane.list()` 的行为一致。

## 示例：安全地跟踪当前窗口

```js
let tracked = null;

function refresh() {
  const ref = helix.window.current();
  if (!ref) return;
  if (tracked && tracked.id === ref.id && tracked.gen === ref.gen) return;
  tracked = ref;
  const info = helix.window.describe(ref);
  helix.echo("window " + info.id + " → buffer " + info.buffer_id);
}

helix.on("buffer-open", refresh);
helix.on("buffer-close", refresh);
```

## 限制（Phase 5 后仍不在对象层）

- `command` / `keymap` / `var` 的实体分别走 `helix.command.*`、
  `helix.keymap.*`、`helix.var.*`；`content` 的读写走 `helix.content.*` /
  `helix.pane.set_content`；`objects.*` 只负责统一引用和查看。
- 没有全文读取；需要全文请用现有命令 `ctx.text` / `helix.by_path`。
- `window.set_buffer` 只切视图，不创建新窗口；创建/切分布局仍用 `helix.split` /
  `helix.pane.*`。
- 没有通用 `register_view`，也没有终端 `term.cells`；终端网格仍由 Rust 绘制。
- 不把 Rust 的 `Document` / `Rope` / `KeyTrie` 暴露给 JS；所有写操作仍走 `UiRequest`。

## 自查

```bash
cargo test -p helix-js
cargo test -p helix-term --features integration --test integration objects
cargo xtask api-check
tsc --noEmit -p plugins/jsconfig.json
```
