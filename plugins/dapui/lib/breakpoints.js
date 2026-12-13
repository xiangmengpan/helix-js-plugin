// dapui/lib/breakpoints.js —— 断点列表/身份/当前项（不含 DAP 写操作）。
(function () {
  function create({ B, T, helix, active_session, data_bps_for, instr_specs_for }) {
function bp_list() {
  const files = (helix.dap.list_breakpoints() || []).map((b) => ({ ...b, kind: "file" }));
  const funcs = T.fnBreakpoints.map((name, i) => ({
    kind: "function",
    path: "(functions)",
    name,
    line: i,
    verified: false,
    enabled: true,
    condition: null,
    hit: null,
    log: null,
  }));
  const sid = active_session() ? active_session().id : null;
  const data = data_bps_for(sid).map((b, i) => ({
    kind: "data",
    path: "(data)",
    name: b.name,
    var_path: b.path || [],
    dataId: b.dataId,
    accessType: b.accessType,
    line: i,
    verified: true,
    enabled: true,
    condition: null,
    hit: null,
    log: null,
  }));
  const session = active_session();
  const instr = (session ? instr_specs_for(session) : []).map((b, i) => ({
    kind: "instruction",
    path: "(instruction)",
    name: String(b.address),
    address: String(b.address),
    line: i,
    verified: true,
    enabled: true,
    condition: null,
    hit: null,
    log: null,
  }));
  return data.concat(instr, funcs, files).sort((a, b) =>
    a.path < b.path ? -1 : a.path > b.path ? 1 : a.line - b.line,
  );
}

/** 断点身份：批量标记跨重新排序仍然稳定。 */
function bp_key(b) {
  if (!b) return "";
  if (b.kind === "file") return `f:${b.path}:${b.line}:${b.column || 0}`;
  if (b.kind === "function") return `fn:${b.name}`;
  if (b.kind === "data") return `d:${b.dataId}`;
  if (b.kind === "instruction") return `i:${b.address}`;
  return "";
}

/** 断点页当前可见列表（可按当前文件过滤）。 */
function bp_visible_list() {
  const list = bp_list();
  if (!B.bp_filter) return list;
  return list.filter((b) => b.kind === "file" && b.path === B.bp_filter);
}

/** 断点页的“当前项”；所有断点业务动作都从这里取，菜单/命令共用。 */
function bp_current() {
  const list = bp_visible_list();
  if (B.bp_cursor >= list.length) B.bp_cursor = Math.max(0, list.length - 1);
  return list[B.bp_cursor] || null;
}

/** 当前可见且被标记的断点。 */
function bp_marked() {
  return bp_visible_list().filter((b) => B.bp_marks.has(bp_key(b)));
}


    return { bp_list, bp_key, bp_visible_list, bp_current, bp_marked };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
