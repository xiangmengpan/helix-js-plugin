// dapui/lib/layout.js —— 布局 preset / 保存加载 / debug workspace 判断。
(function () {
  function create({ LAYOUT, B, T, FOCUS, cfg, bool_opt, num, helix, terminal_available,
                    open_tree, close_tree, open_bottom, close_bottom, focus_editor, note_focus }) {
function layout_name() {
  const want = LAYOUT.override || String(cfg().layout || "full");
  return ["full", "compact", "console"].includes(want) ? want : "full";
}

function layout_store_path() {
  try {
    const cwd = String(helix.cwd() || "").replace(/[\\/]+$/, "");
    return cwd ? cwd + "/.helix/dapui-layout.json" : null;
  } catch (e) {
    return null;
  }
}

function layout_save() {
  if (!bool_opt("persist_layout", true)) return;
  const path = layout_store_path();
  if (!path || typeof helix.write_file !== "function") return;
  const page =
    B.panel_id !== null && ["output", "repl", "breakpoints", "memory", "terminal"].includes(B.tab)
      ? B.tab
      : bottom_page_cfg();
  const payload = {
    layout: layout_name(),
    panel_size: LAYOUT.panel_size || num("panel_size", 40),
    bottom_size: LAYOUT.bottom_size || num("bottom_size", 12),
    bottom_page: page,
  };
  try {
    helix.write_file(path, JSON.stringify(payload, null, 2) + "\n");
  } catch (e) {
    /* ignore */
  }
}

function layout_load() {
  if (LAYOUT.loaded) return;
  LAYOUT.loaded = true;
  if (!bool_opt("persist_layout", true)) return;
  const path = layout_store_path();
  if (!path || typeof helix.read_file !== "function") return;
  try {
    const data = JSON.parse(helix.read_file(path));
    if (!data) return;
    if (["full", "compact", "console"].includes(data.layout)) {
      LAYOUT.override = data.layout;
    }
    const panel = Math.floor(Number(data.panel_size));
    if (Number.isFinite(panel) && panel > 0) LAYOUT.panel_size = panel;
    const bottom = Math.floor(Number(data.bottom_size));
    if (Number.isFinite(bottom) && bottom > 0) LAYOUT.bottom_size = bottom;
    if (["output", "repl", "breakpoints", "memory", "terminal"].includes(data.bottom_page)) {
      LAYOUT.bottom_page = data.bottom_page;
    }
  } catch (e) {
    /* 文件不存在/坏数据：用配置默认 */
  }
}

function bottom_page_cfg() {
  const page = LAYOUT.bottom_page || cfg().bottom_page || "output";
  // 旧核心/无 pty 平台：terminal 页不可用时退回 Output，避免自动布局打不开。
  return page === "terminal" && !terminal_available() ? "output" : page;
}

function has_session() {
  try {
    return (helix.dap.sessions() || []).length > 0;
  } catch (e) {
    return false;
  }
}

/** 当前 active 的是不是 debug 工作区（核心 layout 快照带 workspace）。 */
function in_debug_workspace() {
  try {
    if (!helix.layout || !helix.layout.get) return true; // 老核心/测试夹具
    const dump = helix.layout.get();
    // 老快照没有 workspace 字段 ⇒ 保持旧行为（不再额外判断）。
    if (!dump || dump.workspace === undefined) return true;
    return dump.workspace === "debug";
  } catch (e) {
    return true;
  }
}

/** 按 layout preset 补齐/收起面板；返回是否至少有一块面板在场。 */
function apply_layout(auto) {
  // `open_on = "off"` 只影响自动展开；显式命令/按键仍可打开。
  if (auto && cfg().open_on === "off") return false;

  const layout = layout_name();
  if (layout === "console") {
    if (T.panel_id !== null) close_tree();
    if (B.panel_id === null) open_bottom(bottom_page_cfg(), auto);
    return B.panel_id !== null;
  }
  if (layout === "compact") {
    if (B.panel_id !== null) close_bottom();
    if (T.panel_id === null) open_tree(auto);
    return T.panel_id !== null;
  }
  // full
  if (T.panel_id === null) open_tree(auto);
  if (B.panel_id === null) open_bottom(bottom_page_cfg(), auto);
  return T.panel_id !== null || B.panel_id !== null;
}

/// 按布局展开面板，但**保持停止前的焦点**。
///
/// 焦点作用域模型下，用户从 dapui 里按 `n/s/o` 时，命中后不能把他踢回编辑器，
/// 否则每一步都要重新 `F6` 进面板。这里在 `apply_layout` 前后记住 `FOCUS.where`：
/// - 原来在 tree/bottom ⇒ 展开后把焦点还给同一个面板；
/// - 原来在编辑器 ⇒ 沿用旧行为（`focus_on_auto_open=false` 时不抢焦点）。
/** 当前真实焦点是否在 dapui 面板（C-w 聚焦不会经过 JS 的 note_focus）。 */
function focused_dapui_where() {
  try {
    if (!helix.pane || !helix.pane.list) return undefined;
    const panes = helix.pane.list() || [];
    if (!Array.isArray(panes) || panes.length === 0) return undefined;
    const focused = panes.find((p) => p && p.focused && p.kind !== "group");
    if (!focused) return undefined;
    // `content_id` 是全局内容表 id（editor 也占一个），和 open_panel 返回的
    // panel id 不是同一套编号。核心给 PluginPanel 的 title 是 `panel <panel_id>`。
    const title = String(focused.title || "");
    if (T.panel_id !== null && title === `panel ${T.panel_id}`) return "tree";
    if (B.panel_id !== null && title === `panel ${B.panel_id}`) return "bottom";
    // 老核心/无 title 时用几何兜底：底部 dock 全宽矮条，侧栏是全高窄列。
    if (focused.kind === "PluginPanel" && focused.area) {
      const vp = helix.viewport ? helix.viewport() : null;
      if (vp && focused.area.w >= Math.floor(vp[0] * 0.75)) return "bottom";
      if (vp && focused.area.h >= Math.floor(vp[1] * 0.75)) return "tree";
    }
    return null;
  } catch (e) {
    return undefined;
  }
}

function apply_layout_keep_focus(auto) {
  const actual = focused_dapui_where();
  // C-w 聚焦 dapui 不经过 note_focus ⇒ FOCUS.where 可能是旧值；
  // 有真实 pane 快照时以它为准（null = 焦点确实在编辑器）。
  const keep = actual === undefined ? FOCUS.where : actual;
  const opened = apply_layout(auto);
  if (!opened) return false;
  if (keep === "tree" && T.panel_id !== null) {
    helix.pane.focus_panel(T.panel_id);
    note_focus("tree");
  } else if (keep === "bottom" && B.panel_id !== null) {
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
  } else if (cfg().focus_on_auto_open !== true) {
    focus_editor();
  }
  return true;
}


    return {
      layout_name,
      layout_save,
      layout_load,
      bottom_page_cfg,
      has_session,
      in_debug_workspace,
      apply_layout,
      apply_layout_keep_focus,
    };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
