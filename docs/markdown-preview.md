# Markdown 预览（float / pane）

> 核心命令，不依赖插件。两条命令共享同一套 Markdown 渲染：标题、段落、列表、引用块、
> 任务列表、表格与代码块（代码块保留 tree-sitter 高亮）。

## `:markdown-preview-float`

以**模态浮层**预览当前 buffer 的 Markdown，从**光标所在块**开始渲染。

- 打开：圆角浮层，宽度上限 124 列、高度 80% 视口；标题是文件名。
- 起点：取 `Markdown::block_start_for` 找到 ≤ 光标的最近块（heading / paragraph / item /
  code block / table / blockquote），从该块源文本切片渲染。
- 滚动：`j`/`k`、`↑`/`↓`、`C-e`/`C-y`、`PageUp`/`PageDown`、`C-d`/`C-u`、`g`/`G`、`Home`/`End`。
- 关闭：`Esc` 或 `q`。

## `:markdown-preview-pane`

在**右侧分屏**打开只读实时预览（默认 40% 宽）。

- 焦点留在编辑器；继续编辑时，预览跟随**当前焦点 buffer 的光标**。
- 只在光标所在块变化、文档版本变化或主题变化时重新解析，否则复用缓存。
- 固定从块首显示（不跟随滚动）。
- 再次执行 `:markdown-preview-pane` 关闭。

## 限制

- 预览从光标所在块开始，之前的内容不能滚回去看（float 与 pane 都是）。
- 不渲染图片；链接只显示文本。
- pane 显示的是“光标所在块起”的切片，不是整篇文档的滚动视图。
- 不做行号映射：直接按块源文本渲染，避免换行 / 宽字符导致的行号错位。

## 相关

- 命令文档：[`../book/src/generated/typable-cmd.md`](../book/src/generated/typable-cmd.md)
- 实现：`helix-term/src/ui/markdown.rs`、`helix-term/src/ui/markdown_preview.rs`
- 弹层滚动：[`plugin-api.md` §4.8](plugin-api.md#48-ui面板与鼠标) 的弹窗与 `Popup` 滚动说明
