# 阶段 4 规格：锚定注解层与文档状态统一

> **状态：** 4A 已落地，4B/4C 待续。
> **母计划：** `docs/superpowers/plans/2026-12-14-helix-redesign-from-scratch.md` §7 阶段 4。
> **前置：** 阶段 0/1/2 与阶段 3 可合入切片（LayoutState 上移、Scene 渲染单源）完成并全门禁通过。

## 1. 目标

1. `Document` 持有统一锚定注解存储：稳定 `AnnotationId`、单调 `revision`、事务后自动重映射。
2. 现有插件 virtual text / highlight 通过该存储写入；旧 `Document.plugin_decorations` 作为兼容投影保留。
3. 后续分片将 diagnostics / inlay hints / fold / breakpoint 逐类迁入（旧接口做适配层），并统一视口渲染态派生。

## 2. 非目标

- 不改默认键位/编辑模型；不重写渲染器。
- 不在本阶段把锚定注解替换为 CRDT/协作模型。
- 不改变 3D 已完成的结构边界。

## 3. 设计

### 3.1 `helix-view/src/annotations/store.rs`

- `AnnotationId(u64)`：单调递增、不复用；事务重映射保留 ID，删除后不复用。
- `AnnotationAnchor`：`Point(usize)` 或 `Range { start, end }`。
- `AnnotationAnchor` 另含 `DiagnosticRange { start, end, starts_at_word, ends_at_word, zero_width }`，保留诊断字边界关联规则。
- `AnnotationData`：当前含 `VirtualText { text, style }`、`Highlight { style }`、`Diagnostic { diagnostic }`、`InlayHintsMarker { view_id, first_line, last_line }`、`InlayHint { view_id, kind, text }`、`Fold`（锚点 `FoldRange`，重映射按行首对齐）与 `Unanchored`；breakpoint 使用 editor 级路径键 `BreakpointStore` + `ChangeSet` 适配器。
- `AnnotationStore { next_id, revision, entries }`：
  - `insert`/`insert_virtual_text`/`insert_highlight`：分配 ID、写入条目、`revision += 1`。
  - `remove`/`clear`/`retain`：仅在确实移除时增加 `revision`。
  - `remap(changes, text_len)`：
    - point：`map_pos(pos, Assoc::After)` 并夹到 `text_len`；
    - range：start 用 `Assoc::Before`、end 用 `Assoc::After`，夹到 `text_len`；`start >= end` 的塌缩范围丢弃；
    - 条目变动时增加 `revision`，保留稳定 ID。

### 3.2 `Document` 接入

- 新增私有 `annotations: AnnotationStore` 字段与 `annotation_revision()` / `annotations()` 只读接口。
- `apply_impl` 在文本/选区/诊断等映射之后、`DocumentDidChange` 派发之前调用 `remap_annotations(changes)`；投影重建与丢条目在同一处完成。
- 兼容投影 `plugin_decorations: PluginDecorations` 保留字段形状（现有 reader/测试直接读取），由 `rebuild_plugin_decorations()` 从 store 重建并按原规则排序（virtual text 按 char_idx、highlight 按 start）。
- `set_plugin_decorations` / `clear_plugin_decorations` 负责写入 store 并刷新投影；`apply_plugin_decorations` 只调用这两个方法。

### 3.3 后续 4B/4C 方向

- 4B：diagnostics、inlay hints、fold 已接入统一 store；breakpoint 保留显式 `BreakpointStore`/`breakpoint_remap` 适配器（跨文档关闭存活）。
- 4C：编辑器视口滚动/折叠/gutter 已确认在 `View`/`Document` 纯数据（`ViewPosition`/`Folds`/`GutterConfig`），UI 组件只按传入区域绘制；已补多窗口同文档一致测试。

## 4. 分片与验收

1. **4A（完成）**：`AnnotationStore` + Document 接入 + 插件装饰迁移 + 单测与自动重映射集成测试。
2. **4B（完成）**：diagnostics、inlay hints、fold 已接入；breakpoint 保留显式适配器。
3. **4C（完成）**：编辑器视口状态纯数据化盘点与多窗口一致性测试。

**退出条件：** 编辑后装饰位置自动跟随；多窗口同文档显示一致；现有插件装饰测试等价；全门禁（fmt/clippy/workspace lib/integration/api-check/headless/global gate）通过。
