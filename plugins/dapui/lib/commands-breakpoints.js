// dapui/lib/commands-breakpoints.js —— 断点页命令注册。
(function () {
  function register(commands, bp_action) {
    commands.register(
      "dapui-breakpoint-toggle",
      () => bp_action("toggle"),
      "Enable/disable the current breakpoint",
    );
    commands.register(
      "dapui-breakpoint-delete",
      () => bp_action("delete"),
      "Delete the current breakpoint",
    );
    commands.register(
      "dapui-breakpoint-condition",
      () => bp_action("condition"),
      "Edit the current breakpoint condition",
    );
    commands.register(
      "dapui-breakpoint-log",
      () => bp_action("log"),
      "Edit the current breakpoint log message",
    );
    commands.register(
      "dapui-breakpoint-hit",
      () => bp_action("hit"),
      "Edit the current breakpoint hit condition",
    );
    commands.register(
      "dapui-breakpoint-locations",
      () => bp_action("locations"),
      "Query all locations of the current breakpoint",
    );
    commands.register(
      "dapui-breakpoint-open",
      () => bp_action("open"),
      "Open the current breakpoint source location",
    );
    commands.register(
      "dapui-breakpoint-copy",
      () => bp_action("copy"),
      "Copy the current breakpoint location/name",
    );
    commands.register(
      "dapui-breakpoint-mark",
      () => bp_action("mark"),
      "Mark/unmark the current breakpoint (batch actions)",
    );
    commands.register(
      "dapui-breakpoint-toggle-marked",
      () => bp_action("toggle-marked"),
      "Enable/disable all marked breakpoints",
    );
    commands.register(
      "dapui-breakpoint-delete-marked",
      () => bp_action("delete-marked"),
      "Delete all marked breakpoints",
    );
    commands.register(
      "dapui-breakpoint-clear-marks",
      () => bp_action("clear-marks"),
      "Clear all breakpoint marks",
    );
    commands.register(
      "dapui-breakpoint-filter-file",
      () => bp_action("filter-file"),
      "Show current file only / show all: filter the breakpoints page",
    );
    commands.register(
      "dapui-exception-filters",
      () => bp_action("exception-filters"),
      "Choose exception breakpoint filters",
    );
    commands.register(
      "dapui-exception-editor",
      () => bp_action("exception-editor"),
      "Graphically edit exception filters and conditions",
    );
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { register };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ register });
})();
