// dapui/lib/breakpoint-page.js —— 断点页动作菜单与页内导航。
// 业务动作保持单一实现，插件入口只负责注入状态/命令依赖。
(function () {
  function create(deps) {
    const {
      B,
      T,
      helix,
      say,
      active_session,
      active_doc_path,
      short_path,
      bp_current,
      bp_visible_list,
      bp_key,
      data_bps_for,
      data_spec_path,
      same_path,
      same_instr,
      data_bp_apply,
      send_function_breakpoints,
      send_instruction_breakpoints,
      remember_exception_state,
      send_exception_filters,
      open_exception_editor,
      set_bp_field,
      open_breakpoint_locations,
      breakpoints_save,
      ask_text,
      ask_choice,
      ask_multi,
      err_msg,
      bottom_scope_action,
      bp_batch_toggle,
      bp_batch_delete,
      DATA_BP_SPECS,
      INSTR_BP_SPECS,
      EX_FILTERS_BY_SESSION,
    } = deps;

function bp_action(action) {
  const b = bp_current();
  switch (action) {
    case "mark": {
      if (!b) return say("no breakpoint");
      const key = bp_key(b);
      if (B.bp_marks.has(key)) B.bp_marks.delete(key);
      else B.bp_marks.add(key);
      say(`${B.bp_marks.has(key) ? "marked" : "unmarked"} ${b.name || b.path || ""}`);
      return "handled";
    }
    case "clear-marks":
      B.bp_marks.clear();
      say("cleared breakpoint marks");
      return "handled";
    case "toggle-marked":
      return bp_batch_toggle();
    case "delete-marked":
      return bp_batch_delete();
    case "filter-file": {
      const doc = active_doc_path();
      if (!doc) return say("current document has no local path");
      const path = doc.path;
      B.bp_filter = B.bp_filter === path ? null : path;
      B.bp_marks.clear();
      B.bp_cursor = 0;
      say(B.bp_filter ? `showing only breakpoints in ${short_path(path)}` : "showing all breakpoints");
      return "handled";
    }
    case "add-function":
      ask_text("Function breakpoint", "", (v) => {
        const name = String(v || "").trim();
        if (!name) return say("function name cannot be empty");
        if (!T.fnBreakpoints.includes(name)) T.fnBreakpoints.push(name);
        breakpoints_save();
        send_function_breakpoints();
        say(`Function breakpoint: ${name}`);
      });
      return "handled";
    case "exception-editor":
      return open_exception_editor();
    case "exception-filters": {
      const session = active_session();
      const filters = (session && session.filters) || [];
      if (filters.length === 0) return say("this adapter has no exception breakpoint filters");
      const saved = EX_FILTERS_BY_SESSION.get(session.id);
      const enabled = new Set(
        saved || filters.filter((f) => f.default).map((f) => f.filter),
      );
      ask_multi(
        `Exception breakpoints (session #${session.id})`,
        filters.map((f) => ({ label: f.label || f.filter, value: f.filter })),
        enabled,
        (picked) => {
          EX_FILTERS_BY_SESSION.set(session.id, picked.slice());
          remember_exception_state(session);
          send_exception_filters(session, picked)
            .then(() => say(`exception breakpoints: ${picked.length ? picked.join(", ") : "all off"}`))
            .catch((e) => say("failed to set exception breakpoints: " + err_msg(e)));
        },
      );
      return "handled";
    }
    case "copy": {
      if (!b) return say("no breakpoint");
      let text = "";
      if (b.kind === "file") {
        text = `${b.path}:${b.line + 1}${b.column ? ":" + b.column : ""}`;
      } else if (b.kind === "function" || b.kind === "data") {
        text = String(b.name || b.path || "");
      } else if (b.kind === "instruction") {
        text = String(b.address || "");
      }
      if (!text) return say("this breakpoint has no copyable location");
      helix.set_register(text);
      say(`copied ${text}`);
      return "handled";
    }
    case "locations":
      if (!b) return say("no breakpoint");
      if (b.kind !== "file") return say("only file breakpoints have multiple locations");
      open_breakpoint_locations(b.path, b.line);
      return "handled";
    case "open":
      if (!b) return say("no breakpoint");
      if (b.kind === "function") return say("function breakpoints have no source location");
      if (b.kind === "data") return say("data breakpoints have no source location");
      if (b.kind === "instruction") return say("instruction breakpoints have no source location");
      helix.open_file(b.path, { row: b.line });
      return "handled";
    case "delete": {
      if (!b) return say("no breakpoint");
      if (b.kind === "data") {
        const sid = active_session() ? active_session().id : null;
        const list = data_bps_for(sid).slice();
        const at = list.findIndex((x) => x.dataId === b.dataId);
        if (at >= 0) list.splice(at, 1);
        const spec = DATA_BP_SPECS.findIndex(
          (x) =>
            x.adapter === (active_session() || {}).name &&
            same_path(data_spec_path(x), b.var_path),
        );
        if (spec >= 0) DATA_BP_SPECS.splice(spec, 1);
        breakpoints_save();
        data_bp_apply(sid, list, `deleted data breakpoint ${b.name}`);
        const left = bp_visible_list().length;
        if (B.bp_cursor >= left) B.bp_cursor = Math.max(0, left - 1);
        return "handled";
      }
      if (b.kind === "instruction") {
        const session = active_session();
        const at = INSTR_BP_SPECS.findIndex(
          (x) =>
            (!x.adapter || x.adapter === (session || {}).name) &&
            same_instr(x.address, b.address),
        );
        if (at >= 0) INSTR_BP_SPECS.splice(at, 1);
        breakpoints_save();
        send_instruction_breakpoints(session, `deleted instruction breakpoint ${b.address}`);
        const left = bp_visible_list().length;
        if (B.bp_cursor >= left) B.bp_cursor = Math.max(0, left - 1);
        return "handled";
      }
      if (b.kind === "function") {
        const at = T.fnBreakpoints.indexOf(b.name);
        if (at >= 0) T.fnBreakpoints.splice(at, 1);
        breakpoints_save();
        send_function_breakpoints(true);
        const left = bp_visible_list().length;
        if (B.bp_cursor >= left) B.bp_cursor = Math.max(0, left - 1);
        say(`deleted function breakpoint ${b.name}`);
        return "handled";
      }
      helix.dap
        .remove_breakpoint(b.path, b.line)
        .then(() => {
          const left = bp_visible_list().length;
          if (B.bp_cursor >= left) B.bp_cursor = Math.max(0, left - 1);
          say(`deleted ${short_path(b.path)}:${b.line + 1}`);
        })
        .catch((e) => say("failed to delete breakpoint: " + err_msg(e)));
      return "handled";
    }
    case "condition": {
      if (!b) return say("no breakpoint");
      if (b.kind === "data") {
        ask_choice(
          `Access type: ${b.name}`,
          ["read", "write", "readWrite"].map((t) => ({ label: t, value: t })),
          (accessType) => {
            const sid = active_session() ? active_session().id : null;
            const list = data_bps_for(sid).slice();
            const item = list.find((x) => x.dataId === b.dataId);
            if (!item) return say("data breakpoint no longer exists");
            item.accessType = accessType;
            const spec = DATA_BP_SPECS.find(
              (s) =>
                s.adapter === (active_session() || {}).name &&
                same_path(data_spec_path(s), b.var_path),
            );
            if (spec) spec.accessType = accessType;
            breakpoints_save();
            data_bp_apply(sid, list, `data breakpoint ${b.name}: ${accessType}`);
          },
        );
        return "handled";
      }
      if (b.kind === "function") return say("function breakpoints do not support conditions");
      if (b.kind === "instruction") return say("instruction breakpoints do not support conditions");
      ask_text(`Condition ${short_path(b.path)}:${b.line + 1}`, b.condition || "", (v) =>
        set_bp_field(b, "condition", v),
      );
      return "handled";
    }
    case "log":
      if (!b) return say("no breakpoint");
      if (b.kind === "data") return say("data breakpoints do not support log messages");
      if (b.kind === "function") return say("function breakpoints do not support log messages");
      if (b.kind === "instruction") return say("instruction breakpoints do not support log messages");
      ask_text(`Log message ${short_path(b.path)}:${b.line + 1}`, b.log || "", (v) =>
        set_bp_field(b, "log", v),
      );
      return "handled";
    case "hit":
      if (!b) return say("no breakpoint");
      if (b.kind === "data") return say("data breakpoints do not support hit conditions");
      if (b.kind === "function") return say("function breakpoints do not support hit conditions");
      if (b.kind === "instruction") return say("instruction breakpoints do not support hit conditions");
      ask_text(`Hit condition ${short_path(b.path)}:${b.line + 1}`, b.hit || "", (v) =>
        set_bp_field(b, "hit", v),
      );
      return "handled";
    case "toggle": {
      if (!b) return say("no breakpoint");
      if (b.kind === "data") return say("use the delete action for data breakpoints");
      if (b.kind === "instruction") return say("use the delete action for instruction breakpoints");
      if (b.kind === "function") return say("use add/delete actions for function breakpoints");
      const enabled = b.enabled === false;
      helix.dap
        .set_breakpoint(b.path, b.line, {
          column: b.column || null,
          condition: b.condition || null,
          log: b.log || null,
          hit: b.hit || null,
          enabled,
        })
        .then(() => say(`${enabled ? "enable" : "disable"} ${short_path(b.path)}:${b.line + 1}`))
        .catch((e) => say("failed to toggle breakpoint: " + err_msg(e)));
      return "handled";
    }
    default:
      return "ignore";
  }
}

function key_breakpoints(key) {
  // Space = 行内启用/禁用（VS Code 风格）；不依赖 scope 表，老宿主也能用。
  if (key.name === " " || key.name === "Space") return bp_action("toggle");
  const action = bottom_scope_action(key);
  if (action === "done") return "handled";
  switch (action) {
    case "up":
      B.bp_cursor = Math.max(0, B.bp_cursor - 1);
      return "handled";
    case "down":
      B.bp_cursor = Math.min(Math.max(0, bp_visible_list().length - 1), B.bp_cursor + 1);
      return "handled";
    case "top":
      B.bp_cursor = 0;
      return "handled";
    case "bottom":
      B.bp_cursor = Math.max(0, bp_visible_list().length - 1);
      return "handled";
    case "activate":
      return bp_action("open");
    case "mark":
      return bp_action("mark");
    case "toggle":
      return bp_action("toggle");
    case "filter":
      return bp_action("filter-file");
    default:
      return "ignore";
  }
}

    return { bp_action, key_breakpoints };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
