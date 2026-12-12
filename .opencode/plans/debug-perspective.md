# 调试工作区（Debug Perspective）

> 目标：进入调试时切到一个干净的「代码 + dapui」布局；整个会话期间保持不动；
> 最后一个会话结束后恢复进入前的布局、焦点、当前 buffer/光标/滚动。

## 1. 用户可见行为

```text
:debug-start
  → 保存当前编辑器状态
  → 布局收拢为主编辑器 + dapui（右树 / 底部 REPL·Output）
  → 整个会话保持这个布局

继续 / 单步
  → 只更新高亮、变量树、光标；不恢复、不重开、不重新分屏

最后一个会话 terminated / exited
  → 关闭本次调试新开的 pane / 面板
  → 恢复 layout + 焦点 + 主编辑器原来显示的文档/光标/滚动
```

- 不再使用 dapui 的 stop 级 `perspective`（它会每次 continue 就恢复，导致来回闪）。
- perspective 归核心：布局/焦点/文档恢复是核心不变量，dapui 只负责画面板。

## 2. 核心机制

### 2.1 收拢布局，而不是拆掉

`LayoutTree::collapse_to_editor()`：

- 把根节点替换成单个 `Leaf { id: 0 }`（主编辑器）
- 清空 `active/zoomed/floats/stacks/minimized/fixed/rail/dock` 的**树内**状态
- 把非 0 叶子的 `pane_content` 搬进 `hidden_panes` 旁表：组件仍活着，但不在树里
  ⇒ 不会被命令/聚焦/渲染误碰
- `restore(dump)` 的 `live` 合并旁表，重建时把内容挂回原 pane
- `claimed_view_ids()` 合并旁表，原 BufferLeaf 的 view 不会被主编辑器重复渲染
- `hidden_content_ids()` 把旁表算作「有归属」，不会出现在 ibuffer 的隐藏列表

为什么不是关闭 pane：关闭会销毁组件（终端 pty / 面板状态），无法恢复。

### 2.2 进入 / 退出

新增 `Compositor::debug_perspective: Option<DebugPerspective>`：

```rust
struct DebugPerspective {
    layout: serde_json::Value,       // main_tree.dump()
    view: Option<SavedEditorView>,   // 进入前主编辑器（未认领）view
}

struct SavedEditorView {
    id: ViewId,
    view: View,          // doc/jumps/history 等整套 View
    selection: Selection,
    offset: ViewPosition,
}
```

- 进入：
  1. `layout = serde_json::to_value(main_tree.dump())`
  2. 保存主编辑器当前 view：`focus`、`View` clone、selection、view offset
  3. `main_tree.collapse_to_editor()`
  4. `sync_editor_focus` + `sync_layout_cache`
- 退出：
  1. 关闭当前树里所有非 0 叶子（这些只可能是调试期间新开的；原布局的叶子已被隐藏）
     - `PluginPanel` 先 `helix_js::close_panel_state(id)`，再移除
     - `BufferLeaf` 走 `remove_buffer_leaf`（同步关闭 view）
  2. `main_tree.restore(&layout)`
  3. 恢复主编辑器 view：`*tree.get_mut(focus) = view`、`doc.set_selection`、
     `doc.set_view_offset`
  4. `tree.focus = focus`、`sync_editor_focus`、`sync_layout_cache`
  5. 恢复失败（view/doc 已不存在）时跳过对应部分，不 panic

### 2.3 触发时机（会话级）

- `Registry::has_sessions()`：只算已就绪会话。
- `Application::pump_term_events()`：
  - **开始**：`compositor.ensure_debug_perspective(&mut editor, js)`
    （有会话且未进入 ⇒ 进入；此时 dapui 还没处理本轮事件，不会把面板开在旧布局里）
  - **结束**（`apply_ui_requests` 之后）：`compositor.release_debug_perspective(&mut editor, js)`
    （没有会话且已进入 ⇒ 退出；dapui 的 `dap-terminated` 已经先把面板关掉）

多会话：第一个会话进入，最后一个会话结束才退出。

### 2.4 根因修复

- `jump_to_stack_frame` 不再需要改：进入后主编辑器是唯一代码 pane，
  `Action::Replace` 替换的是主编辑器 view；退出时用快照恢复它的 doc/selection/offset。
- 用户原来的其它 split view 一直藏在旧布局里，调试期间不会被替换。

## 3. 具体改动

| 文件 | 改动 |
|---|---|
| `helix-term/src/ui/layout.rs` | 新增 `collapse_to_editor()`；`LayoutDump` 增加 `dock` 并 restore |
| `helix-term/src/compositor.rs` | 新增 `DebugPerspective` 字段 + `ensure_debug_perspective` / `release_debug_perspective`；关闭调试叶子 |
| `helix-term/src/application.rs` | `pump_term_events` 开始/结束各调用一次 |
| `helix-dap/src/registry.rs` | 新增 `has_sessions()` |
| `plugins/dapui/plugin.js` | 删除 `perspective` / `PERSP` / apply/restore 调用 |
| `plugins/dapui/tests/dapui.test.js` | 删除 perspective 两条测试 |
| `docs/dap-usage.md` | 删除 `perspective` 行，补「调试工作区」说明 |
| `docs/plugin-api.md` | 同步 dapui 配置表/调试视角说明 |

## 4. 验证

- 单测：`LayoutTree::collapse_to_editor` + `dump/restore` 往返；
  `LayoutDump` 的 `dock` 恢复。
- `cargo test -p helix-term --lib`
- `cargo test -p helix-term --features integration --test integration -- --skip server_arsenal --skip plugin_input_multiline`
- `node --test plugins/dapui/tests/dapui.test.js`
- 手工：`hx` → `:debug-start` → 停 → 步进 → `T` 结束，确认：
  - 调试期间只有一个代码 pane + dapui
  - 结束后原分屏/终端/面板、当前文件、光标、滚动都回来

## 5. 风险 / 边界

- 调试期间用户手动新开/关闭 pane：退出时统一关闭非 0 叶子，属于预期。
- 用户在主编辑器里改了代码：文档内容不恢复，只恢复「哪个文档、光标、滚动」。
- 主编辑器 view 被用户 `:bc` 关掉：退出时跳过 view 恢复，只恢复布局。
- 浮窗 / 堆叠 / dock 由 dump/restore 原样带回；`dock` 是新增字段。
- 不做真正的双 workspace（随时切回原布局）；后续需要再加。
