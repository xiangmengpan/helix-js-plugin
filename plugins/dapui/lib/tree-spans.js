// dapui/lib/tree-spans.js —— 变量树单行富文本（缩进/名字/值/类型）。
(function () {
  function create({ T, helix, bool_opt, fit_value, trim_value }) {
/** 一行 = 若干段样式（缩进/名字/`= 值`/右列），这样才能按列对齐。 */
function tree_spans(node, cols, selected, focused) {
  // 注意：**不用 `ui.text.focus`** —— 很多主题给这个 scope 配了 `bg`
  // （实测用户主题是 323843，于是"帧/作用域"每行背后都有一条色带，跟选中行撞色）。
  // 层级只靠 `▾/▸` 记号 + 暗色右列表达。
  const style = selected
    ? focused
      ? "ui.selection"
      : "ui.text"
    : node.error
      ? "error"
      : node.kind === "note"
        ? "ui.virtual"
        : "ui.text";
  // 每层 2 格，最多展开 6 层；更深只留一个竖线提示，避免窄面板把名字挤没。
  const depth = Math.max(0, Math.min(node.depth || 0, 6));
  const indent = " ".repeat(depth * 2);
  const deep = (node.depth || 0) > 6 ? "┆" : "";
  const mark = node.expandable ? (node.expanded ? "▾ " : "▸ ") : "  ";
  // 选中记号 `›` / 多选 `•` 占折叠符左边的一列（所有行都留出来，避免整体右移）
  const multi_sel = T.multi && T.multi.selected.has(node.id);
  const caret = selected ? "›" : multi_sel ? "•" : " ";
  // 记号在最左（固定列），后面才是缩进 —— 选中行一眼能看到，且不挤名字
  const spans = [{ text: `${caret}${indent}${deep}${mark}`, style: "ui.virtual" }];

  const label = String(node.label || "");
  const isVar = node.kind === "var";
  if (node.is_watch) {
    // 监视：`表达式 = 值`，表达式按剩余宽度截断（不进名字列，免得整栏被一条长表达式撑开）
    const used = spans.reduce((n, sp) => n + helix.text.width(sp.text), 0);
    const exprRoom = Math.max(10, Math.min(helix.text.width(label), Math.floor(cols.w * 0.45)));
    spans.push({ text: helix.text.truncate(label, exprRoom), style });
    spans.push({ text: " = ", style: "ui.virtual" });
    spans.push({ text: fit_value(String(node.value || "?"), Math.max(6, cols.value)), style });
    if (node.hint) spans.push({ text: "  " + helix.text.truncate(node.hint, cols.right || 24), style: "ui.virtual" });
    if (node.loading) spans.push({ text: " …", style: "ui.virtual" });
    return spans;
  }
  if (node.value) {
    // 变量：默认**名字后一空格**（`a = 2`）；要按列对齐再开 `align_columns`
    const nameW = bool_opt("align_columns", false) ? cols.name : 0;
    spans.push({
      text: nameW ? helix.text.pad(helix.text.truncate(label, nameW), nameW) : helix.text.truncate(label, Math.max(4, cols.name + 8)),
      style,
    });
    spans.push({ text: " = ", style: "ui.virtual" });
    spans.push({ text: fit_value(trim_value(node.value, node.raw_type || node.type), cols.value), style });
  } else {
    // 帧/分组/说明：名字后面留两格，右列再补
    spans.push({ text: label + (node.hint ? "  " : ""), style });
  }
  if (isVar) {
    // 变量：类型**紧跟值**（留两格）—— 右对齐会在宽栏里拉出很长的空白。
    // 类型按剩余宽度截断（否则会被面板右边裁掉，看起来像"类型只有一半"）
    if (node.type) {
      const ty = String(node.type);
      // 放得下就整段显示；放不下就**整段省略**（截一半的类型比没有更误导）
      if (cols.type && helix.text.width(ty) <= cols.type) {
        spans.push({ text: "  " + ty, style: "ui.virtual" });
      }
    }
  } else {
    // 帧/说明：位置/提示**右对齐**到面板右边（看起来像一列）
    const rightText = helix.text.truncate(String(node.hint || ""), Math.max(4, cols.right || 12));
    if (rightText) {
      const used = spans.reduce((n, sp) => n + helix.text.width(sp.text), 0);
      const gap = Math.max(1, cols.w - used - helix.text.width(rightText));
      spans.push({ text: " ".repeat(gap), style: "ui.virtual" });
      spans.push({ text: rightText, style: "ui.virtual" });
    }
  }
  if (node.loading) spans.push({ text: " …", style: "ui.virtual" });
  return spans;
}


    return { tree_spans };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
