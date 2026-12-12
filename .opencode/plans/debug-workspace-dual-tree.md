# 双布局树调试工作区

> 目标：调试工作区与原工作区**同时存在**，调试中可以切回原布局看代码/改文件；
> 切回调试时恢复离开时的停止文件；最后一个会话结束后回到原工作区。
> 停止时如果人在原工作区，自动切回调试工作区再跳源码。

## 1. 用户可见行为

```text
:debug-start
  → 创建 debug workspace，并切过去（主编辑器 + dapui）

:debug-workspace            切换 user/debug
:debug-workspace user       回原布局（分屏、终端、面板、原文档、光标、滚动）
:debug-workspace debug      回调试布局（停止文件 + dapui）
space G w                   同上（Debug 菜单）

dap-stopped 且人在原工作区
  → 自动切回 debug workspace，再跳到停止行

最后一个会话结束
  ├─ 人在 debug：切回 user（恢复 user 的文档/光标/滚动），收掉 debug tree
  └─ 人在 user ：不切换，只收掉 debug tree
```

## 2. 数据模型

```rust
enum WorkspaceKind { User, Debug }

struct SavedEditorView {
    id: ViewId,
    view: View,            // doc / jumps / history
    selection: Selection,
    offset: ViewPosition,
}

struct StoredWorkspace {
    kind: WorkspaceKind,
    tree: LayoutTree,
    view: Option<SavedEditorView>,
}

// Compositor
main_tree: LayoutTree,       // 当前 active 的树
active_kind: WorkspaceKind,
inactive: Option<StoredWorkspace>,
```

- 永远只有一个 active tree；`self.main_tree` 保持原字段名，避免大面积改动。
- `inactive` 只可能是另一棵（user 或 debug）。
- 进入调试 = 新建 debug tree + 把 user tree 存进 `inactive`。
- 退出调试 = 丢弃 debug tree（必要时先切回 user）。

## 3. 主编辑器 view

`editor.tree` 的规范 view 是全局的，两棵树共享。切换时：

- 捕获当前 active 树的**规范 view**（未被 BufferLeaf 认领的那个）：
  `View` clone + selection + view offset；
- 存进离开的 workspace；
- 把目标 workspace 的 saved view 写回同一个 view id；
- 焦点不在这里设：切完树后由 `sync_editor_focus` 按目标树的 active 叶子决定。

规范 view 的 doc 在 debug 工作区可以是停止文件，在 user 工作区是原文件；
两边的光标/滚动各自独立。

## 4. 防止双画：external claimed views

切到 debug 时，user tree 的 BufferLeaf view 仍在 `editor.tree` 里。
`LayoutTree` 增加：

```rust
external_claimed: Vec<ViewId>
```

- `intrinsic_claimed_view_ids()`：只算本树 `pane_content` 里的 BufferLeaf；
- `claimed_view_ids()`：intrinsic + external；
- 切换时：`新 active.external_claimed = 旧 active.intrinsic_claimed_view_ids()`；
- debug tree 销毁时：清空 user tree 的 external。

## 5. 切换流程

```text
switch_workspace(target):
  if target == active: return false
  let Some(mut other) = inactive.take() else return false
  if other.kind != target: 放回; return false

  let leaving_view = capture_canonical(main_tree, editor)
  let editor_comp = main_tree.take_editor()
  let old_tree = replace(&mut main_tree, other.tree)
  main_tree.set_editor(editor_comp)
  restore_canonical(editor, other.view.take())
  main_tree.set_external_claimed(old_tree.intrinsic_claimed_view_ids())
  inactive = Some(StoredWorkspace { kind: active_kind, tree: old_tree, view: leaving_view })
  active_kind = target
  pane_labels = None
  sync_editor_focus
  sync_layout_cache
```

- `restore_canonical` 不设置 `editor.tree.focus`；由 `sync_editor_focus` 负责。
- 目标 view/doc 已不存在时跳过恢复。
- `SavedEditorView` 需要 `Clone`（进入调试时 debug 的初始 view 可复制 user 的）。

## 6. 进入 / 退出

### 进入（ensure_debug_perspective）

```text
if 已有 debug workspace: return
if 没有会话: return
close_panels_owned_by("dapui")     // 重置 user tree 里旧的 dapui 面板
let user_view = capture_canonical()
let mut debug_tree = LayoutTree::default()
move EditorView: main_tree.take_editor() -> debug_tree.set_editor()
let user_tree = replace(&mut main_tree, debug_tree)
inactive = Some(User { tree: user_tree, view: user_view })
active_kind = Debug
main_tree.external_claimed = user_tree.intrinsic_claimed_view_ids()
pane_labels = None
sync_editor_focus + sync_layout_cache
```

### 退出（release_debug_perspective）

```text
if 还有会话: return
if 没有 debug workspace: return

if active == Debug:
    switch_workspace(User)       // 恢复 user 的 view
// 此时 active = User，inactive = Debug
let debug = inactive.take()
close_workspace_leaves(debug.tree)   // 关 dapui 面板 + BufferLeaf view
drop debug.tree
main_tree.clear_external_claimed()
sync_editor_focus + sync_layout_cache
```

`close_workspace_leaves` 需要作用于任意 `&mut LayoutTree`，不能只作用于 `main_tree`：

- 非 0 叶子；
- `PluginPanel` 先 `helix_js::close_panel_state(id)`；
- rail 走 `tree.take_rail()`；
- BufferLeaf 先记 view id，`tree.remove(leaf)` 后 `editor.close(view)`；
- 其它叶子 `tree.remove(leaf)`；
- 最后统一 sync。

## 7. 停止自动切回

`Application::handle_editor_event` 的 `DebuggerEvent`：

```rust
if let Payload::Event(ev) = &payload {
    if ev.event == "stopped" {
        compositor.ensure_debug_perspective(&mut editor, js);
        compositor.switch_to_debug(&mut editor, js);
    }
}
editor.handle_debugger_message(id, payload).await;
```

保证 `jump_to_stack_frame` 在 debug tree 的规范 view 上执行。

## 8. 命令 / 键位

- `:debug-workspace` / `:debug-workspace user|debug`：
  - 新增 typed command；
  - 通过 `dispatch_blocking` 调 `Compositor`。
- `MappableCommand::debug_workspace_toggle`：给 `space G w` 用。
- `keymap/default.rs` 的 `space G` 菜单加 `"w"`。
- `dap_keymap_matches_space_g` 单测：菜单允许额外 `l` 和 `w`（`w` 不进暂停表，
  因为 `space` 在暂停层是 Pass，会落到普通模式）。

## 9. dapui 兼容

- `focus_panel_by_id` 增加 `&mut Editor` 参数：
  - 先在 active tree 找；
  - 找不到再在 inactive tree 找，找到就切到对应 workspace 再聚焦；
  - 都找不到返回 false。
- 这样 `A-1` / `A-2` / `:dapui` 在原工作区按下会自动切回调试工作区。
- `close_panel_by_id` 不跨树；debug tree 销毁时由 `close_workspace_leaves` 统一清。

## 10. 清理旧机制

- 删除 `LayoutTree.hidden_panes`、`collapse_to_editor`、`restore` 里的旁表合并、
  `hidden_content_ids` 的旁表分支、`claimed_view_ids` 的 hidden 分支。
- 保留 `LayoutDump.dock` 往返与 `detach_pane` 清 dock。
- `SavedEditorView` 从 `DebugPerspective` 迁移到 workspace。

## 11. 测试

- `LayoutTree`：
  - `take_editor` 后 leaf 0 无组件、`set_editor` 能挂回；
  - `external_claimed` 计入 `claimed_view_ids`，`intrinsic` 不计；
  - `dock` 往返（已有）。
- 集成 `debug_perspective`：
  1. 进入调试 → debug active；
  2. `switch_to_user` → 原分屏/原文档/光标回来；
  3. `switch_to_debug` → 调试布局/停止文件回来；
  4. 结束会话 → 回到 user；
  5. 人在 user 时调用 `switch_to_debug`（模拟 stopped 自动切回）。
- 全量 lib + integration + `node --test plugins/dapui/tests/dapui.test.js`。

## 12. 文档

- `docs/dap-usage.md`：新增工作区切换、`space G w`、停止自动切回。
- `docs/plugin-api.md`：双 workspace、active tree、`focus_panel` 跨树行为。
