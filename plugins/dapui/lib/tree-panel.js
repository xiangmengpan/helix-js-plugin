// dapui/lib/tree-panel.js —— 右侧变量树面板的开/关/布局。
(function () {
  function create(deps) {
    const {
      T, helix, cfg, LAYOUT, AUTO, num, say, focus_editor, sync_debug_keys,
      load_roots, getRenderTree, getKeyTree, SCOPE, note_focus, setLastPanel,
    } = deps;
/** 右栏宽度：保留至少 60 列给编辑器；小屏自动收窄。 */
function tree_width() {
  const want = LAYOUT.panel_size || num("panel_size", 40);
  let vw = 120;
  try {
    const vp = helix.viewport ? helix.viewport() : null;
    if (vp && vp[0] > 0) vw = vp[0];
  } catch (e) {
    /* 拿不到视口就用默认 */
  }
  const maxByEditor = Math.max(20, vw - 60);
  return Math.max(20, Math.min(want, maxByEditor, Math.floor(vw * 0.45)));
}

/** 树面板位置：`right`（默认）/ `left`。 */
function tree_side() {
  const want = cfg().tree_side || "right";
  return want === "left" ? "left" : "right";
}

function open_tree(auto) {
  if (T.panel_id !== null) {
    sync_debug_keys();
    helix.pane.focus_panel(T.panel_id);
    note_focus("tree");
    return;
  }
  if (auto) AUTO.tree = true;
  // **先把焦点交给编辑器再开**：`open_panel` 是在**当前活动叶子**上分裂的，
  // 焦点若在底部面板/别处，右侧栏就会在"那半块区域"里开出来（只有半屏高、位置也不对）。
  // 让编辑器做锚点 ⇒ 右栏永远是"整块编辑区右边的全高列"。
  focus_editor();
  T.panel_id = helix.open_panel({
    side: tree_side(),
    size: tree_width(),
    // 绑键位作用域（B 阶段）：徽标 `DAPUI` + Esc 兜底（`esc: "blur"`）
    scope: SCOPE,
    // 注意：**不要**写 `rail: true`。rail 是"贴边全高轨道"，全局**只能有一条** ——
    // 注册新的会把旧的取掉（filetree 也是侧栏，两个一起用会互相驱逐）。
    // 面板打开后本身就是活动叶子 ⇒ 按键直达 `onKey`（`tests/test/window_rail.rs` 有断言）。
    render: getRenderTree(),
    onKey: getKeyTree(),
    focusable: true,
    onClose: () => {
      AUTO.tree = false;
      T.panel_id = null;
    },
  });
  last_panel = "tree";
  sync_debug_keys();
  load_roots();
}

function close_tree() {
  if (T.panel_id !== null) {
    helix.close_panel(T.panel_id);
    T.panel_id = null;
  }
}

function toggle_tree() {
  if (T.panel_id !== null) close_tree();
  else open_tree();
}

// ============================ 底部面板：REPL / Output ============================

/// REPL 历史持久化（`~/.cache/helix/dapui-repl-history`，最多 200 条）。
/// 监视表达式持久化：实现见 `lib/persist.js`（按工作区，第一次建树时懒加载）。

    return { tree_width, tree_side, open_tree, close_tree, toggle_tree };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
