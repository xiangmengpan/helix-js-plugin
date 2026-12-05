# 通用可显示对象协议（Displayable / PaneContent）

> 状态：Phase A 已完成（影子协议，验证通过）；Phase B 已完成（内容表、provider、内容菜单）；Phase C 已完成（JS 内容 API、内容事件、`content` 对象 kind，验证通过）；Phase D 已实现 v1 与扩展（BufferLike 身份、EditorView 动态身份、content 变量作用域、`pane.set_buffer`、隐藏内容描述符跨重启恢复）；完整文本/mode/keymap 语义仍未做。
> 前置：先完成 `pane-mode-consolidation` Phase 4 的收尾（3 个仍用 `<C-p>r` 的旧测试）。  
> 目标：把「布局槽位（pane）」和「显示内容（content）」拆开，让 editor、terminal、filetree、picker、插件面板都能作为同一种可显示对象被 `C-p` 管理；不要求它们都变成 Document，也不要求 v1 达到 Emacs 的 buffer 语义。  
> v2 修订：core 不再硬编码 `C-p g` / `C-p t`；filetree/terminal 由 content provider 注册；明确 `:bc` / `C-p x` / `C-p X` 三层生命周期。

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
- core 只提供通用动作：
  - `C-p b` 把 buffer 放进当前 pane；
  - `C-p c` 打开内容菜单，列出已注册 content provider 与隐藏内容；
  - `C-p x` 关闭 pane（持久内容保留）；
  - `C-p X` 销毁当前内容（buffer 内容拒绝，提示用 `:bc`）。
- terminal/filetree 不作为 core 固定键；由插件通过 `ContentProvider` 注册：
  - provider 可以声明 `defaultKey`（如 `g`），只有插件已加载时才绑定；
  - 未安装/未启用时，菜单不出现、键位不存在、hints 不显示。
- 隐藏内容可被重新挂到任意 pane；buffer 不走隐藏内容菜单，bufferline/buffer picker 是它的规范入口。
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
| `ContentProvider` | 创建某类内容的来源（terminal/filetree/…），由插件注册；不是 core 固定键 |
| `BufferLike` | Phase D 的可选文本接口，不等于 `Document` 本体 |

`ContentKind` 的语义：

| kind | 是什么 | 关闭 pane 后 |
|---|---|---|
| `editor` | leaf 0 的 `EditorView` | 内容保留；由布局重建 |
| `buffer` | `BufferLeaf` 显示的 View；**不是 Document** | Document 保留在 bufferline / buffer picker |
| `terminal` | 原生 pty 终端组件 | 默认 `PERSISTENT`，隐藏；可恢复 |
| `panel` | 插件面板（filetree/arsenal/…） | 由 provider / caps 决定隐藏或销毁 |
| `picker` | 瞬态选择器 | 默认销毁 |
| `custom` | 其他插件内容 | 由 provider 声明 |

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

### 5.6 `ContentProvider`

core 不知道 filetree/terminal 的存在；插件注册 provider：

```rust
pub struct ContentProvider {
    pub id: String,                 // "filetree" / "terminal"
    pub title: String,              // 菜单显示名
    pub kind: ContentKind,
    pub owner: String,              // 插件名；卸载时清理
    pub default_key: Option<char>,  // 可选，Pane 模式动态键
    pub open: Box<dyn Fn(&mut ProviderContext) -> anyhow::Result<ContentId>>,
}
```

规则：

- provider 只在插件成功加载后存在；
- `default_key` 不占用 core 键；与 core 键冲突时拒绝注册并 warning；
- 多个 provider 抢同一个键：后注册者失败，不静默覆盖；
- 用户可以禁用某个 provider 或改键；
- 插件卸载时移除 provider、它创建的隐藏内容、以及动态键；
- core 的 `C-p c` 菜单和 Pane hints 都从 provider registry 动态生成；
- 没有 provider 时不显示对应菜单项/键，不存在“按了 `g` 没反应”的 core 语义。

v1 建议 core 不保留任何 `g`/`t` 固定键；filetree 插件自己声明 `default_key: 'g'`，terminal provider 声明 `default_key: 't'`。如果插件没装，这两个键就不存在。

### 5.7 可选 `BufferLike`（Phase D）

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

| 操作 | 作用域 | pane | content / buffer |
|---|---|---|---|
| `:bc` / `:buffer-close` | buffer / Document | 所有显示它的 pane 都要清理 | `editor.close_document`：彻底关闭 buffer；脏 buffer 默认拒绝，`:bc!` 强关 |
| `C-p x` 关闭 pane | pane / View | 删除当前 leaf/group 引用 | BufferLeaf 只关 View，Document 保留；`PERSISTENT` 的非 buffer 内容隐藏；否则销毁 |
| `C-p X` 销毁内容 | content | 当前 pane 回退到当前 buffer，或变空 | 非 buffer 内容调 `close(User)`；buffer 内容拒绝并提示“关闭 buffer 请用 :bc” |
| 关闭 terminal pane | pane | pane 删除 | terminal 默认 `PERSISTENT`，pty 保留，可重新挂回 |
| 插件卸载 | provider / content | 删除该插件 provider 的动态键 | 该插件 owner 的隐藏内容全部按 `PluginUnload` 销毁 |

关键区别：

- **`:bc` 是 buffer 级**：`buffer_close_by_ids_impl` 调 `editor.close_document(doc_id, force)`，不是关闭 pane。
- **`C-p x` 是 pane / View 级**：`remove_buffer_leaf` 会 `editor.close(view)`；普通文件 buffer 仍留在 bufferline / buffer picker。
- **`C-p X` 是 content 级**：`ContentKind::Buffer` 只是一个显示 View，不是 Document；因此不能通过 `X` “杀 buffer”，应拒绝并引导到 `:bc`。
- 只有“最后一个 View + 未修改 + 无路径 scratch”会在 `C-p x` 时被顺手回收 Document。

### 7.2 空 pane

v1 允许 pane 暂时没有内容（例如 `C-p X` 销毁 terminal 后）：

```text
Pane 内容为空 => 背景 + 标题栏 "empty"
```

推荐行为：

- 当前 pane 销毁非 buffer 内容后，如果还有 buffer，自动挂当前 buffer；
- 没有 buffer 才显示 empty。

### 7.3 隐藏内容恢复

`C-p c` 菜单只列出：

- 当前可见的非 buffer 内容；
- 隐藏的非 buffer 内容（标记 `hidden`）；
- 已注册的 provider（terminal/filetree/custom）。

**buffer 不进入隐藏内容菜单**：

- buffer 的规范列表是 bufferline / buffer picker（`space-b`）；
- 关闭 pane 后的 buffer 仍然在那里；
- 要重新显示 buffer，用 `C-p b`，不是 `C-p c`。

选择内容后 `pane.set_content(pane, content_id)`。隐藏内容重新挂载时调用 `on_focus`，不重建 pty/面板状态。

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

在现有 Pane 键位基础上增加 **core 通用动作**：

| 键 | 行为 |
|---|---|
| `b` | 当前 pane 切换到 buffer（打开 buffer picker） |
| `c` | 内容菜单：当前/隐藏/新建（只列非 buffer 内容与 provider） |
| `x` | 关闭 pane；持久内容保留为 hidden；buffer Document 保留 |
| `X` | 销毁非 buffer 内容；buffer 内容拒绝并提示 `:bc` |
| `o` | 可选：把当前内容移到新 pane（Phase C） |

**不写死 `g` / `t`**：

- filetree 插件注册 provider 时可声明 `default_key: 'g'`；
- terminal provider 可声明 `default_key: 't'`；
- 没装/禁用插件时，对应菜单项和键都不存在；
- `C-p c` 是稳定的通用入口。

保留：

```text
hjkl        focus
H J K L     swap / float nudge
n d v D R   split
f z w e i s p P Tab = a
```

现有 `T`（全宽 terminal）是历史入口，Phase C 应迁到 terminal provider，不再新增同类 core 硬编码。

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
- filetree 通过注册 provider 出现在 `C-p c` 菜单；如果它声明了 `default_key: 'g'`，插件加载后 `g` 才可用。core 不保留 `C-p g` 语义。

---

## 10. JS/API

### 10.1 读

```js
helix.pane.content(paneRef?)
// { content_id, content_kind, title, caps, provider, owner, hidden } | null

helix.content.list(options?)        // 非 buffer 内容：可见 + 隐藏
helix.content.get(contentRef)
helix.content.describe(contentRef)
helix.content.providers()           // [{ id, title, kind, owner, default_key }]
```

`pane.list()` 保留旧字段 `kind`（历史 `type_name` 末段），并增加稳定字段：

```json
{
  "kind": "PluginTerminal",
  "content_id": 12,
  "content_kind": "terminal",
  "title": "zsh",
  "caps": ["scrollable", "persistent", "closable"],
  "provider": "terminal",
  "owner": "terminal"
}
```

说明：

- `kind` 继续保留，避免破坏旧插件；新代码用 `content_kind`。
- `content_kind` 是稳定枚举，不再依赖 Rust 类型名。
- `provider` 是 provider id；buffer/editor 内容为 null。
- `owner` 是插件名；core 内容为 null。

### 10.2 写

```js
helix.content.create({ kind, title?, ... })   // 高级
helix.content.close(contentRef, { force? })
helix.pane.set_content(paneRef, contentRef)
helix.pane.open_content(paneRef, {
  provider: "terminal" | "filetree" | ...,
  title?: string,
})
```

`open_content` 按 provider 查找；provider 不存在时返回明确错误，不静默创建。

### 10.3 provider 注册

```js
const dispose = helix.content.register_provider({
  id: "filetree",
  title: "Filetree",
  kind: "panel",
  defaultKey: "g",       // 可选；不占用 core 键
  open(ctx) {
    // 创建/返回 content；具体 panel 由插件自己构造
  },
});
```

规则：

- 只在插件加载期间注册；`dispose`/插件卸载时自动移除；
- `defaultKey` 冲突时注册失败并 warning；
- `C-p c` 菜单与 Pane hints 动态读取 provider；
- 没有 provider 时，对应键不存在。

所有写操作走 `UiRequest`，在主线程应用；不在 JS 里直接改 `LayoutTree`。

### 10.4 事件

- `content-open`
- `content-close`
- `content-focus`
- `content-blur`
- `pane-content-change`
- `buffer-close`（现有事件；registry 用它清理对应 BufferLeaf content）

事件负载：`content_id`、`kind`、`pane_id`、`title`。

### 10.5 对象模型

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
| `helix-term/src/ui/content.rs` | 新增 `ContentId`、`ContentEntry`、`ContentRegistry`、`ContentProvider` |
| `helix-term/src/ui/content_provider.rs` | 新增 provider 注册表、冲突检测、动态 Pane 键、插件卸载清理 |
| `helix-term/src/ui/layout.rs` | `components` → `pane_content + contents`；所有 leaf/component 查询走 helper；split/remove/render/handle_event/cursor/dump 适配 |
| `helix-term/src/compositor.rs` | `set_active_pane`、内容菜单命令、`C-p` 新键、JS 快照、焦点回调、`sync_panes_cache` 字段 |
| `helix-term/src/ui/editor.rs` | `EditorView` 实现 `Displayable`（Phase A 先 `kind=editor/caps=EDITABLE`） |
| `helix-term/src/ui/buffer_leaf.rs` | 实现 `Displayable`（`kind=buffer`，`BufferLike` Phase D） |
| `helix-term/src/ui/plugin_terminal.rs` | 实现 `Displayable`（`kind=terminal`，`PERSISTENT/SCROLLABLE`） |
| `helix-term/src/ui/plugin_panel.rs` | 实现 `Displayable`（`kind=panel`，owner/close 语义） |
| `helix-term/src/ui/picker.rs` / `menu.rs` | 内容菜单可复用现有 picker/menu；不新增 UI 框架 |
| `helix-term/src/commands/typed/ui_requests/` | 新增 content/pane content 请求处理 |
| `helix-term/src/commands/typed.rs` | `:bc` / `buffer-close` 后清理对应 BufferLeaf content；补 `:pane-close` / `:content-close` 语义 |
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

### Phase 0：先收尾 pane Phase 4（已完成）

已把 3 个仍用旧键的测试 `<C-p>r` 改为 `<C-p>v`：

- `window_mode::window_mode_creates_splits_v_s_n`
- `window_rail::open_panel_left_registers_full_height_rail`
- `window_rail::rail_focus_enter_leave_and_split_stays_in_main`

结果：`cargo integration-test` **506 / 510 通过**；剩余 4 个为既存失败
（`plugin_input_multiline_*`、3 个 `server_arsenal_*`）。pane Phase 4 已完成并提交。

### Phase A：协议影子层（1–2 天）

目标：**零行为变化**。

实现状态：**已完成**（2026-12-05）。

- 新增 `helix-term/src/ui/displayable.rs`：
  `Displayable`、`ContentKind`、`ContentCaps`、`CloseReason`、`CloseOutcome`、`ContentMeta`。
- 新增 `helix-term/src/ui/content.rs`：
  `ContentId`、`ContentEntry`、`ContentRegistry`（单调 id、generation、`hidden`、`remove_owner`）。
- `LayoutTree` 内部同时维护：
  - 旧 `components`（仍是渲染/事件唯一来源）；
  - 新 `pane_content: HashMap<u64, ContentId>` + `contents: ContentRegistry`；
  - `set_editor` / `register_dock_bottom` / `register_rail` / `split_side_ratio` /
    `split_side` / `split_at_group_prealloc` 插入双写；
  - `remove` / `take_rail` / `take_rail_component` 双删；
  - `swap` 交换 pane→content 映射。
- **Phase A 的取舍**：`ContentEntry` 暂不含 `Box<dyn Displayable>`；组件所有权仍在
  `components`，避免双重持有。Phase B 才把组件移入 registry。
- `EditorView`、`BufferLeaf`、`PluginTerminal`、`PluginPanel` 实现 `Displayable`，
  并在 `Component` 增加默认 `as_displayable()`（第三方组件返回 `None` 时按 `Custom` 处理）。
- `Component` 仍是实际渲染/事件接口；`Displayable` 只是元数据超集。
- 不加 `C-p` 新键，不改 JS，不暴露 raw Document/Rope/KeyTrie。
- 测试：
  - `ui::content::tests` 3 项：id 单调不复用、hidden、owner 清理；
  - `ui::layout::tests` 2 项：split/swap/remove 映射；float/minimize 后映射稳定；
  - `ui::displayable::tests` 1 项：四类核心组件 kind/caps。
- 验证：`cargo test --workspace --lib` **1033 passed / 10 ignored**；
  `cargo clippy -p helix-term --lib -- -D warnings`、`cargo fmt --all --check` 通过。
- 全量 `cargo integration-test`：**505 passed / 5 failed / 510 total**（382.73s）。
  - 4 个既存失败与基线一致：`plugin_input_multiline_enter_newline_and_line_move`、
    `server_arsenal_batch_two_installs`、`server_arsenal_ui_smoke`、
    `server_arsenal_wide_desc_truncated_inside_frame`。
  - 第 5 个是并行负载敏感的测试抖动：`harness_util::pump_until_timeout_carries_diagnostics`
    （“缺预算: pump_until 等待期间应用退出”）。单独运行通过，整个 `harness_util`
    模块一起运行 7 项全部通过。
  - 对照运行：跳过上述 4 个既存失败 => **506 passed / 0 failed / 4 filtered out**
    在 154.63s 内完成，`harness_util` 抖动测试在满并行下也通过。
  - 结论：Phase A 无产品行为回归；不宣称全量集成 100% 绿。

### Phase B：真正拆 id + 内容切换（已完成 2026-12-05）

目标：用户可见的 content 能力。

- 删除旧 `components`，全部走 `pane_content + contents`。
- `LayoutTree::split` 改为接收 `Box<dyn Displayable>`，创建新 `ContentId`。
- 新增：
  - `pane.set_content`
  - `content.attach/detach`
  - `content.hidden`
  - `ContentProvider` registry + 动态 Pane 键
  - `C-p c` 内容菜单（只列非 buffer 内容与 provider）
  - `C-p b` buffer 到当前 pane
  - `C-p x` 隐藏/关闭 pane（buffer Document 保留）
  - `C-p X` 销毁非 buffer 内容；buffer 内容拒绝并提示 `:bc`
  - `:pane-close` / `:content-close`（与 `:bc` 区分）
- 焦点切换调用 `on_focus`/`on_blur`。
- terminal 默认 `PERSISTENT`；panel 由插件声明；buffer 默认非持久。
- **不实现 core `C-p t` / `C-p g`**；terminal/filetree 通过 provider 注册，
  只有插件加载时才出现对应菜单项/默认键。
- 测试：
  - `C-p b` 替换当前 pane 内容，旧 buffer 不丢；
  - 没装 filetree：`C-p c` 无 Filetree，`g` 未绑定；
  - 装了 filetree：`C-p c` 出现 Filetree，`g` 可用；
  - terminal provider 建 terminal，`C-p x` 后隐藏，`C-p c` 恢复；
  - `C-p X` 销毁 terminal，pty 退出；
  - `:bc` 关闭 buffer 后，所有显示它的 pane 清理，bufferline 移除；
  - `C-p x` 关闭 buffer pane 后，Document 仍在 bufferline / `space-b`；
  - 关闭最后一个 pane 的边界行为。

**Phase B 实现记录**

- 所有权：`LayoutTree::components` 已删除；`pane_content: HashMap<u64, ContentId>` +
  `contents: ContentRegistry` 成为唯一存储。`ContentEntry` 直接持有
  `Box<dyn Component>`，`ContentRegistry::insert(component)` 从
  `Displayable` 自动推导 kind/title/caps/owner。
- 布局 API：新增 `attach_content` / `detach_content` / `attach_content_id` /
  `replace_content` / `remove_content` / `component` / `component_mut` /
  `pane_of_content` / `insert_content` / `detach_pane`；`remove` 先 detach 再销毁。
  `swap` 只交换 `pane_content` 映射。
- 实际妥协：`LayoutTree::split*` 仍接收 `Box<dyn Component>`，插入时自动生成
  `ContentId`；没有强制改成 `Box<dyn Displayable>`。`Displayable` 通过
  `Component::as_displayable()` 可选暴露，非实现者按 `Custom` 处理。
- Pane 键：`C-p b` 把当前 buffer 放入当前 pane；`C-p c` 内容菜单（隐藏内容、
  可见非 buffer 内容、已注册 provider）；`C-p x` 关闭 pane（buffer 关 View，
  Document 留在 bufferline；持久内容改为隐藏）；`C-p X` 销毁非 buffer 内容，
  buffer 内容拒绝并提示 `:bc` / `:bc!`。`C-p c` 打开菜单时先退出 Pane，
  避免 `Enter`/`Esc` 被 Pane 路由吞掉；持久终端 `x` 隐藏后可从菜单恢复。
- Provider：`helix.content.register_provider/unregister_provider/providers`；
  provider 可声明 `default_key`，core 不硬编码 `g` / `t`。注册时拒绝 core Pane
  键和 provider 间重复键；插件卸载清理 provider。filetree 声明 `g`，terminal
  声明 `t`，都带 `if (helix.content && ...)` 兼容保护。
- 命令：新增 `:pane-close` / `:content-close`，与 `:bc` 语义分离。
- 旧终端测试 `plugin_split_terminal_leaf` / `plugin_terminal_reopen_after_close`
  从 `C-p x` 改为 `C-p X`（新语义：`x` 隐藏持久终端，`X` 销毁）。
- `:bc` / 任意 Document 关闭后，`Application::render` 渲染前调用
  `prune_stale_buffer_contents` 回收所有指向已删除 View 的 BufferLeaf
  （O(pane 数) 的 Rust 检查，不经过 JS）。
- 快照：`pane.list()` 保留旧 `kind`，新增 `content_id` / `content_kind` /
  `title` / `caps` / `provider`。
- 未在 Phase B 完成（明确留到 Phase C）：`pane.set_content`、`content.attach/detach`、
  JS `content.list/get/describe/close`、隐藏内容跨重启恢复、`on_focus`/`on_blur`
  的集中调用、任意内容跨 pane 共享。
- 验证：
  - `cargo test --workspace --lib`：**1034 passed / 10 ignored / 0 failed**。
  - `cargo test -p helix-js`：305 passed / 8 ignored，doc-test 1 passed。
  - `cargo test -p helix-term --features integration --test integration test::content`：
    5 passed（buffer `C-p X` 拒绝、provider 动态键/菜单、无 filetree 时无 core `g`、
    `:bc` 关闭 Document 后回收所有 BufferLeaf 且不留悬空 view、终端 `x` 隐藏后
    通过 `C-p c` 恢复）。
  - `cargo test -p helix-term --features integration --test integration test::pane_modes`：
    25 passed（无回归）。
  - `cargo xtask api-check`：250 成员 / 22 命名空间 / 31 事件；242 个实现函数；
    26 个受保护 API / 3 种能力；runtime 镜像 28 文件一致。
  - `tsc --noEmit -p plugins/jsconfig.json`、`cargo fmt --all --check`、
    `cargo clippy -p helix-js -p helix-term --lib -- -D warnings`、`git diff --check`：
    通过。
- 全量 `cargo integration-test`：**511 passed / 4 failed / 515 total**。4 个失败均为
  既存问题（`plugin_input_multiline` 1 个 + `server_arsenal` 3 个），与内容协议无关；
  5 个 `test::content::*` 全部通过。

### Phase C：leaf 0 / rail / JS 统一（已完成 2026-12-05）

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

**Phase C 实现记录**

- `helix-js/src/types.rs`：`ContentOp::{SetPaneContent, CloseContent}`、
  `ContentOpReq`、`UiRequest::ContentOp`；`ContentEventPayload` /
  `ContentEventData` 与 `EventPayload::ContentEvent`。
- `helix-js/src/content_api.rs`：`pane.content`、`content.list/get/describe/close`、
  `pane.set_content`；从 `panes` 缓存的 `contents` 数组读取，默认排除
  buffer/editor，`includeBuffers:true` 可包含；写操作统一排队 `UiRequest::ContentOp`。
- `helix-term/src/compositor.rs`：`sync_panes_cache` 同时写 `panes` 与 `contents`
  （`id/kind/title/caps/owner/provider/generation/alive/hidden/pane_id`）；
  `set_pane_content` 拒绝跨 pane 共享、保护 buffer/editor 内容，旧持久内容隐藏、
  旧临时内容销毁；`close_content_by_id` 对 buffer 提示 `:bc`、对 editor 拒绝；
  `content-open` / `content-close` / `pane-content-change` 事件在 JS 写入与隐藏恢复路径发射。
- `helix-term/src/commands/typed/ui_requests/content.rs`：新增 `handle_content_op`，
  通过 `job::dispatch_blocking` 落到 compositor。
- `helix-js/src/commands.rs`：事件白名单扩展到 36 个，新增 5 个内容事件；
  `emit_content_event` 公共入口。
- API / 类型 / 文档：`helix.pane.content`、`helix.pane.set_content`、
  `helix.content.list/get/describe/close`；`plugins/helix.d.ts`、`docs/api/content.md`、
  `docs/plugin-api.md` 已同步；`cargo xtask sync-runtime` 已更新运行期 d.ts。
- 测试：`helix-js/src/tests/content_model.rs` 覆盖快照查询与写请求排队；
  `helix-term/tests/test/content.rs` 7 个集成测试，新增
  `js_content_snapshot_and_guarded_writes`、`js_pane_set_content_restores_hidden_terminal`。
- 验证：`cargo test --workspace --lib` **1036 passed / 10 ignored**；
  `cargo test -p helix-js` **307 passed / 8 ignored**；
  `test::content` **7 passed**；`test::pane_modes` **25 passed**；
  `cargo xtask api-check` **256 members / 22 namespaces / 36 events**、
  248 实现函数；`tsc`、`cargo fmt --all --check`、clippy 通过；
  完整 `cargo integration-test` **514 passed / 4 failed / 518 total**（269.61s），
  4 个失败均为已知既存：`plugin_input_multiline_enter_newline_and_line_move`、
  `server_arsenal_batch_two_installs`、`server_arsenal_ui_smoke`、
  `server_arsenal_wide_desc_truncated_inside_frame`；全部内容协议测试通过。
- 统一对象模型：`ObjectKind` 已增加 `content`，读取 `panes` 快照里的 `contents`
  数组；`objects.list/get/describe/alive/relations` 支持内容引用，`describe` 用
  `content_kind` 保留 terminal/panel 等真实种类；`objects_content_table_is_queryable`
  覆盖列表、描述、隐藏内容与 pane 关系。
- 焦点：Application 每帧渲染前调用 `sync_content_focus`，按活动 `ContentId` 变化
  调用一次 `on_blur`/`on_focus`，并发出 `content-blur`/`content-focus` 事件；
  `content_focus_and_blur_fire_once_per_switch` 覆盖 editor↔buffer 切换；
  全量集成跑完后为 514/518（4 个已知既存失败）。
- 未完成/留待后续：内容不可跨 pane 共享。隐藏内容已支持描述符跨重启恢复
  （`<data_dir>/hidden-content.json`，按 provider 去重）；只恢复 provider 菜单入口，
  不恢复 `ContentId`、pane 布局、终端屏幕/scrollback 或面板内部状态。

### Phase D：可选 `BufferLike`（v1 已完成 2026-12-05）

- `BufferLeaf` 实现 `as_buffer_like`，暴露绑定的 `ViewId`。
- 内容表快照增加 `view_id`；`helix.content.buffer(ref)` 通过 window 快照把它
  解析成统一的 buffer 引用，可直接传给 `helix.buffer.*`。
- terminal/panel/picker 没有文本视图，返回 `null`。
- 文本、mode、local vars/keymap 的完整公共接口仍未做。

后续并行扩展（2026-12-05）：

- `EditorView` 在渲染时记录当前文本 `ViewId`；内容快照优先取组件实时的
  `as_buffer_like()`，因此 `helix.content.buffer(0)` 能解析到当前 buffer
  （提交 `f0a460068`）。
- `helix.var` 增加 `content` 作用域，变量按 `ContentId` 存活/清理
  （提交 `f9f3ddd9c`）。
- `helix.pane.set_buffer(pane, bufferRef)`：在同一 Document 上创建独立
  `View`/`BufferLeaf`，支持同一 buffer 多 pane 显示；不共享 `ContentId`
  （提交 `0bd632075`）。
- 隐藏内容描述符写入 data dir，重启后作为 provider 恢复入口出现在 `C-p c`；
  只恢复入口，不恢复 pty/屏幕/面板内部状态（提交 `df87b0743`）。

验证：workspace lib **1047 passed / 10 ignored**；`test::content` **10 passed**；
完整 `cargo integration-test` **516 passed / 4 failed / 520 total**，4 个失败均为
已知既存问题。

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
- `ContentProvider`：
  - 注册/注销；
  - core 键冲突拒绝；
  - provider 之间键冲突拒绝；
  - owner 卸载清理；
  - 无 provider 时菜单为空、键未绑定。

### 13.2 集成

新增 `helix-term/tests/test/content.rs`，并在 `helix-term/tests/integration.rs` 注册：

- `content_switch_buffer_terminal_and_panel`
- `content_hidden_terminal_survives_pane_close`
- `content_kill_terminal_stops_pty`
- `content_menu_lists_hidden_and_visible`
- `content_focus_callbacks_once`
- `content_pane_snapshot_includes_ids`
- `content_leaf0_and_bufferleaf_compat`
- `content_provider_absent_filetree_leaves_no_key`
- `content_provider_present_filetree_menu_and_key`
- `content_provider_unload_removes_key_and_menu`
- `buffer_close_document_vs_pane_close`
- `buffer_stays_in_bufferline_after_pane_close`
- `buffer_x_refuses_and_points_to_bc`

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
| 插件未安装 / provider 不存在 | core 不保留固定 `g/t`；菜单与键都由 provider 动态生成，缺失即不出现 |
| provider 抢键 / 与 core 键冲突 | 注册时拒绝冲突并 warning；core 键优先；不静默覆盖 |
| `:bc` 后留下悬空 BufferLeaf content | 监听现有 `buffer-close` 事件，清理所有指向该 Document 的 content |
| 用户配置引用了已卸载 provider | 启动/重载时 warning；该键不绑定，不影响其他 Pane 键 |
| 把 `:bc` 误当成“关 pane” | 命令与文档明确三层语义，集成测试覆盖 `:bc` / `C-p x` / `C-p X` |

---

## 15. 验收标准

### Phase A

- 所有现有测试不回归。
- `Displayable` 已由 editor/buffer/terminal/panel 实现。
- pane→content 映射在 split/remove/float/stack/minimize 下正确。

### Phase B（v1 用户可见）

- `C-p c` 能看到并切换当前/隐藏的非 buffer 内容，以及已注册 provider。
- `C-p b` 把 buffer 放进当前 pane。
- **没有 core `C-p t` / `C-p g`**：
  - filetree 加载后，`C-p c` 出现 Filetree；若它声明 `g`，`C-p g` 才可用；
  - 未安装 filetree 时，菜单无 Filetree，`g` 未绑定；
  - terminal provider 同理，`t` 是 provider 默认键，不是 core 键。
- `C-p x` 关闭 pane 后 terminal/filetree 按 `PERSISTENT` 隐藏并可恢复。
- `C-p X` 销毁非 buffer 内容，pty 正确退出；对 buffer 内容拒绝并提示 `:bc`。
- `:bc` 关闭 buffer 后，所有显示它的 pane 清理，bufferline 移除；脏 buffer 需 `:bc!`。
- `C-p x` 关闭 buffer pane 后，Document 仍在 bufferline / `space-b`。
- 焦点切换 `on_focus/on_blur` 各一次。
- 现有 `pane.*`、布局、终端、面板测试全绿。

### Phase C

- JS 能查询 pane 当前内容、列出/关闭内容、切换内容。
- `pane.list()` 新增字段不破坏旧消费者。
- API 检查、d.ts、docs、tsc 全绿。
- 完整集成测试除 4 个已知既存失败外无新增失败。

---

## 16. 已定决策

1. **leaf 0 是否立即改造？**  
   不。Phase A/B 保留特殊，Phase C 再统一。

2. **内容是否可跨 pane 共享？**  
   v1 不共享；一个 content 最多一个 pane。

3. **`C-p x` 关闭 terminal pane 是否杀 pty？**  
   不杀。terminal 默认 `PERSISTENT`，`C-p X` 才杀。

4. **`C-p c` 菜单用原生 picker 还是插件？**  
   原生 picker，保证无 JS 也能用；插件只做 provider 扩展。

5. **隐藏内容是否跨 session 恢复？**  
   v1 不恢复；只保证同进程内隐藏/恢复。

6. **是否现在加入 `content` 到统一对象模型？**  
   已加入。Phase C 完成 `ObjectKind::Content`；`pane.list()` 同时保留 content 字段。

7. **filetree/terminal 的键是否由 core 写死？**  
   不。core 只保留 `b/c/x/X`；`t`/`g` 等由 provider 的 `default_key`
   动态声明。插件未装/已禁用时，对应键和菜单项都不存在。

8. **provider 键冲突怎么处理？**  
   core 键优先；provider 与 core 冲突直接拒绝并 warning；
   两个 provider 抢同一键，后注册者失败。用户可在 `init.js` 里改键或禁用。

9. **`:bc` 关闭什么？**  
   Document/buffer。走 `editor.close_document`，所有显示它的 View 都清理；
   脏 buffer 需 `:bc!`。它不等于 `C-p x` 关 pane。

10. **`C-p X` 对 buffer 内容怎么处理？**  
    拒绝，并提示“buffer 内容不能单独销毁；关闭 buffer 请用 :bc”。
    `C-p X` 只负责 terminal/panel/custom 这类 content。

---

## 17. 结论

当前 Helix 的 pane 已经是「布局槽位」，但内容仍是异构 `Component`；它像 Emacs 的 window 布局，却不像 Emacs 的通用 buffer 显示模型。

本计划的核心不是把 terminal 变成 Document，而是：

> **Pane 负责“在哪里显示”，Displayable 负责“显示什么”，ContentRegistry 负责“内容还活着”，ContentProvider 负责“插件能提供什么”。**

先做 Phase A（影子协议）和 Phase B（内容切换/隐藏/恢复），就能让 terminal、filetree、buffer 在同一个 `C-p` 体系下工作；但 core 不硬编码任何插件键：

- `C-p c` 是唯一稳定的“内容入口”，按已注册 provider 动态展开；
- filetree/terminal 的 `g`/`t` 由插件 provider 声明，未安装就不存在；
- `:bc` 关 buffer，`C-p x` 关 pane/View，`C-p X` 关非 buffer 内容，三者严格分开。

`BufferLike` 与真正的 Emacs buffer 语义留到后续。

---

## 18. 后续优先级评估（2026-12-05）

剩余方向按 ROI 排序如下；结论是**停止继续扩展协议本体，优先稳定性和通用读取能力**。

| 项目 | 收益 | 成本 | 风险 | 不做的影响 | 决策 |
|---|---|---|---|---|---|
| 多 session 隐藏状态覆盖 | 低但真实 | 低 | 低 | 极端情况下恢复入口丢失，无数据损坏 | **P0 立即做** |
| 按 buffer 读取文本 | 中 | 中 | 中低 | 插件仍靠 `by_path`/命令上下文拿文本 | **P1 做通用异步 API** |
| provider 可选 restore 回调 | 中低 | 中 | 中 | 重启后重新打开终端/文件树 | P2，有真实需求再做 |
| 完整 BufferLike（mode/local keymap） | 低 | 高 | 高 | 现有 buffer/window/content API 基本够用 | 不做 |
| ContentId 真正跨 pane 共享 | 低 | 很高 | 很高 | 同一 Document 已可多 pane 显示 | 不做 |
| 隐藏内容精确实例/终端现场恢复 | 低 | 高 | 中高 | 重启后重新打开即可 | 不做 |

### 18.1 P0：多 session 隐藏状态（已完成 `d6ea628af`）

当前 `hidden-content.json` 是单文件，多个 app 同时隐藏/恢复时后写覆盖前写。
改成**每 session 独立状态**，启动时合并；写入只碰自己的文件，避免互相覆盖。
保留 best-effort、空状态删除、TTL 清理陈旧 session 文件。集成构建仍不写真实 data dir。

验收：

- 两个 session 各自隐藏不同 provider，互相不覆盖；
- 重启后能合并加载；
- 空 session 文件被删除；
- 陈旧/损坏文件只 warn；
- 单测覆盖并发 session 写入语义。

### 18.2 P1：`helix.buffer.text(ref, range?)`（已完成 `568683c62`）

新增通用异步文本读取，而不是继续扩 `BufferLike`：

```js
const text = await helix.buffer.text(bufferRef);
const part = await helix.buffer.text(bufferRef, {
  start: { row: 0, col: 0 },
  end: { row: 10, col: 0 },
});
```

- 返回 `Promise<string>`；默认整篇，可选 0-based 行列范围。
- 通过 `UiRequest` 在主线程取 Rope 快照，worker/promise 兑现；不暴露 `Rope`。
- stale buffer ref 直接拒绝；范围越界做 clamp 或明确报错（实现时定一种并写文档）。
- 这是通用能力，不只服务 content；`content.buffer(ref)` 可先解析成 buffer ref 再读取。

### 18.3 明确不做

- 不把 mode 做成 content-local：Helix 的 mode 是 Editor 全局。
- 不做 content-local keymap：需要 keymap overlay/优先级/`:keys` 全链路，收益不足。
- 不做 ContentId 多 pane 共享：`pane.set_buffer` 已覆盖 Document 级共享。
- 不恢复 pty/终端屏幕/面板内部状态；最多以后加 provider `restore` 回调。

验证（2026-12-05）：workspace lib **1050 passed / 10 ignored**；hidden_state 单测
8 passed（含并发 session 写、v1 迁移）；`test::buffer_text` 1 passed；
api-check **259 members / 22 namespaces / 36 events**；tsc/fmt/clippy 通过；
完整集成 **517 passed / 4 failed / 521 total**，4 个失败均为已知既存问题。
