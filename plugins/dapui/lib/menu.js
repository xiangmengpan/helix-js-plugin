// dapui/lib/menu.js —— dapui 动作菜单 / hydra。
(function () {
  function create({
    B, T, helix, say, bp_current, bp_marked, terminal_alive,
    selected_nodes, watch_group_nodes, SESSION_PINS,
    getLastPanel, refocus_panel, popup_box, active_session, tree_action,
  }) {
function menu_items(where) {
  if (where === "bottom") {
    if (B.tab === "breakpoints") {
      const b = bp_current();
      const items = [
        { label: "Enable/disable breakpoint", value: "dapui-breakpoint-toggle" },
        { label: "Delete breakpoint", value: "dapui-breakpoint-delete" },
        { label: "Edit condition", value: "dapui-breakpoint-condition" },
        { label: "Edit log message", value: "dapui-breakpoint-log" },
        { label: "Edit hit condition", value: "dapui-breakpoint-hit" },
        { label: "Copy location/name", value: "dapui-breakpoint-copy" },
        { label: "Mark/unmark current breakpoint", value: "dapui-breakpoint-mark" },
        { label: "Add function breakpoint", value: "dapui-function-breakpoint" },
        { label: "Exception breakpoint filters", value: "dapui-exception-filters" },
        { label: "Graphical exception filter editor", value: "dapui-exception-editor" },
      ];
      const marked = bp_marked().length;
      if (marked > 0) {
        items.push({ label: `Enable/disable ${marked} marked breakpoints`, value: "dapui-breakpoint-toggle-marked" });
        items.push({ label: `Delete ${marked} marked breakpoints`, value: "dapui-breakpoint-delete-marked" });
        items.push({ label: "Clear breakpoint marks", value: "dapui-breakpoint-clear-marks" });
      }
      items.push({
        label: B.bp_filter ? "showing all breakpoints" : "Show current-file breakpoints only",
        value: "dapui-breakpoint-filter-file",
      });
      if (b && b.kind === "file") {
        items.push({ label: "All breakpoint locations", value: "dapui-breakpoint-locations" });
        items.push({ label: "Open source", value: "dapui-breakpoint-open" });
      }
      return items;
    }
    if (B.tab === "terminal") {
      const items = [{ label: "Clear terminal", value: "dapui-terminal-clear" }];
      if ((B.terminal_ids || []).filter(terminal_alive).length > 1) {
        items.unshift({ label: "Switch terminal session", value: "dapui-terminal-switch" });
      }
      return items;
    }
    if (B.tab === "output") {
      return [
        { label: "Switch output session", value: "dapui-output-session" },
        { label: "Open source location", value: "dapui-output-open" },
        { label: "Filter output", value: "dapui-output-filter" },
        { label: "Clear output", value: "dapui-output-clear" },
        { label: "Copy current line", value: "dapui-output-copy" },
        { label: "Copy all visible output", value: "dapui-output-copy-all" },
      ];
    }
    return [{ label: "Clear REPL transcript", value: "dapui-repl-clear" }];
  }

  if (T.multi) {
    const nodes = selected_nodes();
    const vars = nodes.filter((n) => n.kind === "var" || n.is_watch).length;
    const watches = nodes.filter((n) => n.is_watch).length;
    const items = [
      { label: `Copy ${nodes.length} selected nodes`, value: "dapui-select-copy" },
    ];
    if (vars > 0) items.push({ label: `Watch ${vars} selected variables`, value: "dapui-select-watch" });
    if (watches > 0) {
      items.push({ label: `Delete ${watches} selected watches`, value: "dapui-select-delete-watches" });
    }
    items.push({ label: "Exit multi-select", value: "dapui-select-clear" });
    return items;
  }

  const node = T.nodes[T.cursor];
  if (node && node.session !== undefined && node.session !== null) {
    return [
      { label: "Rename session", value: "dapui-session-rename" },
      {
        label: SESSION_PINS.has(node.session) ? "Unpin session" : "Pin session",
        value: "dapui-session-pin",
      },
      { label: "Close session", value: "dapui-session-close" },
    ];
  }
  const session = active_session();
  const caps = (session && session.caps) || {};
  const items = [{ label: "Watch selected variable", value: "dapui-watch" }];
  if (node && (node.parent_ref || node.is_watch)) {
    items.push({ label: "Set variable value", value: "dapui-set-value" });
  }
  if (node && /^w\d+$/.test(String(node.id || ""))) {
    items.push({ label: "Edit watch expression", value: "dapui-edit-watch" });
    items.push({ label: "Delete this watch", value: "dapui-delete-watch" });
  }
  if (node && node.kind === "var" && caps.dataBreakpoints) {
    items.push({ label: "Data breakpoint", value: "dapui-data-breakpoint" });
  }
  if (node) items.push({ label: "Copy value/location", value: "dapui-copy-value" });
  if (node) items.push({ label: "Copy subtree", value: "dapui-copy-subtree" });
  if (node && node.expandable) items.push({ label: "Expand loaded branch", value: "dapui-expand-branch" });
  if (node && node.frame) items.push({ label: "Preview stack-frame source", value: "dapui-preview-frame" });
  items.push({ label: "Filter variables", value: "dapui-search" });
  items.push({ label: "Collapse all", value: "dapui-collapse-all" });
  if (T.watches.length > 0) items.push({ label: "Clear watches", value: "dapui-clear-watches" });
  if (watch_group_nodes().some((n) => n.is_watch && n.error)) {
    items.push({ label: "Delete failed watches only", value: "dapui-clear-failed-watches" });
  }
  if (caps.modules) items.push({ label: "Loaded modules", value: "dapui-modules" });
  if (caps.loadedSources) items.push({ label: "Loaded sources", value: "dapui-loaded-sources" });
  if (caps.disassemble) {
    items.push({ label: "Disassemble current frame", value: "dapui-disassemble" });
    items.push({ label: "Open disassembly tab", value: "dapui-disassembly" });
  }
  items.push({ label: "Open adapter source", value: "debug-source" });
  return items;
}

/** 命令入口：动作没有上下文可执行时给一句提示。 */
function tree_command(action, msg) {
  const r = tree_action(action);
  if (r === "ignore" && msg) say(msg);
}

/** `a`：按当前焦点/页打开动作菜单。 */
function open_action_menu(where) {
  let target = where;
  if (!target) {
    if (T.panel_id !== null && B.panel_id !== null) target = getLastPanel();
    else if (T.panel_id !== null) target = "tree";
    else if (B.panel_id !== null) target = "bottom";
    else target = getLastPanel();
  }
  if (target === "bottom" && B.tab === "repl") {
    return say("Press Esc to leave REPL input before opening the action menu");
  }
  const items = menu_items(target);
  if (!helix.dialog || !helix.dialog.select) {
    return say("this build has no action menu (helix.dialog.select unavailable)");
  }
  helix.dialog.select({
    title: target === "tree" ? "DAP variable-tree actions" : "DAP bottom-panel actions",
    multi: false,
    items,
    on_pick: (picked) => {
      const cmd = picked && picked.length ? picked[0] : null;
      if (!cmd) return;
      helix.run_command(cmd);
      // 菜单关闭后焦点可能落在编辑器；把焦点还给原面板（命令弹出的下一层弹窗仍在最上面）。
      refocus_panel();
    },
  });
}

/// Emacs hydra 式的一次性调试菜单：按需弹出，执行一个动作后自动关闭。
/// 不打开时编辑器 100% Helix；打开时才临时接管单键。
function hydra_items() {
  const session = active_session();
  const keys = (key, label, cmd, ctrl) => ({ key, label, cmd, ctrl });
  if (!session) {
    return [
      keys("l", "launch / attach", "dap_launch"),
      keys("b", "breakpoint", "dap_toggle_breakpoint"),
      keys("S", "sessions", "dap_sessions"),
      keys("?", "all keys", "keys"),
    ];
  }
  if (session.state !== "stopped") {
    return [
      keys("p", "pause", "dap_pause"),
      keys("T", "stop", "dap_terminate"),
      keys("D", "detach", "dap_detach"),
      keys("b", "breakpoint", "dap_toggle_breakpoint"),
      keys("S", "sessions", "dap_sessions"),
      keys("?", "all keys", "keys"),
    ];
  }
  return [
    keys("n", "next", "dap_next"),
    keys("s", "step in", "dap_step_in"),
    keys("o", "step out", "dap_step_out"),
    keys("c", "continue", "dap_continue"),
    keys("p", "pause", "dap_pause"),
    keys("r", "restart", "dap_restart"),
    keys("T", "stop", "dap_terminate"),
    keys("D", "detach", "dap_detach"),
    keys("b", "breakpoint", "dap_toggle_breakpoint"),
    keys("C-c", "condition", "dap_edit_condition", "c"),
    keys("C-l", "logpoint", "dap_edit_log", "l"),
    keys("t", "thread", "dap_switch_thread"),
    keys("f", "frame", "dap_switch_stack_frame"),
    keys("S", "sessions", "dap_sessions"),
    keys("v", "variables", "dap_variables"),
    keys("K", "eval", "dap_eval_under_cursor_key"),
    keys("R", "run to cursor", "dap_run_to_cursor_key"),
    keys("?", "all keys", "keys"),
  ];
}

function open_hydra() {
  if (!helix.open_popup) return say("this build has no popup support");
  const items = hydra_items();
  const rows = [];
  for (let i = 0; i < items.length; i += 3) {
    rows.push(
      items
        .slice(i, i + 3)
        .map((it) => `${String(it.key).padEnd(4)} ${it.label}`)
        .join("   "),
    );
  }
  let popup_id = 0;
  const close = () => {
    try {
      helix.close_popup(popup_id);
    } catch (e) {
      /* ignore */
    }
  };
  const widest = rows.reduce((m, line) => Math.max(m, line.length), 20);
  const geo = popup_box(widest + 4, rows.length + 3);
  popup_id = helix.open_popup({
    ...geo,
    position: "bottom",
    render: () =>
      helix.el(
        "box",
        [
          ...rows.map((line) => helix.el("text", line)),
          helix.el("text", "Esc close", { style: "ui.help" }),
        ],
        { border: "round", title: " Debug hydra " },
      ),
    onKey: (key) => {
      const name = key && key.name !== undefined ? String(key.name) : String(key);
      if (name === "Esc" || name === "q") return "close";
      const ctrl = !!(key && key.ctrl);
      const hit = items.find((it) =>
        it.ctrl ? ctrl && it.ctrl === name : !ctrl && it.key === name,
      );
      if (!hit) return "close";
      close();
      helix.run_command(hit.cmd);
      return "handled";
    },
  });
}

/// 底部面板高度（行）：核心按"size / 当前视口行数"算比例，小终端上 12 行会吃掉半个屏，
/// 所以按视口行数收一收（最多 40%）。

    return { open_action_menu, open_hydra, tree_command };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
