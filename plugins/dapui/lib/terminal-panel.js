// dapui/lib/terminal-panel.js —— 底部 Terminal 页/pty 与面板开关。
(function () {
  function create({ B, T, cfg, helix, LAYOUT, AUTO, say, num, note_focus, render_bottom, key_bottom, bottom_scope, disasm_supported, memory_supported, follow_disasm_ip, repl_history_load }) {
function bottom_rows() {
  const want = LAYOUT.bottom_size || num("bottom_size", 12);
  let rows = 40;
  try {
    const vp = helix.viewport();
    if (vp && vp[1] > 8) rows = vp[1];
  } catch (e) {
    /* 无 viewport：用默认行数 */
  }
  return Math.max(5, Math.min(want, Math.floor(rows * 0.4)));
}

/** 宿主是否支持"把原生终端嵌进面板"（新核心才有 `term_show`）。 */
function terminal_available() {
  try {
    return typeof helix.open_terminal === "function" && typeof helix.term_show === "function";
  } catch (e) {
    return false;
  }
}

function terminal_shell() {
  const v = cfg().terminal_shell;
  return typeof v === "string" && v.trim() ? v.trim() : "${SHELL:-bash}";
}

function terminal_top() {
  const n = Math.floor(Number(cfg().terminal_top));
  return Number.isFinite(n) && n >= 0 ? n : 2;
}

/** 让核心在 Output/Memory/Terminal Normal 等页面先尝试全局 debug key；
 * REPL / Terminal Insert 必须关闭，否则会吞掉文本输入。 */
function sync_debug_keys() {
  if (!helix.pane || typeof helix.pane.set_debug_keys !== "function") return;
  try {
    if (T.panel_id !== null) helix.pane.set_debug_keys(T.panel_id, true);
    if (B.panel_id !== null) {
      helix.pane.set_debug_keys(B.panel_id, B.tab !== "repl");
    }
  } catch (e) {
    /* 旧核心没有该 API */
  }
}

function terminal_alive(id) {
  if (id === null || id === undefined) return false;
  try {
    return (helix.term_list() || []).some((t) => t.view_id === id);
  } catch (e) {
    return false;
  }
}

/** 进入 Terminal 页：首次 spawn 内嵌 pty，之后只切可见性。 */
function ensure_terminal(spawn_opts, label) {
  if (B.panel_id === null || !terminal_available()) return null;
  if (!spawn_opts && !terminal_alive(B.terminal_id)) {
    const alive = (B.terminal_ids || []).filter(terminal_alive);
    if (alive.length > 0) {
      B.terminal_id = alive[alive.length - 1];
      try {
        helix.term_show(B.terminal_id, true);
      } catch (e) {
        /* ignore */
      }
      B.terminal_visible = true;
      return B.terminal_id;
    }
  }
  if (terminal_alive(B.terminal_id)) {
    if (!spawn_opts) {
      try {
        helix.term_show(B.terminal_id, true);
      } catch (e) {
        /* ignore */
      }
      B.terminal_visible = true;
      return B.terminal_id;
    }
    // runInTerminal 需要真实程序占用 pty；单槽模型下由 `attach_terminal` 替换旧组件
    // （旧 PluginTerminal Drop 时按自己的 pty_id 回收；JS 手里只有 view_id，不能误用
    // `term_kill(view_id)`）。
    B.terminal_id = null;
  }
  const opts = Object.assign(
    {
      side: "bottom",
      size: bottom_rows(),
      embed: B.panel_id,
      top: terminal_top(),
    },
    spawn_opts || { cmd: terminal_shell() },
  );
  try {
    B.terminal_id = helix.open_terminal(opts);
    B.terminal_visible = true;
    if (!B.terminal_ids.includes(B.terminal_id)) B.terminal_ids.push(B.terminal_id);
    B.terminal_labels.set(B.terminal_id, label || "shell");
  } catch (e) {
    B.terminal_id = null;
    B.terminal_visible = false;
    say("terminal: " + err_msg(e));
  }
  return B.terminal_id;
}

/** 离开 Terminal 页：隐藏但保留 pty/滚动内容。 */
function hide_terminal() {
  if (B.terminal_id !== null) {
    try {
      helix.term_show(B.terminal_id, false);
    } catch (e) {
      /* 旧核心/终端已退出 */
    }
  }
  B.terminal_visible = false;
}

/** 面板关闭时核心会 drop 嵌入终端并回收 pty。 */
function forget_terminal() {
  B.terminal_id = null;
  B.terminal_ids = [];
  B.terminal_labels.clear();
  B.terminal_visible = false;
}

function set_bottom_tab(tab, terminal_opts) {
  if (B.tab === tab) {
    if (tab === "terminal") ensure_terminal(terminal_opts, terminal_opts && terminal_opts.label);
    return;
  }
  if (B.tab === "terminal") hide_terminal();
  B.tab = tab;
  if (tab === "terminal") ensure_terminal(terminal_opts, terminal_opts && terminal_opts.label);
  sync_debug_keys();
}

function open_bottom(tab, auto, terminal_opts, focus) {
  const should_focus_existing = focus !== false;
  const should_focus_new = focus === true;
  if (tab === "disasm" && !disasm_supported()) {
    return say("this adapter does not support disassembly");
  }
  if (tab === "memory" && !memory_supported()) {
    return say("this adapter does not support memory reads");
  }
  if (tab === "terminal" && !terminal_available()) {
    return say("this build does not support an embedded terminal");
  }
  if (tab) set_bottom_tab(tab, terminal_opts);
  // REPL 页第一次打开时加载历史（这里在命令/按键上下文，promise 才泵得动）
  if (B.tab === "repl" && !B.hist_loaded) repl_history_load();
  if (B.tab === "disasm" && B.disasm.instructions.length === 0) follow_disasm_ip();
  if (B.panel_id !== null) {
    // 已经开着：只切 tab 并把焦点送进去（`open_panel` 的 id ⇒ focus_panel）
    sync_debug_keys();
    if (should_focus_existing) {
      helix.pane.focus_panel(B.panel_id);
      note_focus("bottom");
    }
    return;
  }
  if (auto) AUTO.bottom = true;
  // 底部面板要**横跨整宽**（而"在当前叶上分裂"会缩进右栏那一列里）⇒ 用 `rail: true`
  // 让核心把它**停靠到底部**（`register_dock_bottom`，与左右 rail 对称）。
  B.panel_id = helix.open_panel({
    side: "bottom",
    rail: true,
    size: bottom_rows(),
    // 底部面板独立作用域：动作都在 `a` 菜单/命令里，导航键和树分开，which-key 不串。
    scope: bottom_scope(),
    render: render_bottom,
    onKey: key_bottom,
    focusable: true,
    onClose: () => {
      AUTO.bottom = false;
      B.panel_id = null;
      forget_terminal();
    },
  });
  last_panel = "bottom";
  sync_debug_keys();
  if (B.tab === "terminal") ensure_terminal(terminal_opts, terminal_opts && terminal_opts.label);
  if (should_focus_new) {
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
  }
}

function close_bottom() {
  if (B.panel_id !== null) {
    helix.close_panel(B.panel_id);
    B.panel_id = null;
  }
  // panel drop 会回收内嵌 pty；这里只清 JS 侧句柄。
  forget_terminal();
}


    return {
      bottom_rows,
      terminal_available,
      terminal_alive,
      ensure_terminal,
      open_bottom,
      close_bottom,
      set_bottom_tab,
      sync_debug_keys,
    };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
