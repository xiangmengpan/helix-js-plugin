// dapui/lib/output-actions.js —— Output 行定位/动作与 REPL 复制。
(function () {
  function create({ B, helix, say, ask_text, output_view, output_line_text, cycle_output_session }) {
/** 当前 Output 行（与 `y` 复制的行同一个定位）。 */
function output_current_entry() {
  const out = output_view();
  const idx = Math.max(0, out.length - 1 - B.scroll);
  return out[idx] || null;
}

/** 从一行输出里找 `path:line[:col]` / `path(line[,col])`。 */
function output_jump_target(text) {
  const s = String(text || "");
  let m = s.match(/((?:[A-Za-z]:)?[^\s:()\[\]]+):(\d+)(?::(\d+))?/);
  if (!m) m = s.match(/([^\s()]+)\((\d+)(?:,(\d+))?\)/);
  if (!m) return null;
  const row = Number(m[2]);
  if (!Number.isFinite(row) || row <= 0) return null;
  return {
    path: m[1],
    row: row - 1,
    col: m[3] ? Math.max(0, Number(m[3]) - 1) : 0,
  };
}

/** Output 页业务动作；`a` 菜单和 `:dapui-output-*` 命令共用。 */
function output_action(action) {
  switch (action) {
    case "session":
      cycle_output_session();
      return "handled";
    case "filter":
      ask_text("Filter output", B.out_filter || "", (v) => {
        B.out_filter = String(v || "").trim();
        B.scroll = 0;
        B.follow = true;
        say(B.out_filter ? `output filter: ${B.out_filter}` : "cleared output filter");
      });
      return "handled";
    case "clear":
      B.output.length = 0;
      B.out_filter = "";
      B.scroll = 0;
      B.follow = true;
      say("cleared output");
      return "handled";
    case "copy": {
      const out = output_view();
      const idx = Math.max(0, out.length - 1 - B.scroll);
      const line = out[idx];
      if (!line) return say("no output to copy");
      helix.set_register(output_line_text(line));
      return "handled";
    }
    case "copy-all": {
      const out = output_view();
      if (out.length === 0) return say("no output to copy");
      helix.set_register(out.map(output_line_text).join("\n"));
      say(`copied ${out.length} output lines`);
      return "handled";
    }
    case "open": {
      const line = output_current_entry();
      if (!line) return say("no output line to open");
      const target = output_jump_target(line.text);
      if (!target) return say("this line has no path:line");
      helix.open_file(target.path, { row: target.row, col: target.col });
      return "handled";
    }
    default:
      return "ignore";
  }
}

/** 真实 Shift-Tab 在 JS 侧是 { name: "Tab", shift: true }；测试桩可能直接给 "S-Tab"。 */
function is_shift_tab(key) {
  return !!key && (key.name === "S-Tab" || (key.name === "Tab" && !!key.shift));
}

function tab_direction(key) {
  return is_shift_tab(key) ? -1 : 1;
}

/** 可打印字符；兼容旧宿主把空格报成 "Space"/"space"。 */
function text_char(key) {
  if (!key || key.ctrl || key.alt) return "";
  if (key.name === " " || key.name === "Space" || key.name === "space") return " ";
  if (typeof key.name === "string" && key.name.length === 1) return key.name;
  return "";
}

function repl_last_output_text() {
  for (let i = B.transcript.length - 1; i >= 0; i -= 1) {
    const entry = B.transcript[i];
    if (entry && entry.style !== "ui.virtual") return String(entry.text || "");
  }
  const last = B.transcript[B.transcript.length - 1];
  return last ? String(last.text || "") : "";
}

function repl_copy(all) {
  const text = all
    ? B.transcript.map((entry) => String(entry.text || "")).join("\n")
    : repl_last_output_text();
  if (!text) return say("no REPL output to copy");
  helix.set_register(text);
  say(all ? `copied ${B.transcript.length} REPL entries` : "copied last REPL output");
}


    return {
      output_current_entry,
      output_jump_target,
      output_action,
      repl_last_output_text,
      repl_copy,
      is_shift_tab,
      tab_direction,
      text_char,
    };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
