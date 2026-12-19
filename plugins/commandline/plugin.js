// commandline/plugin.js —— `:` 命令行的默认插件渲染层。
//
// 架构（与 picker / which-key 同一模式）：
//   核心算输入/补全/选中/doc/历史建议
//   → helix.set_prompt_render(fn)
//   → 本插件画底部圆角浮层（标题/候选/doc/输入/提示）
//
// 核心没有注册渲染器、插件抛错、或卸载后 ⇒ 自动回退原生 `Prompt`。
// 只对 `:` 命令模式启用；`/` 搜索等仍走原生。

let renderer_on = false;

helix.plugin("commandline", {
  deps: [],
  version: "0.1",
  schema_version: 2,
  onUnload: () => {
    if (renderer_on) guard(() => helix.set_prompt_render(null));
    renderer_on = false;
  },
});

helix.define_config("commandline", {
  max_rows: { type: "number", default: 8, doc: "Maximum number of completion rows." },
  show_docs: { type: "boolean", default: true, doc: "Show the first-line doc for commands/completions." },
});

function guard(fn, fallback) {
  try {
    return fn();
  } catch (e) {
    return fallback;
  }
}

function cfg() {
  return Object.assign(
    { max_rows: 8, show_docs: true },
    (helix.get_config && helix.get_config("commandline")) || {},
  );
}

function dw(s) {
  return helix.text && helix.text.width
    ? helix.text.width(String(s))
    : String(s).length;
}

function cut(s, width) {
  const w = Math.max(0, Number(width) || 0);
  return helix.text && helix.text.truncate
    ? helix.text.truncate(String(s), w)
    : String(s).slice(0, w);
}

/** 取尾部，最多 width 显示列；返回可见文本和左侧丢掉的列数。 */
function tail_fit(s, width) {
  const chars = Array.from(String(s));
  let total = 0;
  for (const ch of chars) total += dw(ch);
  let drop = Math.max(0, total - Math.max(0, width));
  let offset = 0;
  let start = 0;
  while (start < chars.length && offset < drop) {
    offset += dw(chars[start]);
    start++;
  }
  return { text: chars.slice(start).join(""), offset };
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

  // 输入行固定占 1 行；底部提示画在底边框上，不额外占行。
  // box_h = 2 边框 + rows 候选 + sep + doc + 1 输入
  const sep = total > 0 ? 1 : 0;
  const max_rows = Math.max(0, Math.min(Number(c.max_rows) || 8, total, h - 3 - doc_row - sep));
  const rows = Math.max(0, max_rows);
  const box_h = 2 + rows + (rows > 0 ? 1 : 0) + doc_row + 1;
  const box_y = h - box_h;

  helix.draw.rect(0, box_y, w, box_h, {
    border: "round",
    title: [
      {
        text: " " + prefix + " " + label_for(prefix) + (total ? " · " + total : "") + " ",
        style: "ui.text",
      },
    ],
    style: "ui.virtual",
    fill: "ui.background",
  });

  const inner_w = Math.max(1, w - 4);
  const top = box_y + 1;

  // 候选窗口：围绕 selected，单列。
  let start = 0;
  if (selected != null && selected >= rows && rows > 0) {
    start = Math.min(selected - rows + 1, Math.max(0, total - rows));
  }
  const visible = rows > 0 ? completions.slice(start, start + rows) : [];
  for (let i = 0; i < visible.length; i++) {
    const item = visible[i] || {};
    const y = top + i;
    const is_sel = start + i === selected;
    if (is_sel) {
      helix.draw.fill(1, y, Math.max(1, w - 2), 1, { style: "ui.text.focus" });
    }
    const name = String(item.text || "");
    const name_style = is_sel ? "ui.text.focus" : item.style || "ui.text";
    const spans = [
      { text: is_sel ? "▸ " : "  ", style: is_sel ? "ui.text.focus" : "ui.virtual" },
      { text: name, style: name_style },
    ];
    if (item.doc) {
      const used = 2 + dw(name);
      const room = Math.max(0, inner_w - used - 2);
      const d = cut(String(item.doc), room);
      if (d) {
        spans.push({
          text: "  " + d,
          style: is_sel ? "ui.text.focus" : "ui.text.inactive",
        });
      }
    }
    helix.draw.text(2, y, spans, { maxWidth: inner_w + 1 });
  }

  let y = top + rows;
  if (rows > 0) {
    helix.draw.hline(1, y, Math.max(0, w - 2), { style: "ui.virtual" });
    y += 1;
  }
  if (doc_row) {
    helix.draw.text(2, y, cut(doc, inner_w), {
      style: "ui.text.inactive",
      maxWidth: inner_w,
    });
    y += 1;
  }

  // 输入行 = 最后一个内区行。
  const input_y = box_y + box_h - 2;
  const prompt_w = Math.max(0, inner_w - 3); // "> " + 1 列光标
  const view = tail_fit(line, prompt_w);
  helix.draw.text(
    2,
    input_y,
    [
      { text: "> ", style: "ui.virtual" },
      { text: view.text, style: "ui.text" },
    ],
    { maxWidth: inner_w + 1 },
  );

  if (line === "" && ctx && ctx.suggestion) {
    helix.draw.text(4, input_y, cut(String(ctx.suggestion), prompt_w), {
      style: "ui.text.inactive",
      maxWidth: Math.max(1, inner_w - 3),
    });
  }

  const cursor_x = Math.max(
    2,
    Math.min(4 + Math.max(0, cursor - view.offset), Math.max(2, w - 3)),
  );
  helix.draw.text(cursor_x, input_y, "▏", {
    style: "ui.text.focus",
    maxWidth: 1,
  });

  // 底部提示画在底边框上（覆盖中间的 ─），左右角保留。
  helix.draw.text(2, box_y + box_h - 1, hint_for(prefix), {
    style: "ui.text.inactive",
    maxWidth: Math.max(0, w - 4),
  });

  return helix.draw.done();
}

if (helix.set_prompt_render) {
  renderer_on = guard(() => {
    helix.set_prompt_render(render);
    return true;
  }, false);
}

// ============================ node 自检导出 ============================
if (typeof module !== "undefined" && module.exports) {
  module.exports = { tail_fit, label_for, hint_for };
}
