# 每 pane 独立 buffer 列表与 bufferline 计划

> **状态：** 已批准并完成实现与验证（2026-12-25）。语义已按用户决定收口在 §2（split 只复制当前 doc、整表 copy 命令、`buffer-close-*` 局部、空列表销毁 pane、跨 pane 移动/复制命令）。
> **范围：** `helix-view`（`View`/`Editor` 的 per-pane buffer 列表与关闭/引用语义）、`helix-term`（bufferline 渲染与命中、`EditorView`/`BufferLeaf`、布局与 pane 生命周期、buffer 命令、picker/ibuffer）、`helix-js`（`helix.buffer.move` 作用域与测试）、`docs/` 与生成的 TS/IDL 产物、相关集成测试。
> **依据：** 当前实现的 `Editor::documents` 全局顺序、`EditorView::render_bufferline_hits`、`BufferLeaf`、布局树与 `buffer_order.rs`/`window_split.rs` 测试；设计讨论结论。
> **一句话：** 每个可编辑 pane 拥有自己的有序 buffer 列表和当前项，文档本体仍全局共享一份；split 默认只带当前 doc，整表 copy 与跨 pane 移动/复制各有显式命令，关闭/移动局部生效，列表空则销毁 pane，bufferline/picker/导航完全跟随各自 pane。
> **Orchestration: single lane** — 所有阶段在主会话串行执行，不使用 task subagent，不交给用户 handoff。
> **不触碰：** 主工作区已有的未跟踪 `.handoff/`、`.litopencode/`、`docs/superpowers/` 与用户并行改动（`helix-js/src/picker_template.rs`、`helix-term/src/plugin_protocol.rs`、`helix-term/src/ui/picker.rs`）；`plugins/helix.d.ts` 中用户已有的未提交改动必须保留，本计划只通过 `cargo xtask api-idl` 增量合并本计划所需变化，若生成结果与用户改动冲突则停止并请用户确认；不 push、tag、publish、bump version；不修改用户 home 下配置与插件。

---

## 1. 目标与非目标

### 目标

1. **pane 私有有序列表。** 每个可编辑 pane（leaf 0 的代表 view 与每个 `BufferLeaf.view_id`）持有 `pane_buffers: DocumentId 列表（Vec）`，`view.doc` 即 active 项；同一 List 内无重复、active 必在列表内，条目必须存在于 `editor.documents`。
2. **文档仍全局共享一份。** `Editor::documents` 继续持有文本/undo/LSP/诊断；同一 `DocumentId` 可同时出现在多个 pane 列表中，选区按 `ViewId` 隔离不变。
3. **split 默认轻量继承。** 新 pane 的列表只含当前 doc；提供显式命令把整个源列表复制到新 pane 或已有 pane。
4. **关闭局部化。** 所有 `buffer-close*` 只作用于当前 pane 列表；只有移除最后一个列表引用时才真正销毁 `Document`（保留脏 buffer 拒绝/`!` 强关）；另提供全局关闭命令作为显式出口。
5. **空列表销毁 pane。** 非主编辑器 pane 列表被清空时直接关闭该 pane；leaf 0 为常驻主编辑器，代表未认领 view 缺失或列表将空时新建空 scratch 文档与 view 填回。
6. **跨 pane 移动/复制。** 提供移动/复制单个 buffer 到目标 pane 的命令，目标用 pane id 或方向关键字，支持整表复制；移动不销毁文档（目标已引用），不会丢失数据。
7. **bufferline 跟随 pane。** 每块可编辑 pane 在自己的 content rect 顶部按自己的列表画线、按自己的 `view.doc` 高亮、独立命中与拖拽重排；`BufferLine::Multiple` 按本 pane 列表长度判断；窄 pane 在自身矩形内裁剪。
8. **交互面一致。** `:buffer-next/previous`、`:buffer-move-left/right`、鼠标点击/拖拽、`space b` picker 都跟随当前 pane 列表；`space B` ibuffer 保留全局管理视图；`helix.buffer.list()` 保持全局快照，`helix.buffer.move()` 改为活动 pane 列表内重排。
9. **可验证与清理。** 覆盖数据不变量、局部/全局关闭、空列表销毁、整表/单条复制移动、每 pane bufferline 渲染与鼠标、picker/ibuffer/JS 语义；同步命令帮助与文档/生成的 IDL/TS 产物。

### 非目标

- 不做 C（组/工作区共享列表）、不引入隐藏 buffer 池；最后一个列表引用消失即销毁 `Document`。
- 不改 `Document` 存储/LSP/undo/选区模型，不按 pane 复制文档内容。
- 不把 bufferline 改造成通用 tab 管理器；不增加跨 pane 拖拽 UI（本次只做命令）。
- 不改主题 key、默认键位映射（新增命令只进命令表）、不改非 buffer pane（terminal/panel/rail/dock）的布局语义。
- 不做运行期持久化/跨进程恢复；不修改 plugin 表面/模板渲染契约（仅调整 `buffer.move` 语义与文档/生成物）。
- 不提交 commit、不 push/tag/publish/version bump（除非另行批准）。

---

## 2. 已定决策

| # | 决策 | 理由 |
|---|---|---|
| **D1** | **列表挂在 `View` 上（`pane_buffers: DocumentId 列表（Vec）`），active 即 `view.doc`**；`View::new(doc, ...)` 初始化为 `[doc]`；不新增重复的 active 字段以免两份状态漂移。 | 现有可编辑 pane ↔ 一个 view；`current!(editor)`/`sync_editor_focus` 已把活动 pane 的 view 设为焦点；隐藏恢复经 `ContentId` 保留组件与 view，列表随 view 存活。 |
| **D2** | **split 默认只复制当前 doc**：同 doc split 仍可克隆 viewport/选区/滚动等显示状态，但新 view 的 `pane_buffers` 必须重置为 `[当前 doc]`；打开其他文件的新 pane 为 `[该文件]`。整表复制通过新命令：`:vsplit-list` / `:hsplit-list`（新分屏复制源 pane 完整列表）与 `:buffer-copy-list TARGET`（复制到已有 pane；默认追加缺失项、保留目标原顺序/active，`!` 覆盖目标列表并把目标 active 对齐源 active）。 | 用户明确“split 默认复制当前 doc，但得提供命令可将整个列表 copy”；默认轻量避免所有分屏一开始就重复整张表。 |
| **D3** | **所有 `buffer-close*` 都是当前 pane 局部**：`:buffer-close`、`:buffer-close-left/right [N]`、`:buffer-close-others`、`:buffer-close-all` 及其 `!` 版本只改当前 pane 列表；目标 doc 若仍被别的 pane 列表引用则仅局部移除（无需脏检查），否则才销毁 `Document`（未修改直接销毁，已修改默认拒绝，`!` 强关）。另提供显式全局关闭命令 `:buffer-close-global [ids]` / `:buffer-close-global!` 从所有 pane 列表移除并关闭文档。 | 用户明确“buffer-close-* 是局部”；同时需要保留一个“跨 pane 一次关掉”的出口，避免只能逐 pane 操作。 |
| **D4** | **pane 列表为空即销毁该 pane**：非 leaf 0 的 `BufferLeaf` 被局部关掉/移走最后一项后立即关闭 leaf、注销 view、同步焦点；**leaf 0 是常驻主编辑器**（`LayoutTree::remove` 拒绝 id 0，键位回退/`sync_editor_focus` 依赖它），代表未认领 view 缺失或列表将空时新建空 scratch 文档与 view 并置 `[scratch]`，不销毁 leaf 0。`close_document` 可沿用现有 `Action::Close` 关闭列表清空的 view；leaf 0 的恢复由叶子层在渲染/焦点同步前检查代表未认领 view 缺失或列表为空后创建 scratch view 与 `[scratch]` 列表完成，`Editor` 不识别主叶子身份。 | 用户明确“pane列表空时直接销毁”；leaf 0 的特例避免改动主编辑器的全局路由假设，沿用现有 `close_document` 最后文档的 scratch 兜底直觉，同时避免 `Editor` 猜测哪个 view 属于 leaf 0。 |
| **D5** | **关闭含列表的 pane 要做引用回收**：关闭非隐藏 pane/销毁内容时，对其 view 的 `pane_buffers` 中不再被任何其他 pane 列表引用的文档：未修改的随 pane 关闭销毁；已修改的拒绝关闭并列出文件名。`C-w x` 隐藏（`detach_pane` 保留 component/view）不触发回收，列表原样保留。关闭入口统一走集中式 view 移除回收 helper；force 契约固定为：`:pane-close` 与 JS `CloseLeafReq`/`helix.pane.close` 默认无 force 并在遇到孤儿脏文档时拒绝且保持 pane 打开，`:pane-close!`（及 `close_leaf_clean`/`close_active_leaf` 的 forced 变体）强制关闭并销毁这些已修改孤儿。 | 用户选择了空列表销毁且不设隐藏池，关闭 pane 是隐式批量丢弃引用的入口，必须守住数据安全；显式 force 入口避免用户被脏 buffer 卡死或实现静默丢数据。 |
| **D6** | **跨 pane 命令**：`:buffer-move-to-pane TARGET [doc]` 从当前 pane 列表移除条目并加入目标 pane 列表（目标已含则不重复插入；目标 active 不变；源若移走 active 则切到列表相邻项；源列表空按 D4 销毁/兜底）；`:buffer-copy-to-pane TARGET [doc]` 源不变，只把条目加入目标列表（已含则 no-op）。`TARGET` 接受 `helix.pane.list()` 的 pane id 或方向关键字 `left/right/up/down/next`；`[doc]` 缺省为当前 `view.doc`，否则为文档数字 id；目标必须承载 buffer 内容，否则报错。 | 用户明确“支持 buffer 在不同 pane 中移动复制的命令”；文档不会因移动被销毁（目标持有引用），无数据风险。 |
| **D7** | **picker/ibuffer 与 JS 作用域**：`space b`（`buffer_picker`）候选限定为当前 pane 的 `pane_buffers`（保持现有 MRU 排序）；`space B`（ibuffer）仍是全局 buffer+内容管理视图，选择不在当前 pane 列表的 buffer 时先加入当前 pane 列表再切换。`helix.buffer.list()` 仍是全局打开文档快照；`helix.buffer.move(id, to)` 改为在活动 pane 列表内移动。 | 用户问过“space b 打开全局 buffer 是否可优先显示该 pane 有的 buffer”；B 下直接收敛为 pane 列表，ibuffer 作为全局出口。 |
| **D8** | **bufferline 共享渲染单元，逐 pane 状态**：抽出 `ui/bufferline.rs`，输入 `(editor, view_id, area, ...)`，按该 view 的 `pane_buffers` 顺序渲染，active 样式取 `view.doc`；`EditorView`（leaf 0 用本帧确定的代表未认领 view）与 `BufferLeaf` 各自持有 `BufferlineState { hits, y, drag }` 并调用同一渲染/鼠标处理；点击只切被点 pane 的 view（`switch_in_view`），拖拽只重排该 pane 列表；`BufferLine::Multiple` 判断 `pane_buffers.len() > 1`；线画在 leaf content rect 内并按宽裁剪。 | 每 pane 必须有自己的线、高亮、命中与拖拽；`BufferLeaf` 目前不处理鼠标且无状态，必须补齐；坐标与 rect 由 `draw_leaf` 已扣边框/stack header/float 内缩。 |
| **D9** | **导航与顺序命令跟随当前 pane**：`goto_buffer`（`:buffer-next/previous`）在当前 view 的 `pane_buffers` 内循环；`:buffer-move-left/right` 与拖拽只移动当前 pane 列表；`Editor::documents` 容器序退化为注册/全局快照顺序，不再作为屏幕顺序；原 `move_document_to` 的 UI 排序职责迁到 list 级移动函数。 | 全局顺序与新 per-pane 列表并存会产生两套屏幕顺序；单一规则避免 `:buffer-next` 与 bufferline/picker 不一致。 |
| **D10** | **维持不变量集中在一组 helper**：`pane_add`/`pane_remove`/`pane_move`/`pane_neighbor` 类方法封装列表操作；`replace_document_in_view` 保证目标 doc 进入 `pane_buffers`；`View::remove_document`（文档全局关闭/scratch 回收时调用）同时从 `pane_buffers` 移除；所有列表操作后以 `debug_assert` 检查无重复、active 在列表内、条目存在于 `editor.documents`。 | 两份相关状态（`editor.documents` 与各 view 列表）容易漏同步；集中封装和断言让回归在测试早期暴露。 |

---

## 3. 现状证据

| 事实 | 位置 |
|---|---|
| 只有 leaf 0 的 `EditorView` 渲染 bufferline，遍历全局 `editor.documents()`，active 取 `view!(editor).doc`，按 viewport 宽度截断 | `helix-term/src/ui/editor.rs:790-880` |
| `BufferlineHit` / `bufferline_y` / `bufferline_drag` 存储在 `EditorView`，点击/拖动用绝对坐标并改聚焦 view/全局文档序 | `helix-term/src/ui/editor.rs:49-74, 1420-1505` |
| `EditorView::render` 在遍历 unclaimed view 计算 `last_view_id` 之前绘制 bufferline，`bufferline_view()` 可能读上一帧 view | `helix-term/src/ui/editor.rs:2009-2060` |
| `BufferLeaf` 只渲染 view，不画 bufferline，`handle_event` 全部 `Ignored`，未实现 `handle_event_in` | `helix-term/src/ui/buffer_leaf.rs:1-89` |
| 全局顺序唯一来源为 `Editor::documents`（IndexMap）；`document_ids()`/`move_document_to()` 直接操作它 | `helix-view/src/editor.rs:2903-2929` |
| `Editor::switch` 的 Replace 分支改聚焦 view 的 doc、推历史、清理未修改空 scratch；无 per-pane 列表 | `helix-view/src/editor.rs:2392-2500` |
| `close_document` 从 `docs_access_history.pop()` 选替换 doc 或关闭 view；没有列表引用概念 | `helix-view/src/editor.rs:2671-2748` |
| `View` 已有 `docs_access_history`、`remove_document`，但无有序 buffer 列表；`View::new` 只接收单 doc | `helix-view/src/view.rs:156-188, 217-222, 704-707` |
| 分屏在 `compositor` 的 `open_buffer_leaf`/`open_buffer_leaf_at`/`split_active_leaf` 中克隆当前 view 并新建 `BufferLeaf`；无列表复制控制 | `helix-term/src/compositor.rs:2676-2769` |
| `LayoutTree::render` 仅给 leaf 0 传 claimed views；`draw_leaf` 已计算并扣除 focus border/stack header/float 内缩后的 content rect | `helix-term/src/ui/layout.rs:2360-2455` |
| 鼠标点击先经 `handle_mouse_click` 聚焦鼠标下 leaf；布局 `handle_event` 再把鼠标交给活动叶子（浮窗优先） | `helix-term/src/compositor.rs:945-982`、`helix-term/src/ui/layout.rs:2460-2545` |
| `detach_pane`（`C-w x` 隐藏）保留 content 与 view，记录隐藏槽位 | `helix-term/src/ui/layout.rs:959-1005` |
| `:buffer-close*` 与 `:buffer-move-left/right` 都基于全局 `editor.document_ids()`；`goto_buffer` 遍历 `editor.documents.keys()` | `helix-term/src/commands/typed.rs:573-735`、`helix-term/src/commands.rs:1590-1613` |
| `space b` 的 `buffer_picker` 遍历全局 `editor.documents.values()` 按 `focused_at` 排序；ibuffer 也是全局视图 | `helix-term/src/commands.rs:4044-4140`、`helix-term/src/compositor.rs:2266-2457` |
| JS `helix.buffer.list()`/`move()` 的读取/请求分别走全局快照与 `MoveBufferReq`→`handle_move_buffer` | `helix-js/src/layout_api.rs:903-1050`、`helix-term/src/commands/typed/ui_requests/doc.rs:88-100` |
| 现有测试假定全局顺序：`buffer_order.rs` 的 `order()` 读取 `editor.documents()`；`window_split.rs` 覆盖 bufferline 不溢出与 scratch 回收 | `helix-term/tests/test/buffer_order.rs:1-210`、`helix-term/tests/test/window_split.rs:200-305` |

---

## 4. 目标结构

```text
helix-view
  View
    doc: DocumentId              // pane 的 active buffer
    pane_buffers: DocumentId 列表（Vec） // 本 pane 的有序 buffer 列表（唯一、含 doc）
  Editor
    switch_in_view(view_id, doc, action)   // 指定 view 切换（点击/命令/选择器共用）
    close_buffer_in_view(view_id, ids, force) // 局部移除；最后引用时才关闭 Document
    close_document(doc, force)             // 全局关闭：清所有 view 列表 + 按列表邻项替换
    move_in_view_list(view_id, doc, to)    // pane 内重排
    pane reference lookup / orphan GC helpers

helix-term
  ui/bufferline.rs
    BufferlineState { hits, y, drag }
    render_bufferline(js, editor, view_id, area, surface) -> hits
    handle_bufferline_mouse(event, area, editor, view_id, state)
  ui/editor.rs       EditorView：leaf 0 代表 view 的 line + 状态
  ui/buffer_leaf.rs  BufferLeaf：自己的 line + 状态 + handle_event_in 鼠标
  compositor/layout  空列表销毁 BufferLeaf；leaf 0 自动 scratch；关闭 pane 引用 GC；隐藏保留列表
  commands/typed.rs  buffer-close* 局部；buffer-close-global；vsplit-list/hsplit-list；
                     buffer-copy-list；buffer-move-to-pane / buffer-copy-to-pane
  commands.rs        goto_buffer 遍历 view.pane_buffers；buffer_picker 读当前 pane 列表
```

语义表（关键边界）：

| 场景 | 行为 |
|---|---|
| `:vsplit`/`:hsplit` 无参（同 doc） | 新 pane 列表 `[doc]`，可继承光标/选区/滚动；不继承旧列表/历史 |
| `:vsplit`/`:hsplit` 打开其他文件 | 新 pane 列表 `[file]` |
| `:vsplit-list`/`:hsplit-list` | 新 pane 列表完整复制源 `pane_buffers` 顺序，active = 源 `view.doc` |
| `:buffer-copy-list TARGET` | 目标追加缺失项（保留目标原顺序/active）；`!` 用源列表覆盖并把目标 active 对齐源 active |
| `:buffer-move-to-pane TARGET [doc]` | 源移除、目标追加（已含则只移除源）；文档仍被目标引用不销毁；源 active 取相邻项；源空按 D4 |
| `:buffer-copy-to-pane TARGET [doc]` | 源不变；目标已含则 no-op |
| `:buffer-close*` | 只改当前 pane 列表；共享 doc 仅局部移除；最后引用移除才检查 modified 并销毁 |
| `:buffer-close-global [ids]` | 从所有 pane 列表移除并关闭文档 |
| 当前 pane 列表变空（非 leaf 0） | 立即关闭该 BufferLeaf pane |
| leaf 0 列表变空 | 新建空 scratch，列表 `[scratch]`，保留 leaf 0 |
| 关闭 pane 含列表 | 其他 pane 仍引用的 doc 只解除引用；孤儿未修改 doc 销毁；孤儿已修改 doc 阻断关闭（force 除外） |
| 隐藏 `C-w x` | 保留 view 与列表，恢复不变 |
| `BufferLine::Multiple` | 按本 pane `pane_buffers.len() > 1`；新 split 只有 1 项时默认不显示线 |
| `space b` | 仅当前 pane 列表内候选；`space B` ibuffer 全局并可将所选 buffer 加入当前 pane |
| `helix.buffer.list()` / `move()` | `list` 仍全局快照；`move` 在活动 pane 列表内重排 |

---

## 5. 依赖与顺序

- 顺序：1 → 2 → 3 → 4 → 5 → 6 → 7 → 8，全部单 lane 串行。
- Row 1（View 列表模型与 split 初始化）是后续所有行的数据基础。
- Row 2（Editor 切换/关闭/移动/引用 GC）依赖 Row 1，先让核心语义与不变量可独立单测。
- Row 3（本地化 buffer 命令与全局关闭命令）依赖 Row 2；Row 4（整表复制/跨 pane 移动复制命令）依赖 Row 2 的列表操作和 Row 3 的命令框架。
- Row 5（空列表销毁、leaf 0 兜底、关闭 pane 引用回收）依赖 Row 2 与 Row 4 的结果信号，必须和布局/焦点同步一起验证。
- Row 6（bufferline per-pane 渲染/命中/拖拽）依赖 Row 1/2 的列表与 Row 3 的重排命令，需同时改 `EditorView` 与 `BufferLeaf`。
- Row 7（picker/ibuffer/JS）依赖 Row 2/3/4 的列表与切换函数。
- Row 8（文档、回归测试迁移、残留清理）最后执行，必须在 Row 1–7 的行为测试通过后。
- Row 4 新建 `helix-term/tests/test/buffer_panes.rs` 并在 `helix-term/tests/integration.rs` 注册 `mod buffer_panes;`，Row 5–7 在该模块累积新集成测试。

---

## TODOs

- [x] 1. 建立 View 级 pane buffer 列表模型与 split 初始化 — Action: 在 `helix-view/src/view.rs` 给 `View` 增加 `pane_buffers`（DocumentId 有序列表）字段，`View::new(doc, ...)` 初始化为 `vec![doc]`；增加列表操作 helper（add/dedupe、remove、contains、move、移除后的相邻项选取）并在 `remove_document` 时同步从 `pane_buffers` 移除被关文档；在 `View` 的单元测试覆盖初始化/去重/移动/邻项/remove；在 `helix-view/src/editor.rs` 的 `switch` Split 分支与 `helix-term/src/compositor.rs` 的 `open_buffer_leaf`/`open_buffer_leaf_at` 中对同 doc 克隆出来的 view 显式把 `pane_buffers` 重置为 `[doc_id]`（保留其他显示状态），并增加 helper 防止遗漏; Output: `View.pane_buffers` 字段与不变量 helper、split/新 pane 的默认 `[当前 doc]` 初始化、单元测试; Verification: `cargo test -p helix-view --lib`、`cargo test -p helix-term --lib`（新增 split 初始列表测试），并用 `rg -n "pane_buffers" helix-view/src helix-term/src` 核对初始化点。
- [x] 2. 实现指定 view 切换与列表感知的关闭/移动/引用语义 — Action: 在 `helix-view/src/editor.rs` 抽出 `switch_in_view(&mut self, view_id, doc_id, action)`（复用 `switch` 的 Replace/Load/Split 逻辑与 jump/历史/scratch 清理），让 `switch` 委托给聚焦 view，`replace_document_in_view` 在目标 doc 不在列表时追加并保持 active 不变量；`set_view_document` 同步维护列表；重写 `close_document` 为全局清理所有 view 的 `pane_buffers`，对显示被关 doc 的 view 优先从该 view 列表的相邻项（前一/后一，不再先用 `docs_access_history`）选择替换，列表无项时沿用现有 `Action::Close` 关闭 view（`Editor` 不猜测主叶子身份；leaf 0 的 scratch 兜底由 Row 5 在叶子层按 D4 处理）；新增引用查询 helper 计算某 doc 是否仍被任何 view 的 `pane_buffers` 引用、`move_in_view_list(view_id, doc_id, to)`、局部移除/最后引用关闭入口与 `debug_assert` 不变量检查；新增集中式 view 移除回收 helper（收集被移除 view 的 `pane_buffers`、计算孤儿文档、按未修改销毁/已修改返回阻断列表并支持 force），供 `close_document` 内部、`remove_buffer_leaf`、`close_leaf_clean`、`close_content_by_id`、调试布局 view 清理等所有移除 view 的调用点统一使用；把 `switch` 中空 scratch 回收路径改为同时从所有 view 的 `pane_buffers` 清理被删 scratch；同步 `Editor` 单测; Output: `switch_in_view`、列表感知的 `close_document`/`set_view_document`/`move_in_view_list`/引用查询与不变量断言、集中式 view 移除回收 helper; Verification: `cargo test -p helix-view --lib`（新增用例：指定 view 切换只改该 view、目标自动入列表、局部移除最后引用才关闭、已修改末引用报错/force 关闭、`close_document` 按列表邻项替换、scratch 回收清理列表、`set_view_document` 同步 active、view 移除回收 helper 对共享/孤儿未修改/孤儿已修改 doc 的分类及 force 行为）。
- [x] 3. 本地化 buffer 导航/重排/关闭命令并增加全局关闭出口 — Action: 在 `helix-term/src/commands.rs` 改 `goto_buffer` 遍历当前 `view.pane_buffers` 循环（无列表项时安全返回）；在 `helix-term/src/commands/typed.rs` 把 `buffer_close_by_ids_impl`、`buffer_close`、`buffer_close_others`、`buffer_close_all`、`buffer_close_side_impl` 及 force 版本改为当前 pane 局部语义：目标从当前 view 列表（或参数解析出的 doc 且必须存在于当前列表）得出，移除非最后引用不做 modified 检查，最后引用移除时按未修改销毁/已修改拒绝（`!` 强关），成功后状态文案说明局部关闭数量；把 `buffer_move_side_impl` 改为调用 `move_in_view_list`；新增 `:buffer-close-global [ids]` 与 `:buffer-close-global!` 命令（遍历所有 pane 列表清理并 `close_document`，支持现有参数解析规则），更新这些命令的 help/doc 文案与 `:buffer-close` 事件触发时机; Output: 局部 buffer-close/move/next/previous 命令、全局关闭命令、更新后的帮助文本与测试; Verification: `cargo test -p helix-term --lib`、`cargo test -p helix-term --features integration --test integration buffer_order`（改写单 pane 等价断言并补充局部/全局关闭用例），确认 `:buffer-move-*` 改为 pane 列表内重排后旧测试期望已更新。
- [x] 4. 新增整表复制/复制分屏与跨 pane 移动/复制命令 — Action: 先新建 `helix-term/tests/test/buffer_panes.rs` 并在 `helix-term/tests/integration.rs` 注册 `mod buffer_panes;`；在 `helix-term/src/commands/typed.rs` 新增 `:vsplit-list`/`:hsplit-list`（经 `job::dispatch_blocking` 取 compositor：在当前活动 leaf 旁开新 BufferLeaf，复制源 view 的 `pane_buffers` 顺序、保持源 active 为当前 doc、列表独立并聚焦新 leaf）；新增 `:buffer-copy-list TARGET` 与 `:buffer-copy-list! TARGET`（target 为 pane id 或方向；默认追加源列表中缺失项并保留目标顺序/active，`!` 用源顺序覆盖并把目标 active 对齐源 active，通过 `switch_in_view` 同步目标 view）；新增 `:buffer-move-to-pane TARGET [doc]` 与 `:buffer-copy-to-pane TARGET [doc]`（解析 target pane id 或 `left/right/up/down/next` 方向邻居，doc 缺省当前 view.doc 否则数字 id；校验目标承载 buffer 内容，否则状态报错；移动从源列表移除并加入目标、源 active 切相邻项并在源空时按 D4 通知销毁/兜底、目标已含时不重复、目标 active 不变、文档因目标引用不销毁；复制只加入目标、已含 no-op），在命令表注册并写清帮助文案，必要时在 `compositor`/`layout` 增加目标 pane 与方向邻居查询 helper; Output: `buffer_panes` 集成测试模块骨架与注册、整表复制分屏/复制列表命令与跨 pane 单条移动/复制命令及测试; Verification: `cargo test -p helix-term --lib`、`cargo test -p helix-term --features integration --test integration buffer_panes`（新增用例覆盖默认 split 仅当前 doc、vsplit-list/hsplit-list 完整复制且后续独立、copy-list 默认合并与 `!` 覆盖、move/copy 的方向/pane id/缺省 doc/已有项 no-op/目标非 buffer 报错、移动后源 active 切换与文档仍打开）。
- [x] 5. 实现空列表销毁 pane、leaf 0 兜底与关闭 pane 引用回收 — Action: 在 `helix-term/src/compositor.rs` 与 `helix-term/src/ui/layout.rs` 接入列表空结果：非零 `BufferLeaf` 局部 close/move 清空列表后调用现有 `remove_buffer_leaf`/`close_leaf_clean` 路径关闭 leaf、注销 view 并 `sync_editor_focus`；在渲染/焦点同步前的叶子层协调步骤检查 leaf 0 的代表未认领 view 是否缺失或 `pane_buffers` 为空（例如全局关闭 leaf 0 唯一 doc 且仍有其他 BufferLeaf），若是则创建新的空 scratch 文档与 view 并把列表置为 `[scratch]`、必要时聚焦，保持 leaf 0（`Editor` 不感知主叶子身份；现有 `prune_stale_buffer_contents` 继续回收失效非零 BufferLeaf）；所有关闭 pane/销毁内容路径（`remove_buffer_leaf`、`close_leaf_clean`、`close_content_by_id`、`close_active_leaf`、`:pane-close`、调试布局固定 view 清理等）统一调用 Row 2 的集中式 view 移除回收 helper 处理 `pane_buffers` 孤儿：仍被其他 pane 列表引用的只解除引用，未修改孤儿随 pane 销毁，已修改孤儿阻断关闭并在状态栏列出文件名；为关闭 pane 提供显式 force 契约：`:pane-close` 与 JS `CloseLeafReq`/`helix.pane.close` 默认无 force，遇到孤儿脏文档时拒绝并保持 pane 打开，新增 `:pane-close!`（及 `close_leaf_clean`/`close_active_leaf` 的 force 参数或 forced 变体）强制关闭并销毁这些已修改孤儿，更新命令帮助文案；保持 `detach_pane` 隐藏路径不改列表；更新 `prune_stale_buffer_contents` 与现有 scratch 回收测试，确保无 ghost doc/leaf; Output: 空列表销毁与 leaf 0 view 缺失/空列表 scratch 兜底、关闭 pane 引用 GC/脏保护与 `:pane-close!` force 契约、隐藏保持列表及测试; Verification: `cargo test -p helix-term --lib`、`cargo test -p helix-term --features integration --test integration window_split`、`cargo test -p helix-term --features integration --test integration buffer_panes`（新增：关最后一项销毁 BufferLeaf、移走最后一项销毁源 pane、leaf 0 唯一 doc 被全局关闭且有另一 BufferLeaf 时 leaf 0 得到 scratch 且另一 pane 不变、leaf 0 空列表移走最后一项后得 scratch、关闭 pane 时共享 doc 保留/孤儿未修改销毁/孤儿已修改阻断、`:pane-close!` 强制关闭成功、JS `pane.close` 无 force 拒绝、调试固定 view 关闭回收孤儿、隐藏恢复保留列表）。
- [x] 6. 抽取共享 bufferline 渲染并接入 EditorView 与 BufferLeaf 的 per-pane 渲染/命中/拖拽 — Action: 新建 `helix-term/src/ui/bufferline.rs` 定义 `BufferlineState { hits, y, drag }`、`BufferlineHit`、按 view 列表渲染的 `render_bufferline(js, editor, view_id, area, surface)`（按 `view.pane_buffers` 顺序、active 样式取 `view.doc`、`set_stringn` 按 area 宽度裁剪、每调用只取一次 JS host state 避免每 doc clone）、`should_show_bufferline(editor, view_id, config)`（`Multiple` 按 `pane_buffers.len() > 1`，附最小尺寸护栏）及 per-view `handle_bufferline_mouse`（点击命中后确保聚焦该 view 并 `switch_in_view` 切到目标 doc；拖拽 Up 用本 pane hits 计算列表下标并 `move_in_view_list`；过滤已关闭 doc；清理失焦/跨浮窗残留 drag）；在 `ui/editor.rs` 删除内联 `render_bufferline_hits`/`handle_bufferline_mouse`/`bufferline_*` 字段逻辑，改用共享 state/helper，并在渲染开头先确定本帧代表未认领 view（聚焦未认领优先，否则首个）再画线，修掉当前用上一帧 `last_view_id` 的时序；在 `ui/buffer_leaf.rs` 增加 `bufferline: BufferlineState`、提供 `BufferLeaf::new(view_id)` 并更新全部构造点，`render` 按本 pane 是否显示线执行 `clip_top(1)` 并画线后 `render_view`，实现 `handle_event_in` 仅对鼠标事件走共享 handler（命中/拖动态返回 `Consumed`，其余保持 `Ignored` 走现有回退），在 `ui/mod.rs` 注册模块; Output: 共享 bufferline 状态/渲染/鼠标模块，EditorView 与 BufferLeaf 均按各自列表渲染和高亮并独立命中拖拽; Verification: `cargo test -p helix-term --lib`、`cargo test -p helix-term --features integration --test integration window_split`、`cargo test -p helix-term --features integration --test integration buffer_panes`（新增：左右分屏两 pane 各自的线在自身 rect 且 active 按各自 doc；`Multiple` 下 1 项新 split 不显示线、`Always` 显示；窄 pane 不溢出；点击右/左 pane 标签只切换该 pane view；拖拽只重排该 pane 列表；stack header/float 内缩位置正确；焦点在 terminal/panel 时编辑 pane 线仍按自身 doc 显示）。
- [x] 7. 收敛 picker/ibuffer 与 JS `buffer.*` 到 per-pane 列表语义 — Action: 在 `helix-term/src/commands.rs::buffer_picker` 把候选改为当前 view 的 `pane_buffers`（保持 MRU `focused_at` 排序；活动叶子无 view 时沿用 `views.focus` 的上一个编辑 view 并注释说明），选择动作仍走当前 view 的 switch（必要时 `switch_in_view`）；在 `helix-term/src/compositor.rs::run_ibuffer_action` 保留 ibuffer 全局 buffer+内容清单，`Open` buffer 时若目标不在当前编辑 view 列表中先追加再切换（更新测试）；在 `helix-term/src/commands/typed/ui_requests/doc.rs::handle_move_buffer` 把 `helix.buffer.move(id, to)` 改为解析活动编辑 view 的 `pane_buffers` 并调用 `move_in_view_list`（保持无效 id/越界安全）；更新 `helix-js/src/types.rs`/IDL epilogue 注释与 `helix-js/src/tests/pane_stack.rs` 的 move 测试；生成前先检查 `git diff -- plugins/helix.d.ts` / `runtime/plugins/helix.d.ts` 并保留用户既有未提交改动，再通过 `cargo xtask api-idl` 仅合并本计划产生的差异并按仓库约定同步 `runtime/plugins/helix.d.ts` 镜像；若生成与用户改动冲突则停止并请用户确认，不覆盖用户工作; Output: pane 局部 picker、ibuffer 选择入列行为、JS buffer.move 新作用域、保留用户改动后的 IDL/TS 生成物与测试; Verification: `cargo test -p helix-term --features integration --test integration buffer_panes`（新增 picker 仅列当前 pane 列表、ibuffer 选外部 buffer 后加入并切换）、`cargo test -p helix-term --features integration --test integration ibuffer`、`cargo test -p helix-js --lib`（更新 `plugin_buffer_move_reorders_the_bufferline` 为 pane 列表语义）、`cargo xtask api-idl --check`、`cargo xtask api-check`。
- [x] 8. 更新帮助/文档、迁移回归测试与残留清理 — Action: 更新 `docs/plugin-api.md` 中 `helix.buffer.list()`/`move()`/pane 列表相关说明与迁移注记，更新 `commands/typed.rs` 中受影响的命令文档文案（`:buffer-close*` 局部、`:buffer-close-global`、`:vsplit-list`/`:hsplit-list`、`:buffer-copy-list`、`:buffer-move-to-pane`/`:buffer-copy-to-pane`）；把 `helix-term/tests/test/buffer_order.rs` 的 `order()`/断言改为通过当前 view 的 `pane_buffers` 验证并补充两 pane 独立顺序/局部关闭/全局关闭用例，更新 `window_split.rs` 受影响的 scratch/bufferline 断言；确认 `helix-term/tests/integration.rs` 已注册 `mod buffer_panes;` 且新测试文件覆盖全部语义；用 `rg` 清理旧全局 bufferline/order 假设的残留注释与死代码（如 `EditorView` 的旧 inline bufferline 字段与 `move_document_to` 旧 UI 调用），检查 `git status --short` 只含本计划预期改动与原有未跟踪目录; Output: 与实现一致的文档/帮助、迁移后的既有测试、新 `buffer_panes` 集成测试与干净残留; Verification: `cargo fmt --all --check`、`cargo test --workspace --lib`、`cargo test -p helix-term --features integration --test integration buffer_panes`、`cargo test -p helix-term --features integration --test integration buffer_order`、`cargo test -p helix-term --features integration --test integration window_split`、`cargo test -p helix-term --features integration --test integration ibuffer`、`cargo xtask api-check`、`cargo xtask api-idl --check` 全部退出 0，且 `git status --short` 复核无计划外改动。

---

## Final verification

- [x] F1. 数据模型与核心生命周期闭环 — Verification: `View.pane_buffers` 不变量在初始化/split/切换/重排/全局关闭/scratch 回收后成立，局部移除只有在最后引用时销毁 Document 且脏检查正确，指定 view 切换不误伤其他 pane，`close_document` 按列表邻项替换且不隐式制造 leaf 0 无 view，集中式 view 移除回收 helper 覆盖所有 view 关闭入口；`cargo test -p helix-view --lib`、`cargo test -p helix-term --lib` 通过。
- [x] F2. 命令与跨 pane 语义闭环 — Verification: split 默认仅当前 doc、`:vsplit-list`/`:hsplit-list` 与 `:buffer-copy-list` 整表复制/覆盖、`:buffer-move-to-pane`/`:buffer-copy-to-pane` 方向/pane id/缺省 doc/错误分支、`:buffer-close*` 局部与 `:buffer-close-global` 全局、空列表销毁 BufferLeaf 与 leaf 0 view 缺失/空列表 scratch 兜底、`:pane-close` 无 force 拒绝脏孤儿与 `:pane-close!` 强制关闭均按 §2/§4 工作；`cargo test -p helix-term --features integration --test integration buffer_panes`、`buffer_order`、`window_split` 通过。
- [x] F3. bufferline 跟随 pane — Verification: `EditorView` 与每个 `BufferLeaf` 按自己的 `pane_buffers` 画线/按自己 `view.doc` 高亮/宽度裁剪，`BufferLine::Multiple` 按本 pane 列表长度，点击只切换被点 pane 的 view，拖拽只重排该 pane 列表，stack/float/隐藏/非 buffer pane 行为正确；旧 `bufferline_clamped_to_editor_leaf` 回归通过；`cargo test -p helix-term --features integration --test integration window_split`、`buffer_panes` 通过。
- [x] F4. 插件/生成物/文档与全量门禁 — Verification: `space b`/`space B`/`helix.buffer.list()`/`helix.buffer.move()` 语义与文档一致，`plugins/helix.d.ts` 与 `runtime/plugins/helix.d.ts` 镜像一致且用户既有未提交改动被保留、只合并本计划生成差异（冲突已停止并确认）；`cargo xtask api-check`、`cargo xtask api-idl --check`、`cargo xtask protocol-schema --check`、`cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --lib`、`cargo test -p helix-js --lib`、`cargo test -p helix-term --features integration --test integration buffer_panes`、`buffer_order`、`window_split`、`ibuffer` 全部退出 0；`git status --short` 只含本计划预期改动、用户既有未提交改动与原有未跟踪目录。

---

## 6. 文件清单

| 操作 | 路径 |
|---|---|
| 修改 | `helix-view/src/view.rs`（`pane_buffers` 与列表 helper、`remove_document` 清理） |
| 修改 | `helix-view/src/editor.rs`（`switch_in_view`、列表感知 `switch`/`replace_document_in_view`/`set_view_document`/`close_document`/`move_in_view_list`/引用查询与不变量） |
| 新建 | `helix-term/src/ui/bufferline.rs`（共享渲染、状态、命中、拖拽、可见性） |
| 修改 | `helix-term/src/ui/editor.rs`、`helix-term/src/ui/buffer_leaf.rs`、`helix-term/src/ui/mod.rs`（per-pane bufferline 与鼠标） |
| 修改 | `helix-term/src/ui/layout.rs`、`helix-term/src/compositor.rs`、`helix-term/src/commands/dap/layout.rs`（空列表销毁/leaf 0 view 缺失或空列表 scratch 兜底/关闭 pane GC/目标 pane 查询；split 初始化重置） |
| 修改 | `helix-term/src/commands/typed.rs`、`helix-term/src/commands.rs`（局部 close/move/next、全局 close、整表/跨 pane 命令、picker） |
| 修改 | `helix-term/src/commands/typed/ui_requests/doc.rs`、`helix-js/src/types.rs`、`helix-js/src/layout_api.rs`、`helix-js/src/tests/pane_stack.rs`（`buffer.move` 作用域与文档/测试） |
| 修改 | `helix-term/tests/integration.rs`、`helix-term/tests/test/buffer_order.rs`、`helix-term/tests/test/window_split.rs`、`helix-term/tests/test/ibuffer.rs` |
| 新建 | `helix-term/tests/test/buffer_panes.rs`（全部新集成测试） |
| 修改/生成 | `docs/plugin-api.md`、`docs/protocol/helix-api.idl.json`、`plugins/helix.d.ts`、`runtime/plugins/helix.d.ts`（按生成流程同步） |

---

## 7. 风险与停止规则

- **两份状态同步风险：** `editor.documents` 与各 `View.pane_buffers` 不同步会产生已关闭 doc 残留、active 缺失或重复项。所有修改必须经 Row 1/2 的 helper 并带 `debug_assert`；出现无法用 helper 表达的新路径时停止并补 helper，不在命令里直接 mutate 裸 Vec。
- **关闭/销毁数据安全：** 局部关闭共享 doc 不丢数据；最后引用销毁与关闭 pane 孤儿回收必须守住 modified 检查（`!`/force 才强关）。关闭 pane 的 force 契约固定为 `:pane-close`/JS `pane.close` 无 force 拒绝并保持 pane 打开、`:pane-close!` 强制关闭；若发现现有 `remove_buffer_leaf`/`close_content_by_id` 调用链没有可承载错误的返回值，先改为可失败并让所有调用方展示/处理错误，不允许静默丢弃已修改文档。
- **leaf 0 特例：** `LayoutTree::remove` 拒绝 id 0、键位回退与 `sync_editor_focus` 依赖主编辑器叶子；Row 5 在叶子层检查 leaf 0 代表未认领 view 缺失或列表为空后按 D4 新建 scratch view 与 `[scratch]` 列表（`Editor` 不猜测主叶子身份）。若实现中发现必须真正销毁 leaf 0，停止并报告，不在本计划内重写主编辑器叶子身份。
- **测试迁移预期：** 现有 `buffer_order.rs`、`window_split.rs`、`ibuffer.rs`、`pane_stack.rs` 有基于全局顺序的断言，Row 3/5/7/8 必须按新语义改写，不允许通过保留全局旧路径让旧断言继续通过。
- **鼠标/拖拽边界：** `BufferLeaf` 的事件默认回退给 leaf 0；其 `handle_event_in` 必须只消费自己线行/拖拽范围内的事件，Up 落在浮窗/别处时要清理 drag，避免旧状态污染下一帧或误切文档；宽字符/图标截断继续用 `set_stringn` 限制在 area 内。
- **picker 与终端焦点：** 活动叶子无 view（terminal/panel）时 `views.focus` 仍是上一个编辑 view；Row 7 固定该回退并写测试，不引入“当前 pane 无列表”的 panic。
- **生成物与 home 副本：** `plugins/helix.d.ts` 只能通过 `docs/protocol/helix-api.idl.json` + `cargo xtask api-idl` 生成；不要手改生成文件，且必须先保留并核对 `plugins/helix.d.ts`/`runtime/plugins/helix.d.ts` 中用户既有未提交改动，只合并本计划生成差异，冲突时停止请用户确认；不运行会改写用户 home 的同步脚本，按仓库既有约定同步 `runtime/plugins` 镜像并检查。
- **清理回执：** 删除临时证据/草稿，保留既有未跟踪目录与用户并行改动；不 commit/tag/push/publish/version bump，除非用户另行批准。

**DoneClaim：** 每个可编辑 pane 拥有独立有序 `pane_buffers` 列表且 `view.doc` 为 active，文档本体仍全局共享一份；split 默认只复制当前 doc，`:vsplit-list`/`:hsplit-list`、`:buffer-copy-list[!]` 支持整表复制；`buffer-close*` 全部局部、最后引用才销毁文档并保留脏检查，另提供 `:buffer-close-global`；空列表销毁非主编辑器 pane，leaf 0 在代表未认领 view 缺失或列表为空时以 scratch view/list 兜底；`:buffer-move-to-pane`/`:buffer-copy-to-pane` 支持跨 pane 移动/复制；关闭 pane 统一经集中式 view 移除回收 helper 处理孤儿、共享 doc 与脏保护，无 force 入口拒绝脏孤儿并提供 `:pane-close!` 强制关闭，隐藏保留列表；`EditorView` 与 `BufferLeaf` 都按本 pane 列表渲染 bufferline、高亮、独立点击/拖拽与裁剪，`space b`/`space B`/`helix.buffer.move` 语义与文档/生成物一致；F1–F4 门禁通过，且保留用户既有未跟踪/并行改动（含 `plugins/helix.d.ts` 未提交修改）。

## Done when

- check: `cargo test -p helix-term --features integration --test integration buffer_panes`
