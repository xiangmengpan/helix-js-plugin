// dapui/lib/commands-output-repl.js —— Output/REPL/菜单/关闭命令。
(function () {
  function register(COMMANDS, deps) {
    const { output_action, repl_copy, B, open_action_menu, open_hydra, helix, close_tree, close_bottom } = deps;
COMMANDS.register(
  "dapui-output-open",
  () => output_action("open"),
  "Open path:line from the current output line",
);
COMMANDS.register(
  "dapui-output-filter",
  () => output_action("filter"),
  "Filter the current output",
);
COMMANDS.register(
  "dapui-output-clear",
  () => output_action("clear"),
  "Clear output and filter",
);
COMMANDS.register(
  "dapui-output-copy",
  () => output_action("copy"),
  "Copy the current output line",
);
COMMANDS.register(
  "dapui-output-copy-all",
  () => output_action("copy-all"),
  "Copy all visible output",
);
COMMANDS.register(
  "dapui-repl-copy",
  () => {
    repl_copy(false);
  },
  "Copy the latest REPL result",
);
COMMANDS.register(
  "dapui-repl-copy-all",
  () => {
    repl_copy(true);
  },
  "Copy the whole REPL transcript",
);
COMMANDS.register(
  "dapui-repl-clear",
  () => {
    B.transcript.length = 0;
    B.repl_scroll = 0;
    B.more = false;
  },
  "Clear REPL transcript",
);
COMMANDS.register("dapui-menu", () => open_action_menu(null), "Open the action menu for the current panel");
COMMANDS.register("dapui-hydra", () => open_hydra(), "One-shot debug action menu (Emacs-hydra style)");
COMMANDS.register("dapui-help", () => helix.run_command("keys"), "Open the keymap picker for dapui and global debug keys");

COMMANDS.register(
  "dapui-close",
  () => {
    close_tree();
    close_bottom();
  },
  "Close all dapui panels",
);

  }
  if (typeof module !== "undefined" && module.exports) module.exports = { register };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ register });
})();
