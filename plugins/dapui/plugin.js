// dapui/plugin.js — 调试 UI（变量树 / REPL / Output / 断点 / 状态栏段）
//
// 依赖：核心的 `helix.dap.*` + 状态栏插件的外部段通道（`register_statusline_segment`）。
//
// 布局（v1.1，规格见 docs/superpowers/specs/2026-10-25-dapui-layout.md）：
//   · 右侧面板 = **变量树**（栈帧 → 作用域 → 变量，懒加载）
//   · 底侧面板 = **REPL / Output / Breakpoints / Terminal**（tab 条是手绘的；Terminal
//     页用核心 `open_terminal({embed})` 把原生 pty 嵌进面板正文）
//   · 断点不占面板：`:dapui-breakpoints` 开 Picker
//   · 编辑器内：当前执行行高亮 + 行尾内联值（默认关）
//
// 面板按键：面板打开后就是布局的活动叶子 ⇒ `onKey` 直接收键（`tests/test/window_rail.rs`
// 有断言）。所以两个面板各有一套键位，`Esc` 关闭（REPL 里可打印字符都算输入，不能用 q 关）。

/** 加载本插件私有模块：运行时走 `helix.load`（嵌套脚本 + export），
 *  Node 测试走 CommonJS `require`。模块只能依赖注入的状态，不直接摸入口的全局。 */
function load_module(name) {
  if (typeof helix !== "undefined" && typeof helix.load === "function") {
    return helix.load(name);
  }
  if (typeof require === "function") {
    return require(name);
  }
  throw new Error("dapui: no module loader for " + name);
}

// 状态/持久化/纯渲染辅助拆到 lib/：入口只保留组件、命令与事件接线。
const DAPUI_STATE = load_module("./lib/state.js").create_states();
const LAYOUT = DAPUI_STATE.LAYOUT;
const T = DAPUI_STATE.T;
const B = DAPUI_STATE.B;
const AUTO = DAPUI_STATE.AUTO;
const UI_HELPERS = load_module("./lib/ui-helpers.js").create({
  helix,
  hasSession: (...a) => has_session(...a),
  noteFocus: (...a) => note_focus(...a),
  refocusPanel: (...a) => refocus_panel(...a),
});
const focus_editor = UI_HELPERS.focus_editor;
const is_focus_editor_key = UI_HELPERS.is_focus_editor_key;
const popup_box = UI_HELPERS.popup_box;
const say = UI_HELPERS.say;
const err_msg = UI_HELPERS.err_msg;
const ask_text = UI_HELPERS.ask_text;
const ask_multi = UI_HELPERS.ask_multi;
const ask_choice = UI_HELPERS.ask_choice;
const active_session = UI_HELPERS.active_session;
const debug_paused = UI_HELPERS.debug_paused;
const debug_footer_hint = UI_HELPERS.debug_footer_hint;
const short_path = UI_HELPERS.short_path;
const state_icon = UI_HELPERS.state_icon;
const session_badge = UI_HELPERS.session_badge;

const KEYMAP_SCOPES = load_module("./lib/keymap-scopes.js").create({ helix });
const SCOPE = KEYMAP_SCOPES.SCOPE;
const BOTTOM_SCOPE = KEYMAP_SCOPES.BOTTOM_SCOPE;
const tree_scope_action = KEYMAP_SCOPES.tree_scope_action;
const bottom_scope_action = KEYMAP_SCOPES.bottom_scope_action;
const panel_box = UI_HELPERS.panel_box;
const selection_text = UI_HELPERS.selection_text;
const panel_debug_fkey = UI_HELPERS.panel_debug_fkey;

const TERMINAL_PANEL = load_module("./lib/terminal-panel.js").create({
  B,
  T,
  cfg,
  helix,
  LAYOUT,
  AUTO,
  say,
  num,
  note_focus,
  render_bottom: (...a) => render_bottom(...a),
  key_bottom: (key) => key_bottom(key),
  bottom_scope: () => BOTTOM_SCOPE,
  disasm_supported: () => disasm_supported(),
  memory_supported: () => memory_supported(),
  follow_disasm_ip: () => follow_disasm_ip(),
  repl_history_load: () => repl_history_load(),
});
const bottom_rows = TERMINAL_PANEL.bottom_rows;
const terminal_available = TERMINAL_PANEL.terminal_available;
const terminal_alive = TERMINAL_PANEL.terminal_alive;
const ensure_terminal = TERMINAL_PANEL.ensure_terminal;
const open_bottom = TERMINAL_PANEL.open_bottom;
const close_bottom = TERMINAL_PANEL.close_bottom;
const set_bottom_tab = TERMINAL_PANEL.set_bottom_tab;
const sync_debug_keys = TERMINAL_PANEL.sync_debug_keys;

const FOCUS = DAPUI_STATE.FOCUS;

// 纯格式化/渲染辅助（列宽、值截断、base64、hexdump、帧名、断点行）。
const DAPUI_RENDER = load_module("./lib/render.js");
const {
  compute_columns,
  trim_value,
  fit_value,
  short_rust_type,
  rust_string_kind,
  rust_string_exprs,
  cpp_string_kind,
  extract_cpp_string,
  rust_sequence_kind,
  rust_vec_elem,
  cpp_sequence_kind,
  cpp_optional_kind,
  extract_cpp_optional,
  cpp_variant_kind,
  extract_cpp_variant,
  go_container_kind,
  python_container_kind,
  js_container_kind,
  rust_map_kind,
  rust_map_expr,
  rust_variant_kind,
  variant_from_type,
  variant_active_first,
  rust_smart_kind,
  rust_smart_expr,
  extract_scalar,
  extract_rust_string,
  b64_decode,
  b64_encode,
  parse_address,
  hexdump_lines,
  short_err,
  frame_display,
  strip_generics,
  looks_mangled,
  path_tail,
  bp_parts,
} = DAPUI_RENDER;

helix.plugin("dapui", {
  deps: [],
  version: "0.2",
  schema_version: 2,
  // fs_read/fs_write: 只用于 `~/.cache/helix/dapui-repl-history`（REPL 历史持久化）
  // process: 底栏 Terminal 页用 `helix.open_terminal` 起内嵌 ptys。
  permissions: { fs_read: true, fs_write: true, process: true },
  onUnload: () => {
    // 核心只按属主回收命令/事件/面板/键位；只读、虚拟文本必须自己回滚。
    // 布局由核心的调试工作区负责（会话级进出），插件不再碰布局。
    clear_readonly();
    clear_decorations();
    T.ctx = null;
    T.fnBreakpoints = [];
    T.epoch++;
    reset_tree();
    T.panel_id = null;
    B.panel_id = null;
    B.terminal_id = null;
    B.terminal_visible = false;
    AUTO.tree = false;
    AUTO.bottom = false;
  },
});

const DAPUI_CONFIG = load_module("./lib/config.js");
helix.define_config("dapui", DAPUI_CONFIG);

const COMMANDS = load_module("./lib/commands.js").create(helix);
const DAPUI_SORT = load_module("./lib/sort.js");
const TREE = load_module("./lib/tree.js").create({
  T,
  num,
  L: () => L(),
  say,
});
const flatten = TREE.flatten;
const refresh_visible = TREE.refresh_visible;
const collapse_all = TREE.collapse_all;
const collapse_node = TREE.collapse_node;
const DISASM_COUNT = 120;
const DAP_COMPAT = load_module("./lib/dap-compat.js").create({ helix });
const VARIABLES = load_module("./lib/variables.js").create({
  T,
  helix,
  cfg,
  active_session,
  refreshVisible: (node) => refresh_visible(node),
  sortVarNodes: (nodes) => sort_var_nodes(nodes),
  countHint: (v) => count_hint(v),
  dapReadMemory: (...args) => dap_read_memory(...args),
  b64Decode: (s) => b64_decode(s),
});
const variant_inner_value = VARIABLES.variant_inner_value;
const read_vec_values = VARIABLES.read_vec_values;
const read_container_children = VARIABLES.read_container_children;
const pretty_language = VARIABLES.pretty_language;
const pretty_languages = VARIABLES.pretty_languages;
const pretty_enabled = VARIABLES.pretty_enabled;
const pretty_variables = VARIABLES.pretty_variables;
const short_var_type = VARIABLES.short_var_type;
const map_variables = VARIABLES.map_variables;
const short_cpp_type = VARIABLES.short_cpp_type;
const pretty_cpp_nodes = VARIABLES.pretty_cpp_nodes;
const pretty_go_nodes = VARIABLES.pretty_go_nodes;
const pretty_python_nodes = VARIABLES.pretty_python_nodes;
const pretty_js_nodes = VARIABLES.pretty_js_nodes;
const pretty_container_nodes = VARIABLES.pretty_container_nodes;
const EXCEPTIONS = load_module("./lib/exceptions.js").create({
  helix,
  EX_FILTERS_BY_SESSION: DAPUI_STATE.EX_FILTERS_BY_SESSION,
  EX_CONDITIONS_BY_SESSION: DAPUI_STATE.EX_CONDITIONS_BY_SESSION,
  EX_FILTERS_BY_ADAPTER: DAPUI_STATE.EX_FILTERS_BY_ADAPTER,
  EX_CONDITIONS_BY_ADAPTER: DAPUI_STATE.EX_CONDITIONS_BY_ADAPTER,
  breakpoints_save,
});
const ex_conditions = EXCEPTIONS.ex_conditions;
const seed_exception_state = EXCEPTIONS.seed_exception_state;
const remember_exception_state = EXCEPTIONS.remember_exception_state;
const send_exception_filters = EXCEPTIONS.send_exception_filters;
const current_exception_filters = EXCEPTIONS.current_exception_filters;
const exception_details_text = EXCEPTIONS.exception_details_text;
const EXCEPTION_EDITOR = load_module("./lib/exception-editor.js").create({
  helix,
  active_session,
  say,
  err_msg,
  EX_FILTERS_BY_SESSION: DAPUI_STATE.EX_FILTERS_BY_SESSION,
  ex_conditions,
  remember_exception_state,
  send_exception_filters,
});
const open_exception_editor = EXCEPTION_EDITOR.open_exception_editor;
const SESSIONS = load_module("./lib/sessions.js").create({
  T,
  helix,
  SESSION_LABELS: DAPUI_STATE.SESSION_LABELS,
  SESSION_PINS: DAPUI_STATE.SESSION_PINS,
  active_session,
  load_roots,
  say,
  ask_text,
  err_msg,
});
const session_target_id = SESSIONS.session_target_id;
const session_reload = SESSIONS.session_reload;
const session_rename = SESSIONS.session_rename;
const session_toggle_pin = SESSIONS.session_toggle_pin;
const session_close = SESSIONS.session_close;
const MODULES = load_module("./lib/modules.js").create({
  helix,
  active_session,
  dap_modules: DAP_COMPAT.dap_modules,
  dap_loaded_sources: DAP_COMPAT.dap_loaded_sources,
  say,
  MODULES_BY_SESSION: DAPUI_STATE.MODULES_BY_SESSION,
  SOURCES_BY_SESSION: DAPUI_STATE.SOURCES_BY_SESSION,
});
const modules_of = MODULES.modules_of;
const sources_of = MODULES.sources_of;
const source_cache_key = MODULES.source_cache_key;
const clear_session_caches = MODULES.clear_session_caches;
const open_modules_picker = MODULES.open_modules_picker;
const open_loaded_sources_picker = MODULES.open_loaded_sources_picker;
const DISASM = load_module("./lib/disasm.js").create({
  B,
  active_session,
  dap_disassemble: DAP_COMPAT.dap_disassemble,
  frame_instruction_pointer,
  err_msg,
  say,
  same_instr,
  DISASM_COUNT,
});
const disasm_supported = DISASM.disasm_supported;
const load_disasm = DISASM.load_disasm;
const follow_disasm_ip = DISASM.follow_disasm_ip;
const page_disasm = DISASM.page_disasm;
const MEMORY = load_module("./lib/memory.js").create({
  B,
  active_session,
  dap_read_memory: DAP_COMPAT.dap_read_memory,
  dap_write_memory: DAP_COMPAT.dap_write_memory,
  parse_address,
  b64_decode,
  b64_encode,
  say,
  ask_text,
  err_msg,
  open_bottom,
});
const memory_supported = MEMORY.memory_supported;
const memory_load = MEMORY.memory_load;
const memory_page = MEMORY.memory_page;
const memory_write = MEMORY.memory_write;
const key_disasm = (key) =>
  DISASM.key_disasm(key, {
    B,
    helix,
    say,
    cycle_bottom_tab: (...a) => cycle_bottom_tab(...a),
    tab_direction: (...a) => tab_direction(...a),
    close_bottom: (...a) => close_bottom(...a),
    focus_editor,
    active_session,
    toggle_instruction_breakpoint,
  });
const key_memory = (key) =>
  MEMORY.key_memory(key, {
    B,
    helix,
    say,
    ask_text,
    cycle_bottom_tab: (...a) => cycle_bottom_tab(...a),
    tab_direction: (...a) => tab_direction(...a),
    close_bottom: (...a) => close_bottom(...a),
  });
const memory_show = MEMORY.memory_show;
const dap_modules = DAP_COMPAT.dap_modules;
const dap_loaded_sources = DAP_COMPAT.dap_loaded_sources;
const dap_set_variable = DAP_COMPAT.dap_set_variable;
const dap_completions = DAP_COMPAT.dap_completions;
const dap_exception_info = DAP_COMPAT.dap_exception_info;
const dap_disassemble = DAP_COMPAT.dap_disassemble;
const dap_read_memory = DAP_COMPAT.dap_read_memory;
const dap_write_memory = DAP_COMPAT.dap_write_memory;
const dap_data_breakpoint_info = DAP_COMPAT.dap_data_breakpoint_info;
const dap_set_data_breakpoints = DAP_COMPAT.dap_set_data_breakpoints;
const dap_set_function_breakpoints = DAP_COMPAT.dap_set_function_breakpoints;
const dap_set_instruction_breakpoints = DAP_COMPAT.dap_set_instruction_breakpoints;
const BREAKPOINTS = load_module("./lib/breakpoints.js").create({
  B,
  T,
  helix,
  active_session,
  data_bps_for,
  instr_specs_for,
});
const bp_list = BREAKPOINTS.bp_list;
const bp_key = BREAKPOINTS.bp_key;
const bp_visible_list = BREAKPOINTS.bp_visible_list;
const bp_current = BREAKPOINTS.bp_current;
const bp_marked = BREAKPOINTS.bp_marked;
const BP_ACTIONS = load_module("./lib/breakpoint-actions.js").create({
  helix,
  active_session,
  bp_list,
  breakpoints_save,
  ask_choice,
  say,
  err_msg,
  short_path,
  B,
  say,
  bp_marked,
  bp_visible_list,
  bp_key,
  bp_action: (...a) => bp_action(...a),
});
const set_bp_field = BP_ACTIONS.set_bp_field;
const open_breakpoint_locations = BP_ACTIONS.open_breakpoint_locations;
const bp_batch_toggle = BP_ACTIONS.bp_batch_toggle;
const bp_batch_delete = BP_ACTIONS.bp_batch_delete;
const BP_PAGE = load_module("./lib/breakpoint-page.js").create({
  B,
  T,
  helix,
  say,
  active_session,
  active_doc_path,
  short_path,
  bp_current,
  bp_visible_list,
  bp_key,
  data_bps_for,
  data_spec_path,
  same_path,
  same_instr,
  data_bp_apply,
  send_function_breakpoints,
  send_instruction_breakpoints,
  remember_exception_state,
  send_exception_filters,
  open_exception_editor,
  set_bp_field,
  open_breakpoint_locations,
  breakpoints_save,
  ask_text,
  ask_choice,
  ask_multi,
  err_msg,
  bottom_scope_action,
  bp_batch_toggle,
  bp_batch_delete,
  DATA_BP_SPECS: DAPUI_STATE.DATA_BP_SPECS,
  INSTR_BP_SPECS: DAPUI_STATE.INSTR_BP_SPECS,
  EX_FILTERS_BY_SESSION: DAPUI_STATE.EX_FILTERS_BY_SESSION,
});
const bp_action = BP_PAGE.bp_action;
const key_breakpoints = BP_PAGE.key_breakpoints;
const REPL = load_module("./lib/repl.js").create({ B, helix, output_cap });
const repl_history_load = REPL.repl_history_load;
const repl_history_save = REPL.repl_history_save;
const unclosed_brackets = REPL.unclosed_brackets;
const repl_push = REPL.repl_push;
const OUTPUT = load_module("./lib/output.js").create({
  B,
  output_cap,
  theme_style,
  helix,
  say,
});
const output_line_style = OUTPUT.output_line_style;
const output_feed = OUTPUT.output_feed;
const output_flush = OUTPUT.output_flush;
const output_push = OUTPUT.output_push;
const visible_output = OUTPUT.visible_output;
const output_session_ids = OUTPUT.output_session_ids;
const cycle_output_session = OUTPUT.cycle_output_session;
const output_view = OUTPUT.output_view;
const BOTTOM_FORMAT = load_module("./lib/bottom-format.js").create({
  B,
  helix,
  bool_opt,
  bp_parts,
  bp_key,
  theme_style,
});
const output_line_text = BOTTOM_FORMAT.output_line_text;
const bp_spans = BOTTOM_FORMAT.bp_spans;
const bp_columns = BOTTOM_FORMAT.bp_columns;
const OUTPUT_ACTIONS = load_module("./lib/output-actions.js").create({
  B,
  helix,
  say,
  ask_text,
  output_view,
  output_line_text,
  cycle_output_session,
});
const output_current_entry = OUTPUT_ACTIONS.output_current_entry;
const output_jump_target = OUTPUT_ACTIONS.output_jump_target;
const output_action = OUTPUT_ACTIONS.output_action;
const repl_last_output_text = OUTPUT_ACTIONS.repl_last_output_text;
const repl_copy = OUTPUT_ACTIONS.repl_copy;
const is_shift_tab = OUTPUT_ACTIONS.is_shift_tab;
const tab_direction = OUTPUT_ACTIONS.tab_direction;
const text_char = OUTPUT_ACTIONS.text_char;
const WORKSPACE = load_module("./lib/workspace.js").create({ helix });
const workspace_root = WORKSPACE.workspace_root;
const in_workspace = WORKSPACE.in_workspace;

const BOTTOM_RENDER = load_module("./lib/bottom-render.js").create({
  B,
  T,
  helix,
  cfg,
  num,
  panel_box,
  output_line_text,
  output_view,
  bp_columns,
  bp_spans,
  bp_visible_list,
  active_session,
  session_badge,
  debug_footer_hint,
  debug_paused,
  workspace_root,
  in_workspace,
  hexdump_lines,
  find_instr_spec,
  theme_style,
  terminal_available: (...a) => terminal_available(...a),
  memory_supported: (...a) => memory_supported(...a),
  disasm_supported,
  set_bottom_tab: (...a) => set_bottom_tab(...a),
  memory_load: (...a) => memory_load(...a),
  follow_disasm_ip,
});
const render_bottom = BOTTOM_RENDER.render_bottom;
const bottom_tabs = BOTTOM_RENDER.bottom_tabs;
const cycle_bottom_tab = BOTTOM_RENDER.cycle_bottom_tab;
const refresh_disasm_tab = BOTTOM_RENDER.refresh_disasm_tab;


const REPL_ACTIONS = load_module("./lib/repl-actions.js").create({
  B,
  T,
  helix,
  say,
  err_msg,
  dap_completions,
  flatten,
  repl_push,
  repl_history_save,
});
const repl_complete = REPL_ACTIONS.repl_complete;
const apply_completion = REPL_ACTIONS.apply_completion;
const repl_eval = REPL_ACTIONS.repl_eval;

const REPL_KEYS = load_module("./lib/repl-keys.js").create({
  B,
  is_focus_editor_key,
  focus_editor,
  is_shift_tab,
  cycle_bottom_tab,
  repl_complete,
  unclosed_brackets,
  repl_eval,
  repl_copy,
  text_char,
});
const key_repl = REPL_KEYS.key_repl;
const BOTTOM_KEYS_MOD = load_module("./lib/bottom-keys.js").create({
  B,
  focus_cycle,
  cycle_bottom_tab,
  tab_direction,
  panel_debug_fkey,
  key_repl,
  is_focus_editor_key,
  focus_editor,
  key_disasm,
  key_memory,
  bp_visible_list,
  output_action,
  bottom_scope_action,
  close_bottom,
  open_action_menu,
  helix,
  key_breakpoints,
  output_view,
});
const key_bottom = BOTTOM_KEYS_MOD.key_bottom;
const TREE_SELECTION = load_module("./lib/tree-selection.js").create({ T });
const watch_group_nodes = TREE_SELECTION.watch_group_nodes;
const expand_loaded_tree = TREE_SELECTION.expand_loaded_tree;
const subtree_text = TREE_SELECTION.subtree_text;
const selected_nodes = TREE_SELECTION.selected_nodes;
const sync_selection = TREE_SELECTION.sync_selection;

const TREE_ACTIONS = load_module("./lib/tree-actions.js").create({
  T,
  helix,
  say,
  short_path,
  selected_nodes,
  subtree_text,
  watch_group_nodes,
  add_watch,
  set_variable,
  set_expression,
  watches_save,
  load_roots,
  expand_loaded_tree,
  expand_node,
  refresh_visible,
  flatten,
  own_match,
  jump_match,
  toggle_data_breakpoint,
  open_modules_picker,
  cmd_disassemble,
  collapse_all,
  open_loaded_sources_picker,
  ask_text,
  err_msg,
});
const tree_action = TREE_ACTIONS.tree_action;

const TREE_SPANS = load_module("./lib/tree-spans.js").create({
  T,
  helix,
  bool_opt,
  fit_value,
  trim_value,
});
const tree_spans = TREE_SPANS.tree_spans;
const TREE_RENDER = load_module("./lib/tree-render.js").create({
  T,
  helix,
  FOCUS,
  bool_opt,
  num,
  L,
  panel_box,
  compute_columns,
  tree_spans,
  selected_nodes,
  debug_paused,
  session_badge,
  locals_summary,
  active_session,
  theme_style,
});
const render_tree = TREE_RENDER.render_tree;

function cfg() {
  return helix.get_config("dapui") || {};
}

/** 布尔配置：`cfg()` 只返回用户显式写过的键，所以缺省值要调用方给。 */
function bool_opt(key, fallback) {
  const v = cfg()[key];
  return v === undefined || v === null ? fallback : !!v;
}

function num(key, fallback) {
  const n = Math.floor(Number(cfg()[key]));
  return Number.isFinite(n) && n > 0 ? n : fallback;
}

function output_cap() {
  return num("output_lines", 500);
}
function var_page() {
  return num("var_page", 200);
}
function var_max_pages() {
  return Math.max(1, num("var_max_pages", 20));
}

/** 主题定义了语义 scope 就用它，否则回退（`dap.*` 不是所有主题都有）。 */
function theme_style(primary, fallback) {
  try {
    return helix.get_style(primary) ? primary : fallback;
  } catch (e) {
    return fallback;
  }
}

// ============================ 布局 preset ============================

/** 顶层面板 section 之间跳转（Tab / S-Tab）。 */
function jump_section(dir) {
  const sections = [];
  T.nodes.forEach((n, i) => {
    if (n.section) sections.push(i);
  });
  if (sections.length === 0) return "ignore";
  let target;
  if (dir > 0) target = sections.find((i) => i > T.cursor);
  else target = [...sections].reverse().find((i) => i < T.cursor);
  if (target === undefined) target = dir > 0 ? sections[0] : sections[sections.length - 1];
  T.cursor = target;
  return "handled";
}

/** 在树里按 id 找节点（跨 session 包装）。 */
function find_by_id(list, id) {
  for (const node of list || []) {
    if (node.id === id) return node;
    const hit = find_by_id(node.children, id);
    if (hit) return hit;
  }
  return null;
}

function variables_group_node() {
  return find_by_id(T.roots, "variables");
}

/** 把一棵子树整体下移 d 层（多会话包装时用）。 */
function bump_depth(node, d) {
  node.depth = (node.depth || 0) + d;
  for (const child of node.children || []) bump_depth(child, d);
  return node;
}

// ============================ 状态 ============================

const FN_BPS_BY_ADAPTER = DAPUI_STATE.FN_BPS_BY_ADAPTER;
const EX_FILTERS_BY_SESSION = DAPUI_STATE.EX_FILTERS_BY_SESSION;
const EX_CONDITIONS_BY_SESSION = DAPUI_STATE.EX_CONDITIONS_BY_SESSION;
const EX_FILTERS_BY_ADAPTER = DAPUI_STATE.EX_FILTERS_BY_ADAPTER;
const EX_CONDITIONS_BY_ADAPTER = DAPUI_STATE.EX_CONDITIONS_BY_ADAPTER;
const SESSION_LABELS = DAPUI_STATE.SESSION_LABELS;
const SESSION_PINS = DAPUI_STATE.SESSION_PINS;
/** 旧版全局文件没有 `adapter` 字段：归第一个建立的会话。 */
const FN_BPS_LEGACY = T.fnBreakpoints;

/** 监视表达式按 adapter 隔离；持久化文件仍沿用工作区级格式。 */
const WATCHES_BY_SESSION = DAPUI_STATE.WATCHES_BY_SESSION;
const WATCH_LEGACY = T.watches;


/** 当前会话的Function breakpoint列表（`T.fnBreakpoints` 只是视图）。 */


const WATCHES = load_module("./lib/watches.js").create({
  T,
  helix,
  active_session,
  ask_text,
  selection_text,
  watches_save,
  watch_group_nodes,
  load_roots,
  dap_set_variable,
  say,
  err_msg,
  short_err,
  WATCHES_BY_SESSION,
  WATCH_LEGACY,
  FN_BPS_BY_ADAPTER,
  FN_BPS_LEGACY,
});
function sync_watches() { return WATCHES.sync_watches(); }
function sync_fn_breakpoints() { return WATCHES.sync_fn_breakpoints(); }
function add_watch(doc) { return WATCHES.add_watch(doc); }
function set_variable(node, value) { return WATCHES.set_variable(node, value); }
function set_expression(node, value) { return WATCHES.set_expression(node, value); }
function refresh_watches(parent) { return WATCHES.refresh_watches(parent); }

/** 只读联动状态：`readonly_on_stop` 打开时由我们置位，继续/结束时**只撤销我们自己置的**（幂等）。 */
const RO = { applied: false };

/** Data breakpoint：按会话 id 存（`setDataBreakpoints` 每次替换整张表）。 */
const DATA_BPS = DAPUI_STATE.DATA_BPS;
/** Data breakpoint的持久化描述：adapter + 变量path + accessType。 */
const DATA_BP_SPECS = DAPUI_STATE.DATA_BP_SPECS;
/** 指令断点的持久化描述：adapter + 指令地址（address 为 adapter 给的字符串）。 */
const INSTR_BP_SPECS = DAPUI_STATE.INSTR_BP_SPECS;
const INSTR_BP = load_module("./lib/instruction-breakpoints.js").create({
  INSTR_BP_SPECS,
  dap_set_instruction_breakpoints: DAP_COMPAT.dap_set_instruction_breakpoints,
  say,
  err_msg,
  breakpoints_save,
  helix,
  T,
});

const DATA_BREAKPOINTS = load_module("./lib/data-breakpoints.js").create({
  helix,
  T,
  DATA_BPS,
  DATA_BP_SPECS,
  output_push,
  theme_style,
  say,
  err_msg,
  active_session,
  breakpoints_save,
  ask_choice,
  dap_data_breakpoint_info,
  dap_set_data_breakpoints,
  var_page,
  var_max_pages,
});
// 这些 wrapper 在 300 行附近的模块初始化里就会被当作函数引用传入；
// 用 function declaration（提升）而不是 const alias，避免 TDZ。
function data_specs_for(session) { return DATA_BREAKPOINTS.data_specs_for(session); }
function data_spec_path(spec) { return DATA_BREAKPOINTS.data_spec_path(spec); }
function same_path(a, b) { return DATA_BREAKPOINTS.same_path(a, b); }
function data_bps_for(sid) { return DATA_BREAKPOINTS.data_bps_for(sid); }
function restore_data_breakpoints(session) { return DATA_BREAKPOINTS.restore_data_breakpoints(session); }
function toggle_data_breakpoint(node) { return DATA_BREAKPOINTS.toggle_data_breakpoint(node); }
function data_bp_apply(sid, list, msg) { return DATA_BREAKPOINTS.data_bp_apply(sid, list, msg); }

// 持久化模块：只注入状态引用与核心 API，文件格式/回填逻辑在 lib/persist.js。
const dapui_persist = load_module("./lib/persist.js").create({
  boolOpt: bool_opt,
  cwd: () => helix.cwd(),
  home: () => helix.home_dir(),
  readFile: (path) => helix.read_file(path),
  writeFile: (path, text) => helix.write_file(path, text),
  listBreakpoints: () => (helix.dap.list_breakpoints ? helix.dap.list_breakpoints() : []),
  setBreakpoint: (path, line, opts) => helix.dap.set_breakpoint(path, line, opts),
  dataSpecPath: data_spec_path,
  tree: T,
  fnByAdapter: FN_BPS_BY_ADAPTER,
  fnLegacy: FN_BPS_LEGACY,
  dataSpecs: DATA_BP_SPECS,
  exFiltersByAdapter: EX_FILTERS_BY_ADAPTER,
  exConditionsByAdapter: EX_CONDITIONS_BY_ADAPTER,
  instrSpecs: INSTR_BP_SPECS,
});


/** 规格里的变量path。旧文件只有 `scope + name` ⇒ 回退成两段path。 */


/** 在某个 variablesReference 下按名字找直接子项（支持分页；找不到 ⇒ null）。 */


/** 新停止后按变量path重新解析 dataId（dataId 不跨会话/重启稳定）。 */




/**
 * 焦点回编辑器（面板保留 —— 调试时最常见：看一眼代码再回来）。
 *
 * 两个坑：
 * ① **不能硬编码 pane id 0**（虽然本机编辑器恰好是 0，但那是布局给的，不是契约）⇒ 从
 *    `pane.list()` 里按 kind 找；
 * ② **`C-\` 在传统终端编码里就是 `0x1C`，与 `C-4` 同码** —— 实测本机的 termina 把它解析成
 *    `name:"4", ctrl:true`。所以两个名字都认（否则"回编辑器"这个键在某些终端上永远无效）。
 */

/** `C-\` / `C-4`（同码）都算"回编辑器"。 */

/// 弹窗尺寸：**按视口夹紧**（自适应终端）。
///
/// 早先三个弹窗都写死宽高（`64×6` / `60×18` / `60×16`）：小终端上底部会被切掉，
/// 大终端上又浪费。这里统一成"想要多少 → 夹到视口以内"（边框各留 1 格 + 上下留 2 行余量）。
/// 拿不到视口（旧二进制 / 测试夹具）⇒ 80×24 兜底，与旧行为一致。



// ============================ 弹层：输文本 / 选一项 ============================
// 为什么不用 Picker 的 onKey:
//   核心合同——**纯字符键永不交给 picker 的插件钩子**（拾字安全阀，picker.rs:1305）。
//   所以“在 picker 里按 d 删断点”这类需求根本无法实现;而面板/弹层的 onKey 收全部键。
/** 上一次把焦点送进的是哪个面板（`:dapui-focus` 无参数时在两个之间轮换）。 */
let last_panel = "tree";

/// just-my-code：连续 auto-stepOut 的跳数（落到自己代码 / 非单步原因时归零）
const SKIP = { hops: 0, total: 0 };

/// 当前焦点在哪个 dapui 面板里（`"tree"` / `"bottom"` / `null`）。
/// 为什么要自己记:render 的 `focus` 参数是**JS 节点**的焦点（我们的面板是 draw API，
/// 没有节点焦点）⇒ 它永远是 null，不能拿来判断"面板有没有键盘焦点"。


function note_focus(where) {
  FOCUS.where = where;
  if (where === "tree" || where === "bottom") last_panel = where;
}

/** 把焦点还给 dapui 面板（弹层关闭后焦点会回编辑器）。 */
function refocus_panel() {
  // 两个面板都开着时按“最后聚焦的那个”回去（否则底部弹窗提交后会莫名跳到树）。
  if (last_panel === "bottom" && B.panel_id !== null) {
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
    return;
  }
  if (T.panel_id !== null) {
    last_panel = "tree";
    helix.pane.focus_panel(T.panel_id);
    note_focus("tree");
    return;
  }
  if (B.panel_id !== null) {
    last_panel = "bottom";
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
  }
}


/**
 * 多选列表：`items: [{label, value}]，initial 是已选 value 集合。
 * 交给核心（`helix.dialog.select({multi:true})`）：列表渲染、窗口化、j/k/Space/Enter 全在核心。
 */

/**
 * 单选列表：`items: [{label, value}]`；Enter 选中、Esc 取消。
 * 与 `ask_multi` 同一套核心弹层 —— 列表渲染/窗口化/键位不再各写一份。
 */


/// 会话是否停在断点上（面板 footer 只在此时提示调试单键）。

/** footer 用：有会话时提示全局调试键；Terminal Insert/REPL 不显示。 */


/// nerd-font 图标（与主题/其它段一致的字体族；别用 `⏸ ▶ ⏳ ■` 这种会跟图标字体不搭）。


// ============================ 变量树 ============================

/** 分组/标记文案（固定英文）。 */
const LABELS = {
  watches: "Watches",
  callStack: "Call Stack",
  variables: "Variables",
  running: "running…",
  systemFrames: (n) => `… +${n} system frames`,
  noSource: "(no source)",
  expensive: "expensive",
  noSession: "no session",
  sessions: (n) => ` (${n} sessions)`,
  switchHint: "Enter: switch to this session / expand for frames",
  colName: "name",
  colValue: "value",
  colType: "type",
  empty: "(empty)",
  noMatch: "no match",
};

/** adapter scope name → English group name (unknown names are kept as-is, e.g. V8 "Closure"). */
const SCOPE_NAMES = {
  locals: "Locals",
  globals: "Globals",
  registers: "Registers",
  arguments: "Arguments",
  meta: "Meta",
  watches: "Watches",
};

function L() {
  return LABELS;
}

function scope_label(name) {
  const key = String(name || "").toLowerCase();
  return SCOPE_NAMES[key] || String(name || "");
}


/**
 * 拉树。`opts.keep = {thread?, frame?}`：面板里手动切过线程/帧时要尊重它，
 * 否则会被会话快照里的“引擎当前线程/帧”盖回去（`dap-stopped` 不带 keep ⇒ 回到引擎那个）。
 */

/** scopes → 树子节点（帧节点的孩子；`load_roots` 与 `expand_node` 共用）。 */

/** 变量 → 树子节点。 */
/** 「… 更多」节点：展开它 = 拉下一页并追加到父节点。 */

/// 运行时覆盖（`:dapui-sort-variables`）；null = 用配置。
let SORT_OVERRIDE = null;

/// 运行时覆盖（`:dapui-inline-values`）；null = 用配置。
let INLINE_OVERRIDE = null;

function inline_values_on() {
  return INLINE_OVERRIDE !== null
    ? INLINE_OVERRIDE
    : bool_opt("inline_values", false);
}

function sort_mode() {
  return SORT_OVERRIDE || String(cfg().sort_variables || "none");
}

/** 变量节点排序；「更多」/错误/提示节点永远留在末尾。 */
function sort_var_nodes(nodes) {
  return DAPUI_SORT.sort_var_nodes(nodes, sort_mode());
}

/** 已展开的树按当前排序重排（命令切换排序时立即生效）。 */
function resort_tree(list) {
  for (const n of list || []) {
    const kids = n.children;
    if (kids && n.id !== "watches" && kids.some((c) => c.kind === "var" || c.more)) {
      n.children = sort_var_nodes(kids);
      if (n.id) T.cache[n.id] = n.children;
    }
    if (n.children) resort_tree(n.children);
  }
}

/** `(3)` = 有 3 个具名子项；`[64]` = 有 64 个索引子项。 */
function count_hint(v) {
  if (v.namedVariables) return `(${v.namedVariables})`;
  if (v.indexedVariables) return `[${v.indexedVariables}]`;
  return "";
}


// ============================ 右侧面板：渲染 + 键位 ============================

function reset_tree() {
  return TREE_LOAD.reset_tree();
}
function load_roots(opts) {
  return TREE_LOAD.load_roots(opts);
}
function map_scopes(scopes, parent) {
  return TREE_LOAD.map_scopes(scopes, parent);
}
function expand_node(node, auto_depth) {
  return TREE_LOAD.expand_node(node, auto_depth);
}


/** 选中文本（单行选择时直接拿来做监视表达式的初值）。 */


/** 改变量值（`setVariable`；lldb-dap `supportsSetVariable ✓`）。 */

/** 给监视表达式赋值（`setExpression`；没有 variablesReference 的 lvalue）。 */

/** 监视值：每次停止/切帧都重算（`eval(expr, frame)`），失败显示成红色节点。 */

// ─────────────────── 面板键位（作用域声明）───────────────────
// 面板**只负责“移动/展开/搜索/帮助”**：业务操作统一走 `a` 菜单或 `:dapui-*` 命令，
// 这样不会和全局调试键（c/n/s/o/b/e/E…）抢字母。面板不是第二套键位表。
/** 监视组里的节点（失败状态只存在于节点上，不在 `T.watches` 表达式里）。 */

/** 递归展开**已经加载/缓存**的后代；没有缓存的节点不在这里发请求（避免一次展开风暴）。 */

/** 变量子树文本（复制用）：缩进表示层级，值/类型都带上。 */

/** 当前多选范围内的可见节点。 */

/** 把 anchor ↔ cursor 之间的可见节点同步为选中集合。 */

/** 树里所有“业务动作”的唯一实现；`a` 菜单和 `:dapui-*` 命令都走这里。 */

/** 栈帧source预览：只读浮层，不离开当前调试位置。 */

/** F5/F9/F10/F11 在面板焦点下也直接执行，不必先 Esc 回编辑器。 */

/** F6：编辑器 → 树 → 底 → 编辑器。没有面板时按会话状态决定是否补开。 */
function focus_cycle() {
  if (FOCUS.where === "tree") {
    if (B.panel_id !== null) {
      helix.pane.focus_panel(B.panel_id);
      note_focus("bottom");
      return "handled";
    }
    return focus_editor();
  }
  if (FOCUS.where === "bottom") {
    return focus_editor();
  }
  if (T.panel_id !== null) {
    helix.pane.focus_panel(T.panel_id);
    note_focus("tree");
    return "handled";
  }
  if (B.panel_id !== null) {
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
    return "handled";
  }
  if (!has_session()) {
    say("no debug session; press F5 to start");
    return "handled";
  }
  open_tree();
  note_focus("tree");
  return "handled";
}

/** Data breakpoint：`B` 选中变量 → `dataBreakpointInfo` → 加入/移除（再按一次）。 */


// ============================ 指令断点 / 反汇编 / 内存 ============================




/** 把当前 adapter 的指令断点整表推给会话（`setInstructionBreakpoints` 是整表替换）。 */


/** 新停止后把指令断点重新推给 adapter（地址列表不随 dataId 变化，但会话可能新建）。 */

/** 当前栈帧的 `instructionPointerReference`（没有 ⇒ null）。 */

function instr_specs_for(session) { return INSTR_BP.instr_specs_for(session); }
function same_instr(a, b) { return INSTR_BP.same_instr(a, b); }
function find_instr_spec(session, address) { return INSTR_BP.find_instr_spec(session, address); }
function send_instruction_breakpoints(session, msg) { return INSTR_BP.send_instruction_breakpoints(session, msg); }
function toggle_instruction_breakpoint(session, address) { return INSTR_BP.toggle_instruction_breakpoint(session, address); }
function restore_instruction_breakpoints(session) { return INSTR_BP.restore_instruction_breakpoints(session); }
function frame_instruction_pointer(session) { return INSTR_BP.frame_instruction_pointer(session); }

function open_disassembly(session, address) {
  return DISASM_POPUP.open_disassembly(session, address);
}

function cmd_disassemble() {
  return DISASM_POPUP.cmd_disassemble();
}

function cmd_memory() {
  return DISASM_POPUP.cmd_memory();
}

/** Enter：会话节点 = 切会话；帧节点 = 切帧 + 跳源码；其余 = 展开。 */

/// 选中栈帧：打开源码位置，切 core 的 active frame，再按新帧重建变量树。

const TREE_PANEL = load_module("./lib/tree-panel.js").create({
  T,
  helix,
  cfg,
  LAYOUT,
  AUTO,
  num,
  say,
  focus_editor,
  sync_debug_keys,
  load_roots,
  getRenderTree: () => render_tree,
  getKeyTree: () => key_tree,
  SCOPE,
  note_focus,
  setLastPanel: (v) => { last_panel = v; },
});
const tree_width = TREE_PANEL.tree_width;
const tree_side = TREE_PANEL.tree_side;
const open_tree = TREE_PANEL.open_tree;
const close_tree = TREE_PANEL.close_tree;
const toggle_tree = TREE_PANEL.toggle_tree;

const TREE_ACTIVATE = load_module("./lib/tree-activate.js").create({
  T,
  helix,
  say,
  err_msg,
  load_roots,
  expand_node,
  sync_fn_breakpoints,
  sync_watches,
  send_function_breakpoints,
});
const activate_node = TREE_ACTIVATE.activate_node;
const activate_frame = TREE_ACTIVATE.activate_frame;

const TREE_KEYS_MOD = load_module("./lib/tree-keys.js").create({
  T,
  helix,
  focus_cycle,
  panel_debug_fkey,
  is_focus_editor_key,
  focus_editor,
  tree_scope_action,
  close_tree,
  sync_selection,
  activate_node,
  expand_node,
  collapse_node,
  jump_section,
  open_action_menu,
  tree_action,
});
const key_tree = TREE_KEYS_MOD.key_tree;

function watches_load() {
  return dapui_persist.watchesLoad();
}

/** 落盘（写失败不影响调试）。 */
function watches_save() {
  return dapui_persist.watchesSave();
}

/// 每个 `会话:channel` 的**未完成行**（adapter 的输出块可能不含结尾换行）。
const OUT_PARTIAL = new Map();

/// 输出总上限（所有会话共享，保持原来的 500 行环形缓冲语义）。
/** 追加一段原始输出：按 `\n` 拆行；最后一段（可能是半行）留着等下一块。 */
/**
 * REPL 补全（`completions` 请求；lldb-dap 的 `supportsCompletionsRequest` 为 true）。
 *
 * 交互与 shell 一致：第一次 `Tab` 拉候选并补第一个，之后 `Tab`/`Shift-Tab` 在候选间循环；
 * 任何一个字符/退格/回车都会清掉候选。候选条画在提示行**上一行**。
 */

/** 把候选应用到输入框（`text` 优先：DAP 的 text 是"替换后的整行"）。 */


/** 把Function breakpoint表推给 adapter；没有会话就等 created/dap-session。 */
function send_function_breakpoints(force) {
  if (!has_session() || !helix.dap || !helix.dap.request) return;
  if (!force && T.fnBreakpoints.length === 0) return;
  dap_set_function_breakpoints(T.fnBreakpoints.map((name) => ({ name })))
    .catch((e) => say("failed to set function breakpoints: " + err_msg(e)));
}

// ============================ 断点持久化 ============================
// 文件格式、旧数据兼容、按 adapter/会话回填都在 `lib/persist.js`；入口只保留
// 供命令/事件/测试调用的薄包装。

/** 工作区断点文件路径（调试/测试用）。 */
function bp_store_path() {
  return dapui_persist.bpStorePath();
}

/** 把当前断点表（含条件/命中/日志/enable/函数/数据/异常/指令断点）写回工作区。 */
function breakpoints_save() {
  return dapui_persist.breakpointsSave();
}

/** 启动时把工作区 `.helix/breakpoints.json` 灌回核心表（无会话时只写本地）。 */
function breakpoints_load() {
  return dapui_persist.breakpointsLoad();
}

// ============================ 断点列表（底部面板的第三个 tab） ============================
// 为什么不是 Picker:核心合同规定**纯字符键永不交给 picker 的 onKey**(拾字安全阀),
// 所以 d/c/l 在 picker 里根本收不到。底部面板的 onKey 收全部键 ⇒ 放这里。

/** 一行的富文本（各列宽度由整页的最长内容决定 → 逐行对齐）。 */
/// 当前工作区（缓存；`:cd` 后下次 render 会重取）。

/** source是否在**当前工作区**里（std/core 的库source在 rustup 目录 ⇒ 不算）。 */
/** `E`：异常过滤器编辑（enable状态 + condition），单个弹层内完成。 */
/** 批量启停：只对文件断点有效；其它类型会被 `bp_action("toggle")` 提示跳过。 */

/** 批量删除标记断点；逐个走同一套删除逻辑（文件断点会异步回包）。 */

/** 断点页业务动作的唯一实现；`a` 菜单和 `:dapui-breakpoint-*` 命令都走这里。 */

/** 断点页只剩导航/激活；业务动作走 `a` 菜单或命令。 */

/** 底部 REPL：文本输入优先，面板动作键在这里都是普通字符。 */



/** 命中停止时，如果反汇编 tab 开着，跟着新 IP 刷新。 */

/** Disassembly tab 的键位；未识别键冒泡给全局调试表（n/s/o…）。 */

/** Memory tab 的键位；未识别键冒泡给全局调试表（n/s/o…）。 */


/** 当前面板的上下文动作表；菜单项的值就是命令名。 */
function open_action_menu(where) {
  return MENU.open_action_menu(where);
}

function open_hydra() {
  return MENU.open_hydra();
}

// ============================ 状态栏段 ============================


/** `statusline` 插件是否已加载（它负责 debug 工作区的 `DBG(...)` 徽标）。 */


// ============================ 内联值（默认关） ============================

/// 当前执行行用的 scope。主题定义了就用；否则从 `ui.cursorline.primary` / `ui.selection`
/// 的底色派生一个注册（`set_theme` 是合并语义，不会抹掉别人的 scope）。

/// 重写当前帧的所有装饰。
///
/// **必须一次写齐**：Rust 侧按文档处理这一批装饰请求时是**整组替换**
/// （`virtual_text` 与 `highlights` 一起换），所以"先清空再只写一类"会让另一类消失。
/// 这里起手 `set_virtual_text(path)` = Clear（VT + highlight 一起清），再按开关写回。

/** 当前帧 Locals 的一行摘要（`a=2 b=3`）：树头部显示 + 内联值共用。 */
function locals_summary(limit) {
  if (!T.ctx) return "";
  const group = variables_group_node();
  const scopes = (group && group.children) || [];
  const locals = find_scope_by_name(scopes, "locals");
  const vars = (locals && (T.cache[locals.id] || locals.children)) || [];
  return vars
    .slice(0, limit || 6)
    .filter((n) => n.raw || n.value)
    .map((n) => `${n.label}=${n.raw ?? n.value}`)
    .join(" ");
}

/** 这个节点**自身**命中当前搜索吗（祖先节点只是因为子节点命中才留下）。 */
function own_match(node) {
  const f = String(T.filter || "").trim().toLowerCase();
  if (!f || !node) return false;
  const hay = `${node.label || ""} ${node.value || ""}`.toLowerCase();
  return hay.includes(f);
}

/** 在 `T.nodes` 里找下一个/上一个"自身命中"的节点并跳过去（循环）。 */
function jump_match(dir) {
  const n = T.nodes.length;
  if (n === 0) return "handled";
  for (let i = 1; i <= n; i++) {
    const idx = (T.cursor + dir * i + n * 2) % n;
    if (own_match(T.nodes[idx])) {
      T.cursor = idx;
      return "handled";
    }
  }
  say("no more matches");
  return "handled";
}

/** 按**原始作用域名**找（标签可能是中文，不能拿 label 比）。 */
function find_scope_by_name(scopes, want) {
  return (scopes || []).find(
    (sc) => String(sc.raw_name || "").toLowerCase() === want || /^locals$/i.test(String(sc.label)),
  );
}

/** 只重画行尾内联值（scopes/variables 到位后调用，避免重复写高亮）。 */

/// 清掉装饰（继续执行/会话结束）：`set_virtual_text(path)` = Clear。

/**
 * 在**当前文档**的断点行首画标记（`●` 已验证 / `◯` 未验证）。
 *
 * 为什么用虚拟文本:`set_virtual_text` 是唯一的"往缓冲区里写东西"的插件 API，
 * 且只能插在**列 0** ⇒ 断点行会整体右移 1 格（有 `breakpoint_marks=false` 可关）。
 * 调用点：断点变更（b/d、Breakpoints 页）、命中/继续、打开文档。
 */

/** 只画标记（**不清屏**：Clear 会抹掉同文件的高亮/内联值）。 */

/** 当前编辑器文档（`{path}`）；拿不到 shell 信息时返回 null。 */

/** `readonly_on_stop`：停止时上锁（走核心的 `:read-only [all]`，不新增 API）。 */

/** 继续/结束时撤销（只撤销我们置的；用户手动开的只读不动）。 */

// ============================ 事件 ============================

// 新会话建成 ⇒ Output 清空：不清的话每次 `:dapui-output` 看到的都是**上一条会话**的残留。
// 只认 `kind === "created"`（`running` 那种在 continue 之后也会发，清空会误伤）。



/** 事件属于"当前 active 会话"吗？（多会话 / 重启时旧会话的收尾事件不能动新会话的装饰） */



/**
 * 关掉"我们自动打开"的面板；用户手动开的不动。
 *
 * `keep_bottom`：异常退出时留着底部（切到 Output，让你看得见崩溃输出）。
 */


// 换主题 ⇒ 派生 scope 的底色失效，下次重新解析
const DECOR = load_module("./lib/decorations.js").create({
  T,
  helix,
  cfg,
  say,
  err_msg,
  RO,
  num,
  inline_values_on,
  variables_group_node,
  find_scope_by_name,
});
const refresh_decorations = DECOR.refresh_decorations;
const apply_inline_values = DECOR.apply_inline_values;
const clear_decorations = DECOR.clear_decorations;
const refresh_breakpoint_marks = DECOR.refresh_breakpoint_marks;
function active_doc_path() {
  return DECOR.active_doc_path();
}
const apply_readonly = DECOR.apply_readonly;
const clear_readonly = DECOR.clear_readonly;

helix.on("theme-change", () => {
  DECOR.invalidate_theme();
});

const TREE_LOAD = load_module("./lib/tree-load.js").create({
  T,
  helix,
  cfg,
  bool_opt,
  L,
  scope_label,
  active_session,
  flatten,
  refresh_visible,
  say,
  err_msg,
  SKIP,
  in_workspace,
  short_path,
  frame_display,
  strip_generics,
  looks_mangled,
  refresh_decorations,
  refresh_disasm_tab,
  SESSION_LABELS,
  SESSION_PINS,
  state_icon,
  map_variables,
  var_page,
  var_max_pages,
  sort_var_nodes,
  apply_inline_values,
  expand_loaded_tree,
  refresh_watches,
  bump_depth,
  watches_load,
});

// 断点表**本地**变了（切花/删除/条件/日志/编辑重映射）⇒ 重画行首 `●/◯`。
// 这条不能靠 `dap-breakpoint`：那个只在 adapter 回 `setBreakpoints` 时才有，
// 而"还没启动会话就打断点"根本没有回包。

const LAYOUT_MOD = load_module("./lib/layout.js").create({
  LAYOUT,
  B,
  T,
  FOCUS,
  cfg,
  bool_opt,
  num,
  helix,
  terminal_available,
  open_tree,
  close_tree,
  open_bottom,
  close_bottom,
  focus_editor,
  note_focus,
});
const layout_name = LAYOUT_MOD.layout_name;
const layout_save = LAYOUT_MOD.layout_save;
const layout_load = LAYOUT_MOD.layout_load;
const bottom_page_cfg = LAYOUT_MOD.bottom_page_cfg;
const has_session = LAYOUT_MOD.has_session;
const in_debug_workspace = LAYOUT_MOD.in_debug_workspace;
const apply_layout = LAYOUT_MOD.apply_layout;
const apply_layout_keep_focus = LAYOUT_MOD.apply_layout_keep_focus;

const MENU = load_module("./lib/menu.js").create({
  B,
  T,
  helix,
  say,
  bp_current,
  bp_marked,
  terminal_alive,
  selected_nodes,
  watch_group_nodes,
  SESSION_PINS,
  getLastPanel: () => last_panel,
  refocus_panel,
  popup_box,
  active_session,
  tree_action,
});
const open_action_menu_impl = MENU.open_action_menu;
const tree_command = MENU.tree_command;

const MISC_EVENTS = load_module("./lib/events-misc.js").create({
  helix,
  breakpoints_load,
  layout_load,
  modules_of,
  sources_of,
  source_cache_key,
});
MISC_EVENTS.register();

const SESSION_EVENTS = load_module("./lib/events-session.js").create({
  helix,
  B,
  T,
  cfg,
  SKIP,
  AUTO,
  OUT_PARTIAL,
  DATA_BPS,
  EX_FILTERS_BY_SESSION,
  EX_CONDITIONS_BY_SESSION,
  breakpoints_load,
  breakpoints_save,
  layout_load,
  sync_fn_breakpoints,
  sync_watches,
  send_function_breakpoints,
  clear_session_caches,
  seed_exception_state,
  apply_layout_keep_focus,
  load_roots,
  refresh_breakpoint_marks,
  focus_editor,
  apply_readonly,
  clear_readonly,
  clear_decorations,
  reset_tree,
  output_push,
  output_flush,
  close_bottom,
  close_tree,
  open_bottom,
  dap_exception_info,
  exception_details_text,
  restore_data_breakpoints,
  restore_instruction_breakpoints,
  theme_style,
  has_session,
  in_debug_workspace,
  active_session,
  flatten,
  apply_layout,
});
const is_active_event = SESSION_EVENTS.is_active_event;
SESSION_EVENTS.register();

const OUTPUT_EVENTS = load_module("./lib/events-output.js").create({
  helix,
  B,
  cfg,
  open_bottom,
  say,
  err_msg,
  output_push,
  output_feed,
  theme_style,
});
OUTPUT_EVENTS.register();

// ============================ 命令 ============================

const BREAKPOINT_COMMANDS = load_module("./lib/commands-breakpoints.js");

const CORE_COMMANDS = load_module("./lib/commands-core.js");
CORE_COMMANDS.register(COMMANDS, {
  toggle_tree,
  open_bottom,
  B,
  cycle_output_session,
  helix,
  say,
  sort_mode,
  setSort: (v) => { SORT_OVERRIDE = v; },
  resort_tree,
  T,
  flatten,
  inline_values_on,
  setInline: (v) => { INLINE_OVERRIDE = v; },
  apply_inline_values,
  active_session,
  ex_conditions,
  remember_exception_state,
  send_exception_filters,
  current_exception_filters,
  err_msg,
  breakpoints_save,
  send_function_breakpoints,
  ask_text,
});

const DISASM_POPUP = load_module("./lib/disasm-popup.js").create({
  helix,
  say,
  err_msg,
  dap_disassemble,
  DISASM_COUNT,
  same_instr,
  find_instr_spec,
  toggle_instruction_breakpoint,
  frame_instruction_pointer,
  active_session,
  ask_text,
  memory_show,
});

const UI_COMMANDS = load_module("./lib/commands-ui.js");
UI_COMMANDS.register(COMMANDS, {
  B,
  T,
  helix,
  say,
  err_msg,
  terminal_alive,
  ask_choice,
  open_bottom,
  close_bottom,
  open_tree,
  close_tree,
  note_focus,
  focus_cycle,
  cmd_disassemble,
  cmd_memory,
  LAYOUT,
  layout_name,
  layout_save,
  apply_layout,
  has_session,
  in_debug_workspace,
});

const EVAL_COMMANDS = load_module("./lib/commands-eval.js");
EVAL_COMMANDS.register(COMMANDS, {
  helix,
  T,
  say,
  err_msg,
  active_session,
  exception_details_text,
  open_modules_picker,
  open_loaded_sources_picker,
  ask_text,
});

const TREE_COMMANDS = load_module("./lib/commands-tree.js");
TREE_COMMANDS.register(COMMANDS, {
  tree_action,
  tree_command,
  collapse_all,
  session_rename,
  session_toggle_pin,
  session_close,
});

BREAKPOINT_COMMANDS.register(COMMANDS, bp_action);
const OUTPUT_REPL_COMMANDS = load_module("./lib/commands-output-repl.js");
OUTPUT_REPL_COMMANDS.register(COMMANDS, {
  output_action,
  repl_copy,
  B,
  open_action_menu,
  open_hydra,
  helix,
  close_tree,
  close_bottom,
});



// F6 全局绑定：面板焦点时 key_tree/key_bottom 也会先处理；编辑器焦点时走这里。
if (helix.map) {
  helix.map("normal", "F6", "dapui-focus");
  // `space G h`：Emacs hydra 式的一次性调试菜单（编辑器/面板聚焦都可用）。
  helix.map("normal", "space G h", "dapui-hydra", { doc: "Debug hydra (one-shot)" });
}


const STATUSLINE = load_module("./lib/statusline.js").create({
  helix,
  T,
  cfg,
  active_session,
  in_debug_workspace,
  path_tail,
  theme_style,
  state_icon,
});
STATUSLINE.register();
const statusline_segment = STATUSLINE.statusline_segment;
const statusline_plugin_loaded = STATUSLINE.statusline_plugin_loaded;

// REPL 历史在**第一次打开 REPL 页**时懒加载（见 `open_bottom`）——load 期调用
// 那把 promise 不会兑现（实测：then/catch 都不进），所以挪到命令/按键上下文里。

helix.export({
  popup_box,
  layout_name,
  apply_layout,
  jump_section,
  open_tree,
  close_tree,
  toggle_tree,
  open_bottom,
  close_bottom,
  visible_output,
  output_line_text,
  sort_var_nodes,
  sort_mode,
  collapse_all,
  refresh: load_roots,
  render_tree,
  flatten,
  render_bottom,
  bottom_rows,
  key_tree,
  key_bottom,
  key_breakpoints,
  focus_editor,
  is_focus_editor_key,
  is_active_event,
  apply_readonly,
  clear_readonly,
  watches_load,
  watches_save,
  refresh_breakpoint_marks,
  active_doc_path,
  locals_summary,
  frame_display,
  trim_value,
  short_rust_type,
  rust_string_kind,
  rust_string_exprs,
  rust_sequence_kind,
  rust_map_kind,
  rust_map_expr,
  rust_smart_kind,
  rust_smart_expr,
  extract_scalar,
  extract_rust_string,
  own_match,
  jump_match,
  strip_generics,
  looks_mangled,
  fit_value,
  compute_columns,
  repl_eval,
  repl_complete,
  apply_completion,
  repl_history_load,
  repl_history_save,
  unclosed_brackets,
  refocus_panel,
  selection_text,
  add_watch,
  refresh_watches,
  toggle_data_breakpoint,
  data_bps_for,
  data_specs_for,
  bp_key,
  bp_visible_list,
  bp_marked,
  instr_specs_for,
  toggle_instruction_breakpoint,
  restore_instruction_breakpoints,
  frame_instruction_pointer,
  open_disassembly,
  memory_load,
  memory_show,
  memory_page,
  memory_write,
  key_memory,
  b64_decode,
  b64_encode,
  dap_disassemble,
  dap_read_memory,
  dap_write_memory,
  dap_data_breakpoint_info,
  dap_set_data_breakpoints,
  dap_set_function_breakpoints,
  dap_set_instruction_breakpoints,
  hexdump_lines,
  open_modules_picker,
  open_loaded_sources_picker,
  sync_fn_breakpoints,
  sync_watches,
  set_variable,
  set_expression,
  load_roots,
  bp_parts,
  bp_spans,
  path_tail,
  expand_node,
  map_scopes,
  map_variables,
  ask_text,
  ask_choice,
  ask_multi,
  breakpoints_load,
  breakpoints_save,
  bp_list,
  set_bp_field,
  statusline_segment,
  statusline_plugin_loaded,
  T,
  B,
  variant_active_first,
  variant_from_type,
  variant_inner_value,
  rust_vec_elem,
  read_vec_values,
  read_container_children,
  pretty_language,
  pretty_languages,
  pretty_enabled,
  pretty_variables,
  short_var_type,
  short_cpp_type,
  pretty_cpp_nodes,
  cpp_string_kind,
  extract_cpp_string,
  cpp_sequence_kind,
  cpp_optional_kind,
  extract_cpp_optional,
  cpp_variant_kind,
  extract_cpp_variant,
  go_container_kind,
  python_container_kind,
  js_container_kind,
});
