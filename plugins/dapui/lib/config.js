// dapui/lib/config.js —— dapui 的配置 schema（纯数据，不依赖编辑器状态）。
(function () {
  const API = {
  panel_size: { type: "number", default: 40, doc: "Variable-tree panel width in columns." },
  tree_side: {
    type: "enum",
    default: "right",
    options: ["right", "left"],
    doc: "Variable-tree panel side: right (default) or left.",
  },
  status_style: {
    type: "enum",
    default: "full",
    options: ["full", "compact"],
    doc: "Statusline debug segment: full=file:line function · thread · stop reason / compact=session+thread only.",
  },
  persist_watches: {
    type: "boolean",
    default: false,
    doc: "Persist watch expressions per workspace (off by default: only for this run; cleared on restart).",
  },
  persist_breakpoints: {
    type: "boolean",
    default: true,
    doc: "Persist breakpoints (condition/hit/log/enabled state) to `.helix/breakpoints.json` in the workspace.",
  },
  just_my_code: {
    type: "boolean",
    default: false,
    doc: "Skip sources outside the workspace when stepping (std/core/system libraries): auto stepOut when landing outside, up to 12 hops.",
  },
  frame_name: {
    type: "enum",
    default: "short",
    options: ["short", "keeper", "full"],
    doc: "Stack-frame names: short=main/len (default) / keeper=keep type qualifier Point::len / full=fully qualified rsdbg::add.",
  },
  align_columns: {
    type: "boolean",
    default: false,
    doc: "Pad variable names for alignment (`a    = 2`); off writes compact `a = 2`.",
  },
  columns_header: {
    type: "boolean",
    default: false,
    doc: "Draw a header row above variables (name / value / type); adds one line, off by default.",
  },
  locals_summary: {
    type: "boolean",
    default: false,
    doc: "One-line `a=2 b=3` summary at the top of the tree (off by default: expanding Locals shows the same).",
  },
  bottom_size: { type: "number", default: 12, doc: "Bottom REPL/Output panel height in rows." },
  layout: {
    type: "enum",
    default: "full",
    options: ["full", "compact", "console"],
    doc: "Debug workspace layout: full=right tree + bottom console / compact=right tree only / console=bottom only.",
  },
  open_on: {
    type: "enum",
    default: "first_stop",
    options: ["first_stop", "start", "off"],
    doc: "When to open the dapui layout: first stop / session start / off=never auto-open.",
  },
  bottom_page: {
    type: "enum",
    default: "output",
    options: ["output", "repl", "breakpoints", "memory", "terminal"],
    doc: "Default bottom console page (Output / REPL / Breakpoints / Memory / Terminal).",
  },
  terminal_shell: {
    type: "string",
    default: "",
    doc: "Shell command for the bottom Terminal page; empty = ${SHELL:-bash}.",
  },
  terminal_top: {
    type: "number",
    default: 2,
    doc: "Rows reserved for the dapui tab bar above the embedded terminal (0 = terminal fills the panel).",
  },
  terminal_auto_focus: {
    type: "boolean",
    default: true,
    doc: "Focus the Terminal page when adapter runInTerminal launches the debuggee.",
  },
  terminal_auto_switch: {
    type: "boolean",
    default: true,
    doc: "Switch back to the Terminal page when a hidden embedded terminal produces output (stdin prompts).",
  },
  persist_layout: {
    type: "boolean",
    default: true,
    doc: "Persist the `:dapui-layout` preset to `.helix/dapui-layout.json` in the workspace.",
  },
  focus_on_auto_open: {
    type: "boolean",
    default: false,
    doc: "Also focus the dapui panel when it opens automatically (default false: panel opens but focus stays in the editor).",
  },
  max_frames: { type: "number", default: 20, doc: "Maximum stack frames shown in the tree (0=unlimited)." },
  readonly_on_stop: {
    type: "enum",
    default: "off",
    options: ["off", "doc", "all"],
    doc: "Make buffers read-only while stopped (doc=current file / all=all open files); restored on continue/exit.",
  },
  show_all_sessions: {
    type: "boolean",
    default: true,
    doc: "Draw every session in the tree (current expanded, others collapsed; select another session and press Enter to switch).",
  },
  breakpoint_marks: {
    type: "boolean",
    // 默认**关**：核心的 gutter 已经画 `●/◯`（`helix-view/src/gutter.rs`），
    // 这里再插一段虚拟文本就等于"行号前后各一个标记"。
    default: false,
    doc: "Draw ●/◯ marks at the start of breakpoint lines (virtual text only inserts at column 0, so the line shifts right by one cell).",
  },
  inline_values: { type: "boolean", default: false, doc: "(Experimental) write Locals as end-of-line virtual text; off by default." },
  inline_count: { type: "number", default: 8, doc: "Maximum number of Locals shown as inline values." },
  pretty: {
    type: "array",
    items: "string",
    default: ["rust"],
    doc: "Variable pretty languages, e.g. [\"rust\",\"cpp\"]; languages not listed render raw DAP values. Empty disables all.",
  },
  output_lines: { type: "number", default: 500, doc: "Maximum lines retained in the Output buffer." },
  output_timestamps: {
    type: "boolean",
    default: false,
    doc: "Prefix each Output line with HH:MM:SS timestamps (off by default).",
  },
  var_page: { type: "number", default: 200, doc: "Variables per page when variable paging is supported." },
  var_max_pages: { type: "number", default: 20, doc: "Maximum variable pages to load (0/negative is treated as 1)." },
  highlight_current_line: {
    type: "boolean",
    default: true,
    doc: "Highlight the current execution line when stopped (uses the current-line scope).",
  },
  current_line_scope: {
    type: "string",
    default: "dap.current-line",
    doc: "Theme scope for the current execution line; if undefined, derive one from cursorline/selection background.",
  },
  max_depth: { type: "number", default: 2, doc: "Auto-expand depth on stop (0 = fully collapsed)." },
  max_nodes: { type: "number", default: 2000, doc: "Maximum variable-tree nodes (stop requesting beyond this)." },
  sort_variables: {
    type: "enum",
    default: "none",
    options: ["none", "name", "value", "type"],
    doc: "Variable sort order: none=adapter order (default) / name / value / type.",
  },
};
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
