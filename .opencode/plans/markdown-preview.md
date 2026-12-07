# Markdown 预览（float + 右侧 pane）

## 决策

- `:markdown-preview-float`：保留现有模态浮层外观/尺寸/Esc 关闭；只增加“从光标所在块开始渲染”和滚动。
- `:markdown-preview-pane`：右侧 split 的只读实时预览，编辑时跟随光标；再次执行关闭。
- 不保留 `:markdown-preview` / `:md-preview` 别名。
- 不做行号映射：直接从光标所在 Markdown 块的源文本切片渲染，避免换行/宽字符导致的行号错位。

## 实现

### 1. Markdown 块起点

`helix-term/src/ui/markdown.rs`：

- `Markdown::block_starts(contents) -> Vec<usize>`：`pulldown-cmark` 的 `into_offset_iter` 记录 Heading/Paragraph/Item/CodeBlock/Table/BlockQuote 的源 byte offset。
- `Markdown::block_start_for(contents, offset)`：取 ≤ 光标的最近块起点。
- `parse` 返回 owned `Text<'static>`，可被预览缓存。

### 2. MarkdownPreview

`helix-term/src/ui/markdown_preview.rs`：

- 持有已解析 `Text`、标题、footer、`scroll: Option<usize>`。
- `scroll = None`：使用外层 `cx.scroll`（float Popup 管理）。
- `scroll = Some(0)`：pane 本地固定顶部。
- `handle_event`：Esc/q 关闭；j/k/↑/↓/C-e/C-y/PageUp/PageDown/C-d/C-u/g/G 交给 Popup 滚动；其他键吞掉。

### 3. Popup 滚动

`helix-term/src/ui/popup.rs`：

- 滚轮：`has_scrollbar || scrollable` 都处理（float 用 `with_scrollbar(false)` 但仍能滚）。
- `scrollable` 时支持 j/k/↑/↓/C-e/C-y/g/G/Home/End 单行/顶部/底部滚动。
- PageUp/PageDown、C-d/C-u 保持。

### 4. float 命令

`:markdown-preview-float`：

- 取当前 view 的光标 byte offset。
- `block_start_for` 找到光标块，从该 byte 切片。
- `MarkdownPreview` 解析切片，放入 modal `Popup`（124 宽、80% 高、圆角）。
- 打开位置从块首开始；可向下滚，不能滚回块之前。

### 5. pane 命令

`:markdown-preview-pane`：

- 核心 leaf `MarkdownPreviewPanel`，右侧 40%，toggle。
- 焦点留在编辑器。
- 每帧读取当前焦点 view/doc 的光标；按 `block_start_for` 找块；块变化/版本变化/主题变化时重解析切片，否则复用缓存。
- 预览固定从块首显示（`scroll = 0`），随光标切块实时更新。
- 关闭：再次执行命令（`remove_type::<MarkdownPreviewPanel>`）。

## 测试

- `Markdown::block_starts` / `block_start_for` 单测（heading/paragraph/code）。
- float integration：
  - 光标在文件后部，打开后第一条内容对应光标块；
  - `j` 与 PageDown 都能滚动；
  - Esc 关闭。
- pane integration：
  - 打开右侧 pane，焦点仍在编辑器；
  - `:goto` 到后部块，右侧内容跟随；
  - `iZ<esc>` 仍能编辑；
  - 再次执行关闭。
- 现有 markdown/picker/which-key/commandline/LSP hover 测试保持通过。

## 限制

- 预览从光标块开始，之前的内容不可滚回。
- 不渲染图片；链接只显示文本。
- pane 只显示光标所在块起的内容，不是整篇文档滚动视图。
- 代码块保留 tree-sitter 高亮（核心 `Markdown`）。
