# Helix 统一对象模型实施计划

> 状态：已完成。计划已迁移到本仓库 `.opencode/plans/`；**Phase 0–6 已实现**（2026-12-05）。Phase 6 的完整集成测试有 4 个既存失败，已用 Phase 3 基线复现确认，与对象模型改动无关。
>
> 目标：先建立 **JS 脚本层统一对象模型 v1**（buffer / window / pane 的稳定引用、关系、读取与受控写入），再逐步把 command / keymap / var 纳入同一套身份与注册体系。
>
> 原则：JS 决定 **what**，Rust 保证 **how it is drawn/applied safely**；对象 API 不在每帧热路径里做 JS 工作；所有写操作仍走 `UiRequest` 队列。

---

## 1. 背景与问题

当前 `helix.*` API 是“动作 + 快照”风格：

- `helix.buffer.list()` 返回一次性 JSON 快照，没有稳定引用；
- `helix.pane.list()` 返回布局快照，但没有 `view_id` / `buffer_id` 关系；
- `helix.buffer.focus(id)`、`helix.pane.focus(id)` 等都是独立动作；
- 命令、键位、变量各自有零散入口，没有统一的对象身份。

这导致插件很难做：

- 持有“这个 buffer / window / pane”的引用，并在后续回调里安全使用；
- 从 pane 找到对应 window / buffer，或反向查找；
- 判断对象是否已关闭，避免对旧 ID 操作；
- 用同一套 `get / describe / list / relations` 模型访问不同种类的对象；
- 在未来实现通用 `register_view`、终端 grid 自绘等能力。

Emacs 的自由来自统一的 Lisp 对象模型；Helix 不需要把 Rust 内部动态化，但可以给 JS 提供一个 **统一、稳定、可校验的 facade**。本计划就是这层 facade 的第一步。

---

## 2. 目标与非目标

### 2.1 目标

1. 引入 `ObjectRef { kind, id, gen }`，JS 可以安全持有对象引用。
2. 建立 `helix.objects` 通用命名空间：
   - `kinds/list/get/current/describe/alive/relations`；
   - 后续可扩展 `on_change/off_change`。
3. 为 buffer / window / pane 提供统一引用和关系：
   - `buffer ↔ window ↔ pane` 可双向查询；
   - 覆盖 tiled / float / stack / minimized / rail / group / terminal / panel / BufferLeaf / EditorView。
4. 保持现有 API 向后兼容：
   - `helix.buffer.list/current/focus/move` 不变；
   - `helix.pane.list/info/*` 不变；
   - 新增能力以 additive 方式加入。
5. 所有写操作通过 `UiRequest` 排队，在主线程应用；JS 不直接持有 `Document` / `Rope` / `KeyTrie`。
6. 为后续 command / keymap / var 统一注册表打基础。
7. 明确性能边界：对象注册表按需 reconcile，不在每帧热路径做 JSON 解析或 JS 调用。

### 2.2 非目标（v1 明确不做）

- 不把 Rust 内部结构动态化，不允许 JS 直接改 `Document` / `Rope` / `KeyTrie` / `Config`。
- 不实现 Emacs 式 buffer-local variables / buffer-local keymaps。
- 不实现真正的 keymap layer 优先级栈；v1 只做 owner 元数据和现有合并 trie 的只读视图。
- 不实现 native command 的任意 override / advice；v1 先做 command 列表、JS command 注册与 JS command 运行。
- 不实现通用 `register_view` / terminal grid 自绘；这是下一阶段独立计划。
- 不引入 frame / OS window 对象；Helix 仍只有一个终端屏幕。
- 不在每帧路径调用 JS 或做对象全量序列化。
- 不改变 `CHANGELOG.md`、`runtime/` 已安装副本、上游 release 文件。

---

## 3. 术语与映射

### 3.1 对象映射

| JS 对象 | Helix 内部 | 说明 |
|---|---|---|
| `buffer` | `Document` / `DocumentId` | 文本、语法、LSP、undo、fold、per-view selection |
| `window` | `View` / `ViewId` | 一个编辑视口；`View.doc` 指向 buffer |
| `pane` | `LayoutTree` leaf/group id | 布局槽；可能是 `BufferLeaf`、`EditorView`、terminal、panel、group |
| `frame` | 终端屏幕 | v1 不暴露 |
| `command` | `MappableCommand` / JS registry | native / typed / macro / JS |
| `keymap` | `Keymaps` per `Mode` | v1 以 mode 为对象，layer 为元数据 |
| `var` | 新增 host-side store | JS 层变量，不是 Rust `Config` |

### 3.2 重要区别

- `EditorView` 是 compositor 的主叶子（leaf 0），**不是**一个 `View`。它会渲染所有未被 `claimed_views` 认领的 `View`。
- `BufferLeaf { view_id }` 才是最接近 Emacs window 的布局叶子：一个叶子显示一个 `View`。
- 因此 **不能假设 pane ↔ window 一一对应**：
  - `BufferLeaf` 的 `pane.view_id` 有值；
  - `EditorView` / terminal / panel / group 的 `pane.view_id` 为 `null`；
  - 被 `EditorView` 渲染的未认领 `View`，其 `window.pane_id` 为 `null`。
- `Document.selections` / `view_data` 是按 `ViewId` 存的；同一个 buffer 可以被多个 window 显示。

### 3.3 关系图

```text
buffer 1 ─── n window        (View.doc)
pane   1 ─── 0..1 window     (仅 BufferLeaf)
pane   1 ─── n pane          (group children)
window 0..1 ─ pane           (未认领 View 为 null)
pane   0..1 ─ buffer         (通过 window 间接)
```

---

## 4. 对象身份与生命周期

### 4.1 `ObjectRef`

JS 侧只暴露冻结的普通对象，不挂方法：

```ts
type ObjectKind =
  | "buffer"
  | "window"
  | "pane"
  | "command"
  | "keymap"
  | "var";

interface ObjectRef {
  readonly kind: ObjectKind;
  readonly id: number | string;
  readonly gen: number;
}
```

示例：

```js
const ref = helix.buffer.ref(3);
// { kind: "buffer", id: 3, gen: 1 }

helix.objects.describe(ref);
helix.objects.alive(ref); // true / false
```

### 4.2 ID 规则

| kind | id 类型 | 来源 |
|---|---|---|
| `buffer` | number | `DocumentId::as_u64()`，单调递增 |
| `window` | number | `ViewId` 的 slotmap raw key（`KeyData::as_ffi()`），带版本位 |
| `pane` | number | `LayoutTree` leaf/group id；group id 使用 `GROUP_ID_BASE = 1 << 40` |
| `command` | string | 命令名 |
| `keymap` | string | mode 名，如 `"normal"` / `"insert"` / `"select"` |
| `var` | string | `"<scope>/<name>"`，如 `"buffer:7/foo"` |

注意：

- 不要用 `ViewId as usize` 之类的裸转换；使用 `slotmap::Key` / `KeyData::as_ffi()`，保留版本位。
- `DocumentId` 单调，不会复用；`pane` id 单调；`window` 的 slotmap key 带版本，关闭后不会静默复用。
- `pane` 的 `kind` 细节（`BufferLeaf` / `EditorView` / `Terminal` / `Panel` / `Group`）放在 `describe()` 里，不放在 `ObjectRef` 的 `kind` 字段里。

### 4.3 generation 与 stale 检测

每个对象在 host 侧有：

```rust
struct ObjectEntry {
    kind: ObjectKind,
    key: ObjectKey,        // Num(u64) 或 Str(String)
    generation: u64,
    alive: bool,
    owner: Option<String>, // 插件 owner，用于 unload 清理
    last_seen_epoch: u64,
}
```

规则：

1. 首次出现：`generation = 1`。
2. 对象消失（buffer 关闭 / pane 关闭 / window 关闭 / command 注销）：
   - `alive = false`；
   - 保留 tombstone，直到 registry 清理策略触发（见下）。
3. 同一个 key 再次出现：
   - `generation += 1`，`alive = true`。
4. JS 使用 ref 时校验：
   - `entry` 不存在 → `unknown object`；
   - `entry.alive == false` → `stale object reference`；
   - `ref.gen != entry.generation` → `stale object reference`。
5. 错误信息必须包含 `kind/id/gen` 和当前 generation，方便插件调试。

Tombstone 清理：

- 每类对象保留最近 N 个（例如 256）已关闭条目；
- 或在 `reconcile` 时清理 `last_seen_epoch` 超过阈值的条目；
- 不能无限增长。

### 4.4 `ObjectRegistry`

新增 host-side 注册表：

```rust
struct ObjectRegistry {
    epoch: u64,
    entries: HashMap<(ObjectKind, ObjectKey), ObjectEntry>,
    by_native_id: HashMap<(ObjectKind, u64), ObjectKey>,
    tombstones: VecDeque<(ObjectKind, ObjectKey)>,
}
```

职责：

- 从 `buffers_json` / `windows_json` / `panes_json` 懒 reconcile；
- 维护 generation / alive / owner；
- 提供 `resolve(ref)`、`ref_for(kind, native_id)`、`list(kind)`；
- 不做每帧工作；只有 `snapshot_epoch` 变化且 JS 调用对象 API 时才 reconcile。

`snapshot_epoch`：

- 在 `cache_buffers` / `cache_windows` / `cache_panes` 写入时递增；
- `ObjectRegistry` 记录自己已处理的 epoch；
- 避免每帧解析 JSON。

---

## 5. 目标 API

### 5.1 `helix.objects`（通用层）

```js
helix.objects.kinds();                    // ["buffer","window","pane","command","keymap","var"]
helix.objects.list(kind);                 // ObjectRef[]
helix.objects.get(kind, id);              // ObjectRef | null
helix.objects.current(kind);              // ObjectRef | null（buffer/window/pane）
helix.objects.describe(ref);              // 结构化快照
helix.objects.alive(ref);                 // boolean
helix.objects.relations(ref);             // { buffer_ids, window_ids, pane_ids, ... }
```

v1 只要求 `kinds/list/get/current/describe/alive/relations`；`on_change/off_change` 放 Phase 5/6。

`describe` 通用字段：

```js
{
  kind, id, gen, alive,
  // kind-specific:
  // buffer: path, name, dirty, language, readonly, window_ids, pane_ids
  // window: buffer_id, pane_id, area, focused, selection, scroll
  // pane: pane_kind, place, area, focused, fixed, pinned, stack, view_id, buffer_id, children, leaves
}
```

### 5.2 buffer

保留：

```js
helix.buffer.list();          // 现有行为，additive 字段
helix.buffer.current();       // 现有：返回 id
helix.buffer.focus(id);       // 现有
helix.buffer.move(id, to);    // 现有
```

新增：

```js
helix.buffer.ref(id);                 // ObjectRef | null
helix.buffer.current_ref();           // ObjectRef | null
helix.buffer.describe(ref);           // 结构
helix.buffer.text(ref, opts?);        // Promise<string>，见 6.3
helix.buffer.set_selection(ref, anchor, head, window?);
helix.buffer.save(ref, force?);
helix.buffer.set_readonly(ref, readonly);
```

`buffer.text` 参数：

```js
helix.buffer.text(ref, { start: 0, end: 4096 })
```

- `start` / `end` 使用字符偏移（与 Helix 现有 `Rope` 索引一致）；
- 省略表示整个 buffer；
- 单次最多 1 MiB，超出 reject；
- 异步 Promise，不阻塞主线程。

`buffer.list()` 的 additive 字段：

- `readonly`: boolean；
- 其余保持 `id/path/name/dirty/language`；
- 不在每帧快照里计算 `line_count`（成本高）；需要时用 `buffer.describe` 或后续 `buffer.stats`。

### 5.3 window（新 namespace）

```js
helix.window.list();                  // ObjectRef[]
helix.window.current();               // ObjectRef | null
helix.window.get(id);                 // ObjectRef | null
helix.window.ref(id);                 // ObjectRef | null
helix.window.describe(ref);           // 结构
helix.window.focus(ref);
helix.window.set_buffer(ref, bufferRef);
helix.window.selection(ref);          // { anchor, head } | null
```

说明：

- JS 用 `window` 命名，内部对应 `View`；文档里明确写出映射。
- `window.current()` 取 `Editor.tree.focus` 对应的 `View`；如果没有，返回 `null`。
- `window.focus(ref)` 对 `pane_id != null` 的 window 复用 `FocusLeaf`；否则用新的 `FocusWindow` 操作设置 `Editor.tree.focus`，并请求重绘。
- `window.set_buffer` 走 `ObjectOp::SetWindowBuffer`，内部使用现有切换/初始化路径，触发 `ensure_view_init` 与 LSP/diagnostics 更新。
- `window.pane_id` 可能为 `null`（未认领 View）；这是合法状态。

`window.describe`：

```js
{
  kind: "window",
  id, gen, alive,
  buffer_id,
  pane_id,          // number | null
  area: { x, y, w, h },
  focused: boolean,
  selection: { anchor, head } | null,
  scroll: { anchor, vertical, horizontal } | null
}
```

### 5.4 pane

保留：

```js
helix.pane.list();
helix.pane.info(id);
helix.pane.focus(id);
helix.pane.focus_dir(id, dir);
helix.pane.move(...);
helix.pane.resize(...);
helix.pane.close(id);
helix.pane.zoom(id);
helix.pane.unzoom();
helix.pane.minimize(id);
helix.pane.equalize();
helix.pane.float(id);
helix.pane.embed(id);
helix.pane.raise(id);
helix.pane.pin(id);
// stack/layout 相关保持不变
```

新增：

```js
helix.pane.ref(id);          // ObjectRef | null
helix.pane.describe(ref);    // 结构
```

`pane.list()` / `describe()` 增加：

- `view_id`: number | null（仅 `BufferLeaf`）；
- `buffer_id`: number | null（有 view 时）；
- `kind` 仍是组件类型名（`BufferLeaf` / `EditorView` / `Terminal` / `Panel` / `Group`）；
- `place`、`focused`、`fixed`、`pinned`、`stack`、`area`、`children`、`leaves` 保持/补齐。

不修改 `LeafInfo` 结构也可以完成 v1；`view_id` 在 `sync_panes_cache` 里通过 `main_tree.view_id_of(id)` 获取。

### 5.5 command（Phase 3）

```js
helix.command.list();                  // CommandInfo[]
helix.command.get(name);               // CommandInfo | null
helix.command.define(name, fn, doc?);  // 现有 register_command
helix.command.run(name, ctx?);         // v1 仅 JS command
helix.command.override(name, fn);      // v1 仅 JS command
```

`CommandInfo`：

```js
{
  name: "move_char_left",
  kind: "static" | "typed" | "macro" | "js",
  doc: "...",
  args: "...",       // typed 命令参数提示，可空
  source: "core" | "plugin:<name>"
}
```

实现约束：

- native command 列表由 `helix-term` 构建后注入 `helix-js`，避免 `helix-js` 依赖 `helix-term`。
- `helix.command.run` 对 JS command 走现有 `run_command`；对 native command v1 **不支持**，明确报错并提示用 `<cmd>` / key binding。
- native command 的异步执行需要 `Jobs`，而 `apply_ui_requests` 只有 `JsHost`，`job::dispatch_blocking` 也没有 `Jobs`；因此不要在通用 handler 里硬造 `Context`。Phase 3b 单独设计 Application-level runner。
- `override` v1 只允许覆盖 JS registry 中的命令；static/typed native command 不能 `fset`，需要后续 `CommandRegistry` 包装层。

### 5.6 keymap（Phase 4）

```js
helix.keymap.list(mode?);              // KeymapEntry[]
helix.keymap.lookup(mode, keys);       // { kind, command?, commands?, pending? }
helix.keymap.layers();                 // [{ owner, count }]
helix.keymap.bind(mode, keys, command, opts?);   // 复用现有 MapKey
helix.keymap.unbind(mode, keys);
```

`KeymapEntry`：

```js
{
  mode: "normal" | "insert" | "select",
  keys: "<C-w>v",          // canonical key string
  command: "vsplit",
  doc: "...",
  owner: "core" | "plugin:<name>"
}
```

实现约束：

- 需要 `Keymaps::dump_entries()`：递归遍历 `KeyTrie`，把 path 格式化成 canonical key string；`owners` 目前私有，需要在 `keymap.rs` 内提供只读快照。
- `lookup` 不修改 pending/sticky 状态；只做纯查询。
- v1 的 `layers()` 只是 owner 元数据，不是真正的 overlay 优先级栈；buffer/window-local keymap 明确 deferred。
- 保留现有 `helix.keymap.scope/resolve/hints/unregister`（面板/popup 单键 scope），不要混用。
- keymap cache 在 startup、config reload、`MapKey` 应用后刷新；由 `Application` 构建快照，`helix-js` 只读。

### 5.7 var（Phase 5）

```js
helix.var.get(name, ref?);       // any
helix.var.set(name, value, ref?);
helix.var.unset(name, ref?);
helix.var.list(ref?);            // [{ name, value, owner }]
```

作用域：

- `global`：不传 ref；
- `buffer`：传 buffer ref；
- `window`：传 window ref；
- `pane`：传 pane ref。

规则：

- 值只支持可 JSON 序列化的数据；不支持函数、循环引用；
- 这是 **JS 层变量**，不映射到 Rust `Config`；
- owner 取当前插件；插件 unload / 对象 close 时清理；
- `objects.describe` 对 `var` 返回 `{ name, scope, value, owner }`；
- `object-change` 事件 Phase 5 再加；v1 先用现有 `buffer-open/close`、`layout-change`、`selection-change`。

---

## 6. 数据流

### 6.1 读：快照缓存

JS 读取对象时，不直接访问 `Editor`：

```text
helix-term render/update
  → serialize_buffers / serialize_windows / sync_panes_cache
  → host.cache_buffers / cache_windows / cache_panes
  → snapshot_epoch += 1

JS object API
  → ObjectRegistry.reconcile(epoch)
  → 读 JSON cache / VarStore / command metadata
  → 返回 ObjectRef / describe / list
```

要点：

- buffer 快照目前每帧写（`Application::render` 中 `serialize_buffers`），保留；对象注册表只在 epoch 变化且 JS 调用时解析。
- pane 快照目前只在 `main_tree.take_rects_dirty()` 后写；接受“布局变化才更新”的语义。
- window 快照是新增：建议每帧写，或在 `View.area` / focus / selection 变化时写；v1 先跟随 buffer 的每帧模式，后续测量优化。
- 不允许在 `render()` 里调用 JS。

### 6.2 写：`UiRequest`

新增：

```rust
// helix-js/src/types.rs
UiRequest::Object(ObjectReq)

pub struct ObjectReq {
    pub op: ObjectOp,
}

pub enum ObjectOp {
    SetBufferSelection { buffer: u64, window: u64, anchor: usize, head: usize },
    SaveBuffer { buffer: u64, force: bool },
    SetBufferReadonly { buffer: u64, readonly: bool },
    FocusWindow { window: u64 },
    SetWindowBuffer { window: u64, buffer: u64 },
    ReadBufferText { buffer: u64, start: usize, end: usize, promise: u64 },
}
```

应用位置：

- `apply_ui_requests` 增加 `Object(req)` 分支；
- 新文件 `helix-term/src/commands/typed/ui_requests/object.rs`；
- 使用 `job::dispatch_blocking(move |editor, compositor, js| ...)` 或现有 `ui_op::dispatch` 风格；
- 只操作 `Editor` / `Compositor` / `JsHost`，不构造 `commands::Context`；
- 完成后清理/刷新 cache，必要时 emit 现有事件。

错误处理：

- JS 侧先校验 `alive/gen`；
- 主线程应用时仍可能 race（对象刚关闭），此时记录 `helix.log` error 并忽略；
- 异步 text read 则 reject Promise。

### 6.3 异步文本读取

`buffer.text()`：

```text
JS: JsPromise::new_pending
  → 创建 promise id
  → UiRequest::Object(ReadBufferText { promise, ... })

main thread:
  → 从 editor.documents 取 Document
  → 按字符范围截取 text
  → 调用 host.resolve_object_text(promise, Ok(text)/Err(msg))
  → pump boa jobs
```

复用：

- `HostState.async_promises` / `JsPromise::new_pending` / `shell::resolve_async_event` 的现有模式；
- 不新增全局同步 text 缓存；
- 单次上限 1 MiB，超限 reject。

### 6.4 事件

v1 不新增事件类型，复用：

- `buffer-open` / `buffer-close`；
- `layout-change`；
- `selection-change` / `cursor-move`；
- `term-*`。

Phase 5 再增加：

```js
helix.objects.on_change(kind, fn);
helix.objects.off_change(handle);
// event: { kind, id, gen, change: "add"|"remove"|"update"|"prop", prop? }
```

---

## 7. Rust / 文件级改动

### 7.1 新增文件

```text
helix-js/src/objects/mod.rs
helix-js/src/objects/refs.rs          // ObjectKind, ObjectRef, ObjectKey
helix-js/src/objects/registry.rs      // ObjectRegistry, reconcile, stale
helix-js/src/objects/buffer.rs        // buffer APIs
helix-js/src/objects/window.rs        // window APIs
helix-js/src/objects/pane.rs          // pane APIs
helix-js/src/objects/command.rs       // command metadata + JS registry facade
helix-js/src/objects/keymap.rs        // keymap snapshot facade
helix-js/src/objects/var.rs           // VarStore + var APIs

helix-js/src/tests/object_model.rs
helix-term/tests/test/objects.rs

docs/api/objects.md
```

### 7.2 修改文件

```text
helix-js/src/lib.rs
  - pub mod objects;
  - 注册新 namespace / function

helix-js/src/api.rs
  - 增加 helix.objects / window / command / keymap / var 的 Entry
  - 更新 capability（v1 读操作一般 &[]；写入沿用现有约定）

helix-js/src/types.rs
  - UiRequest::Object(ObjectReq)
  - ObjectOp

helix-js/src/host.rs
  - HostState 增加 windows / snapshot_epoch / objects / vars / keymap_cache
  - 注意：HostState 仍在部分迁移，很多 registry 还在 JsHost；新增字段放在 HostState，但不要假设旧字段都已迁移
  - 增加 cache_windows / resolve_object_text / set_native_commands / set_keymap_snapshot

helix-js/src/state.rs
  - cache_windows / windows_json
  - bump_snapshot_epoch（在 cache_buffers / cache_windows / cache_panes 中调用）

helix-js/src/layout_api.rs
  - buffer.ref/current_ref/describe/text/set_selection/save/set_readonly
  - pane.ref/describe

helix-js/src/commands.rs
  - CommandInfo 转换
  - 暴露 JS registry 的 list/get 元数据
  - 不改变现有 run_command 语义

helix-term/src/application.rs
  - render 中调用 serialize_windows + host.cache_windows
  - 启动时构建 native command 列表并注入
  - startup / config reload 后构建 keymap snapshot
  - MapKey 应用后刷新 keymap snapshot

helix-term/src/commands/typed.rs
  - serialize_buffers 增加 readonly
  - apply_ui_requests 增加 Object 分支
  - 可放 serialize_windows helper（或放 compositor.rs）

helix-term/src/commands/typed/ui_requests/mod.rs
  - pub(crate) mod object;

helix-term/src/commands/typed/ui_requests/object.rs
  - ObjectOp 应用逻辑
  - 使用 dispatch_blocking，不构造 commands::Context

helix-term/src/compositor.rs
  - sync_panes_cache：增加 leaf/float 的 view_id
  - 需要时增加 windows_json helper

helix-term/src/keymap.rs
  - Keymaps::dump_entries()
  - format_key_sequence helper
  - owner 只读快照

helix-term/src/commands.rs
  - native CommandInfo 构建（STATIC_COMMAND_LIST + TYPABLE_COMMAND_LIST）
  - 不改变 MappableCommand::execute 语义

plugins/helix.d.ts
  - helic objects / window / command / keymap / var 类型
  - 现有 buffer/pane 类型 additive 字段

docs/api/objects.md
docs/README.md
docs/plugin-api.md（如果索引需要）
```

### 7.3 不修改

- `helix-view` 的 `Document` / `View` / `Editor` 结构（v1 只读访问）；
- `MappableCommand::execute`；
- `apply_ui_requests` 的函数签名；
- `KeyTrie` / `MappableCommand` 的公开表示；
- `CHANGELOG.md`、`runtime/` 已安装副本、上游 release 文件。

---

## 8. 分阶段实施

### Phase 0：身份与注册表（已完成）

- 新增 `ObjectKind` / `ObjectRef` / `ObjectKey`。
- 新增 `ObjectRegistry`，支持：
  - reconcile（Phase 0 先接 buffer/pane 两份快照；windows 在 Phase 2 加）；
  - generation / alive / stale 检测（dead entry 暂留用于报 “closed”；批量清理放 Phase 6）；
  - list / get / current / describe / relations。
- 新增 `snapshot_epoch`，接入 `cache_buffers` / `cache_panes`。
- `helix.objects.kinds/list/get/current/describe/alive/relations` 已实现。
- 单元测试：新增、关闭、重新出现、stale ref、generation bump。

**完成标准**：不改变现有行为；`cargo test -p helix-js` 通过；无每帧解析。

**实际落点**：`helix-js/src/objects/mod.rs`（注册表）、`helix-js/src/objects_api.rs`（JS 入口）、`helix-js/src/tests/object_model.rs`、`docs/api/objects.md`。

### Phase 1：buffer handle（已完成）

- `serialize_buffers` 增加 `readonly`（有效值 `doc.readonly || doc.readonly_forced`）。
- `helix.buffer.ref/current_ref/describe`。
- `buffer.list()` additive 字段。
- `buffer.set_selection/save/set_readonly` 的 `ObjectOp` + `ui_requests/object.rs` handler。
- `buffer.text()` 异步读取延后到 Phase 2；当前仍用 `ctx.text` / `helix.by_path`。
- 单元/集成测试：buffer ref、关闭后 stale、readonly、selection 写入。
- 已知限制：`buffer.save` 直接走 `Editor::save`，不跑 `:w` 的 trim/auto-format/code-actions/save hook；
  `set_selection` 作用在第一个显示该 buffer 的 View（per-window 写入等 Phase 2）。

**完成标准**：`buffer` 可作为稳定对象使用；现有 `list/current/focus/move` 不变。

**实际落点**：`helix-js/src/objects_api.rs`、`helix-js/src/types.rs`、`helix-js/src/api.rs`、
`helix-term/src/commands/typed.rs`、`helix-term/src/commands/typed/ui_requests/object.rs`、
`helix-js/src/tests/object_model.rs`、`helix-term/tests/test/objects.rs`、`docs/api/objects.md`、
`plugins/helix.d.ts`。

### Phase 2：window / pane handle 与关系（已完成）

- 新增 `serialize_windows(editor, layout_tree)`：
  - `id/buffer_id/pane_id/area/focused/selection/scroll`；
  - `pane_id` 通过 `LayoutTree::view_id_of` 反查，未认领 View 为 null。
- `sync_panes_cache` 增加 `view_id`（仅 BufferLeaf）；可选 `buffer_id`。
- `helix.window.*`、`helix.pane.ref/describe`。
- `FocusWindow` / `SetWindowBuffer` handler。
- 关系 join：
  - `buffer.window_ids/pane_ids`；
  - `window.buffer_id/pane_id`；
  - `pane.view_id/buffer_id`；
  - group children/leaves。
- 测试覆盖：
  - tiled BufferLeaf；
  - EditorView 未认领 View；
  - float / stack / minimized / rail；
  - terminal / panel；
  - group 嵌套；
  - 关闭 buffer / pane / window 后 stale。

**完成标准（v1 交付）**：`buffer/window/pane` 的 `ref/list/get/describe/relations` 可用；现有 API 不变；关系在主要布局形态下正确。

**实际落点**：`helix-view/src/lib.rs`（`ViewId::as_u64/from_u64`）、
`helix-js/src/host.rs`（`windows` 缓存）、`helix-js/src/state.rs`
（`cache_windows` + epoch）、`helix-js/src/objects/mod.rs`（window ingest/current/relations）、
`helix-js/src/objects_api.rs`（window/pane 入口）、`helix-js/src/types.rs`
（`WindowFocus/WindowSetBuffer/WindowSetSelection`）、`helix-term/src/application.rs`
（每帧 `cache_windows`）、`helix-term/src/commands/typed.rs`（`serialize_windows`）、
`helix-term/src/compositor.rs`（pane 快照 `view_id`）、
`helix-term/src/commands/typed/ui_requests/object.rs`（window 写操作）、
`helix-js/src/tests/object_model.rs`、`helix-term/tests/test/objects.rs`、
`docs/api/objects.md`、`docs/plugin-api.md`、`plugins/helix.d.ts`。

**验证**：`cargo test -p helix-js object_model`（8 passed）、
`cargo test -p helix-term --features integration --test integration objects`（4 passed）、
`cargo xtask api-check`（234 members / 19 namespaces / 31 events；226 implementers）、
`tsc --noEmit -p plugins/jsconfig.json`、`cargo fmt --all --check`。

### Phase 3：command registry（已完成）

- 新增 `CommandInfo` + native command 列表注入：
  - `serialize_native_commands()` 遍历 `STATIC_COMMAND_LIST` 与
    `TYPABLE_COMMAND_LIST + TERM_NATIVE_COMMAND`，按名字去重；
  - 启动时在 `Application::new` 写入 JS host，静态数据不进每帧路径。
- `helix.command.list/get`：native 优先，支持别名；过滤内部
  `__mapped_*`；返回 `{name,kind,source,doc,aliases,owner?}`。
- `helix.command.define` 复用现有 JS `register_command`。
- `helix.command.run` 仅 JS 命令；native 明确抛出 Phase 3b 错误。
- `helix.command.override` 仅已存在的 JS/plugin 命令；native 不可覆盖。
- 文档明确 native run / override 限制。

**Phase 3b（单独设计，不混入）**：Application-level native command runner，
解决 `Jobs` / `Context` 问题；不要改 `apply_ui_requests` 签名。

**实际落点**：`helix-js/src/host.rs`（`native_commands` 缓存）、
`helix-js/src/state.rs`（`cache_native_commands`）、
`helix-js/src/command_api.rs`（`helix.command.*` 入口）、
`helix-js/src/api.rs`（5 个 API 行 + `command` 命名空间）、
`helix-js/src/lib.rs`、`helix-term/src/commands.rs`
（`serialize_native_commands`）、`helix-term/src/application.rs`（启动注入）、
`helix-js/src/tests/command_model.rs`、`helix-term/tests/test/objects.rs`、
`docs/api/commands.md`、`docs/README.md`、`docs/plugin-api.md`、
`plugins/helix.d.ts`。

**验证**：`cargo test -p helix-js`（289 passed / 7 ignored）、
`cargo test -p helix-term --features integration --test integration objects`
（5 passed）、`cargo test --workspace --lib`（983 passed / 9 ignored）、
`cargo xtask api-check`（239 members / 20 namespaces / 31 events；
231 implementers；docs surface 全绿）、
`tsc --noEmit -p plugins/jsconfig.json`、`cargo fmt --all --check`、
`cargo clippy -p helix-js -p helix-term --lib -- -D warnings`。

### Phase 4：keymap object（已完成）

- `Keymaps::dump_entries()` 展开 `KeyTrie`：command / macro / sequence /
  node 四类；跳过 `no_op`；记录插件 owner；node 只作为前缀项。
- `serialize_keymaps()` 从 `RUNTIME_KEYMAPS` + `PLUGIN_OWNERS` 生成只读快照，
  不调用 `Keymaps::get()`，因此不会污染 pending 状态。
- keymap 快照在启动、config reload 重放插件绑定后、`MapKey` 的
  bind/unbind 之后刷新。
- `helix.keymap.list/lookup/layers`：
  - `list(mode?)`：返回展开项，可按 normal/select/insert 过滤；
  - `lookup(mode, keys)`：接受 `"gg"` / `"g g"` / `["g","g"]`，只读查询；
  - `layers(mode?)`：按 owner 统计 base 与 `plugin:<owner>` 层。
- bind/unbind 继续复用现有 `helix.map` / `UiRequest::MapKey`，本阶段不新增写请求。
- 现有 `keymap.scope/resolve/hints/active_scope/unregister` 保持不变；它们仍是
  面板/popup 的单键作用域，与核心 keymap 是两套东西。

**实际落点**：`helix-term/src/keymap.rs`（`KeymapEntry`、`dump_entries`、
`serialize_keymaps`）、`helix-term/src/application.rs`（启动/config reload 刷新）、
`helix-term/src/commands/typed/ui_requests/editor.rs`（MapKey 后刷新）、
`helix-js/src/keymap_api.rs`（`helix.keymap.*` 入口）、
`helix-js/src/host.rs` / `state.rs`（keymap 缓存）、`helix-js/src/api.rs`、
`helix-js/src/lib.rs`、`helix-js/src/tests/keymap_model.rs`、
`helix-term/tests/test/objects.rs`、`docs/api/keymap.md`、`docs/README.md`、
`docs/plugin-api.md`、`plugins/helix.d.ts`。

**验证**：`cargo test -p helix-js`（291 passed / 7 ignored）、
`cargo test -p helix-term --features integration --test integration objects`
（6 passed）、`cargo test --workspace --lib`（986 passed / 9 ignored）、
`cargo xtask api-check`（242 members / 20 namespaces / 31 events；
234 implementers；docs surface 全绿）、
`tsc --noEmit -p plugins/jsconfig.json`、`cargo fmt --all --check`、
`cargo clippy -p helix-js -p helix-term --lib -- -D warnings`。

### Phase 5：var / prop / introspection（已完成）

实现：

- 新 `helix-js/src/objects/var.rs`：`VarScope`（global/buffer/window/pane）、
  `VarKey`、`VarEntry`、`VarStore`；支持 set/get/unset/list/ref、generation、
  owner 清理、按对象存活状态惰性 prune。
- 新 `helix-js/src/var_api.rs`：`helix.var.get/set/unset/list/ref`，JSON 值校验
  （拒绝函数/循环引用），owner 取当前插件。
- `helix-js/src/objects_api.rs`：`objects.list/get/describe/alive/relations`
  支持 `var` ref；`sync_registry` 同步 prune。
- `helix-js/src/host.rs`：`HostState.vars`；`helix-js/src/commands.rs`：
  `UnloadReport.vars`，插件卸载删除 owner 变量。
- `helix-js/src/api.rs` + `plugins/helix.d.ts`：`helix.var.*` 五个成员。
- `docs/api/var.md` 新增；`docs/README.md`、`docs/plugin-api.md` 更新。
- 测试：`helix-js/src/tests/var_model.rs`（4 个单测）、
  `helix-term/tests/test/objects.rs`（global + buffer scope 集成测试）。

限制：变量是 JS 脚本层存储，不是 Rust `Config`；没有核心 buffer-local
variable；`object-change` 事件留到 Phase 6。

**验证**：`cargo test -p helix-js var`（4 passed）、
`cargo test -p helix-term --features integration --test integration objects`
（7 passed）、`cargo test --workspace --lib`（990 passed / 9 ignored）、
`cargo xtask api-check`（247 members / 21 namespaces / 31 events；
239 implementers；docs surface 全绿）、
`tsc --noEmit -p plugins/jsconfig.json`、`cargo fmt --all --check`、
`cargo clippy -p helix-js -p helix-term --lib -- -D warnings`。

### Phase 6：文档、类型、性能与收尾（已完成）

- `plugins/helix.d.ts` 全量更新。
- `docs/api/objects.md` + `docs/README.md` 索引。
- `cargo xtask api-check`、`tsc --noEmit -p plugins/jsconfig.json`、`cargo xtask docgen`。
- 微基准：100 buffers / 50 panes 下 `list/describe/relations` 耗时；确认不在每帧解析。
  - 新增 `object_registry_large_snapshot_bench`（`#[ignore]`，手动跑）：
    100 buffers / 50 panes，1000 次 `list + describe + relations`，
    debug 构建 **156.7–177.3 ms**（约 **157–177 µs/次**，随机器波动）。
  - 读取路径只在 JS 调用时按 `snapshot_epoch` 惰性 reconcile；每帧只 bump epoch。
- 检查无 `CHANGELOG.md` / `runtime/` 改动。
- 最终跑 `cargo integration-test`（带 `--features integration`，避免假绿）。
  - 结果：**505 / 509 通过**，4 个失败均在 Phase 3 基线
    `0a4b6470a` 的独立 worktree 中同样复现，与对象模型改动无关：
    - `plugin_input_multiline_enter_newline_and_line_move`：popup 自动聚焦
      首输入（`29606544e`）后测试仍按旧行为发送 `<tab>`，属于过期测试；
    - `server_arsenal_ui_smoke`：行宽截断后断言完整 `rust-analyzer` 文本；
    - `server_arsenal_batch_two_installs`：等待安装完成超时；
    - `server_arsenal_wide_desc_truncated_inside_frame`：`q` 未关闭 market popup。
  - 7 个 `test::objects::*` 全部通过。未把完整集成标为绿色。

---

## 9. 测试计划

### 9.1 单元测试（`helix-js/src/tests/object_model.rs`）

- `ObjectRef` / `ObjectKind` 序列化与校验。
- registry：
  - 新增 → gen 1；
  - 消失 → alive=false；
  - 重新出现 → gen+1；
  - stale ref 错误信息；
  - tombstone 上限。
- relation join：
  - buffer ↔ window ↔ pane；
  - 未认领 View 的 `window.pane_id == null`；
  - terminal/panel 的 `pane.view_id == null`；
  - group children/leaves。
- `buffer.text`：
  - 全量、range、超 1 MiB reject、stale reject。
- command：
  - native + JS 合并、重名、doc、override 限制。
- keymap：
  - flatten、owner、lookup、pending 不变。
- var：
  - scope、覆盖、unset、owner cleanup。

### 9.2 集成测试（`helix-term/tests/test/objects.rs`）

注册到 `helix-term/tests/integration.rs`：

```rust
mod objects;
```

场景：

1. 打开两个 buffer，split 成两个 BufferLeaf：
   - `pane.view_id` 正确；
   - `window.pane_id` 正确；
   - `buffer.window_ids` 包含两个 window。
2. 主 EditorView 渲染未认领 View：
   - `window.pane_id == null`；
   - `pane.view_id` 仅 BufferLeaf 有值。
3. 打开 terminal / panel：
   - pane 存在、`buffer_id == null`；
   - 不参与 buffer 关系。
4. float / stack / minimized / rail：
   - pane 仍可 `list/describe`；
   - focus / area 正确；
   - 关闭后 ref stale。
5. `window.set_buffer` / `window.focus`：
   - buffer 关系更新；
   - selection 初始化。
6. 关闭 buffer / window / pane：
   - refs 变 stale；
   - 不 panic；
   - 相关 var 清理。
7. command list/get：
   - 包含 native static/typed；
   - JS command 可见；
   - native run 报明确错误。
8. keymap list/lookup：
   - 覆盖核心 binding；
   - plugin owner 正确；
   - bind/unbind 后缓存刷新。

### 9.3 命令

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --features integration -- -D warnings
cargo test -p helix-js
cargo test --workspace --lib
cargo test -p helix-term --features integration --test integration objects
cargo integration-test
cargo xtask api-check
tsc --noEmit -p plugins/jsconfig.json
cargo xtask docgen
```

注意：integration test 必须带 `--features integration`，否则会 0 tests 假绿。

---

## 10. 风险与缓解

| 风险 | 缓解 |
|---|---|
| `HostState` 只完成部分迁移，很多 registry 仍在 `JsHost` | 新字段放 `HostState`，旧字段不要假设；对象模块通过 `JsHost` 访问，不依赖迁移完成 |
| `apply_ui_requests` 签名改动波及大量调用点 | 不改签名；对象写操作用 `dispatch_blocking`；native command run 单独 Phase 3b |
| `job::dispatch_blocking` 没有 `Jobs`，不能构造 `commands::Context` | v1 不执行 native command；不要硬造 Context |
| `Editor.tree` 与 `LayoutTree` 双结构 | window 从 `Editor.tree`；pane 从 `LayoutTree`；关系 join；明确未认领 View 语义 |
| `EditorView` 一次渲染多个 View，`claimed_views` 复杂 | `window.pane_id` 允许 null；pane 仅 BufferLeaf 有 view_id；测试覆盖 |
| slotmap ID 复用 / stale | `ViewId` 用 raw FFI（含版本）；buffer/pane 单调；ObjectRegistry generation |
| boa 单借用 / 重入 panic | 所有写操作排队；JS 不在 Rust 回调里重入 engine；异步 resolve 后再 pump |
| 每帧 JSON 解析成本 | `snapshot_epoch` + 懒 reconcile；窗口缓存可后续按 dirty 优化；测量 |
| 全量文本读取成本 | 异步 + range + 1 MiB 上限；不把 text 放每帧快照 |
| keymap owner 私有 / trie 复杂 | 在 `keymap.rs` 内加 `dump_entries`；只读快照；不暴露 `KeyTrie` |
| API 漂移 | `api-check` + `helix.d.ts` + docs + capability checkpoints |
| var 泄漏 | owner 记录；对象 close / plugin unload 清理；tombstone 上限 |
| native command override 期望落空 | 文档明确 v1 不支持；后续 `CommandRegistry` 包装层 |
| `window` 命名与 `View` 混淆 | 文档和类型注释强制映射；JS 用 `window`，Rust 用 `View` |

---

## 11. 验收标准

### v1（Phase 0–2）

- [ ] `helix.objects.kinds/list/get/current/describe/alive/relations` 可用。
- [ ] `helix.buffer.ref/current_ref/describe` 可用，旧 API 不变。
- [ ] `helix.window.list/current/get/ref/describe/focus/set_buffer/selection` 可用。
- [ ] `helix.pane.ref/describe` 可用，`pane.list` 增加 `view_id/buffer_id`。
- [ ] tiled / float / stack / minimized / rail / group / terminal / panel / EditorView 关系正确。
- [ ] 关闭对象后 ref stale，错误清晰，不 panic。
- [ ] 没有 JS 进入每帧渲染路径。
- [ ] `cargo fmt`、`clippy -D warnings`、`cargo test -p helix-js`、`cargo test --workspace --lib`、`cargo integration-test`、`api-check`、`tsc`、`docgen` 全绿。
- [ ] 新增测试覆盖对象身份、关系、stale、布局形态。

### 全阶段

- [ ] command / keymap / var 接入同一 `ObjectRef` / registry 体系。
- [ ] `helix.d.ts`、`docs/api/objects.md`、`docs/README.md` 更新。
- [ ] `cargo xtask api-check` 计数更新并通过。
- [ ] 无 `CHANGELOG.md`、`runtime/` 已安装副本改动。
- [ ] 有对象读取路径的基准数据；无每帧解析回归。

---

## 12. 默认决策与待确认项

已定的默认：

1. JS 侧用 `window` 命名，内部映射 `View`。
2. `pane` 包含 leaf 和 group；`pane.kind` 区分具体组件。
3. `window.pane_id` 允许 `null`；`pane.view_id` 仅 BufferLeaf 有值。
4. v1 不执行 native command；`command.run` 只跑 JS command。
5. keymap `layers` 只是 owner 元数据，不是真正的覆盖栈。
6. var 是 JS 层变量，不映射 Rust `Config`。
7. `buffer.text` 异步、字符偏移、单次 1 MiB。
8. `object-change` 事件延后到 Phase 5/6。

待确认（可在实现前拍板）：

- `buffer.list()` 是否加 `line_count`？默认不加（成本高）。
- `window` 快照每帧写还是按 dirty 写？默认先每帧写，测量后优化。
- `command.override` 是否 v1 就做 JS-only？默认是。
- `var` 是否需要 `global` 以外的隐式继承？默认不继承，显式 scope。
- `keymap.lookup` 的 key 字符串格式是否与 `:keys` 完全一致？默认使用 canonical 格式并写进文档。

---

## 13. 提交建议

每个 Phase 至少一个独立 commit，遵循 `docs/architecture-audit.md`：

1. `feat(js): add object refs and registry`
2. `feat(js): expose buffer handles`
3. `feat(term): serialize windows and pane relations`
4. `feat(js): add window and pane handle APIs`
5. `feat(js): add command registry facade`
6. `feat(js): add keymap snapshot API`
7. `feat(js): add scoped vars`
8. `docs(js): document unified object model`

每个 commit 前跑：

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --features integration -- -D warnings
cargo test -p helix-js
cargo xtask api-check
```

涉及 integration 的 commit 再加：

```bash
cargo test -p helix-term --features integration --test integration objects
```

---

## 14. 与后续能力的关系

这个对象模型是以下能力的前置：

- 通用 `helix.register_view({ render, onKey, onMouse })`；
- `term.cells` / `term.render` 终端自绘；
- buffer-local 装饰、诊断、折叠的统一访问；
- command advice / wrapper；
- 真正的 keymap layer 与 buffer-local keymap；
- 插件之间的对象级协作（传递 ref，而不是传裸 ID）。

v1 先把 **身份、关系、读取、受控写入** 做稳，不急着扩大 API 面。对象模型稳定后，终端 grid 和通用 view 才有可靠的挂载点。
