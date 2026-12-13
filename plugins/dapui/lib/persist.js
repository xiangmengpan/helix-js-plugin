// dapui/lib/persist.js —— 持久化（watch / breakpoint / function / data / exception /
// instruction）。只做"文件 + 序列化 + 状态回填"，不渲染、不碰面板。
//
// plugin.js 把运行时状态（T / Maps / specs）和核心 API 作为 deps 注入；
// 这样模块可以被 Node 测试单独 require，也不会偷偷依赖某个全局单例。

(function () {
  function create(deps) {
    const {
      boolOpt,
      cwd,
      home,
      readFile,
      writeFile,
      listBreakpoints,
      setBreakpoint,
      dataSpecPath,
      tree,
      fnByAdapter,
      fnLegacy,
      dataSpecs,
      exFiltersByAdapter,
      exConditionsByAdapter,
      instrSpecs,
    } = deps;

    // ── watch ────────────────────────────────────────────────────────────
    const watchFs = { path: null, loaded: false };

    /** 工作区 slug：`/home/u/proj` → `home-u-proj`。 */
    function workspaceSlug() {
      let dir = "";
      try {
        dir = String(cwd() || "");
      } catch (e) {
        dir = "";
      }
      return dir.replace(/^\/+|\/+$/g, "").replace(/[^A-Za-z0-9._-]+/g, "-") || "default";
    }

    /** 懒加载监视表（第一次建树时；同步读，理由同 REPL 历史）。 */
    function watchesLoad() {
      if (watchFs.loaded) return;
      watchFs.loaded = true;
      if (boolOpt("persist_watches", true) === false) return;
      try {
        const dir = String(home() || "").trim();
        if (!dir) return;
        watchFs.path = `${dir}/.cache/helix/dapui-watches-${workspaceSlug()}`;
        const text = readFile(watchFs.path);
        const list = String(text || "")
          .split("\n")
          .map((l) => l.trim())
          .filter(Boolean);
        for (const expr of list) {
          if (!tree.watches.includes(expr)) tree.watches.push(expr);
        }
      } catch (e) {
        /* 首次运行没有这个文件：正常 */
      }
    }

    /** 落盘（写失败不影响调试）。 */
    function watchesSave() {
      if (boolOpt("persist_watches", true) === false) return;
      if (!watchFs.path) {
        // 还没解析过家目录（例如刚启动就加监视）：先解析一次
        try {
          const dir = String(home() || "").trim();
          if (dir) watchFs.path = `${dir}/.cache/helix/dapui-watches-${workspaceSlug()}`;
        } catch (e) {
          return;
        }
      }
      if (!watchFs.path) return;
      try {
        writeFile(
          watchFs.path,
          tree.watches.join("\n") + (tree.watches.length ? "\n" : ""),
        );
      } catch (e) {
        /* ignore */
      }
    }

    // ── 断点 ─────────────────────────────────────────────────────────────
    let bpLoaded = false;
    let bpLoading = false;

    function bpStorePath() {
      try {
        const dir = String(cwd() || "").replace(/[\\/]+$/, "");
        return dir ? dir + "/.helix/breakpoints.json" : null;
      } catch (e) {
        return null;
      }
    }

    /** 把当前断点表（含条件/命中/日志/enable状态）写回工作区。 */
    function breakpointsSave() {
      if (bpLoading || !boolOpt("persist_breakpoints", true)) return;
      const path = bpStorePath();
      if (!path || typeof writeFile !== "function") return;
      try {
        const list = (listBreakpoints() || []).map((b) => ({
          kind: "file",
          path: b.path,
          line: b.line,
          column: b.column || null,
          condition: b.condition || null,
          hit: b.hit || null,
          log: b.log || null,
          enabled: b.enabled !== false,
        }));
        for (const [adapter, names] of fnByAdapter) {
          for (const name of names) list.push({ kind: "function", name, adapter });
        }
        for (const name of fnLegacy) list.push({ kind: "function", name });
        for (const s of dataSpecs) {
          const path = dataSpecPath(s);
          if (path.length < 2) continue;
          list.push({
            kind: "data",
            adapter: s.adapter,
            path,
            accessType: s.accessType,
          });
        }
        const excAdapters = new Set([...exFiltersByAdapter.keys(), ...exConditionsByAdapter.keys()]);
        for (const adapter of excAdapters) {
          const filters = exFiltersByAdapter.get(adapter) || [];
          const conds = exConditionsByAdapter.get(adapter) || new Map();
          if (filters.length === 0 && conds.size === 0) continue;
          list.push({
            kind: "exception",
            adapter,
            filters,
            conditions: Object.fromEntries(conds),
          });
        }
        for (const s of instrSpecs) {
          if (!s.address) continue;
          list.push({
            kind: "instruction",
            adapter: s.adapter,
            address: String(s.address),
          });
        }
        writeFile(path, JSON.stringify(list, null, 2) + "\n");
      } catch (e) {
        /* 只读工作区/权限不足：静默，别打断调试 */
      }
    }

    /** 启动时把工作区 `.helix/breakpoints.json` 灌回核心表（无会话时只写本地）。 */
    function breakpointsLoad() {
      if (bpLoaded) return;
      bpLoaded = true;
      if (!boolOpt("persist_breakpoints", true)) return;
      const path = bpStorePath();
      if (!path || typeof readFile !== "function") return;
      let text = "";
      try {
        text = readFile(path);
      } catch (e) {
        return; // 文件不存在 = 正常
      }
      if (!text.trim()) return;
      let list = [];
      try {
        list = JSON.parse(text);
      } catch (e) {
        return;
      }
      bpLoading = true;
      try {
        for (const b of list || []) {
          if (!b) continue;
          if (b.kind === "instruction") {
            const address = String(b.address || "").trim();
            if (address) {
              instrSpecs.push({ adapter: b.adapter || "", address });
            }
            continue;
          }
          if (b.kind === "exception") {
            const adapter = String(b.adapter || "").trim();
            if (!adapter) continue;
            const filters = Array.isArray(b.filters) ? b.filters.map(String) : [];
            exFiltersByAdapter.set(adapter, filters);
            const conds = new Map();
            for (const [filter, condition] of Object.entries(b.conditions || {})) {
              if (
                condition !== null &&
                condition !== undefined &&
                String(condition).trim() !== ""
              ) {
                conds.set(String(filter), String(condition));
              }
            }
            if (conds.size > 0) exConditionsByAdapter.set(adapter, conds);
            else exConditionsByAdapter.delete(adapter);
            continue;
          }
          if (b.kind === "data") {
            let path = Array.isArray(b.path) ? b.path.map(String).filter(Boolean) : [];
            if (path.length === 0) {
              // 旧格式：scope + name ⇒ 两段path
              const name = String(b.name || "").trim();
              if (b.scope) path.push(String(b.scope));
              if (name) path.push(name);
            }
            if (path.length < 2) continue;
            dataSpecs.push({
              adapter: b.adapter || "",
              path,
              name: path[path.length - 1],
              accessType: b.accessType || "write",
            });
            continue;
          }
          if (b.kind === "function") {
            const name = String(b.name || "").trim();
            if (!name) continue;
            const adapter = b.adapter ? String(b.adapter) : "";
            let list;
            if (adapter) {
              if (!fnByAdapter.has(adapter)) fnByAdapter.set(adapter, []);
              list = fnByAdapter.get(adapter);
            } else {
              list = fnLegacy;
            }
            if (!list.includes(name)) list.push(name);
            continue;
          }
          if (typeof b.path !== "string") continue;
          setBreakpoint(b.path, Number(b.line) || 0, {
            column: b.column || null,
            condition: b.condition || null,
            hit: b.hit || null,
            log: b.log || null,
            enabled: b.enabled !== false,
          });
        }
      } catch (e) {
        /* 单条坏数据不阻塞其余条目 */
      } finally {
        bpLoading = false;
      }
    }

    return {
      workspaceSlug,
      watchesLoad,
      watchesSave,
      bpStorePath,
      breakpointsSave,
      breakpointsLoad,
    };
  }

  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
