// dapui/lib/commands-core.js —— 面板入口 / 输出过滤 / 排序 / inline / 异常条件 / 函数断点。
(function () {
  function register(COMMANDS, deps) {
    const {
      toggle_tree, open_bottom, B, cycle_output_session, helix, say,
      sort_mode, setSort, resort_tree, T, flatten,
      inline_values_on, setInline, apply_inline_values,
      active_session, ex_conditions, remember_exception_state,
      send_exception_filters, current_exception_filters, err_msg,
      breakpoints_save, send_function_breakpoints, ask_text,
    } = deps;

COMMANDS.register("dapui", () => toggle_tree(), "Toggle the right variable-tree panel");
COMMANDS.register("dapui-repl", () => open_bottom("repl"), "Switch the bottom panel to REPL (evaluation input)");
COMMANDS.register("dapui-output", () => open_bottom("output"), "Switch the bottom panel to Output (build/program output)");
COMMANDS.register(
  "dapui-output-session",
  () => {
    let arg = "";
    try {
      arg = String((helix.command_args() || [])[0] || "").trim();
    } catch (e) {
      /* 拿不到参数就当没给 */
    }
    if (!arg) {
      cycle_output_session();
      return;
    }
    if (arg === "all" || arg === "0") {
      B.out_session = null;
      B.scroll = 0;
      B.follow = true;
      say("output: all");
      return;
    }
    const sid = Number(arg);
    if (!Number.isFinite(sid)) {
      say("usage: :dapui-output-session [all|<id>]");
      return;
    }
    B.out_session = sid;
    B.scroll = 0;
    B.follow = true;
    say(`output: session #${sid}`);
  },
  "Filter the Output page by session: :dapui-output-session [all|<id>]",
);
COMMANDS.register("dapui-breakpoints", () => open_bottom("breakpoints"), "Switch the bottom panel to breakpoints (a actions · Enter open)");
COMMANDS.register(
  "dapui-sort-variables",
  () => {
    let arg = "";
    try {
      arg = String((helix.command_args() || [])[0] || "").trim();
    } catch (e) {
      arg = "";
    }
    const modes = ["none", "name", "value", "type"];
    if (!arg) {
      const at = modes.indexOf(sort_mode());
      setSort(modes[(at + 1) % modes.length]);
    } else if (!modes.includes(arg)) {
      return say("usage: :dapui-sort-variables [none|name|value|type]");
    } else {
      setSort(arg);
    }
    resort_tree(T.roots);
    flatten();
    say(`variable sort: ${sort_mode()}`);
  },
  "Sort the variable tree (none/name/value/type; omit argument to cycle)",
);

COMMANDS.register(
  "dapui-inline-values",
  () => {
    let arg = "";
    try {
      arg = String((helix.command_args() || [])[0] || "").trim();
    } catch (e) {
      arg = "";
    }
    if (!arg || arg === "toggle") setInline(!inline_values_on());
    else if (arg === "on") setInline(true);
    else if (arg === "off") setInline(false);
    else return say("usage: :dapui-inline-values [on|off|toggle]");
    apply_inline_values();
    say(`inline values: ${inline_values_on() ? "on" : "off"}`);
  },
  "Toggle inline values at end of the current line (on/off/toggle)",
);

COMMANDS.register("dapui-exception-condition", () => {
  const args = helix.command_args() || [];
  const filter = String(args[0] || "").trim();
  const condition = args.slice(1).join(" ").trim();
  const session = active_session();
  if (!session) return say("no debug session");
  const known = (session.filters || []).find((f) => f.filter === filter);
  if (!known) return say(`unknown exception filter: ${filter || "(empty)"}`);
  if (condition && !known.supportsCondition) {
    return say(`exception filter ${filter} does not support conditions`);
  }
  const conds = ex_conditions(session.id);
  if (condition) conds.set(filter, condition);
  else conds.delete(filter);
  remember_exception_state(session);
  send_exception_filters(session, current_exception_filters(session))
    .then(() =>
      say(
        condition
          ? `exception filter ${filter} condition: ${condition}`
          : `cleared condition for exception filter ${filter}`,
      ),
    )
    .catch((e) => say("failed to set exception breakpoints: " + err_msg(e)));
}, "Set an exception-filter condition: :dapui-exception-condition <filter> <condition>");

COMMANDS.register("dapui-function-breakpoint", () => {
  let name = "";
  try {
    name = (helix.command_args() || []).join(" ").trim();
  } catch (e) {
    /* ignore */
  }
  const add = (v) => {
    const n = String(v || "").trim();
    if (!n) return;
    if (!T.fnBreakpoints.includes(n)) T.fnBreakpoints.push(n);
    breakpoints_save();
    send_function_breakpoints();
    say(`Function breakpoint: ${n}`);
  };
  if (name) add(name);
  else ask_text("Function breakpoint", "", add);
}, "Add function breakpoint（DAP setFunctionBreakpoints）");
/**
 * 把焦点送进 dapui 面板（auto_open 不再抢焦点之后，这是"进面板"的显式入口）。
 *
 * 实现用**方向聚焦**（`pane.focus_dir(编辑器id, dir)`）：面板是布局叶子，按方向移动是
 * 核心既有的能力，不必再给核心加"按面板 id 聚焦"的新 API。默认往右（变量树那一列）。
 */
/**
 * `:dapui-focus [tree|bottom]`：把焦点送进 dapui 面板（auto_open 不抢焦点之后的"回去"入口）。
 *
 * 不带参数时**在两个面板之间轮换**（只开了一个就聚焦它；都没开就开右侧树）——
 * 这样从编辑器回来只要重复同一条命令/同一个键，就能在"右树 ↔ 底面板"之间跳。
 * 带参数则直达：`:dapui-focus bottom`（不需要先知道上次停在哪个）。
 */

  }
  if (typeof module !== "undefined" && module.exports) module.exports = { register };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ register });
})();
