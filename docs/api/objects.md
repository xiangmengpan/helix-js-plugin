# API:统一对象模型（Phase 0）

> 详细参考。总览见 [`docs/plugin-api.md`](../plugin-api.md)。
>
> **状态**：Phase 0 只提供**身份 + 只读快照**。写操作、window/command/keymap/var
> 的实体、终端网格与通用视图都还没接；不要把这个命名空间当成“所有 Rust 内部对象已动态化”。

## 目标

Emacs 的自由来自“编辑器主体和扩展代码共用一套对象模型”。这个 fork 不能把 Rust 内部
全部动态化，但可以先给 JS 一层**稳定引用**：

```text
{ kind, id, gen }
```

- `kind`：`buffer` / `window` / `pane` / `command` / `keymap` / `var`
- `id`：当前是数字（buffer / pane / 未来的 window），command/keymap/var 以后可以是字符串
- `gen`：宿主分配的代次。对象关闭后旧引用的 `gen` 不再匹配，`describe()` 会明确报错，
  `alive()` 返回 `false`

这样插件可以安全地缓存引用，而不会在对象被关闭、槽位被复用后悄悄操作到“另一个对象”。

## API

```js
helix.objects.kinds()
// → ["buffer","window","pane","command","keymap","var"]

helix.objects.list("buffer")
// → [{ kind:"buffer", id:1, gen:3 }, ...]

helix.objects.get("buffer", 1)
// → { kind:"buffer", id:1, gen:3 } | null

helix.objects.current("buffer")
// → 当前文档引用 | null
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
const ref = helix.objects.current("buffer");
const info = helix.objects.describe(ref);
// {
//   id: 1, path: "/tmp/a.txt", name: "a.txt", dirty: false, language: "rust",
//   kind: "buffer", gen: 3, alive: true
// }
```

字段来自现有的 `helix.buffer.list()` / `helix.pane.list()` 快照，所以：

- buffer 当前只有 `id/path/name/dirty/language`
- pane 当前有 `id/kind/place/focused/fixed/pinned/stack/area` 等
- 没有全文、选区、滚动位置、`view_id`（这些是后续 Phase）

### 当前对象

- `current("buffer")`：读 buffers 快照的 `current` 字段。
- `current("pane")`：找 `pane.list()` 里 `focused: true` 的项。
- `current("window")` / `command` / `keymap` / `var`：Phase 0 返回 `null`。

## 生命周期与代次

对象注册表不逐帧解析 JSON。它只在 **JS 调用** 时检查一个快照 epoch：

1. helix-term 写 `cache_buffers` / `cache_panes` 时递增 epoch；
2. 插件第一次调用 `helix.objects.*` 时，注册表按 epoch 对账；
3. 同一 epoch 内后续调用直接读注册表。

对象消失时标记为 dead；同一 id 重新出现时分配**新的 `gen`**。所以：

```js
const ref = helix.objects.get("buffer", 1);
// ... 用户关闭了 buffer 1，又重新打开同一路径 ...
helix.objects.alive(ref);       // false
helix.objects.describe(ref);    // throw: buffer handle is stale
helix.objects.get("buffer", 1); // 新引用，gen 更大
```

## 映射关系（Phase 0 的边界）

| JS 对象 | Rust 侧 | 当前状态 |
|---|---|---|
| `buffer` | `Document` / `DocumentId` | 只读快照（id/path/name/dirty/language） |
| `pane` | `LayoutTree` 叶子 id | 只读快照（含浮窗/组/最小化） |
| `window` | `View` / `ViewId` | **占位**；Phase 2 接快照 |
| `command` | `MappableCommand` + JS registry | **占位**；Phase 3 接统一命令表 |
| `keymap` | `Keymaps` | **占位**；Phase 4 接只读视图 |
| `var` | 宿主侧变量表（未来） | **占位**；Phase 5 接 global/buffer/window/pane 作用域 |

`pane` 和 `window` **不是** 1:1：

- `BufferLeaf` 持有 `view_id`，最接近 Emacs 的 window；
- 主 `EditorView` 是 leaf 0，可以渲染多个未被 `claimed_views` 认领的 `View`；
- 终端 / panel / picker 是 `Component`，不是 `Document`；
- 所以后续 `window.pane_id` 允许是 `null`，`pane.view_id` 也只对 `BufferLeaf` 有值。

## 快照时机

- buffers：helix-term **每帧**写 `serialize_buffers`（现有行为，保证 JS 同步读不空）。
- panes：布局树 `rects_dirty` 后写（现有 `sync_panes_cache`）。
- 对象注册表：**不**在每帧路径上；只在 JS 读时按 epoch 对账。

因此刚 split 出来、还没渲染过的 pane 可能暂时没有 `area`；这与现有
`helix.pane.list()` 的行为一致。

## 示例：安全地跟踪当前 buffer

```js
let tracked = null;

function refresh() {
  const ref = helix.objects.current("buffer");
  if (!ref) return;
  if (tracked && tracked.id === ref.id && tracked.gen === ref.gen) return;
  tracked = ref;
  helix.echo("now: " + helix.objects.describe(ref).name);
}

helix.on("buffer-open", refresh);
helix.on("buffer-close", refresh);
```

## 限制（明确不在 Phase 0）

- 没有写操作：`set_selection` / `apply_edits` / `save` / `set_readonly` 等仍在后续 Phase。
- 没有全文读取；需要全文请用现有命令 `ctx.text` / `helix.by_path`。
- 没有 `window` / `command` / `keymap` / `var` 实体，只有 `kinds()` 占位。
- `relations()` 目前是尽力而为：pane 的 `buffer_id` 还没进快照，window 关系为空。
- 没有通用 `register_view`，也没有终端 `term.cells`；终端网格仍由 Rust 绘制。
- 不把 Rust 的 `Document` / `Rope` / `KeyTrie` 暴露给 JS；所有写操作以后仍走 `UiRequest`。

## 自查

```bash
cargo test -p helix-js
cargo xtask api-check
tsc --noEmit -p plugins/jsconfig.json
```
