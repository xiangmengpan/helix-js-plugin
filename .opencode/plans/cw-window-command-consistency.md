# C-w Window 命令一致性（P0）

> 背景：`C-w` 已由 `input_router` 接管为 Pane 模式前缀；但 `space w`
> 仍走上游 keymap Window 菜单，其中的 `jump_view_*` / `swap_view_*` /
> `rotate_view` / `wclose` 仍操作 core view tree，与 compositor 的
> `main_tree`（BufferLeaf）不同步。
>
> 目标：把 `space w` 与 `C-w` 都收敛到 compositor 布局树；嵌套 split 下
> 焦点、交换、关闭行为一致。

## P0 改动

1. `helix-term/src/commands.rs`
   - `jump_view_left/right/up/down` → `cx.callback` 中调用
     `compositor.focus_leaf_dir(active, dir, first, scope, js)` + `sync_editor_focus`。
   - `swap_view_*` → `compositor.swap_leaf_dir(...)` + `sync_editor_focus`。
   - `rotate_view` / `rotate_view_reverse` → `compositor.cycle_focus(...)`。
   - `wclose` → `compositor.close_active_leaf(...)`。
2. `helix-term/src/compositor.rs`
   - 新增 `pub fn cycle_focus(forward, editor, js)`（复用现有 Pane 循环逻辑）。
   - 新增 `pub fn close_active_leaf(editor, js)`（从 `window_mode_close` 抽出）。
   - `window_mode_cycle_focus` / `window_mode_close` 改为调用新方法。
3. 测试
   - 嵌套 split：`:vsplit` → `:hsplit` → `space w h/j/k/l` 焦点正确。
   - `space w H/J/K/L` 交换正确。
   - `space w q` 关闭活动 BufferLeaf，不留僵尸。
   - `space w w` 循环焦点。
4. 文档
   - README / `docs/plugin-api.md`：说明 `space w` 与 `C-w` 共用 compositor 行为。

## 暂不做

- `space w o`（wonly）、`space w t`（transpose）尚未接入布局树；先保留/隐藏。
- Pane 键位上游冲突重排（`s/w/f`）单独做。

## 验收

- `cargo test -p helix-term --lib`
- `window_mode` / `pane_modes` / `window_split` 集成测试
- 手工：嵌套 split 下 `space w` 与 `C-w` 的 h/j/k/l、H/J/K/L、q、w 行为一致。
