// dapui/lib/events-session.js —— DAP session/stop/continue/terminated/exited 事件。
(function () {
  function create(deps) {
    const {
      helix, B, T, cfg, SKIP, AUTO, OUT_PARTIAL,
      DATA_BPS, EX_FILTERS_BY_SESSION, EX_CONDITIONS_BY_SESSION,
      breakpoints_load, breakpoints_save, layout_load,
      sync_fn_breakpoints, sync_watches, send_function_breakpoints,
      clear_session_caches, seed_exception_state, apply_layout_keep_focus,
      load_roots, refresh_breakpoint_marks, focus_editor,
      apply_readonly, clear_readonly, clear_decorations, reset_tree,
      output_push, output_flush, close_bottom, close_tree, open_bottom,
      dap_exception_info, exception_details_text,
      restore_data_breakpoints, restore_instruction_breakpoints,
      theme_style, has_session, in_debug_workspace, active_session, flatten, apply_layout,
    } = deps;

function is_active_event(payload) {
  if (!payload || payload.id === undefined || payload.id === null) return true;
  const s = active_session();
  return !s || s.id === payload.id;
}

function close_auto_opened(keep_bottom) {
  if (AUTO.bottom) {
    AUTO.bottom = false;
    if (keep_bottom) {
      B.tab = "output"; // 留着给你看崩溃输出
    } else {
      close_bottom();
    }
  }
  if (AUTO.tree) {
    AUTO.tree = false;
    close_tree();
  }
}

    function register() {
helix.on("dap-session", (payload) => {
  breakpoints_load();
  layout_load();
  if (!payload || payload.kind !== "created") return;
  // 新会话（含重启复用 id）：旧会话的Data breakpoint/异常过滤器状态已失效。
  if (payload.id !== undefined && payload.id !== null) {
    DATA_BPS.delete(payload.id);
    EX_FILTERS_BY_SESSION.delete(payload.id);
    EX_CONDITIONS_BY_SESSION.delete(payload.id);
    clear_session_caches(payload.id);
    const snap = (helix.dap.sessions() || []).find((s) => s.id === payload.id);
    seed_exception_state(payload.id, payload.name || (snap && snap.name) || "");
  }
  // 只清这个会话自己的旧输出（id 可能被 adapter 复用）；别的会话和全局构建输出留着。
  const sid = payload.id || 0;
  B.output = B.output.filter((e) => e.sid !== sid);
  for (const key of Array.from(OUT_PARTIAL.keys())) {
    if (Number(key.slice(0, key.indexOf(":"))) === sid) OUT_PARTIAL.delete(key);
  }
  // open_on = "start"：会话一创建就把调试布局展开，显示 running 状态。
  if (payload.kind === "created") {
    sync_fn_breakpoints();
    sync_watches();
    send_function_breakpoints();
  }
  if (cfg().open_on === "start" && in_debug_workspace()) {
    apply_layout_keep_focus(true);
    load_roots();
  }
});

helix.on("workspace-change", (payload) => {
  if (!payload) return;
  if (payload.active !== "debug") return;
  // 面板本来就留在 debug tree；回到调试工作区只刷新行首标记。
  refresh_breakpoint_marks();
  if (cfg().open_on === "off") return;
  // 两边都被关掉时按 preset 补回调试布局（有 stop 上下文，或 open_on=start）。
  if (
    has_session() &&
    (T.ctx || cfg().open_on === "start") &&
    T.panel_id === null &&
    B.panel_id === null
  ) {
    const opened = apply_layout(false);
    if (opened && cfg().focus_on_auto_open !== true) focus_editor();
  }
});

helix.on("dap-stopped", (payload) => {
  if (!is_active_event(payload)) return;
  T.lastStopReason = payload && payload.reason ? String(payload.reason) : "";
  T.lastStopText = payload && payload.text ? String(payload.text) : "";
  T.lastStopDescription = payload && payload.description ? String(payload.description) : "";
  T.exceptionInfo = null;
  // `step` 是正常单步流程：lldb-dap 会带 text "step over"；它不是错误，
  // 也不该刷 Output。状态栏/执行行已经表达了停止状态。
  // 断点/暂停只在有描述时用暗色；异常才用 error（红色）并继续走下面的 exceptionInfo。
  if (T.lastStopReason !== "step" && (T.lastStopText || T.lastStopDescription)) {
    const detail = [T.lastStopDescription, T.lastStopText].filter(Boolean).join(" · ");
    const sid = active_session() ? active_session().id : 0;
    const style = T.lastStopReason === "exception"
      ? theme_style("error", "error")
      : theme_style("warning", "ui.virtual");
    output_push(`[stop] ${detail}`, style, sid);
  }
  if (T.lastStopReason === "exception" && payload.thread_id !== undefined && payload.thread_id !== null) {
    dap_exception_info(payload.thread_id)
      .then((info) => {
        if (!is_active_event(payload)) return;
        T.exceptionInfo = info || null;
        const id = active_session() ? active_session().id : 0;
        const head = [info && info.exceptionId, info && info.description].filter(Boolean).join(": ");
        if (head) output_push(`[exception] ${head}`, theme_style("error", "error"), id);
        for (const line of exception_details_text(info).split("\n")) {
          if (line.trim()) output_push(line, theme_style("error", "error"), id);
        }
      })
      .catch(() => {
        /* adapter 不支持 exceptionInfo 时不打扰 */
      });
  }
  if (T.lastStopReason !== "step") {
    // 断点/异常/attch 停在库里也要停给人看 ⇒ 重新计数
    SKIP.hops = 0;
    SKIP.total = 0;
  }
  apply_readonly();
  refresh_breakpoint_marks();
  // 自动打开**不抢焦点**：命中那一刻你要的是继续看代码/按 step，不是先按 Esc 逃出来。
  // 面板只在 debug 工作区里展开，避免在 user 布局里误开调试面板。
  if (in_debug_workspace()) {
    apply_layout_keep_focus(true);
  }
  load_roots();
  restore_data_breakpoints(active_session());
  restore_instruction_breakpoints(active_session());
});

helix.on("dap-continued", (payload) => {
  if (!is_active_event(payload)) return;
  T.epoch++;
  clear_readonly();
  refresh_breakpoint_marks();
  clear_decorations();
  T.ctx = null;
  T.exceptionInfo = null;
  reset_tree();
});

helix.on("dap-terminated", (payload) => {
  if (!is_active_event(payload)) return;
  if (payload && payload.id !== undefined && payload.id !== null) {
    DATA_BPS.delete(payload.id);
    EX_FILTERS_BY_SESSION.delete(payload.id);
    EX_CONDITIONS_BY_SESSION.delete(payload.id);
    clear_session_caches(payload.id);
  }
  T.epoch++;
  clear_readonly();
  refresh_breakpoint_marks();
  clear_decorations();
  T.ctx = null;
  T.exceptionInfo = null;
  reset_tree();
  // 会话没了 ⇒ 树没有栈帧可看，收掉；**异常退出**才把底部（Output）留着给你看输出
  output_flush();
  // 正过滤的会话结束 ⇒ 回「全部」（输出仍留在缓冲里可回看）
  if (
    payload &&
    payload.id !== undefined &&
    payload.id !== null &&
    B.out_session === payload.id
  ) {
    B.out_session = null;
    B.scroll = 0;
    B.follow = true;
  }
  const crashed = T.exit !== null && T.exit !== 0;
  close_auto_opened(crashed);
  T.exit = null;
});

helix.on("dap-exited", (payload) => {
  if (!is_active_event(payload)) return;
  clear_decorations();
  const code = payload && payload.exit_code;
  T.exit = code === undefined || code === null ? null : code;
  if (code && code !== 0) {
    // 异常退出：把底部切到 Output（崩溃信息在那儿），状态栏报退出码
    if (B.panel_id === null) open_bottom("output", true);
    B.tab = "output";
    say(`process exited with code ${code} (see Output)`);
  } else if (code === 0) {
    say("process exited normally (0)");
  }
});

helix.on("dap-breakpoints", () => {
  refresh_breakpoint_marks();
  breakpoints_save();
});

helix.on("dap-invalidated", (payload) => {
  if (!is_active_event(payload)) return;
  const areas = (payload && payload.areas) || [];
  if (areas.includes("all") || areas.includes("variables") || areas.includes("stacks")) {
    // 变量/栈引用已失效：清缓存并重建当前树（停在别的页面时也不受影响）
    T.cache = {};
    if (T.ctx) {
      load_roots({ keep: { thread: T.ctx.thread, frame: T.ctx.frame } });
    } else {
      flatten();
    }
  }
});

    }
    return { register, is_active_event, close_auto_opened };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
