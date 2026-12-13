// dapui/lib/decorations.js —— 当前行高亮、inline values、断点标记、readonly。
(function () {
  function create({ T, helix, cfg, say, err_msg, RO, num, inline_values_on, variables_group_node, find_scope_by_name }) {
    let current_line_scope_cache;
function current_line_scope() {
  if (current_line_scope_cache !== undefined) return current_line_scope_cache;
  const want = cfg().current_line_scope || "dap.current-line";
  let scope = want;
  try {
    if (!helix.get_style(want)) {
      const base = helix.get_style("ui.cursorline.primary") || helix.get_style("ui.selection");
      const bg = base && base.bg;
      if (bg) {
        helix.set_theme({ [want]: { bg: bg } });
      } else {
        // 主题里连 cursorline/selection 都没有 ⇒ 直接借用（渲染成主题默认，不报错）
        scope = "ui.cursorline.primary";
      }
    }
  } catch (e) {
    scope = "ui.cursorline.primary";
  }
  current_line_scope_cache = scope;
  return scope;
}

function refresh_decorations() {
  const path = T.ctx && T.ctx.source;
  if (!path) return;
  try {
    helix.set_virtual_text(path); // Clear：VT + highlight 一起清
  } catch (e) {
    return;
  }
  const row = T.ctx.line || 0;
  // ① 当前执行行高亮（默认开）
  if (cfg().highlight_current_line !== false) {
    try {
      helix.set_highlight(path, row, 0, row + 1, 0, current_line_scope());
    } catch (e) {
      /* 行号越界等，忽略 */
    }
  }
  // ② 行尾内联值（默认开）
  apply_inline_values();
  // ③ 断点行标记（**最后画**：`apply_inline_values` 不再 Clear，但顺序上更安全）
  draw_breakpoint_marks(path);
}

function apply_inline_values() {
  const path = T.ctx && T.ctx.source;
  if (!path) return;
  if (!inline_values_on()) {
    // 关掉时清掉旧的行尾虚拟文本，避免残留。
    try {
      helix.set_virtual_text(path);
    } catch (e) {
      /* ignore */
    }
    return;
  }
  const row = T.ctx.line || 0;
  const group = variables_group_node();
  const scopes = (group && group.children) || [];
  const locals = find_scope_by_name(scopes, "locals");
  const vars = (locals && (T.cache[locals.id] || locals.children)) || [];
  const text = vars
    .slice(0, num("inline_count", 8))
    .filter((n) => n.raw || n.value)
    .map((n) => `${n.label}=${n.raw ?? n.value}`)
    .join(" ");
  if (!text) return;
  // 放到**行尾**而不是列 0：列 0 会把整行代码右移。`by_path` 只查已打开 buffer，
  // 拿不到就退回列 0（老行为）。
  let col = 0;
  try {
    const doc = helix.by_path ? helix.by_path(path) : null;
    if (doc && typeof doc.text === "string") {
      const lines = doc.text.split("\n");
      col = (lines[row] || "").length;
    }
  } catch (e) {
    col = 0;
  }
  try {
    helix.set_virtual_text(path, row, col, "  " + text, "ui.virtual");
  } catch (e) {
    /* 忽略 */
  }
}

function clear_decorations() {
  const path = T.ctx && T.ctx.source;
  if (!path) return;
  try {
    helix.set_virtual_text(path);
  } catch (e) {
    /* ignore */
  }
}

function refresh_breakpoint_marks() {
  if (!cfg().breakpoint_marks) return;
  // 有会话上下文 ⇒ 交给 `refresh_decorations()`（它会先 Clear 再把高亮/内联/标记一起画）
  if (T.ctx) {
    refresh_decorations();
    return;
  }
  const doc = active_doc_path();
  if (!doc) return;
  try {
    helix.set_virtual_text(doc.path); // 无会话：自己清一次
  } catch (e) {
    return;
  }
  draw_breakpoint_marks(doc.path);
}

function draw_breakpoint_marks(path) {
  if (!cfg().breakpoint_marks) return;
  for (const bp of helix.dap.list_breakpoints(path) || []) {
    if (bp.path !== path) continue;
    try {
      helix.set_virtual_text(path, bp.line, 0, bp.verified ? "●" : "◯", "error");
    } catch (e) {
      /* 行号越界等，忽略 */
    }
  }
}

function active_doc_path() {
  try {
    const list = helix.buffer && helix.buffer.list ? helix.buffer.list() : null;
    const id = helix.buffer && helix.buffer.current ? helix.buffer.current() : null;
    if (!list || id === null || id === undefined) return null;
    const doc = list.find((b) => b.id === id);
    return doc && doc.path ? { path: doc.path } : null;
  } catch (e) {
    return null;
  }
}

function apply_readonly() {
  const mode = cfg().readonly_on_stop || "off";
  if (mode === "off" || RO.applied) return;
  try {
    helix.set_readonly(true, mode === "all");
    RO.applied = true;
    say(`read-only enabled (${mode}); editing is blocked until you leave debug state with Esc or run :read-only`);
  } catch (e) {
    say("failed to enable read-only: " + err_msg(e));
  }
}

function clear_readonly() {
  if (!RO.applied) return;
  RO.applied = false;
  try {
    helix.set_readonly(false, (cfg().readonly_on_stop || "off") === "all");
  } catch (e) {
    /* ignore */
  }
}

    function invalidate_theme() {
      current_line_scope_cache = undefined;
    }
    return {
      refresh_decorations, apply_inline_values, clear_decorations,
      refresh_breakpoint_marks, active_doc_path,
      apply_readonly, clear_readonly, invalidate_theme,
    };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
