// dapui/lib/bottom-format.js —— 底部面板的纯文本/列宽/断点行格式化。
(function () {
  function create({ B, helix, bool_opt, bp_parts, bp_key, theme_style }) {
/** Output 一行的显示文本（可选时间戳前缀）。 */
function output_line_text(e) {
  if (!e) return "";
  if (!bool_opt("output_timestamps", false)) return String(e.text || "");
  try {
    const d = new Date(e.ts || Date.now());
    const p = (n) => String(n).padStart(2, "0");
    return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())} ${e.text || ""}`;
  } catch (err) {
    return String(e.text || "");
  }
}

function bp_spans(b, cols, selected) {
  const p = bp_parts(b);
  const disabled = b.enabled === false;
  const isFn = b.kind === "function";
  const disabled_style = theme_style("dap.breakpoint.disabled", "ui.virtual");
  const base = selected ? "ui.selection" : disabled ? disabled_style : null;
  const dim = selected ? "ui.selection" : "ui.virtual";
  const marked = B.bp_marks && B.bp_marks.has(bp_key(b));
  const spans = [
    {
      text: (marked ? "*" : " ") + p.mark + " ",
      style: selected
        ? "ui.selection"
        : disabled
          ? disabled_style
          : isFn
            ? "ui.text"
            : b.verified
              ? "ui.text"
              : "error",
    },
    { text: helix.text.pad(p.where, cols.where), style: base },
  ];
  if (p.cond) spans.push({ text: "  cond: " + helix.text.truncate(p.cond, cols.cond), style: dim });
  else if (p.log) spans.push({ text: "  log: " + helix.text.truncate(p.log, cols.log), style: dim });
  if (p.hit) spans.push({ text: "  hit: " + helix.text.truncate(p.hit, cols.hit), style: dim });
  if (p.note) spans.push({ text: "  !" + p.note, style: selected ? "ui.selection" : "error" });
  return spans;
}

function bp_columns(list, w) {
  let where = 0;
  let cond = 0;
  let log = 0;
  let hit = 0;
  for (const b of list) {
    const p = bp_parts(b);
    where = Math.max(where, helix.text.width(p.where));
    if (p.cond) cond = Math.max(cond, helix.text.width(p.cond));
    if (p.log) log = Math.max(log, helix.text.width(p.log));
    if (p.hit) hit = Math.max(hit, helix.text.width(p.hit));
  }
  const maxWhere = Math.max(12, Math.floor(w * 0.45));
  const room = Math.max(8, w - Math.min(where, maxWhere) - 12);
  return {
    where: Math.min(where, maxWhere),
    cond: Math.min(cond, room),
    log: Math.min(log, room),
    hit: Math.min(hit, room),
  };
}


    return { output_line_text, bp_spans, bp_columns };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
