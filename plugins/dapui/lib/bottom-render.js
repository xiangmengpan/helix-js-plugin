// dapui/lib/bottom-render.js —— 底部面板渲染 / tab 循环 / disasm 刷新。
(function () {
  function create(deps) {
    const {
      B, T, helix, cfg, num, panel_box, output_line_text, output_view,
      bp_columns, bp_spans, bp_visible_list, active_session, session_badge,
      debug_footer_hint, debug_paused, workspace_root, in_workspace, hexdump_lines,
      find_instr_spec, theme_style,
      terminal_available, memory_supported, disasm_supported,
      set_bottom_tab, memory_load, follow_disasm_ip,
    } = deps;

function render_bottom(focus, ctx) {
  const { w, h } = panel_box(focus, ctx, 80, num("bottom_size", 12));
  // ① tab 条：手绘（面板没有 tab 原语）
  const out_label =
    B.out_session === null || B.out_session === undefined
      ? "Output·all"
      : `Output·#${B.out_session}`;
  const tabs = bottom_tabs();
  if (!tabs.includes(B.tab)) B.tab = "output";
  const tab_bar = tabs
    .map(
      (t) =>
        (B.tab === t ? "▸" : " ") +
        (t === "repl"
          ? "REPL"
          : t === "output"
            ? out_label
            : t === "breakpoints"
              ? "Breakpoints"
              : t === "disasm"
                ? "Disassembly"
                : t === "terminal"
                  ? "Terminal"
                  : "Memory"),
    )
    .join("  ");
  helix.draw.text(0, 0, tab_bar, { style: "ui.text" });
  // 树开着时树头已经有会话 badge；底部只在树关闭或多会话时重复显示。
  const sessCount = (helix.dap.sessions() || []).length;
  const badge = T.panel_id === null || sessCount > 1 ? session_badge() : "";
  if (badge && badge.length + 8 < w) {
    helix.draw.text(w - badge.length - 1, 0, badge, { style: "ui.virtual" });
  }
  helix.draw.hline(0, 1, w, { style: "ui.virtual" });

  const body_h = Math.max(1, h - 2);
  if (B.tab === "repl") {
    // 多行草稿：占最后 showN 行（最多 4 行 / 一半面板），转录区相应收缩。
    const draft = B.input.split("\n");
    const maxDraft = Math.max(1, Math.min(4, Math.floor(body_h / 2)));
    const showN = Math.min(draft.length, maxDraft);
    const from = draft.length - showN;
    const listH = Math.max(1, body_h - showN);
    const lines = B.transcript.slice(-(listH - 1));
    for (let i = 0; i < lines.length; i++) {
      helix.draw.text(0, 2 + i, helix.text.truncate(lines[i].text, w), {
        style: lines[i].style,
      });
    }
    // 候选条：紧贴草稿上方
    const items = (B.comp && B.comp.items) || [];
    if (items.length > 0) {
      const cur = B.comp.idx >= 0 ? B.comp.idx + 1 : 1;
      const bar =
        `[${cur}/${items.length}] ` +
        items.map((i) => String(i.label || i.text || "").trim()).join("  ");
      helix.draw.text(0, h - 1 - showN, helix.text.truncate(bar, w), { style: "ui.virtual" });
    }
    // 草稿逐行画：首行带提示符（续行 `... `，被裁掉过则 `… `），末行带光标块
    for (let i = 0; i < showN; i++) {
      const prefix = i === 0 ? (from > 0 ? "… " : B.more ? "... " : "> ") : "  ";
      const tail = i === showN - 1 ? "█" : "";
      const text = prefix + draft[from + i] + tail;
      helix.draw.text(0, h - showN + i, helix.text.truncate(text, w), {
        style: "ui.text.focus",
      });
    }
  } else if (B.tab === "disasm") {
    const st = B.disasm;
    const session = active_session();
    if (!session || session.state !== "stopped") {
      helix.draw.text(0, 2, "running… (disassembly refreshes on next stop)", {
        style: "ui.virtual",
      });
    } else if (st.loading) {
      helix.draw.text(0, 2, "loading…", { style: "ui.virtual" });
    } else if (st.error) {
      helix.draw.text(0, 2, helix.text.truncate(st.error, w), { style: "ui.virtual" });
    } else {
      const view = Math.max(1, body_h - 1);
      // 居中偏移必须按**实际可视行数**算：DISASM_VIEW 是浮层固定高度，
      // 底栏被调矮时用 16/2=8 会把光标行推到窗口外（高亮消失）。
      const half = Math.floor(view / 2);
      const from = Math.max(
        0,
        Math.min(
          st.cursor - half,
          Math.max(0, st.instructions.length - view),
        ),
      );
      const to = Math.min(st.instructions.length, from + view);
      for (let i = from; i < to; i += 1) {
        const it = st.instructions[i];
        const selected = i === st.cursor;
        const mark = session && find_instr_spec(session, it.address) ? "●" : " ";
        const symbol = it.symbol ? `  ${it.symbol}` : "";
        const line = `${selected ? "▸" : " "}${mark} ${it.address || ""}  ${it.instruction || ""}${symbol}`;
        helix.draw.text(0, 2 + (i - from), helix.text.truncate(line, w), {
          style: selected ? "ui.selection" : "ui.text",
        });
      }
      if (st.instructions.length === 0) {
        helix.draw.text(0, 2, "(no disassembly; press i to follow IP)", {
          style: "ui.virtual",
        });
      }
    }
    helix.draw.text(
      0,
      h - 1,
      helix.text.truncate(
        " j/k move · C-d/C-u page · i follow IP · C-r refresh · Enter insn bp · o source · ? help · q close",
        w,
      ),
      { style: "ui.help" },
    );
  } else if (B.tab === "memory") {
    const st = B.memory;
    const rows = Math.max(1, body_h - 1);
    st.rows = rows;
    const session = active_session();
    if (!session) {
      helix.draw.text(0, 2, "no debug session", { style: "ui.virtual" });
    } else if (!st.address && !st.actual) {
      helix.draw.text(0, 2, "no address; press a", { style: "ui.virtual" });
    } else if (st.loading) {
      helix.draw.text(0, 2, "loading…", { style: "ui.virtual" });
    } else if (st.error) {
      helix.draw.text(0, 2, helix.text.truncate(st.error, w), { style: "ui.virtual" });
    } else {
      const dump = hexdump_lines(st.bytes, st.actual);
      const maxFrom = Math.max(0, dump.length - rows);
      const from = Math.min(st.scroll, maxFrom);
      for (let i = 0; i < rows && from + i < dump.length; i += 1) {
        helix.draw.text(0, 2 + i, helix.text.truncate(dump[from + i], w), {
          style: "ui.text",
        });
      }
      if (dump.length === 0) {
        helix.draw.text(0, 2, "(no data; press C-r to refresh)", { style: "ui.virtual" });
      }
    }
    helix.draw.text(
      0,
      h - 1,
      helix.text.truncate(
        " j/k scroll · C-d/C-u page · a address · w write · C-r refresh · ? help · q close",
        w,
      ),
      { style: "ui.help" },
    );
  } else if (B.tab === "terminal") {
    // 终端正文由核心 `PluginTerminal` 覆盖第 2 行以下；这里只在尚未 attach/失败时
    // 给一行提示（attach 后会被终端网格盖掉）。
    const msg = B.terminal_id === null ? "starting embedded terminal…" : "";
    if (msg) helix.draw.text(0, 2, helix.text.truncate(msg, w), { style: "ui.virtual" });
    helix.draw.text(
      0,
      h - 1,
      helix.text.truncate(` Esc normal · ${debug_footer_hint()}Tab pages · i input · C-\ leave`, w),
      { style: "ui.help" },
    );
  } else if (B.tab === "breakpoints") {
    const list = bp_visible_list();
    if (list.length === 0) {
      const msg = B.bp_filter
        ? `(no breakpoints in current file; :dapui-breakpoint-filter-file shows all)`
        : "(no breakpoints: press F9 / <space>G b in the editor)";
      helix.draw.text(0, 2, msg, { style: "ui.virtual" });
    } else {
      if (B.bp_cursor >= list.length) B.bp_cursor = Math.max(0, list.length - 1);
      const top = Math.min(
        Math.max(0, B.bp_cursor - Math.floor((body_h - 1) / 2)),
        Math.max(0, list.length - body_h),
      );
      const cols = bp_columns(list, w);
      for (let i = 0; i < body_h - 1 && top + i < list.length; i++) {
        const idx = top + i;
        helix.draw.text(0, 2 + i, bp_spans(list[idx], cols, idx === B.bp_cursor), {
          style: null,
        });
      }
    }
    const step = debug_paused() ? "n/s/o step · " : "";
    helix.draw.text(0, h - 1, helix.text.truncate(` ${step}j/k move · C-d/C-u page · Space toggle · m mark · Enter source · a actions · ? help · q close`, w), {
      style: "ui.help",
    });
  } else {
    const out = output_view();
    const start = Math.max(0, out.length - body_h - B.scroll);
    const lines = out.slice(start, start + body_h);
    for (let i = 0; i < lines.length; i++) {
      helix.draw.text(0, 2 + i, helix.text.truncate(output_line_text(lines[i]), w), {
        style: lines[i].style,
      });
    }
    if (out.length === 0) {
      helix.draw.text(0, 2, "(no output yet)", { style: "ui.virtual" });
    }
    const step = debug_paused() ? "n/s/o step · " : "";
    helix.draw.text(0, h - 1, helix.text.truncate(` ${step}j/k scroll · C-d/C-u page · / filter · a actions · ? help · q close · Esc editor`, w), {
      style: "ui.help",
    });
  }
  return helix.draw.done();
}

function bottom_tabs() {
  const tabs = ["repl", "output", "breakpoints"];
  if (disasm_supported()) tabs.push("disasm");
  if (memory_supported()) tabs.push("memory");
  if (terminal_available()) tabs.push("terminal");
  return tabs;
}

function cycle_bottom_tab(dir) {
  const tabs = bottom_tabs();
  let at = tabs.indexOf(B.tab);
  if (at < 0) at = 0;
  set_bottom_tab(tabs[(at + dir + tabs.length) % tabs.length]);
  if (B.tab === "disasm" && B.disasm.instructions.length === 0) follow_disasm_ip();
  if (
    B.tab === "memory" &&
    B.memory.address &&
    B.memory.bytes.length === 0 &&
    !B.memory.loading
  ) {
    memory_load();
  }
}

function refresh_disasm_tab() {
  if (B.tab !== "disasm") return;
  if (!disasm_supported()) {
    B.tab = "output";
    return;
  }
  follow_disasm_ip();
}

    return { render_bottom, bottom_tabs, cycle_bottom_tab, refresh_disasm_tab };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
