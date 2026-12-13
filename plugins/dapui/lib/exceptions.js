// dapui/lib/exceptions.js —— 异常过滤器/条件状态与详情文本。
(function () {
  function create({
    helix,
    EX_FILTERS_BY_SESSION,
    EX_CONDITIONS_BY_SESSION,
    EX_FILTERS_BY_ADAPTER,
    EX_CONDITIONS_BY_ADAPTER,
    breakpoints_save,
  }) {
function ex_conditions(sid) {
  let map = EX_CONDITIONS_BY_SESSION.get(sid);
  if (!map) {
    map = new Map();
    EX_CONDITIONS_BY_SESSION.set(sid, map);
  }
  return map;
}

function seed_exception_state(sid, adapter) {
  if (!adapter) return;
  const filters = EX_FILTERS_BY_ADAPTER.get(adapter);
  if (filters) EX_FILTERS_BY_SESSION.set(sid, filters.slice());
  const conds = EX_CONDITIONS_BY_ADAPTER.get(adapter);
  if (conds) EX_CONDITIONS_BY_SESSION.set(sid, new Map(conds));
}

function remember_exception_state(session) {
  const adapter = session && session.name ? String(session.name) : "";
  if (!adapter) return;
  EX_FILTERS_BY_ADAPTER.set(
    adapter,
    (EX_FILTERS_BY_SESSION.get(session.id) || []).slice(),
  );
  const conds = EX_CONDITIONS_BY_SESSION.get(session.id);
  if (conds && conds.size > 0) EX_CONDITIONS_BY_ADAPTER.set(adapter, new Map(conds));
  else EX_CONDITIONS_BY_ADAPTER.delete(adapter);
  breakpoints_save();
}

/** 发送异常过滤器；有条件时走 raw `filterOptions`，否则保持原来的 typed API。 */
function send_exception_filters(session, filters) {
  const conds = EX_CONDITIONS_BY_SESSION.get(session.id) || new Map();
  const filterOptions = filters
    .filter((f) => conds.get(f))
    .map((f) => ({ filterId: f, condition: conds.get(f) }));
  if (filterOptions.length > 0) {
    return helix.dap.request("setExceptionBreakpoints", { filters, filterOptions });
  }
  return helix.dap.set_exception_breakpoints(filters);
}

/** 当前已勾选的过滤器（用于条件命令重发）。 */
function current_exception_filters(session) {
  return (
    EX_FILTERS_BY_SESSION.get(session.id) ||
    ((session && session.filters) || []).filter((f) => f.default).map((f) => f.filter)
  );
}
/** DAP `details` 可能是对象（ExceptionDetails）或字符串。 */
function exception_details_text(info) {
  const d = info && info.details;
  if (!d) return "";
  if (typeof d === "string") return d;
  if (typeof d.message === "string") return d.message;
  try {
    return JSON.stringify(d);
  } catch (e) {
    return String(d);
  }
}


    return {
      ex_conditions,
      seed_exception_state,
      remember_exception_state,
      send_exception_filters,
      current_exception_filters,
      exception_details_text,
    };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
