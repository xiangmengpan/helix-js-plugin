// dapui/lib/bottom-keys.js —— 底部面板统一按键分派。
// 页面自己的 handler 仍然在各自模块；这里只做优先级与 tab 导航。
(function () {
  function create(deps) {
    const {
      B,
      focus_cycle,
      cycle_bottom_tab,
      tab_direction,
      panel_debug_fkey,
      key_repl,
      is_focus_editor_key,
      focus_editor,
      key_disasm,
      key_memory,
      bp_visible_list,
      output_action,
      bottom_scope_action,
      close_bottom,
      open_action_menu,
      helix,
      key_breakpoints,
      output_view,
    } = deps;

function key_bottom(key) {
  if (key.name === "F6") return focus_cycle();
  // 终端在 Normal 模式时只有 Tab/S-Tab 回到这里切页；其余键由核心终端处理。
  if (B.tab === "terminal") {
    if (key.name === "Tab" || key.name === "S-Tab") {
      cycle_bottom_tab(tab_direction(key));
      return "handled";
    }
    return "ignore";
  }
  const fkey = panel_debug_fkey(key);
  if (fkey) return fkey;

  // REPL 是文本框：可打印键先归输入，面板动作键不在这里抢。
  if (B.tab === "repl") return key_repl(key);

  if (key.ctrl || key.alt) {
    if (is_focus_editor_key(key)) return focus_editor();
    // C-d/C-u 是所有底部 tab 的翻页键；必须在通用 Ctrl 放行之前处理。
    if (key.ctrl && (key.name === "d" || key.name === "u")) {
      const dir = key.name === "d" ? 1 : -1;
      if (B.tab === "disasm") return key_disasm(key);
      if (B.tab === "memory") return key_memory(key);
      if (B.tab === "output") {
        const page = Math.max(1, (Number(B.body_rows) || 10) - 1);
        if (dir > 0) {
          B.scroll = Math.max(0, B.scroll - page);
          B.follow = B.scroll === 0;
        } else {
          B.scroll += page;
          B.follow = false;
        }
        return "handled";
      }
      if (B.tab === "breakpoints") {
        const page = Math.max(1, (Number(B.body_rows) || 10) - 1);
        const len = bp_visible_list().length;
        B.bp_cursor = Math.max(0, Math.min(Math.max(0, len - 1), B.bp_cursor + dir * page));
        return "handled";
      }
    }
    // 全局调试键占用 r=restart；Memory/Disassembly 的刷新改到 C-r。
    if (key.ctrl && key.name === "r") {
      if (B.tab === "memory") return key_memory(key);
      if (B.tab === "disasm") return key_disasm(key);
    }
    return "ignore";
  }
  if (key.name === "Esc") return "handled";
  if (B.tab === "disasm") return key_disasm(key);
  if (B.tab === "memory") return key_memory(key);
  // 真实 Shift-Tab 是 { name: "Tab", shift: true }，统一在本地循环，
  // 不依赖 keymap.resolve 对 shift 的归一化（旧宿主/测试桩可能没有）。
  if (key.name === "Tab" || key.name === "S-Tab") {
    cycle_bottom_tab(tab_direction(key));
    return "handled";
  }
  if (B.tab === "output") {
    if (key.name === "y" && !key.shift) return output_action("copy");
    if (key.name === "Y" || (key.name === "y" && key.shift)) return output_action("copy-all");
  }

  const action = bottom_scope_action(key);
  if (action === "done") return "handled";
  switch (action) {
    case "close":
      close_bottom();
      return "handled";
    case "next-page":
      cycle_bottom_tab(1);
      return "handled";
    case "prev-page":
      cycle_bottom_tab(-1);
      return "handled";
    case "menu":
      open_action_menu("bottom");
      return "handled";
    case "help":
      helix.run_command("keys");
      return "handled";
  }

  if (B.tab === "breakpoints") return key_breakpoints(key);

  // Output：只剩导航/过滤；清空、复制、会话过滤走 a 菜单/命令。
  switch (action) {
    case "up":
      B.scroll = Math.min(Math.max(0, output_view().length - 1), B.scroll + 1);
      B.follow = false;
      return "handled";
    case "down":
      B.scroll = Math.max(0, B.scroll - 1);
      if (B.scroll === 0) B.follow = true;
      return "handled";
    case "top":
      B.scroll = Math.max(0, output_view().length - 1);
      B.follow = false;
      return "handled";
    case "bottom":
      B.scroll = 0;
      B.follow = true;
      return "handled";
    case "filter":
      return output_action("filter");
    case "activate":
      return output_action("open");
    default:
      return "ignore";
  }
}

    return { key_bottom };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
