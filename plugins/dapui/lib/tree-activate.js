// dapui/lib/tree-activate.js —— Enter 激活会话/帧节点。
(function () {
  function create({ T, helix, say, err_msg, load_roots, expand_node, sync_fn_breakpoints, sync_watches, send_function_breakpoints }) {
function activate_node(node) {
  if (!node) return "handled";
  if (node.session && T.ctx && node.session !== T.ctx.id) {
    helix.dap
      .switch_session(node.session)
      .then(() => {
        sync_fn_breakpoints();
        sync_watches();
        send_function_breakpoints(true);
        load_roots();
      })
      .catch((e) => say("failed to switch session: " + err_msg(e)));
    return "handled";
  }
  if (node.kind === "frame" && node.frame !== undefined && node.frame !== null) {
    return activate_frame(node);
  }
  expand_node(node, 0);
  return "handled";
}

function activate_frame(node) {
  const frame = node.frame;
  const thread = T.ctx && T.ctx.thread;
  if (node.source) {
    try {
      helix.open_file(node.source, {
        row: Math.max(0, node.line || 0),
        col: Math.max(0, node.column || 0),
      });
    } catch (e) {
      /* 源码打不开不影响切帧 */
    }
  }
  const reload = () => {
    if (T.ctx) T.ctx.frame = frame;
    load_roots({ keep: { thread, frame } });
  };
  if (!helix.dap.switch_frame) {
    reload();
    return "handled";
  }
  helix.dap
    .switch_frame(frame)
    .then(reload)
    .catch((e) => say("switch frame: " + err_msg(e)));
  return "handled";
}

    return { activate_node, activate_frame };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
