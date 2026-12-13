// dapui/lib/data-breakpoints.js —— data breakpoint 的持久化描述与解析。
(function () {
  function create(deps) {
    const {
      helix, T, DATA_BPS, DATA_BP_SPECS, output_push, theme_style, say, err_msg,
      active_session, breakpoints_save, ask_choice,
      dap_data_breakpoint_info, dap_set_data_breakpoints,
      var_page, var_max_pages,
    } = deps;

function data_specs_for(session) {
  if (!session) return [];
  return DATA_BP_SPECS.filter((s) => !s.adapter || s.adapter === session.name);
}

function data_spec_path(spec) {
  if (spec && Array.isArray(spec.path) && spec.path.length > 0) {
    return spec.path.map(String);
  }
  const path = [];
  if (spec && spec.scope) path.push(String(spec.scope));
  if (spec && spec.name) path.push(String(spec.name));
  return path;
}

function same_path(a, b) {
  return (
    Array.isArray(a) &&
    Array.isArray(b) &&
    a.length === b.length &&
    a.every((seg, i) => seg === b[i])
  );
}

function find_variable_ref(ref, name) {
  let start = 0;
  let prevFirst = null;
  const scan = () =>
    helix.dap.variables(ref, undefined, start, var_page()).then((vars) => {
      const list = vars || [];
      const hit = list.find((v) => String(v.name) === name);
      if (hit) return hit;
      if (list.length !== var_page()) return null;
      // adapter 不认分页时会原地返回同一页 ⇒ 别一路翻到上限
      const first = list[0] ? String(list[0].name) : "";
      if (first === prevFirst) return null;
      prevFirst = first;
      start += var_page();
      if (start >= var_page() * var_max_pages()) return null;
      return scan();
    });
  return scan();
}

function data_bp_skip(sid, path, reason) {
  output_push(`[data-breakpoint] skip ${path.join(".")} (${reason})`, theme_style("warning", "ui.virtual"), sid);
}

function restore_data_breakpoints(session) {
  if (!session || !T.ctx || !T.ctx.frame) return;
  const specs = data_specs_for(session);
  if (specs.length === 0) return;
  const sid = session.id;
  const frame = T.ctx.frame;
  helix.dap
    .scopes(frame)
    .then(async (scopes) => {
      const list = [];
      for (const s of specs) {
        const path = data_spec_path(s);
        if (path.length < 2) {
          data_bp_skip(sid, path, "missing variable path");
          continue;
        }
        const scope = (scopes || []).find(
          (sc) => String(sc.raw_name || sc.name || "") === path[0],
        );
        if (!scope) {
          data_bp_skip(sid, path, "scope not found");
          continue;
        }
        let ref = scope.variablesReference;
        let missing = null;
        for (let i = 1; i < path.length - 1; i += 1) {
          const child = await find_variable_ref(ref, path[i]).catch(() => null);
          if (!child) {
            missing = path.slice(0, i + 1).join(".");
            break;
          }
          ref = child.variablesReference;
        }
        if (missing) {
          data_bp_skip(sid, path, `variable not found (${missing})`);
          continue;
        }
        const name = path[path.length - 1];
        let info = null;
        try {
          info = await dap_data_breakpoint_info(ref, name, frame);
        } catch (e) {
          data_bp_skip(sid, path, err_msg(e));
          continue;
        }
        if (!info || !info.dataId) {
          data_bp_skip(sid, path, "adapter could not resolve this variable");
          continue;
        }
        list.push({
          dataId: info.dataId,
          accessType: s.accessType,
          name,
          path,
          description: info.description || "",
        });
      }
      if (list.length === 0) return;
      DATA_BPS.set(sid, list);
      await dap_set_data_breakpoints(
        list.map((b) => ({ dataId: b.dataId, accessType: b.accessType })),
      );
    })
    .catch(() => {
      /* best effort：不打断停止流程 */
    });
}

function data_bps_for(sid) {
  if (sid === undefined || sid === null) return [];
  let list = DATA_BPS.get(sid);
  if (!list) {
    list = [];
    DATA_BPS.set(sid, list);
  }
  return list;
}

function toggle_data_breakpoint(node) {
  const session = active_session();
  if (!session) return say("no debug session");
  if (!node || node.kind !== "var") return say("select a variable");
  if (!(session.caps && session.caps.dataBreakpoints)) {
    return say("this adapter does not support data breakpoints");
  }
  const path =
    Array.isArray(node.path) && node.path.length > 1 ? node.path.map(String) : null;
  if (!path) return say("select a variable in the tree (watch expressions do not support data breakpoints)");
  const sid = session.id;
  const frame = T.ctx && T.ctx.frame !== undefined && T.ctx.frame !== null ? T.ctx.frame : undefined;
  dap_data_breakpoint_info(node.parent_ref || 0, node.label, frame)
    .then((info) => {
      if (!active_session() || active_session().id !== sid) return say("session changed; ignoring result");
      if (!info || !info.dataId) {
        return say((info && info.description) || "adapter cannot set a data breakpoint on this variable");
      }
      const list = data_bps_for(sid).slice();
      const idx = list.findIndex((b) => b.dataId === info.dataId);
      if (idx >= 0) {
        const removed = list.splice(idx, 1)[0];
        const at = DATA_BP_SPECS.findIndex(
          (s) => s.adapter === session.name && same_path(data_spec_path(s), path),
        );
        if (at >= 0) DATA_BP_SPECS.splice(at, 1);
        breakpoints_save();
        data_bp_apply(sid, list, `deleted data breakpoint ${removed.name || node.label}`);
        return;
      }
      const types = (info.accessTypes || []).filter((t) =>
        ["read", "write", "readWrite"].includes(t),
      );
      const add = (accessType) => {
        if (!active_session() || active_session().id !== sid) return say("session changed; ignoring result");
        const name = path[path.length - 1];
        list.push({
          dataId: info.dataId,
          accessType,
          name,
          path,
          description: info.description || "",
        });
        if (
          !DATA_BP_SPECS.some(
            (s) => s.adapter === session.name && same_path(data_spec_path(s), path),
          )
        ) {
          DATA_BP_SPECS.push({ adapter: session.name, path, name, accessType });
        }
        breakpoints_save();
        data_bp_apply(sid, list, `data breakpoint: ${node.label} (${accessType})`);
      };
      if (types.length > 1) {
        ask_choice(
          `Access type: ${node.label}`,
          types.map((t) => ({ label: t, value: t })),
          add,
        );
      } else {
        add(types[0] || "write");
      }
    })
    .catch((e) => say("data breakpoint failed: " + err_msg(e)));
}

function data_bp_apply(sid, list, msg) {
  dap_set_data_breakpoints(
      list.map((b) => ({ dataId: b.dataId, accessType: b.accessType })),
    )
    .then(() => {
      DATA_BPS.set(sid, list);
      say(msg);
    })
    .catch((e) => say("failed to set data breakpoint: " + err_msg(e)));
}

    return {
      data_specs_for, data_spec_path, same_path, data_bps_for,
      restore_data_breakpoints, toggle_data_breakpoint, data_bp_apply,
    };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
