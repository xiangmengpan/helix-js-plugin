// dapui/lib/modules.js —— modules / loadedSources 缓存与 Picker。
(function () {
  function create({
    helix,
    active_session,
    dap_modules,
    dap_loaded_sources,
    say,
    MODULES_BY_SESSION,
    SOURCES_BY_SESSION,
  }) {
function modules_of(sid) {
  let m = MODULES_BY_SESSION.get(sid);
  if (!m) {
    m = new Map();
    MODULES_BY_SESSION.set(sid, m);
  }
  return m;
}

function sources_of(sid) {
  let m = SOURCES_BY_SESSION.get(sid);
  if (!m) {
    m = new Map();
    SOURCES_BY_SESSION.set(sid, m);
  }
  return m;
}

function source_cache_key(s) {
  if (!s) return "";
  if (s.path) return "p:" + s.path;
  if (s.sourceReference !== null && s.sourceReference !== undefined) {
    return "r:" + s.sourceReference;
  }
  return "n:" + String(s.name || "?");
}

function clear_session_caches(sid) {
  MODULES_BY_SESSION.delete(sid);
  SOURCES_BY_SESSION.delete(sid);
}

/** `M`：adapter 报告的Loaded modules（DAP `modules`）。 */
function module_rows(sid) {
  return [...modules_of(sid).values()]
    .sort((a, b) =>
      String(a.name || "").localeCompare(String(b.name || "")) ||
      String(a.path || "").localeCompare(String(b.path || "")),
    )
    .map((m) => ({
      cells: [m.name || "?", m.path || "", m.version || ""],
      // payload 只放path：Enter 打开；没有sourcepath的行提示
      payload: [m.path || ""],
    }));
}

function load_modules(sid) {
  return dap_modules(0, 1000).then((mods) => {
    // 请求期间切了会话 ⇒ 别把旧会话的module塞进新 Picker
    if (!active_session() || active_session().id !== sid) return [];
    const m = modules_of(sid);
    m.clear();
    for (const mod of mods || []) {
        const key = String(mod.id !== undefined && mod.id !== null ? mod.id : mod.name || "?");
        m.set(key, mod);
      }
      return module_rows(sid);
    });
}

function open_modules_picker() {
  const session = active_session();
  if (!session) return say("no debug session");
  if (!(session.caps && session.caps.modules)) return say("this adapter does not support modules");
  if (!helix.picker || !helix.picker.define || !helix.picker.run) {
    return say("this build has no helix.picker");
  }
  const sid = session.id;
  helix.picker.define("dapui-modules", {
    columns: ["module", "path", "version"],
    items: () => {
      const cached = module_rows(sid);
      if (cached.length === 0) return load_modules(sid);
      // 先用缓存立即显示；后台刷新，下次打开拿到最新列表
      load_modules(sid).catch(() => {});
      return cached;
    },
    action: (row) => {
      const path = row && row[0];
      if (!path) return say("this module has no source path");
      helix.open_file(path);
    },
  });
  helix.picker.run("dapui-modules");
}

/** `L`：adapter 报告的Loaded sources（DAP `loadedSources`）。 */
function source_rows(sid) {
  return [...sources_of(sid).values()]
    .sort((a, b) =>
      String(a.name || a.path || "").localeCompare(String(b.name || b.path || "")),
    )
    .map((s) => ({
      cells: [
        s.name || "?",
        s.path || (s.sourceReference !== null && s.sourceReference !== undefined
          ? "#" + s.sourceReference
          : ""),
      ],
      payload: [s.path || ""],
    }));
}

function load_sources(sid) {
  return dap_loaded_sources().then((sources) => {
    if (!active_session() || active_session().id !== sid) return [];
    const m = sources_of(sid);
    m.clear();
    for (const src of sources || []) m.set(source_cache_key(src), src);
    return source_rows(sid);
  });
}

function open_loaded_sources_picker() {
  const session = active_session();
  if (!session) return say("no debug session");
  if (!(session.caps && session.caps.loadedSources)) {
    return say("this adapter does not support loadedSources");
  }
  if (!helix.picker || !helix.picker.define || !helix.picker.run) {
    return say("this build has no helix.picker");
  }
  const sid = session.id;
  helix.picker.define("dapui-loaded-sources", {
    columns: ["source", "path"],
    items: () => {
      const cached = source_rows(sid);
      if (cached.length === 0) return load_sources(sid);
      load_sources(sid).catch(() => {});
      return cached;
    },
    action: (row) => {
      const path = row && row[0];
      if (!path) return say("this source has no local path (adapter only provided sourceReference)");
      helix.open_file(path);
    },
  });
  helix.picker.run("dapui-loaded-sources");
}


    return {
      modules_of,
      sources_of,
      source_cache_key,
      clear_session_caches,
      module_rows,
      load_modules,
      open_modules_picker,
      source_rows,
      load_sources,
      open_loaded_sources_picker,
    };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
