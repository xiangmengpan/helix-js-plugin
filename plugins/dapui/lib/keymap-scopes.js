// dapui/lib/keymap-scopes.js —— dapui / dapui.bottom 键位作用域声明。
(function () {
  function create({ helix }) {
const SCOPE = "dapui";
const BOTTOM_SCOPE = "dapui.bottom";

const TREE_KEYS = {
  q: { action: "close", desc: "close panel" },
  Up: { action: "up", desc: "up" },
  k: { action: "up", desc: "up" },
  Down: { action: "down", desc: "down" },
  j: { action: "down", desc: "down" },
  Enter: { action: "activate", desc: "switch frame/session · expand" },
  Right: { action: "expand", desc: "expand" },
  l: { action: "expand", desc: "expand" },
  Left: { action: "collapse", desc: "collapse" },
  h: { action: "collapse", desc: "collapse" },
  g: { action: "top", desc: "top" },
  G: { action: "bottom", desc: "bottom" },
  Tab: { action: "next-section", desc: "next section" },
  "S-Tab": { action: "prev-section", desc: "previous section" },
  "/": { action: "search", desc: "search variables (name or value)" },
  "]": { action: "next-match", desc: "next match" },
  "[": { action: "prev-match", desc: "previous match" },
  a: { action: "menu", desc: "actions menu" },
  V: { action: "select", desc: "multi-select (extend with j/k)" },
  "?": { action: "help", desc: "panel key help" },
};

const BOTTOM_KEYS = {
  q: { action: "close", desc: "close bottom panel" },
  Tab: { action: "next-page", desc: "next page" },
  "S-Tab": { action: "prev-page", desc: "previous page" },
  Up: { action: "up", desc: "up / scroll up" },
  k: { action: "up", desc: "up / scroll up" },
  Down: { action: "down", desc: "down / scroll down" },
  j: { action: "down", desc: "down / scroll down" },
  g: { action: "top", desc: "top" },
  G: { action: "bottom", desc: "bottom" },
  Enter: { action: "activate", desc: "activate (breakpoints = open source)" },
  m: { action: "mark", desc: "mark breakpoint for batch actions" },
  space: { action: "toggle", desc: "enable/disable breakpoint" },
  "/": { action: "filter", desc: "filter current page" },
  a: { action: "menu", desc: "actions menu" },
  "?": { action: "help", desc: "panel key help" },
};

if (helix.keymap && helix.keymap.scope) {
  for (const [name, keys] of [
    [SCOPE, TREE_KEYS],
    [BOTTOM_SCOPE, BOTTOM_KEYS],
  ]) {
    helix.keymap.scope(name, {
      keys,
      // Esc 不再退回编辑器：面板自己吞掉（key_tree/key_bottom/key_repl 都会 return "handled"）。
      esc: "ignore",
      // JS 没处理的键默认吞掉，不落到编辑器（避免在树里按 d 删文档）。
      // 例外由 passthrough 声明；暂停时的 n/s/o 由核心先查 debug_keymap 再执行。
      unmapped: "consume",
      passthrough: [":", "space", "C-w", "C-p"],
    });
  }
}

/// 查键 → 动作名（`null` = 没绑定 ⇒ 穿透给编辑器，全局调试键靠这条冒泡）。
function scope_action(name, key) {
  if (helix.keymap && helix.keymap.resolve) {
    const hit = helix.keymap.resolve(name, key);
    if (!hit) return null;
    if (hit.command) {
      helix.run_command(hit.command);
      return "done";
    }
    return hit.action || null;
  }
  // 旧编辑器兜底：与作用域表等价
  const nm = key && key.name !== undefined ? String(key.name) : String(key);
  const tree = {
    q: "close",
    Up: "up", k: "up", Down: "down", j: "down",
    Enter: "activate", Right: "expand", l: "expand", Left: "collapse", h: "collapse",
    g: "top", G: "bottom", Tab: "next-section", "S-Tab": "prev-section",
    "/": "search", "]": "next-match", "[": "prev-match", a: "menu", V: "select", "?": "help",
  };
  const bottom = {
    q: "close", Tab: "next-page", "S-Tab": "prev-page",
    Up: "up", k: "up", Down: "down", j: "down", g: "top", G: "bottom",
    Enter: "activate", m: "mark", " ": "toggle", space: "toggle", "/": "filter", a: "menu", "?": "help",
  };
  return (name === BOTTOM_SCOPE ? bottom : tree)[nm] || null;
}

function tree_scope_action(key) {
  return scope_action(SCOPE, key);
}

function bottom_scope_action(key) {
  return scope_action(BOTTOM_SCOPE, key);
}


    return { SCOPE, BOTTOM_SCOPE, tree_scope_action, bottom_scope_action };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
