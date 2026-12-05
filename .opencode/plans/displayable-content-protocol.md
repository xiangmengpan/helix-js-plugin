# 通用可显示对象协议（Displayable / PaneContent）

> 状态：设计稿，未开始实现。  
> 前置：先完成 `pane-mode-consolidation` Phase 4 的收尾（3 个仍用 `<C-p>r` 的旧测试）。  
> 目标：把「布局槽位（pane）」和「显示内容（content）」拆开，让 editor、terminal、filetree、picker、插件面板都能作为同一种可显示对象被 `C-p` 管理；不要求它们都变成 Document，也不要求 v1 达到 Emacs 的 buffer 语义。

---

## 1. 背景

### 1.1 现状不是 Emacs 模型

当前三个核心概念：

| 概念 | 当前实现 | 说明 |
|---|---|---|
| buffer | `Document` / `DocumentId` | 文本、rope、选区、语法、LSP、undo、路径；`Editor.documents` 的顺序就是 bufferline |
| window | `View` / `ViewId` | 绑定一个 `DocumentId` 的编辑视口；area、jumps、gutters；每个 View 的 selection 存在 `Document.selections` 里 |
| pane | `LayoutTree` 的 leaf / group id | 布局槽位；叶子内容是一个 `Box<dyn Component>` |

`Component` 只提供：

```rust
trait Component {
    fn handle_event(...) -> EventResult;
    fn render(...);
    fn cursor(...);
    fn type_name(...);
    fn key_scope(...);
}
```

它没有统一的：

- 内容身份（content id）
- 生命周期（关闭 pane vs 销毁内容）
- 标题/能力声明
- 焦点/失焦回调
- 隐藏与恢复
- “这个 pane 现在显示的是什么”的稳定查询

### 1.2 所有窗格并不是一种对象

- `BufferLeaf { view_id }` 最接近 Emacs window：一个叶子显示一个 View。
- `EditorView` 是 leaf 0 的特殊组件，会渲染所有未被 `BufferLeaf` 认领的 View。
- terminal、plugin panel、picker、popup 都是特殊 `Component`，不是 Document。
- `pane.view_id` 只有 `BufferLeaf` 有；主 `EditorView`、终端、面板为 null。
- `C-p` 已经能对所有布局叶子做聚焦、分屏、交换、缩放、浮动、堆叠，但**不能替换内容、隐藏内容、把隐藏内容放回来**。

所以用户看到的是「pane 能控制几何」，但不是「pane 能控制内容」。

### 1.3 用户目标

> terminal、filetree 之类的都能在同一种组件下，通过 `C-p` 控制，类似 Emacs。

准确说，目标不是把 terminal 变成文本 buffer，而是：

1. 所有可显示内容实现同一个协议；
2. pane 是通用显示槽；
3. `C-p` 能切换/隐藏/恢复内容；
4. terminal/filetree 关闭 pane 后内容仍可保留；
5. 以后可以在此基础上再做 `BufferLike`（文本、major mode、buffer-local 变量/keymap）。

---

## 2. 目标与非目标

### 2.1 目标（v1）

- 引入 `ContentId`，与 `PaneId` 分离。
- 引入 `Displayable: Component` 协议。
- `ContentRegistry` 管理内容，`LayoutTree` 管理 pane 到 content 的映射。
- 支持：
  - `C-p b` 把 buffer 放进当前 pane；
  - `C-p c` 打开内容菜单，切换当前 pane 的内容；
  - `C-p t` 在当前 pane 新建/切换 terminal；
  - `C-p g` 在当前 pane 打开 filetree 面板；
  - `C-p x` 关闭 pane（持久内容保留）；
  - `C-p X` 销毁当前内容。
- 隐藏内容可被重新挂到任意 pane。
- 焦点切换时调用 `on_focus` / `on_blur`，且只调用一次。
- 现有布局算法、终端、面板、rail、float、stack、JS `pane.*` API 不回归。
- 不把 JS 放进每帧渲染路径。

### 2.2 非目标（v1）

- 不把 terminal/filetree 变成 `Document`。
- 不实现 Emacs 的 major/minor mode、buffer-local 变量/keymap。
- 不实现一个 buffer 同时显示在多个 pane（content 共享）。
- 不实现跨进程/跨 session 的内容恢复。
- 不改布局树的分割算法。
- 不重写 `EditorView` 的多 View 渲染模型（Phase C 再收口）。
- 不暴露裸 `Document` / `Rope` / `KeyTrie`。

---

## 3. 术语

| 名称 | 含义 |
|---|---|
| `PaneId` | 布局槽位 id。仍是 `LayoutNode::Leaf` 的 id；group 也使用同一号段 |
| `ContentId` | 内容 id。独立单调递增，与 pane id 不共享 |
| `ContentKind` | `editor` / `buffer` / `terminal` / `panel` / `picker` / `custom` |
| `Displayable` | 所有 pane 内容的统一协议，扩展 `Component` |
| `ContentCaps` | 内容能力位：可编辑、可滚动、可搜索、可关闭、可持久、可分裂 |
| `ContentRegistry` | 内容表：`ContentId -> ContentEntry`，包含隐藏内容 |
| `BufferLike` | Phase D 的可选文本接口，不等于 `Document` 本体 |

---

## 4. 目标模型

```text
Compositor
  ├─ layers: Vec<Box<dyn Component>>         # popup/picker/menu，仍是瞬态层
  └─ main_tree: LayoutTree
        ├─ root: LayoutNode                  # Leaf { pane_id } / Split
        ├─ pane_content: HashMap<PaneId, ContentId>
        └─ contents: ContentRegistry
              ├─ ContentId -> ContentEntry
              │     ├─ kind
              │     ├─ title
              │     ├─ caps
              │     └─ display: Box<dyn Displayable>
              └─ 隐藏内容仍在这里，只是没有 pane 指向它
```

关键不变量：

1. 一个 pane 最多挂一个 content。
2. 一个 content 在 v1 最多挂一个 pane（不做共享）。
3. pane 关闭不等于 content 销毁；是否销毁由 `CloseOutcome` 与用户命令决定。
4. `LayoutNode::Leaf` 的 id 永远是 `PaneId`，不是 content id。
5. 所有内容操作都经过 `Compositor`/`ContentRegistry`，不允许 UI 组件直接改布局树。

---

## 5. 协议设计

### 5.1 `ContentId`

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentId(u64);
```

- 由 `ContentRegistry::next_id` 单调分配。
- 不复用；关闭后 id 作废。
- JS 侧引用带 `gen` 时，由 registry 维护 generation；v1 可先只暴露 `id`，Phase C 再补 stale 检测。

### 5.2 `Displayable`

放在新文件：

```text
helix-term/src/ui/displayable.rs
```

```rust
pub trait Displayable: Component {
    fn kind(&self) -> ContentKind;
    fn title(&self) -> std::borrow::Cow<'_, str>;
    fn capabilities(&self) -> ContentCaps;

    /// 内容被挂到新的 pane / 成为焦点时调用一次。
    fn on_focus(&mut self, _cx: &mut Context) {}

    /// 内容失去焦点 / pane 被隐藏时调用一次。
    fn on_blur(&mut self, _cx: &mut Context) {}

    /// 用户要求销毁内容；返回是否允许、是否需要先保存。
    fn close(&mut self, _reason: CloseReason) -> CloseOutcome {
        CloseOutcome::Destroy
    }

    /// Phase D：只有文本类内容实现。
    fn as_buffer_like(&mut self) -> Option<&mut dyn BufferLike> {
        None
    }
}
```

`Displayable` 不自己保存 `ContentId`；id 在 `ContentEntry` 上，避免每个组件重复字段。

### 5.3 `ContentCaps`

```rust
bitflags::bitflags! {
    pub struct ContentCaps: u16 {
        const EDITABLE   = 1 << 0;
        const SCROLLABLE = 1 << 1;
        const SEARCHABLE = 1 << 2;
        const CLOSABLE   = 1 << 3;
        const PERSISTENT = 1 << 4; // 关闭 pane 后保留内容
        const SPLITTABLE = 1 << 5;
    }
}
```

用途：

- `C-p c` 菜单只列出可切换的内容；
- `C-p x` 对 `PERSISTENT` 内容只隐藏，不销毁；
- `C-p X` 对不可关闭内容给错误；
- picker/搜索/滚动命令可按能力降级，而不是靠 `type_name()` 字符串判断。

### 5.4 `ContentEntry`

```rust
pub struct ContentEntry {
    pub id: ContentId,
    pub kind: ContentKind,
    pub title: String,
    pub caps: ContentCaps,
    pub owner: Option<String>, // 插件 owner；卸载时清理
    pub alive: bool,
    pub display: Box<dyn Displayable>,
}
```

`title` 在内容创建/标题变化时更新；不要每帧向组件查询字符串。

### 5.5 `ContentRegistry`

```rust
#[derive(Default)]
pub struct ContentRegistry {
    entries: HashMap<ContentId, ContentEntry>,
    next_id: u64,
    next_generation: u64,
}
```

方法：

- `insert(display, kind, title, caps, owner) -> ContentId`
- `get(id) -> Option<&ContentEntry>`
- `get_mut(id) -> Option<&mut ContentEntry>`
- `remove(id) -> Option<ContentEntry>`
- `list() -> Vec<ContentId>`
- `hidden() -> Vec<ContentId>`（没有 pane 指向的）
- `attach(pane, content)` / `detach(pane)` 由 `LayoutTree` 调
- `remove_owner(owner)`（插件卸载）
- `mark_alive` / `generation`

### 5.6 可选 `BufferLike`（Phase D）

```rust
pub trait BufferLike {
    fn buffer_id(&self) -> DocumentId;
    fn text(&self) -> &Rope;          // 只在内部使用，不暴露给 JS
    fn mode(&self) -> Mode;
    fn set_selection(...);
    fn local_var(...);
}
```

v1 不实现。先把 `as_buffer_like()` 留在协议里，避免以后大改 trait。

---

## 6. 布局树改造

### 6.1 现状

```rust
pub struct LayoutTree {
    root: LayoutNode,
    components: HashMap<u64, Box<dyn Component>>,
    active: u64,
    ...
}
```

大量方法假设：

```text
leaf id == components key
```

例如：

- `split_side_ratio` 检查 `components.contains_key(&id)`；
- `remove(id)` 删除 `components[id]`；
- `draw_leaves` 直接用 `components.get_mut(&id)`；
- `find_component` / `active_component` 按 leaf id 查找；
- `component_kind_of(id)` 直接读 `components[id]`。

### 6.2 目标结构

```rust
pub struct LayoutTree {
    root: LayoutNode,
    pane_content: HashMap<u64, ContentId>,
    contents: ContentRegistry,
    active: u64,
    ...
}
```

`LayoutNode::Leaf { id }` 不变，`id` 仍是 `PaneId`。

新增内部 helper：

```rust
fn content_of(&self, pane: u64) -> Option<ContentId>;
fn display_of(&self, pane: u64) -> Option<&dyn Displayable>;
fn display_of_mut(&mut self, pane: u64) -> Option<&mut dyn Displayable>;
fn content_entry(&self, pane: u64) -> Option<&ContentEntry>;
```

所有原来的 `components.get(&pane_id)` 改成：

```rust
self.content_of(pane_id)
    .and_then(|cid| self.contents.get(cid))
```

### 6.3 为什么 registry 放在 `LayoutTree` 里

备选方案是放在 `Compositor`，但那样：

- `LayoutTree::render` / `handle_event` / `cursor` / `find_component` 都要多传一个 registry 参数；
- 大量调用点要改；
- pane 与 content 的映射和布局树强相关，放一起更容易保证不变量。

v1 先放在 `LayoutTree` 内部。等 Phase C 需要跨 pane/隐藏内容查询时，再抽成 `ContentRegistry` 独立字段或独立服务；接口不变。

### 6.4 兼容层

为了减少一次大改的风险，Phase A 可以先加：

```rust
impl LayoutTree {
    fn display(&self, pane: u64) -> Option<&dyn Component> // 旧接口
}
```

内部仍走 `pane_content + contents`，但外部调用先不改。Phase B 再把调用点逐个改为 `Displayable`。

---

## 7. 生命周期

### 7.1 关闭语义

```rust
pub enum CloseReason {
    User,
    PaneClosed,
    PluginUnload,
    Shutdown,
}

pub enum CloseOutcome {
    Destroy,
    Hide,       // 内容保留，pane 可关闭
    Keep,       // 不能关闭，给用户错误
}
```

规则：

| 操作 | pane | content |
|---|---|---|
| `C-p x` 关闭 pane | 删除 leaf/group 引用 | `PERSISTENT` => 隐藏；否则销毁 |
| `C-p X` 销毁内容 | 若当前 pane 显示它，pane 关闭或回退到空内容 | 调 `close(User)`，按 `CloseOutcome` |
| 关闭 buffer 文件 | 相关 BufferLeaf 关闭 | `Document` 按现有 buffer 关闭逻辑 |
| 关闭 terminal pane | pane 删除 | 默认 terminal `PERSISTENT`，pty 保留，可重新挂回 |
| 插件卸载 | 该插件 owner 的 content 全部销毁 | `PluginUnload` |

### 7.2 空 pane

v1 允许 pane 暂时没有内容（例如 `C-p X` 后）：

```text
Pane 内容为空 => 背景 + 标题栏 "empty"
```

或者回退到当前 buffer。实施时二选一，推荐：

- 当前 pane 销毁内容后，如果还有 buffer，自动挂当前 buffer；
- 没有 buffer 才显示 empty。

### 7.3 隐藏内容恢复

`C-p c` 菜单列出：

- 当前可见内容；
- 隐藏内容（标记 `hidden`）；
- 可选：全局 buffer 列表；
- 可选：新建 terminal/filetree。

选择后 `pane.set_content(pane, content_id)`。隐藏内容重新挂载时调用 `on_focus`，不重建 pty/面板状态。

---

## 8. 输入与渲染

### 8.1 输入顺序

`Compositor::handle_event` 保持一个决策点，顺序固定：

```text
macro recording
  → pane labels（avy）
  → pane mode / prefix
  → Locked 直通
  → 插件层 key_scope
  → 当前内容的 key_scope / handle_event
  → EditorView 兜底
```

`Displayable` 不直接决定 pane 模式；pane 模式仍由 `PaneMode`/`PanePrefix` 管理。

### 8.2 焦点

新增：

```rust
Compositor::set_active_pane(pane, cx)
```

负责：

1. `main_tree.focus(pane)`；
2. 旧 content `on_blur`；
3. 新 content `on_focus`；
4. `sync_editor_focus`；
5. `sync_layout_cache`；
6. 发布 `content-focus` / `pane-focus` 事件。

禁止在 render 里触发 `on_focus`/`on_blur`。

### 8.3 渲染

`LayoutTree::render` 的每个 leaf：

```rust
let entry = self.contents.get_mut(cid)?;
entry.display.render(area, surface, cx);
```

- 内容自己的标题栏/边框仍由组件画（terminal 保持现状）。
- `title` 只用于 tab/内容菜单/JS，不强制每帧画。
- 隐藏内容不渲染、不接收事件。

### 8.4 JS 每帧路径

- 不新增每帧 JS 调用。
- 内容列表、pane→content 映射按现有 `sync_panes_cache` 的脏标记方式更新。
- 只有 JS 主动查询时才解析快照。

---

## 9. `C-p` 用户体验

在现有 Pane 键位基础上增加：

| 键 | 行为 |
|---|---|
| `b` | 当前 pane 切换到 buffer（打开 buffer picker） |
| `c` | 内容菜单：当前/隐藏/新建 |
| `t` | 当前 pane 新建 terminal，或切到已有 terminal |
| `g` | 当前 pane 打开 filetree 面板 |
| `x` | 关闭 pane；持久内容保留为 hidden |
| `X` | 销毁当前内容；pane 回退/关闭 |
| `o` | 可选：把当前内容移到新 pane（Phase C） |

保留：

```text
hjkl        focus
H J K L     swap / float nudge
n d v D R   split
T           full-width terminal（现有）
f z w e i s p P Tab = a
```

### 9.1 leaf 0 的特殊性

v1 保留：

- `EditorView` 仍是 leaf 0；
- 它仍是“未认领 View 的默认渲染器”；
- `pane.content` 对 leaf 0 返回 `editor` 内容；
- 不把 leaf 0 改造成普通 `BufferLeaf`。

Phase C 再决定：

- 是否让 `EditorView` 变成 `ContentKind::Editor` 的普通 content；
- 是否让每个 View 强制有独立 BufferLeaf；
- 是否移除 `claimed_views`。

### 9.2 rail/filetree

- rail 仍是特殊布局节点，不参与 split/swap/minimize。
- filetree 作为 `ContentKind::Panel`，可以挂在 rail 或普通 pane。
- `C-p g` 在普通 pane 打开 filetree，不强制把它变成 rail。

---

## 10. JS/API

### 10.1 读

```js
helix.pane.content(paneRef?)        // { id, kind, title, caps, hidden } | null
helix.content.list(options?)        // 可见 + 隐藏
helix.content.get(contentRef)
helix.content.describe(contentRef)
```

`pane.list()` 增加可选字段：

```json
{
  "content_id": 12,
  "content_kind": "terminal",
  "title": "zsh",
  "caps": ["scrollable", "persistent", "closable"]
}
```

### 10.2 写

```js
helix.content.create({ kind, title?, ... })   // 高级
helix.content.close(contentRef, { force? })
helix.pane.set_content(paneRef, contentRef)
helix.pane.open_content(paneRef, {
  kind: "terminal" | "buffer" | "panel",
  ...
})
```

所有写操作走 `UiRequest`，在主线程应用；不在 JS 里直接改 `LayoutTree`。

### 10.3 事件

- `content-open`
- `content-close`
- `content-focus`
- `content-blur`
- `pane-content-change`

事件负载：`content_id`、`kind`、`pane_id`、`title`。

### 10.4 对象模型

Phase C 可以给 `ObjectKind` 增加 `content`：

```text
{ kind: "content", id: <content id>, gen: <generation> }
```

v1 先不做 stale/content ref，避免 API 面积过早扩大。

---

## 11. 文件级改动

| 文件/目录 | 改动 |
|---|---|
| `helix-term/src/ui/displayable.rs` | 新增 `Displayable`、`ContentKind`、`ContentCaps`、`CloseReason`、`CloseOutcome` |
| `helix-term/src/ui/content.rs` | 新增 `ContentId`、`ContentEntry`、`ContentRegistry` |
| `helix-term/src/ui/layout.rs` | `components` → `pane_content + contents`；所有 leaf/component 查询走 helper；split/remove/render/handle_event/cursor/dump 适配 |
| `helix-term/src/compositor.rs` | `set_active_pane`、内容菜单命令、`C-p` 新键、JS 快照、焦点回调、`sync_panes_cache` 字段 |
| `helix-term/src/ui/editor.rs` | `EditorView` 实现 `Displayable`（Phase A 先 `kind=editor/caps=EDITABLE`） |
| `helix-term/src/ui/buffer_leaf.rs` | 实现 `Displayable`（`kind=buffer`，`BufferLike` Phase D） |
| `helix-term/src/ui/plugin_terminal.rs` | 实现 `Displayable`（`kind=terminal`，`PERSISTENT/SCROLLABLE`） |
| `helix-term/src/ui/plugin_panel.rs` | 实现 `Displayable`（`kind=panel`，owner/close 语义） |
| `helix-term/src/ui/picker.rs` / `menu.rs` | 内容菜单可复用现有 picker/menu；不新增 UI 框架 |
| `helix-term/src/commands/typed/ui_requests/` | 新增 content/pane content 请求处理 |
| `helix-js/src/api.rs` | 新 API 行；capability 检查 |
| `helix-js/src/layout_api.rs` / `state.rs` | `pane.content`、`content.*` 快照/请求 |
| `plugins/helix.d.ts` | `ContentInfo`、`ContentRef`、`pane.content`、`content.*` |
| `docs/api/terminal-layout.md` | pane/content 模型、`C-p` 新键 |
| `docs/plugin-api.md` | 内容 API 与生命周期 |
| `docs/architecture.md` | 组件/内容/布局层说明 |
| `helix-term/tests/test/pane_modes.rs` | 内容切换、隐藏恢复、关闭语义 |
| `helix-term/tests/test/content.rs` | 新增集成模块，并在 `integration.rs` 注册 |

---

## 12. 实施阶段

### Phase 0：先收尾 pane Phase 4（0.5 天）

当前 `cargo integration-test` 有 7 个失败，其中 3 个是测试仍用旧键：

- `window_mode::window_mode_creates_splits_v_s_n`（`helix-term/tests/test/window_mode.rs:386`）
- `window_rail::open_panel_left_registers_full_height_rail`（`window_rail.rs:44`）
- `window_rail::rail_focus_enter_leave_and_split_stays_in_main`（`window_rail.rs:100`）

把 `<C-p>r` 改为 `<C-p>v`，不涉及实现变更。

预期：

- 506 / 510 通过；
- 仍保留 4 个既存失败：
  - `plugin_input_multiline_enter_newline_and_line_move`
  - `server_arsenal_batch_two_installs`
  - `server_arsenal_ui_smoke`
  - `server_arsenal_wide_desc_truncated_inside_frame`

完成后提交 `test(pane): 更新垂直分屏旧键`，并更新 pane Phase 4 计划状态。

### Phase A：协议影子层（1–2 天）

目标：**零行为变化**。

- 新增 `Displayable` / `ContentId` / `ContentEntry` / `ContentRegistry`。
- `LayoutTree` 内部同时维护：
  - 旧 `components`（过渡）；
  - 新 `pane_content + contents`；
  - 所有插入/移除在两个结构里同步。
- `EditorView`、`BufferLeaf`、`PluginTerminal`、`PluginPanel` 实现 `Displayable`。
- `Component` 仍是实际渲染/事件接口；`Displayable` 只是超集。
- 不加 `C-p` 新键，不改 JS。
- 测试：
  - registry 插入/移除/id 单调；
  - layout split/remove 后 pane→content 关系正确；
  - 现有 `pane_modes`、`window_mode`、`window_rail`、终端/面板测试全绿。

验收：`cargo test --workspace --lib` 与现有集成测试不回归。

### Phase B：真正拆 id + 内容切换（2–3 天）

目标：用户可见的 content 能力。

- 删除旧 `components`，全部走 `pane_content + contents`。
- `LayoutTree::split` 改为接收 `Box<dyn Displayable>`，创建新 `ContentId`。
- 新增：
  - `pane.set_content`
  - `content.attach/detach`
  - `content.hidden`
  - `C-p c` 内容菜单
  - `C-p b` buffer 到当前 pane
  - `C-p t` terminal 到当前 pane
  - `C-p g` filetree 到当前 pane
  - `C-p x` 隐藏/关闭 pane
  - `C-p X` 销毁内容
- 焦点切换调用 `on_focus`/`on_blur`。
- terminal 默认 `PERSISTENT`；panel 由插件声明；buffer 默认非持久。
- 测试：
  - `C-p b` 替换当前 pane 内容，旧 buffer 不丢；
  - `C-p t` 建 terminal，`C-p x` 后 terminal 隐藏，`C-p c` 恢复；
  - `C-p X` 销毁 terminal，pty 退出；
  - 关闭 filetree pane 后内容隐藏，重新打开恢复；
  - 关闭最后一个 pane 的边界行为。

### Phase C：leaf 0 / rail / JS 统一（2 天）

- `EditorView` 作为 `ContentKind::Editor` 的普通 content（或保留 leaf 0 但暴露统一 content id）。
- `claimed_views` 与 `BufferLeaf` 的边界整理。
- rail 内容也走 `Displayable`，但布局仍特殊。
- JS：
  - `pane.content`
  - `content.list/get/describe/close`
  - `pane.set_content`
  - `content-*` 事件
  - `pane.list()` 增加 content 字段
- d.ts/docs/api-check/tsc。
- 测试：JS 读取内容、切换、隐藏、关闭；`pane.list` 兼容旧字段。

### Phase D：可选 `BufferLike`（后续）

- `BufferLeaf`/`EditorView` 实现 `as_buffer_like`。
- 文本、mode、local vars/keymap 的公共接口。
- 这一步才接近 Emacs 的“任何东西都是 buffer”；v1 不承诺。

---

## 13. 测试计划

### 13.1 单元

- `ContentRegistry`：
  - id 单调、不复用；
  - insert/get/remove；
  - hidden 列表；
  - owner 清理；
  - generation/stale。
- `LayoutTree`：
  - split 后 pane→content 映射；
  - remove pane 不删 content；
  - `remove_content` 清理映射；
  - zoom/minimized/float/stack 下内容仍正确；
  - dump/restore 不丢 content（v1 可只恢复可见内容，隐藏内容不跨 session）。
- `Displayable`：
  - caps 判定；
  - `close` 返回 `Destroy/Hide/Keep`；
  - `on_focus/on_blur` 只调用一次。

### 13.2 集成

新增 `helix-term/tests/test/content.rs`，并在 `helix-term/tests/integration.rs` 注册：

- `content_switch_buffer_terminal_and_panel`
- `content_hidden_terminal_survives_pane_close`
- `content_kill_terminal_stops_pty`
- `content_menu_lists_hidden_and_visible`
- `content_focus_callbacks_once`
- `content_pane_snapshot_includes_ids`
- `content_leaf0_and_bufferleaf_compat`

保留并回归：

- `pane_modes` 25 tests
- `window_mode`
- `window_rail`
- `plugin_terminal_modes`
- `plugin_panel`
- `layout` unit tests

### 13.3 命令

```bash
cargo test -p helix-term --lib content
cargo test -p helix-term --lib layout
cargo test -p helix-term --features integration --test integration content
cargo test -p helix-term --features integration --test integration pane_modes
cargo test --workspace --lib
cargo fmt --all --check
cargo clippy -p helix-term -p helix-js --lib -- -D warnings
cargo xtask api-check   # Phase C
npx --yes -p typescript@5.6.3 tsc --noEmit -p plugins/jsconfig.json  # Phase C
```

完整 `cargo integration-test` 在 Phase B/C 边界跑；已知 4 个既存失败单独记录，不混入新回归。

---

## 14. 风险

| 风险 | 处理 |
|---|---|
| `LayoutTree` 所有方法假设 leaf id == component id | Phase A 先双写影子结构，Phase B 一次性切换；每次只改一个方法组 |
| 借用冲突：同时拿 `pane_content` 与 `contents` | 用 `content_of` 先取 Copy 的 `ContentId`，再取 entry；避免长借用 |
| 焦点/失焦重复调用 | 只在 `set_active_pane` 的边沿调用；render 不触发 |
| 关闭 pane 误杀 terminal/pty | `PERSISTENT` + `CloseOutcome::Hide`；先写测试再改 |
| 隐藏内容泄漏 | registry 有 owner、close、shutdown 清理；插件卸载批量删除 |
| leaf 0 / claimed_views 复杂 | v1 保留 leaf 0 特殊；Phase C 再动 |
| JS API 面积过大 | Phase C 才加 content API；先快照字段，后写操作 |
| 每帧 JS | content/pane 快照沿用脏标记，不在 render 里调 JS |
| 布局 dump/restore 兼容 | v1 只恢复可见 content；隐藏内容恢复留到后续 |
| 与 pane Phase 4 未收尾叠加 | Phase 0 先修 3 个旧键测试并提交 |

---

## 15. 验收标准

### Phase A

- 所有现有测试不回归。
- `Displayable` 已由 editor/buffer/terminal/panel 实现。
- pane→content 映射在 split/remove/float/stack/minimize 下正确。

### Phase B（v1 用户可见）

- `C-p c` 能看到并切换当前/隐藏内容。
- `C-p b` 把 buffer 放进当前 pane。
- `C-p t` 在当前 pane 打开 terminal。
- `C-p g` 在当前 pane 打开 filetree。
- `C-p x` 关闭 pane 后 terminal/filetree 可恢复。
- `C-p X` 销毁内容，pty 正确退出。
- 焦点切换 `on_focus/on_blur` 各一次。
- 现有 `pane.*`、布局、终端、面板测试全绿。

### Phase C

- JS 能查询 pane 当前内容、列出/关闭内容、切换内容。
- `pane.list()` 新增字段不破坏旧消费者。
- API 检查、d.ts、docs、tsc 全绿。
- 完整集成测试除 4 个已知既存失败外无新增失败。

---

## 16. 待定决策（推荐值）

1. **leaf 0 是否立即改造？**  
   推荐：不。Phase A/B 保留特殊，Phase C 再统一。

2. **内容是否可跨 pane 共享？**  
   推荐：v1 不共享；一个 content 最多一个 pane。

3. **`C-p x` 关闭 terminal pane 是否杀 pty？**  
   推荐：不杀。terminal 默认 `PERSISTENT`，`C-p X` 才杀。

4. **`C-p c` 菜单用原生 picker 还是插件？**  
   推荐：原生 picker，保证无 JS 也能用；插件只做扩展。

5. **隐藏内容是否跨 session 恢复？**  
   推荐：v1 不恢复；只保证同进程内隐藏/恢复。

6. **是否现在加入 `content` 到统一对象模型？**  
   推荐：Phase C 再加；v1 只在 `pane.list()` 暴露 content 字段。

---

## 17. 结论

当前 Helix 的 pane 已经是「布局槽位」，但内容仍是异构 `Component`；它像 Emacs 的 window 布局，却不像 Emacs 的通用 buffer 显示模型。

本计划的核心不是把 terminal 变成 Document，而是：

> **Pane 负责“在哪里显示”，Displayable 负责“显示什么”，ContentRegistry 负责“内容还活着”。**

先做 Phase A（影子协议）和 Phase B（内容切换/隐藏/恢复），就能让 terminal、filetree、buffer 在同一个 `C-p` 体系下工作；`BufferLike` 与真正的 Emacs buffer 语义留到后续。
