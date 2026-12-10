# Markdown 预览（float / pane）

> 核心命令，不依赖插件。两条命令共享同一套 Markdown 渲染：标题、段落、列表、引用块、
> 任务列表、表格与代码块（代码块保留 tree-sitter 高亮）。

## `:markdown-preview-float`

以**模态浮层**预览当前 buffer 的整篇 Markdown，打开时滚动到**光标所在块**。

- 打开：圆角浮层，宽度上限 124 列、高度 80% 视口；标题是文件名。
- 起点：解析整篇文档，把光标源 offset 映射到最近的块（heading / paragraph / item /
  code block / table / blockquote）对应的渲染行，并把该行滚到视口顶部。
- 光标前的内容不会丢：`g` / `Home` / `PageUp` / `k` 都能继续向上滚。
- 滚动：`j`/`k`、`↑`/`↓`、`C-e`/`C-y`、`PageUp`/`PageDown`、`C-d`/`C-u`、`g`/`G`、`Home`/`End`。
- 关闭：`Esc` 或 `q`。

## `:markdown-preview-pane`

在**右侧分屏**打开只读实时预览（默认 40% 宽）。

- 焦点留在编辑器；继续编辑时，预览跟随**当前焦点 buffer 的光标**。
- 解析整篇文档；只在切换文档、文档版本、主题或标题变化时重新解析，光标移动只更新滚动位置。
- pane 内按光标所在块滚动，**不限制**光标之前的内容：光标移回上方时同样可显示。
- 再次执行 `:markdown-preview-pane` 关闭。

## 滚动映射

- `Markdown::parse_with_source_map` 在解析时记录 `(源 byte offset, 渲染逻辑行)`。
- 预览按内容宽度用与 `Paragraph` 相同的 `WordWrapper` 计算锚点行之前的**视觉行数**，
  因此换行、CJK 宽字符和终端宽度变化不会导致错位。
- float 在文末附近会给内容补足尾部空白，使光标块仍能滚到视口第一行。

## 限制

- 不渲染图片；链接只显示文本。
- 光标在超长段落中间时，预览定位到该段落的**块首**，不是段内的精确行。

## 相关

- 命令文档：[`../book/src/generated/typable-cmd.md`](../book/src/generated/typable-cmd.md)
- 实现：`helix-term/src/ui/markdown.rs`、`helix-term/src/ui/markdown_preview.rs`
- 弹层滚动：[`plugin-api.md` §4.8](plugin-api.md#48-ui面板与鼠标) 的弹窗与 `Popup` 滚动说明
