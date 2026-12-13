// dapui/lib/statusline.js —— dapui 状态栏段与 statusline 插件探测。
(function () {
  function create({ helix, T, cfg, active_session, in_debug_workspace, path_tail, theme_style, state_icon }) {
function reason_label(reason) {
  const map = {
    step: "step",
    breakpoint: "breakpoint",
    exception: "exception",
    pause: "pause",
    entry: "entry",
    "function breakpoint": "fn breakpoint",
    "data breakpoint": "data breakpoint",
    "instruction breakpoint": "insn breakpoint",
  };
  return map[reason] || reason;
}

function statusline_plugin_loaded() {
  try {
    const list = helix.loaded_plugins ? helix.loaded_plugins() : [];
    return (list || []).some((name) => String(name).includes("statusline"));
  } catch (e) {
    return false;
  }
}

function statusline_segment() {
  // debug 工作区的状态由 statusline `layers` 的 `DBG(...)` 统一表达；
  // 但 statusline 被disable/卸载时必须由 dapui 自己兜底，否则整个 HUD 消失。
  if (in_debug_workspace() && statusline_plugin_loaded()) return null;
  // 层徽标由 `statusline` 插件的 `layers` 段统一显示（`\uf188 DEBUG`）——
  // 这里**只报会话**，否则 `[DEBUG]` 会出现两次。
  const session = active_session();
  if (!session) return null;
  const full = (cfg().status_style || "full") !== "compact";
  let text = `#${session.id} ${state_icon(session.state)}`;
  if (session.state === "stopped") {
    if (full && session.frame) {
      const file = T.ctx && T.ctx.source ? path_tail(T.ctx.source, 1) : "";
      const loc = `${file ? file + ":" : ""}${session.frame.line + 1}`;
      text += ` ${loc} ${session.frame.name}`;
    }
    if (session.thread !== null && session.thread !== undefined) {
      text += ` t${session.thread}`;
    }
    if (full && T.lastStopReason) {
      text += ` · ${reason_label(T.lastStopReason)}`;
    }
    const detail = T.lastStopText || T.lastStopDescription || "";
    if (full && detail) {
      text += ` ${helix.text.truncate(detail, 40)}`;
    }
  }
  return {
    text,
    style:
      session.state === "stopped"
        ? theme_style("dap.stopped", "error")
        : theme_style("dap.running", "ui.virtual"),
  };
}

    function register() {
      helix.register_statusline_segment("dap", statusline_segment);
    }
    return { register, statusline_segment, statusline_plugin_loaded };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
