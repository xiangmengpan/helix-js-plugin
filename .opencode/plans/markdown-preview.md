# Markdown 预览（内置 core + 表格/任务列表/引用块）

## 决策

**直接内置到 core**，不新增 `helix.markdown.*` JS API，也不做 `plugins/markdown-preview`。

## 目标

在 Helix fork 里增加 `:markdown-preview`：

- **弹窗预览**当前 buffer 的 Markdown（含未保存修改），不编辑。
- 复用 `helix-term/src/ui/markdown.rs` 的渲染器。
- 圆角框 + 文件名标题 + 底部提示，和 picker / commandline 风格一致。
- 支持滚动：PageUp/PageDown、C-d/C-u、鼠标滚轮。
- `Esc` / `q` 关闭；其他键吞掉，不落回编辑器。
- 补齐渲染器：表格、任务列表、引用块。
- 弹窗默认 124 列宽（阅读宽度），高度 80%。

## 现状

`ui::Markdown`（`helix-term/src/ui/markdown.rs`）已经支持：

- 标题 `markup.heading.1..6`
- 粗体/斜体/删除线
- 有序/无序列表
- 行内代码、代码块（按语言语法高亮）
- 分隔线
- 自动换行；`cx.scroll` 滚动

目前只用于 LSP hover / completion 文档。缺入口、表格/任务列表/引用块，以及浮动浮层的滚动支持。

## 设计

### 1. `Popup::scrollable(true)`

`helix-term/src/ui/popup.rs`：

- 新增字段 `scrollable: bool`（默认 false）+ builder `pub fn scrollable(mut self, yes: bool)`。
- `render_info_float`：
  - `scrollable` 为 true 时，`child_height = contents.required_size(inner_size).1`（取内容高度）；
  - 否则保持现在的 `inner_h`。
- 现有 hover/completion/bottom 浮层不设置 ⇒ 行为不变。

### 2. `ui::MarkdownPreview` 组件

新文件 `helix-term/src/ui/markdown_preview.rs`（在 `ui/mod.rs` 导出）：

```rust
pub struct MarkdownPreview {
    markdown: Markdown,
    title: String,
}
```

- `new(title, contents, loader)`。
- `render`：
  - `Block::bordered().border_type(BorderType::Rounded)`
    - 边框 `ui.virtual`，标题 `ui.text`
    - 标题 = 文件名（无路径时 `[scratch]`）
  - 底边框写 `Esc 关闭 · PageUp/Down 滚动`（`ui.text.inactive`）
  - 内部调用 `markdown.render(inner, surface, cx)`（沿用 `cx.scroll`）
- `required_size`：`markdown.required_size()` + 上下边框。
- `handle_event`：
  - `Esc` / `q`（无修饰）⇒ `Consumed(Some(close))`（`compositor.pop()`）
  - `PageUp/PageDown/C-d/C-u`、鼠标 ⇒ `Ignored(None)`，交给 `Popup` 滚动
  - 其他键 ⇒ `Consumed(None)`（模态预览，不落到编辑器）

### 3. `:markdown-preview` 命令

`helix-term/src/commands/typed.rs`：

```rust
fn markdown_preview(cx: &mut Context) -> anyhow::Result<()> {
    let (_, doc) = current_ref!(cx.editor);
    let title = doc.path().and_then(|p| p.file_name())...;
    let text = doc.text().to_string();
    let content = ui::MarkdownPreview::new(title, text, cx.editor.syn_loader.clone());
    let popup = ui::Popup::new("markdown-preview", content)
        .floating(Some(124), None, None) // 124 列宽，高度默认 80%
        .scrollable(true);
    cx.push_layer(Box::new(popup));
    Ok(())
}
```

- 注册到 `TYPABLE_COMMAND_LIST`：`name: "markdown-preview"`，`completer: none`，`Signature::DEFAULT`。
- 任何 buffer 都可以预览；代码块按语言高亮。
- 关闭由组件处理（不用 `auto_close`，避免误触关闭并透传按键）。

### 4. Markdown 渲染器补齐

`helix-term/src/ui/markdown.rs`：

- 打开 `Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS`。
- **表格**：
  - 状态：`alignments`, 当前行/单元格, 汇总的 rows。
  - `End(Table)` 时计算每列显示宽度（`UnicodeWidthStr`，限制单元格最大宽度 ~40）。
  - 输出：
    ```
    Header │ Header2
    ───────┼────────
    cell   │ cell
    ```
  - 表头用 `markup.heading` / 加粗；分隔符 `punctuation.special`；正文 `ui.text`。
  - 对齐按 `Alignment::{Left, Center, Right}`。
- **任务列表**：`Event::TaskListMarker(checked)` → `[x] ` / `[ ] `，列表色。
- **引用块**：
  - 维护 `quote_depth`；每行前缀 `│ `.repeat(depth)。
  - 引用内文字用 `ui.text.inactive`。
- **链接**：v1 只保留链接文字；URL 作为后续可选（` (url)` 或 OSC 8）。

### 5. 键位

- 命令：`:markdown-preview` / `:md-preview`。
- `init.js` 顶层**不支持** `helix.map`（实测 bootstrap 会报 `not a callable function`）。
  需要键位时在插件里绑定：
  ```js
  helix.map("normal", "space m p", "markdown-preview");
  ```
  或在默认 keymap 里绑定 `":markdown-preview<ret>"`。
- 默认只保留命令，不引入全局键位。

## 文件清单

- `helix-term/src/ui/popup.rs`：`scrollable` 字段/builder + float 高度
- `helix-term/src/ui/markdown_preview.rs`（新）
- `helix-term/src/ui/mod.rs`：导出
- `helix-term/src/ui/markdown.rs`：表格/任务列表/引用块
- `helix-term/src/commands/typed.rs`：`markdown_preview` + 命令表
- `helix-term/tests/test/`：预览集成测试（新文件或并入 `commands.rs`）
- `book/src/generated/typable-cmd.md`：`cargo xtask docgen` 重新生成
- `~/.config/helix/init.js`：可选 `space m p`

## 测试

- `markdown.rs` 单元测试：
  - 表格：表头/分隔线/单元格对齐/列宽
  - 任务列表：`[x]` / `[ ]`
  - 引用块：`│ ` 前缀和嵌套
- `popup.rs` 单测：`scrollable` 的 `child_height` 来自 `required_size`；默认 false 行为不变
- 集成测试：
  - 打开临时 `README.md`（含标题、代码块、表格、任务列表、引用）
  - `:markdown-preview<ret>` 后屏幕出现渲染后的标题文本（无 `#` 标记）、表格 `│`、代码内容
  - `PageDown` 后出现后面的内容；`Esc` 关闭，回到编辑器
- 手动：
  - 100×30 下弹窗约 100×24（终端不足 124 列时 clamp）
  - 200×30 下 124 列宽、居中
  - CJK 标题/表格宽度不错位

## 提交批次

1. `feat(popup): floating 浮层支持内容滚动`
2. `feat(markdown): 表格/任务列表/引用块渲染`
3. `feat(markdown-preview): 圆角预览组件 + :markdown-preview`
4. `test/docs(markdown-preview): 集成测试与生成文档`
5. release 构建 + 安装 `~/.local/bin/hx`

## 暂不做

- 侧边常驻、随编辑实时更新的预览（需要新 leaf / plugin panel + 增量重渲染）。
- 图片渲染（TUI 只能显示 alt 文本）。
- 可点击链接（OSC 8）。
- 预览跳转到光标所在章节。
