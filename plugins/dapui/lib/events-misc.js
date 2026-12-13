// dapui/lib/events-misc.js —— startup / modules / loaded sources 事件。
(function () {
  function create(deps) {
    const {
      helix, breakpoints_load, layout_load,
      modules_of, sources_of, source_cache_key,
    } = deps;

    function register() {
      helix.on("startup", () => {
        breakpoints_load();
        layout_load();
      });

      helix.on("dap-module", (payload) => {
        if (!payload || !payload.id) return;
        const m = modules_of(payload.id);
        const mod = payload.module || {};
        const key = String(mod.id !== undefined && mod.id !== null ? mod.id : mod.name || "?");
        if (payload.reason === "removed") m.delete(key);
        else m.set(key, mod);
      });

      helix.on("dap-loaded-source", (payload) => {
        if (!payload || !payload.id) return;
        const m = sources_of(payload.id);
        const src = payload.source || {};
        const key = source_cache_key(src);
        if (payload.reason === "removed") m.delete(key);
        else m.set(key, src);
      });
    }

    return { register };
  }

  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
