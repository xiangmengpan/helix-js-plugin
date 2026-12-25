// commandline/plugin.js —— `:` 命令行的内置插件渲染层（核心默认 Prompt 的显式 override）。
//
// 架构（与 picker / which-key / statusline 同一模式）：
//   核心保持原生 `Prompt` 默认渲染与输入/补全/历史/doc/按键；
//   本插件只负责外观：`[plugins.commandline] renderer = "plugin"`（默认）注册
//   `prompt` 声明式模板，`renderer = "core"` 时不注册、回退核心原生；卸载/抛错同样回退。
// 只对 `:` 命令模式启用；`/` 搜索等仍走原生。

const STATE = { renderer_on: false };

let PLUGIN = null;

if (typeof definePlugin === "function") {
  PLUGIN = definePlugin({
    name: "commandline",
    deps: [],
    permissions: {},
    state: STATE,
    onUnload: (state) => {
      if (state.renderer_on) {
        guard(() => PLUGIN.setTemplate("prompt", null));
      }
      state.renderer_on = false;
    },
  });
}

function guard(fn, fallback) {
  try {
    return fn();
  } catch (e) {
    return fallback;
  }
}

function cfg() {
  return (PLUGIN && PLUGIN.config ? PLUGIN.config() : {}) || {};
}

function label_for(prefix) {
  if (prefix === ":") return "command";
  if (prefix === "/") return "search";
  return prefix || "command";
}

function hint_for(prefix) {
  return prefix === "/"
    ? "Enter search · Esc cancel"
    : "Tab complete · Enter run · Esc cancel";
}

function selected_doc(ctx, selected) {
  const list = Array.isArray(ctx.completions) ? ctx.completions : [];
  if (selected != null && list[selected] && list[selected].doc) {
    return String(list[selected].doc);
  }
  return ctx.doc ? String(ctx.doc) : "";
}

function spans_width(spans) {
  return (spans || []).reduce((n, s) => n + PLUGIN.textWidth(s.text || ""), 0);
}

function fit_spans(spans, width) {
  const out = [];
  let left = Math.max(0, width);
  for (const s of spans || []) {
    if (left <= 0) break;
    const text = PLUGIN.textTruncate(s.text, left);
    if (!text) continue;
    out.push({ text, style: s.style });
    left -= PLUGIN.textWidth(text);
  }
  return out;
}

function pad_spans(spans, width, style) {
  const gap = Math.max(0, width - spans_width(spans));
  if (gap <= 0) return spans;
  return spans.concat([{ text: " ".repeat(gap), style }]);
}

function split_at_col(text, col) {
  const chars = Array.from(String(text ?? ""));
  let used = 0;
  let idx = 0;
  while (idx < chars.length) {
    const w = PLUGIN.textWidth(chars[idx]);
    if (used + w > Math.max(0, col)) break;
    used += w;
    idx += 1;
  }
  return [chars.slice(0, idx).join(""), chars.slice(idx).join("")];
}

function completion_spans(item, selected, line_w) {
  const name = String(item.text || "");
  const name_style = selected ? "ui.text.focus" : item.style || "ui.text";
  let spans = [
    { text: " ", style: selected ? "ui.text.focus" : "ui.virtual" },
    { text: selected ? "▸ " : "  ", style: selected ? "ui.text.focus" : "ui.virtual" },
    { text: name, style: name_style },
  ];
  if (item.doc) {
    const used = spans_width(spans);
    const room = Math.max(0, line_w - used - 2);
    const d = PLUGIN.textTruncate(String(item.doc), room);
    if (d) {
      spans.push({ text: "  " + d, style: selected ? "ui.text.focus" : "ui.text.inactive" });
    }
  }
  return fit_spans(spans, line_w);
}

// Visible window of `text` that keeps the cursor inside `width` display columns.
function input_window(text, cursor, width) {
  const s = String(text ?? "");
  const total = PLUGIN.textWidth(s);
  if (width <= 0) return { text: "", offset: 0 };
  if (total <= width) return { text: s, offset: 0 };
  const cur = Math.max(0, Math.min(Number(cursor) || 0, total));
  const start = cur >= width ? cur - width + 1 : 0;
  let col = 0;
  let out = "";
  let outW = 0;
  for (const ch of Array.from(s)) {
    const w = PLUGIN.textWidth(ch);
    const next = col + w;
    if (next <= start) {
      col = next;
      continue;
    }
    if (outW + w > width) break;
    out += ch;
    outW += w;
    col = next;
  }
  return { text: out, offset: start };
}

function input_spans(line, cursor, suggestion, inner_w) {
  const prompt_w = Math.max(0, inner_w - 3);
  const spans = [
    { text: " ", style: "ui.virtual" },
    { text: "> ", style: "ui.virtual" },
  ];
  if (line === "" && suggestion) {
    spans.push({ text: "▏", style: "ui.selection" });
    const sug = PLUGIN.textTruncate(String(suggestion), prompt_w);
    if (sug) spans.push({ text: sug, style: "ui.text.inactive" });
    return spans;
  }
  const view = input_window(line, cursor, prompt_w);
  const visible = String(view.text || "");
  const rel = Math.max(0, Number(cursor || 0) - (view.offset || 0));
  const [before, after] = split_at_col(visible, rel);
  if (before) spans.push({ text: before, style: "ui.text" });
  spans.push({ text: "▏", style: "ui.selection" });
  if (after) spans.push({ text: after, style: "ui.text" });
  return spans;
}

function render(ctx) {
  const c = cfg();
  const w = Math.max(1, Number(ctx && ctx.width) || 1);
  const h = Math.max(1, Number(ctx && ctx.height) || 1);
  const prefix = String((ctx && ctx.prefix) || ":");
  const line = String((ctx && ctx.line) || "");
  const cursor = Math.max(0, Number(ctx && ctx.cursor) || 0);
  const completions = Array.isArray(ctx && ctx.completions) ? ctx.completions : [];
  const total = completions.length;
  const selected =
    typeof (ctx && ctx.selected) === "number" &&
    ctx.selected >= 0 &&
    ctx.selected < total
      ? ctx.selected
      : null;
  const doc = c.show_docs ? selected_doc(ctx, selected) : "";
  const doc_row = doc ? 1 : 0;

  const inner_w = Math.max(1, w - 4); // 左右各 1 格边距后的可用内容宽
  const line_w = inner_w + 1; // 含左 1 格边距、不含右 1 格边距的行宽
  const sep = total > 0 ? 1 : 0;
  const max_rows = Math.max(
    0,
    Math.min(Number(c.max_rows) || 8, total, h - 4 - doc_row - sep),
  );
  const rows = Math.max(0, max_rows);
  const box_h = 4 + rows + (rows > 0 ? 1 : 0) + doc_row; // 边框2 + 候选 + 分隔 + doc + 输入 + 底栏
  const box_y = Math.max(0, h - box_h);

  let start = 0;
  if (selected != null && selected >= rows && rows > 0) {
    start = Math.min(selected - rows + 1, Math.max(0, total - rows));
  }
  const visible = rows > 0 ? completions.slice(start, start + rows) : [];

  const children = [];
  for (let i = 0; i < visible.length; i++) {
    const is_sel = start + i === selected;
    let spans = completion_spans(visible[i] || {}, is_sel, line_w);
    // 选中行铺满边框内区（与 picker / 列表统一：整行 ui.text.focus）。
    if (is_sel) spans = pad_spans(spans, Math.max(1, w - 2), "ui.text.focus");
    children.push(PLUGIN.el("text", spans));
  }
  if (rows > 0) {
    children.push(PLUGIN.el("text", [{ text: "─".repeat(Math.max(1, w - 2)), style: "ui.virtual" }]));
  }
  if (doc_row) {
    children.push(
      PLUGIN.el("text", [
        { text: " ", style: "ui.text.inactive" },
        { text: PLUGIN.textTruncate(doc, inner_w), style: "ui.text.inactive" },
      ]),
    );
  }
  children.push(
    PLUGIN.el("text", input_spans(line, cursor, ctx && ctx.suggestion, inner_w)),
  );
  children.push(
    PLUGIN.el("text", [
      { text: " ", style: "ui.text.inactive" },
      { text: PLUGIN.textTruncate(hint_for(prefix), inner_w), style: "ui.text.inactive" },
    ]),
  );

  const box = PLUGIN.ui.box(children, {
    title: [
      {
        text:
          " " + prefix + " " + label_for(prefix) + (total ? " · " + total : "") + " ",
        style: "ui.text",
      },
    ],
    width: w,
    height: box_h,
  });
  if (box_y <= 0) return box;
  const lines = [];
  for (let i = 0; i < box_y; i++) lines.push(PLUGIN.ui.text("", null));
  lines.push(box);
  return PLUGIN.ui.col(lines, { gap: 0 });
}

if (PLUGIN) {
  const startCfg = cfg();
  if ((startCfg.renderer || "plugin") === "plugin") {
    STATE.renderer_on = guard(() => {
      PLUGIN.setTemplate("prompt", render);
      return true;
    }, false);
  }
}

// ============================ node 自检导出 ============================
// 只导出纯逻辑；engine 加载时 `module` 未定义。
if (typeof module !== "undefined" && module.exports) {
  module.exports = { label_for, hint_for };
}
