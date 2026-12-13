// dapui/lib/tree-render.js —— 变量树面板渲染（纯绘制，靠 create 注入状态/文案/格式化）。
(function () {
  function create({
    T,
    helix,
    FOCUS,
    bool_opt,
    num,
    L,
    panel_box,
    compute_columns,
    tree_spans,
    selected_nodes,
    debug_paused,
    session_badge,
    locals_summary,
    active_session,
    theme_style,
  }) {
function render_tree(focus, ctx) {
  const { w, h } = panel_box(focus, ctx, num("panel_size", 40), 20);
  // 面板没焦点时不要把选中行画成亮底（否则整栏像一条彩色带，跟别处分不清）；
  // 焦点在面板里才用 `ui.selection`，同时**永远**加 `›` 记号 —— 单色终端也看得出选中。
  const focused = FOCUS.where === "tree";
  const session = active_session();
  const sessCount = (helix.dap.sessions() || []).length;
  const head = session_badge() + (sessCount > 1 ? L().sessions(sessCount) : "");
  const program = (session && session.program) || "";
  // 顶部摘要默认不显示（展开 Locals 就有同样信息）；要的话配 locals_summary = true
  const locals = bool_opt("locals_summary", false) ? locals_summary(6) : "";
  helix.draw.text(
    0,
    0,
    [
      // 徽标也用 `ui.text`：`ui.text.focus` 在很多主题里带 bg（整行一条色带）
      {
        text: ` ${session ? head : L().noSession}`,
        style: session
          ? session.state === "stopped"
            ? theme_style("dap.stopped", "ui.text")
            : theme_style("dap.running", "ui.text")
          : "ui.virtual",
      },
      // 被调试程序名（多会话时最有用）：暗色，跟在会话徽标后面
      ...(program ? [{ text: " · " + program, style: "ui.virtual" }] : []),
      ...(locals ? [{ text: "  │ " + locals, style: "ui.virtual" }] : []),
    ],
    { style: null },
  );
  // 可选列头（默认关：多占一行，小屏不值）。用与正文**同一套列宽**才对得上。
  const showHead = bool_opt("columns_header", false);
  if (showHead) {
    const hc = compute_columns(T.nodes, w);
    const t = L();
    helix.draw.text(
      0,
      1,
      [
        // 与变量行**逐列对齐**：缩进 + 名字列 + ` = ` + 值 + 两格 + 类型
        { text: " ".repeat(Math.max(2, hc.indent)), style: "ui.virtual" },
        { text: helix.text.pad(t.colName, hc.name), style: "ui.virtual" },
        { text: " = " + t.colValue, style: "ui.virtual" },
        ...(hc.type ? [{ text: "  " + t.colType, style: "ui.virtual" }] : []),
      ],
      { style: null },
    );
  }
  // 有焦点才画一行键位提示（没焦点时省下这一行给内容）
  const showFoot = focused && h > 6;
  const tree_h = Math.max(1, h - 1 - (showHead ? 1 : 0) - (showFoot ? 1 : 0));
  const tree_y0 = showHead ? 2 : 1;
  const total = T.nodes.length;
  let top = 0;
  if (total > tree_h) {
    top = Math.min(Math.max(0, T.cursor - Math.floor(tree_h / 2)), Math.max(0, total - tree_h));
  }
  const sel = T.nodes[T.cursor];
  const visible = T.nodes.slice(top, top + tree_h);
  const cols = compute_columns(visible, w);
  for (let i = 0; i < visible.length; i++) {
    const node = visible[i];
    const spans = tree_spans(node, cols, node === sel, focused);
    helix.draw.text(0, tree_y0 + i, spans, { style: null });
  }
  if (showFoot) {
    const n = T.multi ? selected_nodes().length : 0;
    const help = T.multi
      ? ` ${n} selected · j/k extend · a actions · V exit multi-select`
      : debug_paused()
        ? " n/s/o · a menu · ? keys · q close"
        : " j/k move · Tab sections · l/Enter expand · / filter · a actions · ? help · q close";
    helix.draw.text(0, h - 1, helix.text.truncate(help, w), { style: "ui.help" });
  }
  return helix.draw.done();
}


    return { render_tree };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
