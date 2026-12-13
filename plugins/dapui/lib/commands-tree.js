// dapui/lib/commands-tree.js —— 变量树/会话/多选相关命令注册。
(function () {
  function register(commands, deps) {
    const { tree_action, tree_command, collapse_all, session_rename, session_toggle_pin, session_close } = deps;
commands.register("dapui-watch", () => tree_action("watch"), "Watch the current variable or selected text");
commands.register(
  "dapui-set-value",
  () => tree_command("edit-value", "select a variable or watch expression"),
  "Set the value of the current variable/watch expression",
);
commands.register(
  "dapui-edit-watch",
  () => tree_action("edit-watch"),
  "Edit the current watch expression",
);
commands.register(
  "dapui-delete-watch",
  () => tree_command("delete-watch", "select a watch expression"),
  "Delete the current watch expression",
);
commands.register(
  "dapui-data-breakpoint",
  () => tree_action("data-breakpoint"),
  "Add/remove a data breakpoint for the current variable",
);
commands.register(
  "dapui-copy-value",
  () => tree_command("yank", "no value or location to copy"),
  "Copy the current variable value or stack-frame location",
);
commands.register("dapui-session-rename", () => session_rename(), "Rename the current/selected debug session");
commands.register("dapui-session-pin", () => session_toggle_pin(), "Pin/unpin the current/selected debug session");
commands.register("dapui-session-close", () => session_close(), "Close the current/selected debug session");
commands.register("dapui-select-toggle", () => tree_action("select"), "Enter/exit variable-tree multi-select");
commands.register(
  "dapui-select-copy",
  () => tree_action("select-copy"),
  "Copy subtrees of selected nodes",
);
commands.register(
  "dapui-select-watch",
  () => tree_action("select-watch"),
  "Add selected variables to watches",
);
commands.register(
  "dapui-select-delete-watches",
  () => tree_action("select-delete-watches"),
  "Delete selected watch expressions",
);
commands.register("dapui-select-clear", () => tree_action("select-clear"), "Exit multi-select");
commands.register(
  "dapui-copy-subtree",
  () => tree_command("copy-subtree", "select a node"),
  "Copy the current variable subtree (indented text)",
);
commands.register(
  "dapui-expand-branch",
  () => tree_command("expand-branch", "this node cannot be expanded"),
  "Expand already-loaded nodes in the current branch",
);
commands.register(
  "dapui-clear-failed-watches",
  () => tree_action("clear-failed-watches"),
  "Delete only watch expressions that failed to evaluate",
);
commands.register(
  "dapui-preview-frame",
  () => tree_action("preview-frame"),
  "Preview the current stack-frame source location",
);
commands.register("dapui-search", () => tree_action("search"), "Filter variables (name or value)");
commands.register(
  "dapui-next-match",
  () => tree_command("next-match", "press / to filter variables first"),
  "Jump to the next filter match",
);
commands.register(
  "dapui-prev-match",
  () => tree_command("prev-match", "press / to filter variables first"),
  "Jump to the previous filter match",
);
commands.register("dapui-collapse-all", () => collapse_all(), "Collapse the whole variable tree");
commands.register(
  "dapui-clear-watches",
  () => tree_action("clear-watches"),
  "Clear all watch expressions",
);

  }
  if (typeof module !== "undefined" && module.exports) module.exports = { register };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ register });
})();
