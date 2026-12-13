// dapui/lib/tree.js —— 变量树可见列表的纯模型操作。
// 不直接摸 plugin.js 的全局；状态/配置/文案/提示由 create 注入。
(function () {
  function create({ T, num, L, say }) {
    /** 把树按"可见"展平成 `T.nodes`（折叠的子节点不进列表）。 */
    function flatten() {
      T.rebuilds += 1;
      const out = [];
      const budget = num("max_nodes", 2000);
      let truncated = false;
      const f = String(T.filter || "").trim().toLowerCase();
      const matched = new Map();
      const keep = (node) => {
        if (!f) return true;
        if (matched.has(node)) return matched.get(node);
        const hay = `${node.label || ""} ${node.value || ""}`.toLowerCase();
        const hit = hay.includes(f) || (node.children || []).some(keep);
        matched.set(node, hit);
        return hit;
      };
      const walk = (list) => {
        for (const node of list || []) {
          if (out.length >= budget) {
            truncated = true;
            return;
          }
          if (!keep(node)) continue;
          out.push(node);
          if ((f ? true : node.expanded) && node.children) walk(node.children);
        }
      };
      walk(T.roots);
      if (truncated) {
        out.push({
          id: "trunc",
          depth: 0,
          label: `… (truncated, max_nodes=${budget})`,
          value: "",
        });
      }
      if (out.length === 0 && f) {
        out.push({
          id: "__no_match",
          depth: 0,
          kind: "note",
          label: `${L().noMatch}: ${T.filter}`,
          value: "",
        });
      }
      T.nodes = out;
      if (T.cursor >= T.nodes.length) T.cursor = Math.max(0, T.nodes.length - 1);
    }

    /** 增量刷新某个节点以下的可见列表。 */
    function refresh_visible(node) {
      if (!node || String(T.filter || "").trim()) {
        flatten();
        return;
      }
      const idx = T.nodes.indexOf(node);
      if (idx < 0) {
        flatten();
        return;
      }
      const selected = T.nodes[T.cursor] || null;
      let end = idx + 1;
      while (end < T.nodes.length && (T.nodes[end].depth || 0) > (node.depth || 0)) end++;
      const list = [];
      const budget = num("max_nodes", 2000);
      const fixed = T.nodes.length - (end - idx - 1);
      if (fixed >= budget) {
        flatten();
        return;
      }
      const limit = budget - fixed;
      let overflow = false;
      const walk = (arr) => {
        for (const n of arr || []) {
          if (list.length >= limit) {
            overflow = true;
            return;
          }
          list.push(n);
          if (n.expanded && n.children && n.children.length > 0) {
            walk(n.children);
            if (overflow) return;
          }
        }
      };
      if (node.expanded) walk(node.children);
      if (overflow) {
        flatten();
        return;
      }
      T.nodes = T.nodes.slice(0, idx + 1).concat(list, T.nodes.slice(end));
      if (selected) {
        const at = T.nodes.indexOf(selected);
        if (at >= 0) T.cursor = at;
        else T.cursor = Math.max(0, Math.min(idx, T.nodes.length - 1));
      }
      if (T.cursor >= T.nodes.length) T.cursor = Math.max(0, T.nodes.length - 1);
    }

    function collapse_all() {
      for (const root of T.roots || []) root.expanded = false;
      T.cursor = 0;
      flatten();
      say("collapsed variable tree");
    }

    function collapse_node(node) {
      if (!node) return;
      if (node.expanded) {
        node.expanded = false;
        refresh_visible(node);
        return;
      }
      for (let i = T.cursor - 1; i >= 0; i--) {
        if (T.nodes[i].depth < node.depth) {
          T.cursor = i;
          return;
        }
      }
    }

    return { flatten, refresh_visible, collapse_all, collapse_node };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
