// dapui/lib/watches.js —— watch 表达式 / setVariable / 函数断点按 adapter 隔离。
(function () {
  function create(deps) {
    const {
      T, helix, active_session, ask_text, selection_text,
      watches_save, watch_group_nodes, load_roots,
      dap_set_variable, say, err_msg, short_err,
      WATCHES_BY_SESSION, WATCH_LEGACY,
      FN_BPS_BY_ADAPTER, FN_BPS_LEGACY,
    } = deps;

function sync_watches() {
  const session = active_session();
  if (!session) {
    T.watches = WATCH_LEGACY;
    return;
  }
  const key = fn_session_key(session);
  if (!WATCHES_BY_SESSION.has(key)) {
    const seed = WATCH_LEGACY.slice();
    WATCHES_BY_SESSION.set(key, seed);
    WATCH_LEGACY.length = 0;
  }
  T.watches = WATCHES_BY_SESSION.get(key);
}

function fn_session_key(session) {
  return session && session.name ? String(session.name) : "default";
}

function sync_fn_breakpoints() {
  const session = active_session();
  if (!session) {
    T.fnBreakpoints = FN_BPS_LEGACY;
    return;
  }
  const key = fn_session_key(session);
  if (!FN_BPS_BY_ADAPTER.has(key)) {
    const seed = FN_BPS_LEGACY.slice();
    FN_BPS_BY_ADAPTER.set(key, seed);
    // 旧文件无 adapter：只归第一个会话，避免每次换 adapter 都重复推。
    FN_BPS_LEGACY.length = 0;
  }
  T.fnBreakpoints = FN_BPS_BY_ADAPTER.get(key);
}

function add_watch(doc) {
  ask_text("Watch expression (re-evaluated on every stop)", selection_text(doc), (expr) => {
    const name = String(expr || "").trim();
    if (!name) return;
    if (!T.watches.includes(name)) T.watches.push(name);
    watches_save();
    load_roots();
  });
}

function set_variable(node, value) {
  dap_set_variable(node.parent_ref, node.label, value)
    .then((r) => {
      say(`${node.label} = ${(r && r.value) || value}`);
      node.value = (r && r.value) || value;
    })
    .catch((e) => say("failed to change variable: " + err_msg(e)));
}

function set_expression(node, value) {
  const frame = T.ctx ? T.ctx.frame : undefined;
  helix.dap
    .set_expression(node.label, value, frame)
    .then((r) => {
      say(`${node.label} = ${(r && r.value) || value}`);
      node.value = (r && r.value) || value;
    })
    .catch((e) => say("failed to set expression: " + err_msg(e)));
}

function refresh_watches(parent) {
  if (T.watches.length === 0) return;
  const nodes = T.watches.map((expr, i) => ({
    id: "w" + i,
    depth: 1,
    kind: "var",
    is_watch: true, // 表达式不是标识符：不参与名字列宽、也不按列 padding（否则一行能撑爆整栏）
    label: expr,
    value: "…",
    type: "",
    error: false,
  }));
  parent.children = nodes;
  parent.expanded = true;
  // 可见列表由调用方（load_roots）在根节点装好后统一 flatten；
  // 这里只填数据，异步 eval 回包也只改字段、不再触发整树重建。
  if (!T.ctx) {
    for (const n of nodes) n.value = "(no stopped session)";
    return;
  }
  T.watches.forEach((expr, i) => {
    helix.dap
      .eval(expr, T.ctx ? T.ctx.frame : undefined)
      .then((r) => {
        nodes[i].value =
          r && r.result !== undefined && r.result !== null ? String(r.result) : "";
        nodes[i].type = (r && r.type) || "";
        nodes[i].hint = "";
      })
      .catch((e) => {
        // 值位置只放一个 `?`：完整错误太长，塞在值列会把整行挤爆。
        // 原因放右列（暗色）—— 一眼能看出"没这个变量"还是"表达式写错"。
        nodes[i].value = "?";
        nodes[i].hint = short_err(e);
        nodes[i].error = true;
      });
  });
}

    return {
      sync_watches,
      sync_fn_breakpoints,
      add_watch,
      set_variable,
      set_expression,
      refresh_watches,
    };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
