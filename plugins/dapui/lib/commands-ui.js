// dapui/lib/commands-ui.js —— terminal / disasm / memory / layout / focus 命令。
(function () {
  function register(COMMANDS, deps) {
    const {
      B, T, helix, say, err_msg, terminal_alive, ask_choice,
      open_bottom, close_bottom, open_tree, close_tree,
      note_focus, focus_cycle, cmd_disassemble, cmd_memory,
      LAYOUT, layout_name, layout_save, apply_layout,
      has_session, in_debug_workspace,
    } = deps;

COMMANDS.register(
  "dapui-terminal",
  () => open_bottom("terminal"),
  "Switch the bottom panel to the embedded Terminal",
);
COMMANDS.register(
  "dapui-terminal-switch",
  () => {
    const ids = (B.terminal_ids || []).filter(terminal_alive);
    if (ids.length <= 1) {
      say("only one embedded terminal");
      return;
    }
    ask_choice(
      "Terminal session",
      ids.map((id) => ({
        label: B.terminal_labels.get(id) || `terminal ${id}`,
        value: id,
      })),
      (id) => {
        B.terminal_id = Number(id);
        open_bottom("terminal");
      },
    );
  },
  "Switch between multiple embedded terminal sessions",
);
COMMANDS.register(
  "dapui-terminal-clear",
  () => {
    if (B.terminal_id !== null) {
      try {
        helix.term_clear(B.terminal_id);
      } catch (e) {
        say("terminal: " + err_msg(e));
      }
    }
  },
  "Clear the embedded Terminal (keeps the shell/pty)",
);
COMMANDS.register(
  "dapui-disassemble",
  () => cmd_disassemble(),
  "Disassemble the current frame or a given address: :dapui-disassemble [address]",
);
COMMANDS.register(
  "dapui-disassembly",
  () => open_bottom("disasm"),
  "Show disassembly in the bottom panel (follows the current frame IP)",
);
COMMANDS.register(
  "dapui-memory",
  () => cmd_memory(),
  "View memory: :dapui-memory [address] [count]",
);
COMMANDS.register("dapui-focus", () => {
  let want = null;
  try {
    want = (helix.command_args() || [])[0] || null;
  } catch (e) {
    /* 拿不到参数就当没给 */
  }
  const has_tree = T.panel_id !== null;
  const has_bottom = B.panel_id !== null;
  const focus_tree = () => {
    helix.pane.focus_panel(T.panel_id);
    note_focus("tree");
  };
  const focus_bottom = () => {
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
  };

  if (want === "tree" || want === "bottom") {
    if (want === "tree") {
      has_tree ? focus_tree() : open_tree();
    } else {
      has_bottom ? focus_bottom() : open_bottom(B.tab || "output");
    }
    return;
  }

  // 无参数：编辑器 → 树 → 底 → 编辑器（与 F6 同一循环）。
  return focus_cycle();
}, "Focus the dapui panel (no argument cycles panels; tree|bottom selects one)");

COMMANDS.register(
  "dapui-layout",
  () => {
    const args = helix.command_args() || [];
    const want = String(args[0] || "").trim();
    const order = ["full", "compact", "console"];
    let next = want;
    if (!order.includes(next)) {
      if (want) {
        say(`unknown layout ${want} (full|compact|console)`);
        return;
      }
      const cur = layout_name();
      next = order[(order.indexOf(cur) + 1) % order.length];
    }
    if (has_session() && !in_debug_workspace()) {
      say("switch to the debug workspace with space G w first");
      return;
    }
    LAYOUT.override = next;
    layout_save();
    apply_layout(false);
    say(`dapui layout: ${next}`);
  },
  "Switch the dapui layout: full|compact|console",
);

COMMANDS.register(
  "dapui-resize",
  () => {
    const args = helix.command_args() || [];
    const target = String(args[0] || "").trim().toLowerCase();
    const size = Math.floor(Number(args[1]));
    if (!["tree", "bottom"].includes(target) || !Number.isFinite(size) || size <= 0) {
      say("usage: :dapui-resize tree|bottom <columns/rows>");
      return;
    }
    if (has_session() && !in_debug_workspace()) {
      say("switch to the debug workspace with space G w first");
      return;
    }
    if (target === "tree") {
      LAYOUT.panel_size = size;
      if (T.panel_id !== null) {
        close_tree();
        open_tree(false);
      }
    } else {
      LAYOUT.bottom_size = size;
      if (B.panel_id !== null) {
        const tab = B.tab;
        close_bottom();
        open_bottom(tab, false);
      }
    }
    layout_save();
    say(`dapui ${target} size: ${size}`);
  },
  "Resize the dapui right panel / bottom height and persist the layout",
);


  }
  if (typeof module !== "undefined" && module.exports) module.exports = { register };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ register });
})();
