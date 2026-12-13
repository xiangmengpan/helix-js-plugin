// dapui/lib/sessions.js —— 会话选择、重命名、pin、关闭。
(function () {
  function create({
    T,
    helix,
    SESSION_LABELS,
    SESSION_PINS,
    active_session,
    load_roots,
    say,
    ask_text,
    err_msg,
  }) {
/** 当前选中的会话节点；没有就退回活动会话。 */
function session_target_id() {
  const node = T.nodes[T.cursor];
  if (node && node.session !== undefined && node.session !== null) return node.session;
  const active = active_session();
  return active ? active.id : null;
}

function session_reload() {
  load_roots({
    keep: T.ctx ? { thread: T.ctx.thread, frame: T.ctx.frame } : {},
  });
}

function session_rename() {
  const sid = session_target_id();
  if (sid === null) return say("no debug session");
  const session = (helix.dap.sessions() || []).find((s) => s.id === sid) || {};
  const initial = SESSION_LABELS.get(sid) || session.name || "";
  ask_text(`Rename session #${sid}`, initial, (v) => {
    const name = String(v || "").trim();
    if (name) SESSION_LABELS.set(sid, name);
    else SESSION_LABELS.delete(sid);
    session_reload();
    say(name ? `session #${sid} → ${name}` : `restored default name for session #${sid}`);
  });
}

function session_toggle_pin() {
  const sid = session_target_id();
  if (sid === null) return say("no debug session");
  if (SESSION_PINS.has(sid)) SESSION_PINS.delete(sid);
  else SESSION_PINS.add(sid);
  session_reload();
  say(`session #${sid} ${SESSION_PINS.has(sid) ? "pinned" : "unpinned"}`);
}

function session_close() {
  const sid = session_target_id();
  if (sid === null) return say("no debug session");
  const close = () => {
    helix.dap
      .terminate(sid)
      .then(() => {
        SESSION_PINS.delete(sid);
        session_reload();
        say(`closed session #${sid}`);
      })
      .catch((e) => say("failed to close session: " + err_msg(e)));
  };
  if (helix.dialog && helix.dialog.confirm) {
    helix.dialog.confirm({ title: `Close debug session #${sid}?`, on_ok: close });
  } else {
    close();
  }
}


    return { session_target_id, session_reload, session_rename, session_toggle_pin, session_close };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
