// dapui/lib/exception-editor.js —— 异常过滤器图形编辑器（popup）。
(function () {
  function create({
    helix,
    active_session,
    say,
    err_msg,
    EX_FILTERS_BY_SESSION,
    ex_conditions,
    remember_exception_state,
    send_exception_filters,
  }) {
function open_exception_editor() {
  const session = active_session();
  if (!session) return say("no debug session");
  const filters = session.filters || [];
  if (filters.length === 0) return say("this adapter has no exception breakpoint filters");
  if (!helix.open_popup) return say("this build has no popup support");
  const sid = session.id;
  const saved = EX_FILTERS_BY_SESSION.get(sid);
  const enabled = new Set(
    saved || filters.filter((f) => f.default).map((f) => f.filter),
  );
  const conds = ex_conditions(sid);
  const rows = filters.map((f) => ({
    filter: f.filter,
    label: f.label || f.filter,
    supportsCondition: !!f.supportsCondition,
    on: enabled.has(f.filter),
    cond: conds.get(f.filter) || "",
  }));
  let cursor = 0;
  let popup_id = 0;
  const close = () => {
    try {
      helix.close_popup(popup_id);
    } catch (e) {
      /* ignore */
    }
  };
  const commit = () => {
    const picked = rows.filter((r) => r.on).map((r) => r.filter);
    EX_FILTERS_BY_SESSION.set(sid, picked.slice());
    for (const r of rows) {
      if (!r.supportsCondition) continue;
      if (r.cond) conds.set(r.filter, r.cond);
      else conds.delete(r.filter);
    }
    remember_exception_state(session);
    send_exception_filters(session, picked)
      .then(() => say(`exception breakpoints: ${picked.length ? picked.join(", ") : "all off"}`))
      .catch((e) => say("failed to set exception breakpoints: " + err_msg(e)));
  };
  const row_spans = (r, sel) => {
    const spans = [
      { text: sel ? "▸ " : "  ", style: "ui.selection" },
      { text: r.on ? "[x] " : "[ ] ", style: sel ? "ui.selection" : "ui.text" },
      { text: r.label, style: sel ? "ui.selection" : "ui.text" },
    ];
    if (r.cond) {
      spans.push({
        text: `  ⟨${r.cond}⟩`,
        style: sel ? "ui.selection" : "ui.virtual",
      });
    }
    if (!r.supportsCondition) {
      spans.push({ text: "  (no condition)", style: sel ? "ui.selection" : "ui.virtual" });
    }
    return spans;
  };
  // 条件编辑走核心 prompt（输入/IME/粘贴全归核心）；提交后回到同一个编辑器。
  // 先关编辑器再开 prompt：两者层不同，但关掉能避免 `refocus` 之类的干扰。
  const edit_condition = (r) => {
    close();
    const back = () => open();
    if (!helix.dialog || !helix.dialog.prompt) {
      say("this build has no helix.dialog.prompt (condition editing unavailable)");
      back();
      return;
    }
    helix.dialog.prompt({
      title: `Exception condition · ${r.label}`,
      value: r.cond || "",
      on_submit: (v) => {
        r.cond = String(v || "").trim();
        back();
      },
      on_cancel: back,
    });
  };
  const open = () => {
    popup_id = helix.open_popup({
      render: () => {
        const lines = rows.map((r, i) => helix.el("text", row_spans(r, i === cursor)));
        lines.push(
          helix.el(
            "text",
            "Space toggle · c edit condition · Enter apply · Esc cancel",
            { style: "ui.help" },
          ),
        );
        return helix.el("box", lines, { border: "round", title: " exception filters " });
      },
      onKey: (k) => {
        const name = k && k.name;
        if (name === "j" || name === "Down") {
          cursor = Math.min(rows.length - 1, cursor + 1);
          return "handled";
        }
        if (name === "k" || name === "Up") {
          cursor = Math.max(0, cursor - 1);
          return "handled";
        }
        if (name === "g") {
          cursor = 0;
          return "handled";
        }
        if (name === "G") {
          cursor = rows.length - 1;
          return "handled";
        }
        if (name === " " || name === "Space") {
          const r = rows[cursor];
          if (r) r.on = !r.on;
          return "handled";
        }
        if (name === "c") {
          const r = rows[cursor];
          if (!r) return "handled";
          if (!r.supportsCondition) {
            say(`${r.label} does not support conditions`);
            return "handled";
          }
          edit_condition(r);
          return "handled";
        }
        if (name === "Enter") {
          commit();
          close();
          return "close";
        }
        if (name === "Esc") return "close";
        return "handled";
      },
    });
  };
  open();
  return "handled";
}


    return { open_exception_editor };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
