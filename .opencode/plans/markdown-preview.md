# Markdown 预览（float + 右侧 pane）

## 决策

- `:markdown-preview-float`：保留模态浮层外观/尺寸/Esc 关闭；整篇解析，初始滚动到光标所在块，之后可自由上下滚。
- `:markdown-preview-pane`：右侧 split 的只读实时预览，编辑时跟随光标；再次执行关闭。
- 不保留 `:markdown-preview` / `:md-preview` 别名。
- 不做“从光标块切片”。切片会让光标前的内容永远不可达；改为整篇渲染 + 源 offset 到渲染行映射。

## 实现

### 1. 源 offset → 渲染行映射

`helix-term/src/ui/markdown.rs`：

- 删除旧的 `Markdown::block_starts` / `block_start_for`；块起点判断统一为 `parse_with_source_map` 内部的 `is_block_start`。
- `Markdown::parse_with_source_map` 在 `pulldown-cmark` 的 `into_offset_iter` 事件流里记录
  Heading/Paragraph/Item/CodeBlock/Table/BlockQuote/Rule 的 `(源 byte offset, 当前渲染行)`。
- `parse` 仍返回 `Text<'static>`，内部复用 `parse_with_source_map`。
- 映射按源 offset 排序、按 offset 去重。

### 2. MarkdownPreview

`helix-term/src/ui/markdown_preview.rs`：

- 持有整篇 `Text`、`source_lines` 映射、`anchor_line`、`anchor_scroll(width, 视觉行)` 缓存。
- `scroll_to_source(byte)`：取 ≤ 光标的最近块起点对应的渲染逻辑行。
- `anchored_scroll(width)`：用 `Paragraph` 的 `WordWrapper` 计算锚点之前的视觉行数，
  保证换行/CJK/宽度变化下滚动位置准确。
- float：`internal_scroll = false`，实现 `Component::initial_scroll`，由 `Popup` 第一帧采用。
- pane：`with_internal_scroll()`，每帧按光标重新定位。
- `required_size` 用真实 wrap 高度；float 在文末附近补足尾部空白，让光标块能滚到首行。

### 3. Popup 首帧滚动

`helix-term/src/compositor.rs` / `helix-term/src/ui/popup.rs`：

- `Component::initial_scroll(area)` 默认 `None`。
- `Popup` 新增 `scroll_initialized`：第一帧调用内容 `initial_scroll`，之后完全由用户滚动。
- 既有 j/k/↑/↓/C-e/C-y/g/G/Home/End/PageUp/PageDown/C-d/C-u 与滚轮行为不变。

### 4. float 命令

`:markdown-preview-float`：

- 取当前 view 的光标 byte offset。
- 整篇文本构造 `MarkdownPreview`，`scroll_to_source(byte)` 设置锚点。
- 放入 modal `Popup`（124 宽、80% 高、圆角、无滚动条但可滚）。

### 5. pane 命令

`:markdown-preview-pane`：

- 核心 leaf `MarkdownPreviewPanel`，右侧 40%，toggle。
- 焦点留在编辑器。
- 每帧读取当前焦点 view/doc 的光标；document version/主题/标题变化时重解析整篇，
  光标移动只更新 `anchor_line`。
- 关闭：再次执行命令（`remove_type::<MarkdownPreviewPanel>`）。

## 测试

- `Markdown::parse_with_source_map` 单测：标题/正文 offset 映射到正确渲染行。
- float integration：
  - 光标在文件后部，打开后第一条内容对应该光标块；
  - `g` 能滚回文首并看到光标前的 filler；
  - `j`、滚轮、PageDown 均能滚动；Esc 关闭。
- pane integration：
  - 打开右侧 pane，焦点仍在编辑器；
  - `:goto` 后部块时右侧跟随；
  - 光标移回上方时右侧显示之前的内容；
  - `iZ<esc>` 仍能编辑；再次执行关闭。

## 限制

- 不渲染图片；链接只显示文本。
- 光标在超长段落中间时，定位到段落块首，不是段内精确行。
- 代码块保留 tree-sitter 高亮（核心 `Markdown`）。
