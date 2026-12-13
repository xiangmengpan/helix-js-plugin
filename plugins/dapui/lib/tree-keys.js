// dapui/lib/tree-keys.js —— 变量树面板按键。
(function () {
  function create(deps) {
    const {
      T, helix, focus_cycle, panel_debug_fkey, is_focus_editor_key,
      focus_editor, tree_scope_action, close_tree, sync_selection,
      activate_node, expand_node, collapse_node, jump_section,
      open_action_menu, tree_action,
    } = deps;

    function key_tree(key, doc) {
      // Esc 完全无动作：焦点留在面板；回编辑器用 C-\\ / C-4（或 F6 / q）。
      if (key.name === "Esc") return "handled";
      if (key.name === "F6") return focus_cycle();
      const fkey = panel_debug_fkey(key);
      if (fkey) return fkey;
      if (key.ctrl || key.alt) {
        if (is_focus_editor_key(key)) return focus_editor();
        return "ignore";
      }
      const action = tree_scope_action(key);
      if (action === "done") return "handled";
      switch (action) {
        case "close": close_tree(); return "handled";
        case "up":
          T.cursor = Math.max(0, T.cursor - 1);
          sync_selection();
          return "handled";
        case "down":
          T.cursor = Math.min(Math.max(0, T.nodes.length - 1), T.cursor + 1);
          sync_selection();
          return "handled";
        case "activate": return activate_node(T.nodes[T.cursor]);
        case "expand": expand_node(T.nodes[T.cursor], 0); return "handled";
        case "collapse": collapse_node(T.nodes[T.cursor]); return "handled";
        case "top": T.cursor = 0; sync_selection(); return "handled";
        case "bottom": T.cursor = Math.max(0, T.nodes.length - 1); sync_selection(); return "handled";
        case "next-section": return jump_section(1);
        case "prev-section": return jump_section(-1);
        case "menu": open_action_menu("tree"); return "handled";
        case "select": return tree_action("select");
        case "help": helix.run_command("keys"); return "handled";
        default: return tree_action(action, doc);
      }
    }

    return { key_tree };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
