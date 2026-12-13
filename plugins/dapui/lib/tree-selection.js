// dapui/lib/tree-selection.js —— 变量树的多选/子树/监视组纯 helper。
(function () {
  function create({ T }) {
function watch_group_nodes() {
  const group = (T.roots || []).find((r) => r.id === "watches");
  return (group && group.children) || [];
}

function expand_loaded_tree(node) {
  if (!node || !node.expandable) return;
  if (!node.loaded && !T.cache[node.id]) return;
  node.expanded = true;
  const kids = node.children || T.cache[node.id] || [];
  for (const c of kids) {
    if (c && c.expandable && !c.more) expand_loaded_tree(c);
  }
}

function subtree_text(node, indent, out) {
  const pad = indent || "";
  const lines = out || [];
  if (!node) return lines;
  const value = node.value === null || node.value === undefined ? "" : String(node.value);
  const type = node.type ? ` : ${node.type}` : "";
  lines.push(`${pad}${node.label || "?"}${value ? " = " + value : ""}${type}`);
  for (const c of node.children || []) {
    if (!c || c.more || c.error || c.kind === "note") continue;
    subtree_text(c, pad + "  ", lines);
  }
  return lines;
}

function selected_nodes() {
  if (!T.multi) return [];
  return (T.nodes || []).filter((n) => T.multi.selected.has(n.id));
}

function sync_selection() {
  if (!T.multi) return;
  const a = T.nodes.indexOf(T.multi.anchor);
  const b = T.cursor;
  if (a < 0 || b < 0) {
    T.multi = null;
    return;
  }
  const lo = Math.min(a, b);
  const hi = Math.max(a, b);
  T.multi.selected = new Set(T.nodes.slice(lo, hi + 1).map((n) => n.id));
}

    return { watch_group_nodes, expand_loaded_tree, subtree_text, selected_nodes, sync_selection };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
