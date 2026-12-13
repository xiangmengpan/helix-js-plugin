// dapui/lib/sort.js —— 变量树排序的纯逻辑。
(function () {
  function sort_var_nodes(nodes, mode) {
    if (mode === "none" || !Array.isArray(nodes) || nodes.length < 2) return nodes;
    const head = [];
    const tail = [];
    for (const n of nodes) {
      if (n.more || (n.id && n.id.endsWith("/more-end")) || n.error || n.kind === "note") {
        tail.push(n);
      } else {
        head.push(n);
      }
    }
    const key = (n) => {
      if (mode === "value") return String(n.raw ?? n.value ?? "");
      if (mode === "type") return String(n.type || "");
      return String(n.label || "");
    };
    head.sort((a, b) => {
      const ra = key(a);
      const rb = key(b);
      if (mode === "value") {
        const na = Number(ra);
        const nb = Number(rb);
        if (ra !== "" && rb !== "" && Number.isFinite(na) && Number.isFinite(nb)) {
          return na - nb;
        }
      }
      const ka = ra.toLowerCase();
      const kb = rb.toLowerCase();
      return ka < kb ? -1 : ka > kb ? 1 : 0;
    });
    return head.concat(tail);
  }
  const API = { sort_var_nodes };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
