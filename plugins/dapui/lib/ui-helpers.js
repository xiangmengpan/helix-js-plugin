// dapui/lib/ui-helpers.js —— 焦点/状态/弹窗与通用格式化 helper。
(function () {
  function create({ helix, hasSession, noteFocus, refocusPanel }) {
    const has_session = hasSession;
    const note_focus = noteFocus;
    const refocus_panel = refocusPanel;
function focus_editor() {
  let id = 0;
  try {
    const list = helix.pane.list() || [];
    const ed = list.find((p) => p.kind === "EditorView");
    if (ed) id = ed.id;
  } catch (e) {
    /* 拿不到 pane 列表：退回 0（老行为） */
  }
  helix.pane.focus(id);
  note_focus(null);
  return "handled";
}

function is_focus_editor_key(key) {
  return !!key.ctrl && (key.name === "\\" || key.name === "4");
}

function popup_box(want_w, want_h) {
  let vw = 80;
  let vh = 24;
  try {
    const vp = helix.viewport ? helix.viewport() : null;
    if (vp && vp[0] > 0 && vp[1] > 0) {
      vw = vp[0];
      vh = vp[1];
    }
  } catch (e) {
    // 没有视口信息 ⇒ 用兜底值
  }
  return {
    width: Math.min(Math.max(20, want_w), Math.max(20, vw - 4)),
    height: Math.min(Math.max(3, want_h), Math.max(3, vh - 4)),
  };
}

function say(msg) {
  helix.echo("dapui: " + msg);
}

function err_msg(e) {
  // 核心抛给 JS 的 API 错误是**字符串**（不是 Error 对象）⇒ 两种都要认
  return String(e && e.message ? e.message : e);
}

function ask_text(title, initial, on_submit) {
  // 交给核心（`helix.dialog.prompt`）：与 filetree 的输入弹窗**同一套**渲染与输入
  // （圆角框 + 引擎权威的 input：光标/方向键/粘贴/IME）。
  if (!helix.dialog || !helix.dialog.prompt) {
    say("this build has no helix.dialog.prompt (input dialog unavailable)");
    return;
  }
  helix.dialog.prompt({
    title,
    value: initial === null || initial === undefined ? "" : String(initial),
    on_submit: (v) => {
      on_submit(v);
      refocus_panel();
    },
    on_cancel: () => refocus_panel(),
  });
}

function ask_multi(title, items, enabled, on_done) {
  if (!helix.dialog || !helix.dialog.select) {
    say("this build has no helix.dialog.select (multi-select dialog unavailable)");
    return;
  }
  helix.dialog.select({
    title,
    multi: true,
    items: items.map((it) => ({ label: it.label || it.value, value: it.value })),
    initial: [...(enabled || [])],
    on_pick: (picked) => on_done(picked || []),
  });
}

function ask_choice(title, items, on_pick) {
  if (!helix.dialog || !helix.dialog.select) {
    say("this build has no helix.dialog.select (select dialog unavailable)");
    return;
  }
  helix.dialog.select({
    title,
    multi: false,
    items: items.map((it) => ({ label: it.label, value: it.value })),
    on_pick: (picked) => {
      const v = picked && picked.length ? picked[0] : null;
      if (v !== null) on_pick(v);
      refocus_panel();
    },
  });
}

function active_session() {
  const list = helix.dap.sessions() || [];
  return list.find((s) => s.active) || list[0] || null;
}

function debug_paused() {
  const session = active_session();
  return !!(session && session.state === "stopped");
}

function debug_footer_hint() {
  return has_session() ? "n/s/o/c/r debug · " : "";
}

function short_path(p) {
  if (!p) return "?";
  const parts = String(p).split("/");
  return parts[parts.length - 1] || p;
}

function state_icon(state) {
  switch (state) {
    case "stopped":
      return "\uf04c"; // pause
    case "running":
      return "\uf04b"; // play
    case "starting":
      return "\uf017"; // clock
    default:
      return "\uf04d"; // stop
  }
}

function session_badge() {
  const s = active_session();
  if (!s) return "no session";
  let text = `#${s.id} ${state_icon(s.state)}`;
  if (s.state === "stopped" && s.thread !== null && s.thread !== undefined) {
    text += ` t${s.thread}`;
  }
  return text;
}

function panel_box(focus, ctx, fallback_w, fallback_h) {
  const w = Math.max(12, (ctx && ctx.width) || fallback_w);
  const h = Math.max(3, (ctx && ctx.height) || fallback_h);
  return { w, h };
}

function selection_text(doc) {
  if (!doc || !doc.selection || !doc.text) return "";
  const a = doc.selection.anchor;
  const h = doc.selection.head;
  if (!a || !h || a.row !== h.row) return "";
  const [from, to] = [Math.min(a.col, h.col), Math.max(a.col, h.col)];
  const line = String(doc.text).split("\n")[a.row] || "";
  return line.slice(from, to).trim();
}

function panel_debug_fkey(key) {
  if (!helix.run_command) return null;
  let cmd = null;
  if (key.name === "F5") cmd = "dap_start_or_continue";
  else if (key.name === "F9") cmd = "dap_toggle_breakpoint";
  else if (key.name === "F10") cmd = key.shift ? "dap_step_back" : "dap_next";
  else if (key.name === "F11") cmd = key.shift ? "dap_step_out" : "dap_step_in";
  else if (key.name === "r" && key.alt) cmd = "dap_restart_frame";
  if (!cmd) return null;
  helix.run_command(cmd);
  return "handled";
}

    return {
      panel_box,
      selection_text,
      panel_debug_fkey,
      focus_editor, is_focus_editor_key, popup_box, say, err_msg,
      ask_text, ask_multi, ask_choice, active_session, debug_paused,
      debug_footer_hint, short_path, state_icon, session_badge,
    };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
