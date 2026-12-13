// dapui/lib/breakpoint-actions.js —— 断点字段更新与多位置选择。
(function () {
  function create({
    helix,
    active_session,
    bp_list,
    breakpoints_save,
    ask_choice,
    say,
    err_msg,
    short_path,
    B,
    bp_marked,
    bp_visible_list,
    bp_key,
    bp_action,
  }) {
/** 改单项时把另几项原样带上:核心的 set_breakpoint 是**整组覆盖**(缺省 = 清空)。 */
function set_bp_field(b, field, value) {
  const opts = {
    column: b.column || null,
    condition: field === "condition" ? value || null : b.condition || null,
    log: field === "log" ? value || null : b.log || null,
    hit: field === "hit" ? value || null : b.hit || null,
  };
  helix.dap
    .set_breakpoint(b.path, b.line, opts)
    .then(() => say(`${short_path(b.path)}:${b.line + 1} updated`))
    .catch((e) => say("failed to update breakpoint: " + err_msg(e)));
}

/** `L`：查询断点行的所有位置（模板/内联代码），选一个落成断点。 */
function open_breakpoint_locations(path, row) {
  const session = active_session();
  if (!session) return say("no debug session");
  if (!(session.caps && session.caps.breakpointLocations)) {
    return say("this adapter does not support breakpointLocations");
  }
  const bp =
    bp_list().find((b) => b.kind === "file" && b.path === path && b.line === row) || {};
  const apply = (loc) => {
    const opts = {
      column: loc.column || null,
      condition: bp.condition || null,
      hit: bp.hit || null,
      log: bp.log || null,
      enabled: bp.enabled !== false,
    };
    const set = () =>
      helix.dap
        .set_breakpoint(path, loc.line, opts)
        .then(() => {
          breakpoints_save();
          say(
            `breakpoint ${short_path(path)}:${loc.line + 1}${loc.column ? ":" + loc.column : ""}`,
          );
        })
        .catch((e) => say("failed to set breakpoint: " + err_msg(e)));
    // adapter 可能把位置挪到另一行：先摘掉原行再落新行，避免一行变两条
    if (loc.line !== row) {
      return helix.dap
        .remove_breakpoint(path, row)
        .then(set)
        .catch(() => set());
    }
    set();
  };
  helix.dap
    .breakpoint_locations(path, row)
    .then((locs) => {
      if (!locs || locs.length === 0) return say("no available breakpoint locations on this line");
      if (locs.length === 1) return apply(locs[0]);
      ask_choice(
        `breakpoint location ${short_path(path)}:${row + 1}`,
        locs.map((loc, i) => ({
          label: `${loc.line + 1}${loc.column ? ":" + loc.column : ""}`,
          value: i,
        })),
        (i) => apply(locs[i]),
      );
    })
    .catch((e) => say("failed to query breakpoint locations: " + err_msg(e)));
}


function bp_batch_toggle() {
  const list = bp_marked();
  if (list.length === 0) return say("no marked breakpoints (press m on the breakpoints page)");
  for (const b of list) {
    const idx = bp_visible_list().findIndex((x) => bp_key(x) === bp_key(b));
    if (idx < 0) continue;
    B.bp_cursor = idx;
    bp_action("toggle");
  }
  say(`toggled ${list.length} marked breakpoints`);
  return "handled";
}

function bp_batch_delete() {
  const keys = bp_marked().map(bp_key);
  if (keys.length === 0) return say("no marked breakpoints (press m on the breakpoints page)");
  for (const key of keys) {
    const idx = bp_visible_list().findIndex((x) => bp_key(x) === key);
    if (idx < 0) continue;
    B.bp_cursor = idx;
    bp_action("delete");
  }
  B.bp_marks.clear();
  say(`deleted ${keys.length} marked breakpoints`);
  return "handled";
}

    return { set_bp_field, open_breakpoint_locations, bp_batch_toggle, bp_batch_delete };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
