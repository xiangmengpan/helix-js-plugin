# dapui 模块化重构

## 现状

- `plugins/dapui/plugin.js` 约 7.2k 行
- `lib/` 约 1k 行
- 单文件测试约 4.6k 行
- 72 个命令 / 34 个配置项

目标：**增量拆分，不改变行为**；每一步都可测试、可回滚。

## Stage 1：配置 schema

- 新增 `plugins/dapui/lib/config.js`
- 把 `helix.define_config("dapui", {...})` 的 schema 移进去
- `plugin.js` 只保留：
  ```js
  const DAPUI_CONFIG = load_module("./lib/config.js");
  helix.define_config("dapui", DAPUI_CONFIG);
  ```
- 测试：现有 node tests + api-check + runtime sync

## Stage 2：命令注册表

- 新增 `plugins/dapui/lib/commands.js`
- 先只移**命令描述数据**（name/doc/action 字符串），执行函数仍由 plugin 注入
- 后续再把命令实现按功能域迁出

## Stage 3：树 / 底部 UI

- `lib/tree.js`：变量树渲染、flatten、watch、节点操作
- `lib/bottom.js`：Output/REPL/Breakpoints 渲染与键位
- plugin.js 保留事件、DAP 请求、共享状态接线

## Stage 4：功能域

按低耦合顺序拆：

1. `lib/breakpoints.js`
2. `lib/output.js`
3. `lib/repl.js`
4. `lib/disasm-memory.js`
5. `lib/sessions.js`

## Stage 5：测试拆分

- 按功能拆 `tests/`
- 共享 fake host / fixtures
- 保证 node test 数量和覆盖不下降

## 约束

- 不改用户可见行为
- 每阶段只搬代码，不同时改逻辑
- 每阶段运行 `node --test plugins/dapui/tests/dapui.test.js`
- 每阶段同步 runtime / `~/.config`
- 每阶段运行 `cargo xtask api-check`
- 不构建 release hx，除非用户明确要求

## 进度

- Stage 1 done：`lib/config.js` 提取 36 个配置项；plugin.js 改为
  `load_module("./lib/config.js")` + `helix.define_config`。
  - dapui node tests：193 passed
  - runtime / `~/.config` 已同步
  - api-check 全绿
- 未构建 release hx。

- Stage 2 done：`lib/commands.js` 提供集中注册入口；plugin.js 的 72 个
  `helix.register_command` 全部改为 `COMMANDS.register`，并记录命令名/文档。
  - dapui node tests：193 passed
  - runtime / `~/.config` 已同步
  - api-check 全绿

- 开始 Stage 3：`lib/sort.js` 提取变量树排序纯逻辑；
  plugin.js 的 `sort_var_nodes` 改为调用模块。dapui tests 193 passed；api-check 全绿。

- Stage 3 继续：`lib/tree.js` 提取 flatten / refresh_visible / collapse_all / collapse_node；
  plugin.js 用 TREE 注入 T/num/L/say。plugin.js 7044 -> 6920 行；tests 193；api-check 全绿。

- Stage 3 继续：`lib/tree-render.js` 提取 render_tree；依赖注入 FOCUS/theme_style/
  session_badge/locals_summary/tree_spans 等。plugin.js 6920 -> 6861；tests 193；
  runtime/lib 同步；api-check 全绿。

- Stage 3 完成：`lib/tree-spans.js` 提取 tree_spans；plugin.js 6861 -> 6796。
  tests 193；runtime/lib 同步；api-check 全绿。

- Stage 4 开始：`lib/bottom-format.js` 提取 output_line_text / bp_spans / bp_columns；
  plugin.js 6796 -> 6742；tests 193；runtime/lib 同步；api-check 全绿。

- Stage 4 继续：`lib/output.js` 提取 Output 环形缓冲/会话过滤/状态着色/output_view；
  plugin.js 6742 -> 6676；tests 193；runtime/lib 同步；api-check 全绿。

- Stage 4 继续：`lib/repl.js` 提取 REPL 历史持久化、多行判断、repl_push；
  plugin.js 6676 -> 6614；tests 193；runtime/lib 同步；api-check 全绿。

- Stage 4 继续：`lib/breakpoints.js` 提取 bp_list/bp_key/bp_visible_list/
  bp_current/bp_marked；plugin.js 6614 -> 6552；tests 193；runtime/lib 同步；
  api-check 全绿。

- Stage 4 继续：`lib/dap-compat.js` 提取 typed API/request 回退包装；
  plugin.js 6552 -> 6470；tests 193；runtime/lib 同步；api-check 全绿。

- Stage 4 继续：`lib/memory.js` 提取 memory_supported/load/page/write/show；
  plugin.js 6470 -> 6388；tests 193；runtime/lib 同步；api-check 全绿。

- Stage 4 继续：`lib/disasm.js` 提取 disasm_supported/load_disasm/follow_disasm_ip/page_disasm；
  DISASM_COUNT 提前定义。plugin.js 6388 -> 6341；tests 193；api-check 全绿。

- Stage 4 继续：`lib/modules.js` 提取 modules/loadedSources 缓存与 Picker、
  modules_of/sources_of/source_cache_key/clear_session_caches；plugin.js 6341 -> 6213；
  tests 193；runtime/lib 同步；api-check 全绿。

- Stage 4 继续：`lib/sessions.js` 提取 session_target_id/reload/rename/pin/close；
  plugin.js 6213 -> 6172；tests 193；runtime/lib 同步；api-check 全绿。

- Stage 4 继续：`lib/exceptions.js` 提取 ex_conditions/seed/remember/send/current/
  exception_details_text；plugin.js 6172 -> 6124；tests 193；runtime/lib 同步；api-check 全绿。

- Stage 4 继续：`lib/output-actions.js` 提取 output_current_entry/output_jump_target/
  output_action/repl_last_output_text/repl_copy/is_shift_tab/tab_direction/text_char；
  plugin.js 6124 -> 6035；tests 193；api-check 全绿。

- Stage 4 继续：`lib/exception-editor.js` 提取异常过滤器图形编辑器；
  plugin.js 6035 -> 5908；tests 193；runtime/lib 同步；api-check 全绿。

- Stage 4 继续：`lib/breakpoint-actions.js` 提取 set_bp_field/open_breakpoint_locations；
  plugin.js 5908 -> 5853；tests 193；runtime/lib 同步；api-check 全绿。

- `lib/breakpoint-page.js`：bp_action + key_breakpoints（批量启停/删除依赖注入）；
  plugin.js 5853 -> 5646 行；tests 193 passed；api-check 全绿；runtime/lib 已同步。

- 新增 `lib/repl-keys.js`（97 行），迁出 `key_repl`。
  plugin.js 5646 -> 5586；dapui tests 193 passed；runtime/lib 同步；api-check 全绿。

- 新增 `lib/bottom-keys.js`（141 行），迁出 `key_bottom` 统一分派。
  plugin.js 5586 -> 5497；dapui tests 193 passed；runtime/lib 同步；api-check 全绿。

- 新增 `lib/tree-actions.js`（256 行）：tree_action + preview_frame。
  plugin.js 5497 -> 5288；dapui tests 193；runtime/api-check 全绿。

- 新增 `lib/events-output.js`：提取 `dap-run-in-terminal` / `term-activity` /
  `dap-process` / `dap-output` 事件；plugin.js 5288 -> 5215。
  dapui tests 193 passed；api-check 全绿；runtime 同步。

- 新增 `lib/events-session.js`（222 行）：dap-session/workspace-change/dap-stopped/
  dap-continued/dap-terminated/dap-exited/dap-breakpoints/dap-invalidated +
  is_active_event/close_auto_opened。plugin.js 5215 -> 5073 行。
  dapui tests 193 passed；runtime/lib 同步；api-check 301/43 全绿。

- 新增 `lib/events-misc.js`（39 行）：startup / dap-module / dap-loaded-source。
  plugin.js 5073 -> 5059 行；tests 193 passed；runtime/lib 同步；api-check 全绿。

- 新增 `lib/tree-keys.js`（51 行）：key_tree。plugin.js 5059 -> 5019 行。
  tests 193 passed；runtime/lib 同步；api-check 全绿。

- 新增 `lib/commands-breakpoints.js`（82 行）：dapui-breakpoint-* / exception-filters/editor
  命令注册；plugin.js 5019 -> 4948 行。tests 193；api-check 全绿。

- 新增 `lib/commands-tree.js`（92 行）：变量树/会话/多选/搜索命令注册。
  plugin.js 4948 -> 4874 行；dapui tests 193；api-check 301/43 全绿。

- 新增 `lib/commands-output-repl.js`（69 行）：Output/REPL 命令、menu/hydra/help/close。
  plugin.js 4874 -> 4825 行。dapui tests 193 passed；runtime/lib 同步；api-check 301/43。

- 新增 `lib/commands-eval.js`（112 行）：dapui-eval / dapui-exception /
  dapui-modules / dapui-loaded-sources + show_eval/show_exception/eval_and_show。
  plugin.js 4825 -> 4739 行；tests 193；api-check 301/43 全绿。

- 新增 `lib/commands-ui.js`（163 行）：terminal/terminal-switch/clear、disassemble/
  disassembly、memory、focus、layout、resize。plugin.js 4739 -> 4615 行。
  dapui tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/commands-core.js`（154 行）：dapui/repl/output/output-session/
  breakpoints/sort-variables/inline-values/exception-condition/function-breakpoint。
  plugin.js 4615 -> 4505 行；tests 193；api-check 301/43 全绿。

- 新增 `lib/statusline.js`（70 行）：reason_label/statusline_plugin_loaded/
  statusline_segment + 注册；plugin.js 4505 -> 4461 行。
  tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/terminal-panel.js`（217 行）：bottom_rows/terminal_available/alive、
  ensure/hide/forget、set_bottom_tab/open_bottom/close_bottom、sync_debug_keys。
  plugin.js 4461 -> 4289 行；tests 193；api-check 301/43 全绿。

- 新增 `lib/bottom-render.js`（257 行）：render_bottom/bottom_tabs/
  cycle_bottom_tab/refresh_disasm_tab；plugin.js 4289 -> 4087 行。
  tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/tree-panel.js`（82 行）：tree_width/tree_side/open_tree/close_tree/toggle_tree。
  key_tree/render_tree 用 lazy getter，last_panel 用 setter 注入，避免 TDZ。
  plugin.js 4087 -> 4041 行；tests 193；api-check 301/43 全绿。

- 新增 `lib/decorations.js`（176 行）：current-line scope、refresh_decorations、
  inline values、clear decorations、breakpoint marks、active_doc_path、readonly。
  `active_doc_path` 保留函数 wrapper 解决早期模块 init 的 TDZ。
  plugin.js 4041 -> 3910 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/menu.js`（256 行）：menu_items/open_action_menu/hydra_items/open_hydra/
  tree_command；plugin 只保留 open_action_menu/open_hydra 两个 hoisted 包装。
  plugin.js 4087 -> 3695 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- key_disasm / key_memory 移入 disasm.js / memory.js，plugin 通过 lazy 依赖包装；
  plugin.js 3695 -> 3592 行；tests 193；api-check 301/43；runtime/lib 同步。

- 批量断点操作 bp_batch_toggle/bp_batch_delete 移入 `lib/breakpoint-actions.js`；
  plugin.js 3592 -> 3575 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/layout.js`（177 行）：layout preset 保存/加载、bottom_page_cfg、
  has_session/in_debug_workspace、apply_layout/apply_layout_keep_focus。
  plugin.js 3575 -> 3443 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/variables.js`（508 行）：variant_inner_value/read_vec_values/
  read_container_children/pretty_* / short_var_type / map_variables 全链路。
  plugin.js 3592 -> 3001 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/tree-load.js`（491 行）：reset_tree/load_roots/map_scopes/more_node/expand_node。
  plugin.js 3001 -> 2579 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/ui-helpers.js`（152 行）：focus_editor/is_focus_editor_key/popup_box/
  say/err_msg/ask_text/ask_multi/ask_choice/active_session/debug_paused/
  debug_footer_hint/short_path/state_icon/session_badge。
  plugin.js 2579 -> 2477 行；tests 193；api-check 301/43 全绿。

- 新增 `lib/watches.js`（127 行）：sync_watches/sync_fn_breakpoints/add_watch/
  set_variable/set_expression/refresh_watches。plugin.js 2477 -> 2405 行；
  tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/data-breakpoints.js`（221 行）：data_specs_for/data_spec_path/same_path/
  find_variable_ref/data_bp_skip/restore_data_breakpoints/data_bps_for/
  toggle_data_breakpoint/data_bp_apply。
  plugin.js 2405 -> 2238 行；tests 193；api-check 301/43 全绿。

- 新增 `lib/instruction-breakpoints.js`（69 行）：instr specs/同址匹配/setInstructionBreakpoints/
  toggle/restore/frame IP；plugin 保留 hoisted wrappers。
  plugin.js 2238 -> 2201 行；tests 193；api-check 301/43 全绿。

- 新增 `lib/disasm-popup.js`（217 行）：open_disassembly/cmd_disassemble/cmd_memory。
  plugin.js 2201 -> 2025 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/tree-activate.js`（57 行）：activate_node/activate_frame。
  plugin.js 2025 -> 1992 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/repl-actions.js`（86 行）：repl_complete/apply_completion/repl_eval。
  plugin.js 2025 -> 1932 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/tree-selection.js`（55 行）：watch_group_nodes/expand_loaded_tree/
  subtree_text/selected_nodes/sync_selection。
  plugin.js 1932 -> 1897 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- ui-helpers 增补 panel_box/selection_text/panel_debug_fkey。
  plugin.js 1932 -> 1874 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 新增 `lib/keymap-scopes.js`（106 行）：SCOPE/BOTTOM_SCOPE/TREE_KEYS/BOTTOM_KEYS/
  scope_action/tree_scope_action/bottom_scope_action + keymap.scope 注册。
  plugin.js 1874 -> 1783 行；tests 193；api-check 301/43 全绿；runtime/lib 同步。

- 测试开始拆分：新增 `plugins/dapui/tests/harness.js`（491 行）：
  make_host/load/tick/type_into/press_enter/stopped；
  dapui.test.js 4617 -> 4136 行；193 passed；api-check 301/43 全绿。

- 测试文件拆分：`dapui.test.js` 仅 7 行 runner；cases:
  harness.js 491, variables 684, frames-bottom 76, ui-keys 273,
  decorations-popup 1510, layout 1632。193 passed；api-check 301/43 全绿；
  runtime/~/.config cases 同步。

## 测试拆分第二轮

- `decorations-popup.cases.js` -> `decorations-status-breakpoints.cases.js` (768) +
  `decorations-data-terminal.cases.js` (754)。
- `layout.cases.js` -> `layout-core.cases.js` (822) + `layout-features.cases.js` (824)；
  第二个文件补 `one_frame` helper。
- runner 更新，删除旧两个 case 文件；dapui tests 193 passed；runtime 同步；api-check 301/43。

- 新增 `lib/workspace.js`（33 行）：workspace_root/in_workspace + WS_CACHE。
  plugin.js 1783 -> 1765 行；tests 193；api-check 301/43；runtime/lib 同步。
