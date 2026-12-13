// dapui/lib/repl-keys.js —— REPL 输入框按键语义。
// 依赖注入，避免把编辑/补全/复制逻辑塞回入口。
(function () {
  function create(deps) {
    const {
      B,
      is_focus_editor_key,
      focus_editor,
      is_shift_tab,
      cycle_bottom_tab,
      repl_complete,
      unclosed_brackets,
      repl_eval,
      repl_copy,
      text_char,
    } = deps;

function key_repl(key) {
  if (key.name === "Esc") {
    if (B.input.length > 0) {
      B.input = "";
      B.more = false;
    }
    // Esc 不再退回编辑器；回编辑器用 C-\ / C-4。
    return "handled";
  }
  if (key.ctrl && key.name === "l") {
    B.transcript.length = 0;
    B.repl_scroll = 0;
    B.more = false;
    return "handled";
  }
  const page = Math.max(1, (Number(B.body_rows) || 10) - 1);
  if (key.ctrl && key.name === "d") {
    B.repl_scroll = Math.max(0, B.repl_scroll - page);
    return "handled";
  }
  if (key.ctrl && key.name === "u") {
    B.repl_scroll += page;
    return "handled";
  }
  if (key.ctrl && (key.name === "y" || key.name === "Y")) {
    repl_copy(key.name === "Y" || !!key.shift);
    return "handled";
  }
  if (key.ctrl || key.alt) {
    if (is_focus_editor_key(key)) return focus_editor();
    return "ignore";
  }
  switch (key.name) {
    case "Tab":
    case "S-Tab": {
      const back = is_shift_tab(key);
      if (B.input.length > 0) {
        repl_complete(back);
        return "handled";
      }
      cycle_bottom_tab(back ? -1 : 1);
      return "handled";
    }
    case "Enter":
      if (unclosed_brackets(B.input)) {
        B.input += "\n";
        B.more = true;
        return "handled";
      }
      repl_eval();
      return "handled";
    case "Backspace":
      B.input = B.input.slice(0, -1);
      B.comp = { items: [], idx: -1 };
      return "handled";
    case "Up":
    case "Down": {
      if (B.history.length === 0) return "handled";
      if (key.name === "Up") B.pos = Math.min(B.history.length - 1, B.pos + 1);
      else B.pos = Math.max(-1, B.pos - 1);
      B.input = B.pos >= 0 ? B.history[B.history.length - 1 - B.pos] : "";
      return "handled";
    }
    default: {
      const ch = text_char(key);
      if (ch) {
        B.input += ch;
        B.comp = { items: [], idx: -1 };
        return "handled";
      }
      return "ignore";
    }
  }
}

    return { key_repl };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
