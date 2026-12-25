// picker/plugin.js —— 内置 picker 的统一渲染层（核心原生 picker 的显式 override）。
//
// 架构（与 commandline / statusline / which-key 同一模式）：
//   核心保留原生 picker 默认渲染作为回退，并算 picker 状态（匹配/分页/预览/键位）
//   → `[plugins.picker] renderer = "plugin"`（默认）注册 `picker` 声明式模板
//   → 本插件用共享 `plugin.ui.box` 基线画整个 picker（圆角浮层/标题/查询行/列表/滚动条/底栏）
//   → `renderer = "core"`、卸载、抛错或返回空 ⇒ 自动回退核心原生 picker。
//
// 同时合并旧 picker-ui / examples/picker.js 的源定义：
//   files / buffers / grep / symbols / changes
// 命令保留 :pick · :pick-files · :pick-buffers · :pick-grep · :pick-symbols ·
// :pick-changes · :pick-diag。默认键位仍走核心命令；本插件源是可选入口。

const STATE = {
  renderer_on: false,
  open_count: 0,
  last_source: "",
  last_count: 0,
  buffer_items: [],
};

let PLUGIN = null;
if (typeof definePlugin === "function") {
  PLUGIN = definePlugin({
    name: "picker",
    deps: [],
    permissions: { process: true, fs_read: true },
    state: STATE,
    onUnload: (state) => {
      if (state.renderer_on) {
        guard(() =>
          PLUGIN.setTemplate("picker", null),
        );
      }
      state.renderer_on = false;
    },
    commands: {
      pick: {
        run: () => {
          const a = PLUGIN.commandArgs();
          open_source(String((a && a[0]) || "").trim() || "files");
        },
      },
      "pick-files": { run: () => open_source("files") },
      "pick-buffers": { run: () => open_source("buffers") },
      "pick-grep": { run: () => open_source("grep") },
      "pick-symbols": { run: () => open_source("symbols") },
      "pick-changes": { run: () => open_source("changes") },
      "picker-files": { run: () => open_source("files") },
      "picker-buffers": { run: () => open_source("buffers") },
      "picker-grep": { run: () => open_source("grep") },
      "picker-symbols": { run: () => open_source("symbols") },
      "picker-changes": { run: () => open_source("changes") },
      "pick-diag": {
        run: () => {
          say(
            "pick-diag: renderer=" +
              (STATE.renderer_on ? "on" : "off") +
              " sources=" +
              SOURCE_NAMES.join(",") +
              " opens=" +
              STATE.open_count +
              " last=" +
              (STATE.last_source || "-") +
              " all=" +
              STATE.last_count
          );
        },
      },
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
function say(msg) {
  guard(() => PLUGIN.echo(msg));
}
// ── 路径：存绝对、看相对 ────────────────────────────────────────────────
function cwd_now() {
  return guard(() => String(PLUGIN.cwd() || "").replace(/\/$/, ""), "");
}
function to_abs(p, prefix) {
  const s = String(p).replace(/^\.\//, "");
  const is_abs =
    s.startsWith("/") || /^[A-Za-z]:[\\/]/.test(s) || s.startsWith("\\\\");
  if (is_abs) return s;
  if (!prefix) return s;
  return PLUGIN.path.join(prefix, s);
}
let cwd_view = "";
function refresh_cwd_view() {
  cwd_view = cwd_now();
}
function view(p) {
  const s = String(p);
  if (cwd_view && s.startsWith(cwd_view + "/")) return s.slice(cwd_view.length + 1);
  return s.replace(/^\.\//, "");
}
function files_only(entries) {
  return (Array.isArray(entries) ? entries : []).filter(
    (e) => typeof e === "string" || !e || !e.is_dir
  );
}
function normalize(entries, prefix) {
  const base = prefix === undefined ? cwd_now() : prefix;
  return (Array.isArray(entries) ? entries : [])
    .map((x) => (typeof x === "string" ? x : x && (x.path || x.name) ? x.path || x.name : null))
    .filter((x) => typeof x === "string" && x.length > 0)
    .map((x) => to_abs(x, base));
}

// ── 渲染 ──────────────────────────────────────────────────────────────────
function path_spans(path) {
  const s = String(path || "");
  const i = Math.max(s.lastIndexOf("/"), s.lastIndexOf("\\"));
  if (i < 0) return [{ text: s, style: "ui.text" }];
  return [
    { text: s.slice(0, i + 1), style: "ui.text.directory" },
    { text: s.slice(i + 1), style: "ui.text" },
  ];
}

function split_name_dir(cell) {
  const s = String(cell || "");
  const i = s.indexOf("  ");
  if (i < 0) return [s, ""];
  return [s.slice(0, i), s.slice(i + 2)];
}

function severity_style(sev) {
  switch (String(sev).toUpperCase()) {
    case "ERROR":
      return "error";
    case "WARN":
      return "warning";
    case "INFO":
      return "info";
    case "HINT":
      return "hint";
    default:
      return "ui.text";
  }
}

function status_style(ch) {
  switch (String(ch).trim()) {
    case "~":
      return "diff.delta";
    case "+":
      return "diff.plus";
    case "-":
      return "diff.minus";
    case "→":
    case ">":
      return "diff.delta.moved";
    case "!":
    case "x":
      return "diff.delta.conflict";
    default:
      return "ui.text";
  }
}

function generic_cell_spans(cell) {
  return [{ text: String(cell || ""), style: "ui.text" }];
}

function cell_spans(title, cells) {
  const t = String(title || "").toLowerCase();
  const c = (i) => String((cells && cells[i]) || "");

  if (t === "files" || t === "explorer" || t === "buffers") {
    let [name, dir] = split_name_dir(c(0));
    if (!dir && name) {
      // 插件源 files 的 cells 是完整相对路径（过滤用）；显示时改成文件名优先。
      const s = name;
      const i = Math.max(s.lastIndexOf("/"), s.lastIndexOf("\\"));
      if (i >= 0 && i < s.length - 1) {
        name = s.slice(i + 1);
        dir = s.slice(0, i + 1);
      }
    }
    const out = [{ text: name, style: "ui.text" }];
    if (dir) out.push({ text: "  " + dir, style: "ui.text.directory" });
    return [out];
  }

  if (t === "jumplist") {
    const [name, dir] = split_name_dir(c(0));
    const out = [{ text: name, style: "ui.text" }];
    if (dir) out.push({ text: "  " + dir, style: "ui.text.directory" });
    if (c(1)) out.push({ text: "  " + c(1), style: "ui.virtual" });
    return [out];
  }

  if (t === "changes") {
    let raw = c(0).trim() || "?";
    let path = c(1);
    if (!path) {
      const sp = c(0).indexOf("  ");
      if (sp >= 0) {
        raw = c(0).slice(0, sp).trim();
        path = c(0).slice(sp + 2);
      }
    }
    const glyph = raw || "?";
    const out = [{ text: glyph, style: status_style(glyph) }];
    if (path) {
      out.push({ text: "  " });
      out.push(...path_spans(path));
    }
    return [out];
  }

  if (t === "diagnostics" || t === "workspace diagnostics") {
    const workspace = t.includes("workspace");
    const sev = c(0);
    const path = workspace ? c(1) : "";
    const msg = workspace ? c(2) : c(1);
    const src = workspace ? c(3) : c(2);
    const code = workspace ? c(4) : c(3);
    const out = [{ text: sev, style: severity_style(sev) }];
    if (path) {
      out.push({ text: "  " });
      out.push(...path_spans(path));
    }
    if (msg) out.push({ text: "  " + msg, style: "ui.text" });
    if (src || code) {
      const tag = src + (code ? (src ? "(" : "") + code + (src ? ")" : "") : "");
      if (tag) out.push({ text: "  [" + tag + "]", style: "ui.virtual" });
    }
    return [out];
  }

  if (t === "symbols" || t === "workspace symbols" || t === "tags" || t === "workspace tags") {
    if ((cells || []).length === 1) {
      const [name, kind] = split_name_dir(c(0));
      const out = [{ text: name, style: "ui.text" }];
      if (kind) out.push({ text: "  " + kind, style: "ui.virtual" });
      return [out];
    }
    const kind = c(0);
    const name = c(1);
    const container = c(2);
    const path = c(3);
    const out = [];
    if (kind) out.push({ text: kind, style: "ui.virtual" });
    if (name) out.push({ text: (out.length ? "  " : "") + name, style: "ui.text" });
    if (container) out.push({ text: "  " + container, style: "ui.virtual" });
    if (path) {
      out.push({ text: "  " });
      out.push(...path_spans(path));
    }
    return [out];
  }

  if (t === "commands") {
    const out = [{ text: c(0), style: "ui.text" }];
    if (c(1)) out.push({ text: "  " + c(1), style: "ui.virtual" });
    if (c(2)) out.push({ text: "  " + c(2), style: "ui.virtual" });
    return [out];
  }

  if (t === "search") {
    return [[...path_spans(c(0)), { text: "  " + c(1), style: "ui.virtual" }]];
  }

  if (t === "grep") {
    const raw = c(0);
    const m = /^(.*?):(\d+):\s?(.*)$/.exec(raw);
    if (!m) return [[...path_spans(raw)]];
    const out = [...path_spans(m[1]), { text: ":" + m[2], style: "ui.virtual" }];
    if (m[3]) out.push({ text: "  " + m[3], style: "ui.virtual" });
    return [out];
  }

  if (t === "locations") {
    return [path_spans(c(0))];
  }

  // 通用：第一列正常，其余弱化
  const out = [];
  for (let i = 0; i < (cells || []).length; i++) {
    if (!c(i)) continue;
    if (out.length) out.push({ text: "  " });
    out.push({ text: c(i), style: i === 0 ? "ui.text" : "ui.virtual" });
  }
  return [out];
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

function spans_width(spans) {
  return (spans || []).reduce((n, s) => n + PLUGIN.textWidth(s.text || ""), 0);
}

function join_cell_spans(per_cell) {
  const out = [];
  for (let i = 0; i < per_cell.length; i++) {
    if (i) out.push({ text: "  ", style: "ui.virtual" });
    out.push(...per_cell[i]);
  }
  return out;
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

function pad_spans(spans, width, style) {
  const gap = Math.max(0, width - spans_width(spans));
  if (gap <= 0) return spans;
  return spans.concat([{ text: " ".repeat(gap), style }]);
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

function prompt_spans(prompt, prompt_cursor, list_w, style) {
  const s = style || {};
  const promptStyle = s.prompt || "ui.virtual";
  const queryStyle = s.query || "ui.text";
  const cursorStyle = s.cursor || "ui.selection";
  const prompt_w = Math.max(0, list_w - 3);
  const view = input_window(prompt, prompt_cursor, prompt_w);
  const visible = String(view.text || "");
  const rel = Math.max(0, Number(prompt_cursor || 0) - (view.offset || 0));
  const [before, after] = split_at_col(visible, rel);
  const spans = [
    { text: " ", style: promptStyle },
    { text: "> ", style: promptStyle },
  ];
  if (before) spans.push({ text: before, style: queryStyle });
  spans.push({ text: "▏", style: cursorStyle });
  if (after) spans.push({ text: after, style: queryStyle });
  return spans;
}

function list_row_spans(title, cells, selected, content_w) {
  const content = fit_spans(join_cell_spans(cell_spans(title, cells)), content_w);
  const marker = selected ? "▸ " : "  ";
  if (selected) {
    return [
      { text: " ", style: "ui.text.focus" },
      { text: marker, style: "ui.text.focus" },
      ...content.map((s) => ({ text: s.text, style: "ui.text.focus" })),
    ];
  }
  return [
    { text: " ", style: "ui.virtual" },
    { text: marker, style: "ui.virtual" },
    ...content,
  ];
}

function render_picker(ctx) {
  if (ctx && ctx.kind === "ibuffer") return render_ibuffer(ctx);
  const w = Math.max(1, Number(ctx && ctx.width) || 1);
  const h = Math.max(1, Number(ctx && ctx.height) || 1);
  const title = String((ctx && ctx.title) || "");
  const rows = Array.isArray(ctx && ctx.rows) ? ctx.rows : [];
  const matched = Number(ctx && ctx.matched) || 0;
  const total = Number(ctx && ctx.total) || 0;
  const cursor = Number(ctx && ctx.cursor) || 0;
  const offset = Number(ctx && ctx.offset) || 0;
  const list_h = Math.max(0, h - 5);
  const inner_w = Math.max(1, w - 2);
  const list_w = Math.max(1, w - 4);
  const content_w = Math.max(0, inner_w - 4);
  const selected = cursor - offset;

  const scroll = matched > list_h && list_h > 0;
  const max_scroll = Math.max(1, matched - list_h);
  const thumb = Math.min(list_h - 1, Math.round((offset / max_scroll) * (list_h - 1)));

  const children = [];
  children.push(PLUGIN.el("text", prompt_spans(ctx && ctx.query, ctx && ctx.prompt_cursor, list_w)));
  children.push(PLUGIN.el("text", [{ text: "─".repeat(inner_w), style: "ui.virtual" }]));

  const visible_rows = Math.min(rows.length, list_h);
  if (visible_rows === 0) {
    const msg = ctx && ctx.running ? "loading …" : "no matches";
    children.push(
      PLUGIN.el("text", [
        { text: " ", style: "ui.virtual" },
        { text: "  " + msg, style: "ui.virtual" },
      ]),
    );
    for (let i = 1; i < list_h; i++) children.push(PLUGIN.ui.text("", null));
  } else {
    for (let i = 0; i < visible_rows; i++) {
      const is_sel = i === selected;
      let spans = list_row_spans(title, rows[i], is_sel, content_w);
      const target = is_sel ? (scroll ? inner_w - 1 : inner_w) : scroll ? inner_w - 1 : 0;
      if (is_sel) spans = pad_spans(spans, target, "ui.text.focus");
      else if (target > 0) spans = pad_spans(spans, target, "ui.virtual");
      if (scroll) {
        const ch = i === thumb ? "█" : "│";
        const style = i === thumb ? "ui.text" : "ui.virtual";
        children.push(
          PLUGIN.ui.row([PLUGIN.el("text", spans), PLUGIN.el("text", [{ text: ch, style }])], {
            gap: 0,
          }),
        );
      } else {
        children.push(PLUGIN.el("text", spans));
      }
    }
    for (let i = visible_rows; i < list_h; i++) {
      if (scroll) {
        children.push(
          PLUGIN.ui.row(
            [
              PLUGIN.el("text", [
                { text: " ".repeat(Math.max(1, inner_w - 1)), style: "ui.virtual" },
              ]),
              PLUGIN.el("text", [{ text: "│", style: "ui.virtual" }]),
            ],
            { gap: 0 },
          ),
        );
      } else {
        children.push(PLUGIN.ui.text("", null));
      }
    }
  }

  const count = (ctx && ctx.running ? "running " : "") + matched + "/" + total;
  const preview = !!(ctx && ctx.preview);
  const room = Math.max(1, inner_w - 1);
  let footer = "[" + count + "]  ↑↓ move · Enter open · Esc close";
  if (preview) footer += " · C-e/C-y scroll · C-t preview";
  if (PLUGIN.textWidth(footer) > room) {
    footer = "[" + count + "]  ↑↓ · Enter · Esc";
    if (preview) footer += " · C-e/C-y · C-t";
  }
  if (PLUGIN.textWidth(footer) > room) footer = "[" + count + "]";
  children.push(
    PLUGIN.el("text", [
      { text: " ", style: "ui.text.inactive" },
      { text: PLUGIN.textTruncate(footer, room), style: "ui.text.inactive" },
    ]),
  );

  return PLUGIN.ui.box(children, {
    title: [{ text: " picker" + (title ? " · " + title : "") + " ", style: "ui.text" }],
    width: w,
    height: h,
  });
}

// ── ibuffer 渲染（复用 picker 模板与 UI 基线，样式角色可由配置覆盖） ──────
const IBUFFER_STYLE_DEFAULTS = {
  title: "ui.text",
  prompt: "ui.virtual",
  query: "ui.text",
  cursor: "ui.selection",
  separator: "ui.background.separator",
  header: "ui.picker.header",
  group: "ui.picker.header",
  item: "ui.text",
  selected: "ui.text.focus",
  marked: "special",
  current: "ui.text",
  hidden: "ui.text.inactive",
  modified: "diff.delta",
  footer: "ui.text.inactive",
  hint: "ui.text.inactive",
};

function ibuffer_styles() {
  const out = Object.assign({}, IBUFFER_STYLE_DEFAULTS);
  const cfg = guard(() => PLUGIN.config() || {}, {});
  const table = cfg && typeof cfg === "object" && cfg.ibuffer && cfg.ibuffer.styles;
  if (table && typeof table === "object") {
    for (const role of Object.keys(out)) {
      const value = table[role];
      if (typeof value === "string" && value.trim()) out[role] = value.trim();
    }
  }
  return out;
}

function trim_width(text, width) {
  const s = String(text ?? "");
  const limit = Math.max(0, Number(width) || 0);
  if (PLUGIN.textWidth(s) <= limit) return s;
  return PLUGIN.textTruncate(s, limit);
}

function render_ibuffer(ctx) {
  const st = ibuffer_styles();
  const w = Math.max(1, Number(ctx && ctx.width) || 1);
  const h = Math.max(1, Number(ctx && ctx.height) || 1);
  const title = String((ctx && ctx.title) || "ibuffer");
  const rows = Array.isArray(ctx && ctx.rows) ? ctx.rows : [];
  const metas = Array.isArray(ctx && ctx.rows_meta) ? ctx.rows_meta : [];
  const columns = Array.isArray(ctx && ctx.columns) ? ctx.columns : [];
  const matched = Number(ctx && ctx.matched) || 0;
  const total = Number(ctx && ctx.total) || 0;
  const offset = Number(ctx && ctx.offset) || 0;
  const footerLeft = String((ctx && ctx.footer_left) || "");
  const hints = Array.isArray(ctx && ctx.hints) ? ctx.hints : [];
  const inner_w = Math.max(1, w - 2);
  const list_w = Math.max(1, w - 4);
  // border(2) + prompt(1) + separator(1) + column header(1) + footer(1)
  const list_h = Math.max(0, h - 6);

  const marker_w = 2;
  const kind_w = Math.max(6, Math.min(9, Math.floor(inner_w / 5)));
  const name_w = Math.min(
    Math.max(12, Math.floor((inner_w * 30) / 100)),
    Math.max(1, inner_w - (marker_w + kind_w + 6)),
  );
  const info_w = Math.max(4, inner_w - (marker_w + name_w + kind_w + 5));

  const children = [];
  children.push(
    PLUGIN.el("text", prompt_spans(ctx && ctx.query, ctx && ctx.prompt_cursor, list_w, st)),
  );
  children.push(PLUGIN.el("text", [{ text: "─".repeat(inner_w), style: st.separator }]));

  let header = [{ text: " ".repeat(1 + marker_w), style: st.header }];
  const colTexts = columns.length > 0 ? columns : ["Name", "Kind", "Path / Title"];
  const colWidths = [name_w, kind_w, info_w];
  colTexts.forEach((col, index) => {
    const width = colWidths[Math.min(index, colWidths.length - 1)];
    header.push({
      text: PLUGIN.textPad(trim_width(col, width), width),
      style: st.header,
    });
    if (index < colTexts.length - 1) header.push({ text: " ", style: st.header });
  });
  header = pad_spans(fit_spans(header, inner_w), inner_w, st.header);
  children.push(PLUGIN.el("text", header));

  const visibleRows = rows.slice(0, Math.max(0, list_h));
  let itemRows = 0;
  for (let i = 0; i < visibleRows.length; i++) {
    const meta = metas[i] || {};
    if (meta.kind !== "group") itemRows += 1;
  }
  const scroll = offset > 0 || matched > itemRows;
  const targetW = scroll ? Math.max(1, inner_w - 1) : inner_w;
  const maxScroll = Math.max(1, matched - list_h);
  const thumb =
    list_h > 0 ? Math.min(list_h - 1, Math.round((offset / maxScroll) * (list_h - 1))) : 0;

  if (visibleRows.length === 0) {
    const msg = total > 0 && matched === 0 ? "no matches" : "no items";
    children.push(PLUGIN.el("text", [{ text: " " + msg, style: st.footer }]));
    for (let i = 1; i < list_h; i++) children.push(PLUGIN.ui.text("", null));
  } else {
    for (let i = 0; i < visibleRows.length; i++) {
      const cells = Array.isArray(visibleRows[i]) ? visibleRows[i] : [];
      const meta = Object.assign({ kind: "item" }, metas[i] || {});
      if (meta.kind === "group") {
        const label = String(cells[0] || meta.group || "");
        const spans = pad_spans(
          fit_spans(
            [
              { text: " ", style: st.group },
              { text: trim_width(label, Math.max(1, inner_w - 2)), style: st.group },
            ],
            targetW,
          ),
          targetW,
          st.group,
        );
        if (scroll) {
          const ch = i === thumb ? "█" : "│";
          children.push(
            PLUGIN.ui.row(
              [
                PLUGIN.el("text", spans),
                PLUGIN.el("text", [{ text: ch, style: ch === "█" ? st.item : st.footer }]),
              ],
              { gap: 0 },
            ),
          );
        } else {
          children.push(PLUGIN.el("text", spans));
        }
        continue;
      }
      const selected = !!meta.selected;
      const styleFor = (role) => (selected ? st.selected : role);
      let marker = " ";
      let markerRole = st.item;
      if (meta.marked) {
        marker = "*";
        markerRole = st.marked;
      } else if (meta.current || meta.visible) {
        marker = "▸";
        markerRole = st.current;
      } else if (String(cells[1] || "").toLowerCase() !== "buffer") {
        marker = "◌";
        markerRole = st.hidden;
      }
      const spans = [
        { text: " ", style: styleFor(st.item) },
        {
          text: marker + " ".repeat(Math.max(0, marker_w - 1)),
          style: styleFor(markerRole),
        },
      ];
      const name = String(cells[0] || "");
      const modified = !!meta.modified;
      const nameBudget = Math.max(0, name_w - (modified ? 2 : 0));
      const shownName = trim_width(name, nameBudget);
      spans.push({
        text: PLUGIN.textPad(shownName, nameBudget),
        style: styleFor(st.item),
      });
      if (modified) spans.push({ text: " ●", style: styleFor(st.modified) });
      spans.push({ text: " ", style: styleFor(st.item) });
      spans.push({
        text: PLUGIN.textPad(trim_width(cells[1] || "", kind_w), kind_w),
        style: styleFor(st.item),
      });
      spans.push({ text: " ", style: styleFor(st.item) });
      spans.push({
        text: trim_width(cells[2] || "", info_w),
        style: styleFor(st.item),
      });
      const padStyle = selected ? st.selected : st.item;
      if (scroll) {
        const ch = i === thumb ? "█" : "│";
        children.push(
          PLUGIN.ui.row(
            [
              PLUGIN.el(
                "text",
                pad_spans(
                  fit_spans(spans, Math.max(1, targetW)),
                  targetW,
                  padStyle,
                ),
              ),
              PLUGIN.el("text", [{ text: ch, style: ch === "█" ? st.item : st.footer }]),
            ],
            { gap: 0 },
          ),
        );
      } else {
        children.push(
          PLUGIN.el(
            "text",
            pad_spans(fit_spans(spans, targetW), targetW, padStyle),
          ),
        );
      }
    }
    for (let i = visibleRows.length; i < list_h; i++) {
      if (scroll) {
        children.push(
          PLUGIN.ui.row(
            [
              PLUGIN.el("text", [
                { text: " ".repeat(Math.max(1, inner_w - 1)), style: st.item },
              ]),
              PLUGIN.el("text", [{ text: "│", style: st.footer }]),
            ],
            { gap: 0 },
          ),
        );
      } else {
        children.push(PLUGIN.ui.text("", null));
      }
    }
  }

  const countText = "[" + matched + "/" + total + "]";
  const budget = Math.max(1, inner_w - 2);
  let leftText = countText + (footerLeft ? "  " + footerLeft : "");
  if (PLUGIN.textWidth(leftText) > budget) leftText = trim_width(leftText, budget);
  const hintTexts = hints
    .map((hint) => {
      const keys = String((hint && hint.keys) || "");
      const label = String((hint && hint.label) || "");
      return keys && label ? keys + " " + label : keys || label;
    })
    .filter(Boolean);
  let shownHints = hintTexts.slice();
  let hintJoined = shownHints.join(" · ");
  while (
    shownHints.length > 0 &&
    PLUGIN.textWidth(leftText) + 2 + PLUGIN.textWidth(hintJoined) + 1 > inner_w
  ) {
    shownHints = shownHints.slice(0, -1);
    hintJoined = shownHints.join(" · ");
  }
  const footerSpans = [
    { text: " ", style: st.footer },
    { text: leftText, style: st.footer },
  ];
  if (hintJoined) {
    footerSpans.push({ text: "  ", style: st.footer });
    const hintRoom = Math.max(0, inner_w - 1 - PLUGIN.textWidth(leftText) - 2);
    footerSpans.push({ text: trim_width(hintJoined, hintRoom), style: st.hint });
  }
  children.push(PLUGIN.el("text", footerSpans));

  return PLUGIN.ui.box(children, {
    title: [{ text: " " + title + " ", style: st.title }],
    width: w,
    height: h,
  });
}

// ── 源 ────────────────────────────────────────────────────────────────────
PLUGIN.picker.define("files", {
  columns: ["path"],
  items: () => {
    const prefix = cwd_now();
    const from_tree = () =>
      PLUGIN.fs.readTree(".").then((entries) =>
        files_only(entries).map((e) => {
          const rel = String((e && (e.path || e.name)) || "").replace(/^\.\//, "");
          return { cells: [rel], payload: [to_abs(rel, prefix)] };
        }),
      );
    return PLUGIN.process
      .runAsync(["rg", "--files", "--", "."])
      .then((out) =>
        String(out)
          .split("\n")
          .map((line) => line.replace(/\r$/, "").replace(/^\.\//, ""))
          .filter((line) => line.length > 0)
          .slice(0, 50000)
          .map((rel) => ({ cells: [rel], payload: [to_abs(rel, prefix)] })),
      )
      .catch(() => from_tree())
      .then((rows) => {
        STATE.last_count = rows.length;
        return rows;
      });
  },
  preview: (row) => ({ path: row[0], line: 0 }),
  action: (row) => PLUGIN.openFile(row[0], {}),
});

PLUGIN.picker.define("buffers", {
  columns: ["name"],
  items: () => {
    const raw = guard(() => PLUGIN.buffers(), []);
    STATE.buffer_items = (Array.isArray(raw) ? raw : [])
      .map((b) => (b && (b.name || b.path) ? { id: b.id, label: String(b.name || b.path) } : null))
      .filter((x) => x !== null);
    STATE.last_count = STATE.buffer_items.length;
    return STATE.buffer_items.map((x) => ({ cells: [x.label], payload: [String(x.id)] }));
  },
  action: (row) => {
    const id = Number(row[0]);
    return guard(() => PLUGIN.focusBuffer(id), false);
  },
});

PLUGIN.picker.define("grep", {
  columns: ["match"],
  items: () =>
    PLUGIN.process
      .runAsync(["rg", "-n", "--no-heading", "-g", "!target", "-g", "!.git", "."])
      .then((out) => {
        const rows = [];
        for (const line of String(out).split("\n")) {
          if (!line) continue;
          const m = /^(.*?):(\d+):(.*)$/.exec(line);
          if (!m) continue;
          const rel = m[1].replace(/^\.\//, "");
          rows.push({
            cells: [rel + ":" + m[2] + "  " + m[3]],
            payload: [to_abs(rel, cwd_now()), String(Number(m[2]) - 1)],
          });
        }
        STATE.last_count = rows.length;
        return rows;
      })
      .catch((e) => {
        if (e && /^exit 1(:|\s|$)/.test(String(e.message))) return [];
        throw e;
      }),
  preview: (row) => ({ path: row[0], line: Number(row[1]) }),
  action: (row) => PLUGIN.openFile(row[0], { row: Number(row[1]), col: 0 }),
});

PLUGIN.picker.define("symbols", {
  columns: ["symbol"],
  items: () =>
    PLUGIN.documentSymbols().then((syms) => {
      const rows = [];
      (function walk(list) {
        for (const x of list || []) {
          const line = x.range ? x.range.start.line : 0;
          rows.push({
            cells: [String(x.name || "") + "  " + String(x.kind == null ? "" : x.kind)],
            payload: [String(x.name || ""), String(line)],
          });
          if (x.children) walk(x.children);
        }
      })(syms || []);
      STATE.last_count = rows.length;
      return rows;
    }),
  action: (row) => PLUGIN.setCursor(Number(row[1]), 0),
});

PLUGIN.picker.define("changes", {
  columns: ["change"],
  items: () => {
    let root = cwd_now();
    try {
      const top = String(
        PLUGIN.process.run(["git", "rev-parse", "--show-toplevel"]) || "",
      ).trim();
      if (top) root = top;
    } catch (e) {
      /* 非 git 仓库/旧宿主：退回 cwd */
    }
    return PLUGIN.process
      .runAsync(["git", "status", "--porcelain=v1", "-z"])
      .then((out) => {
        const rows = [];
        const entries = String(out).split("\0");
        for (let i = 0; i < entries.length; i++) {
          const entry = entries[i];
          if (!entry || entry.length < 3) continue;
          const xy = entry.slice(0, 2);
          const rel = entry.slice(3);
          if (xy.includes("R") || xy.includes("C")) i++; // next NUL item is old path
          let glyph = "~";
          if (xy === "??") glyph = "+";
          else if (xy.includes("D")) glyph = "-";
          else if (xy.includes("R")) glyph = "→";
          else if (xy.includes("U") || xy.includes("C")) glyph = "!";
          rows.push({
            cells: [glyph + "  " + rel],
            payload: [to_abs(rel, root)],
          });
        }
        STATE.last_count = rows.length;
        return rows;
      });
  },
  action: (row) => PLUGIN.openFile(row[0], {}),
});

const SOURCE_NAMES = ["files", "buffers", "grep", "symbols", "changes"];

function open_source(name) {
  const src = SOURCE_NAMES.includes(name) ? name : "files";
  STATE.last_source = src;
  STATE.open_count++;
  refresh_cwd_view();
  const ok = guard(() => {
    PLUGIN.picker.run(src);
    return true;
  }, false);
  if (!ok) say("picker: failed to open " + src);
}

// ── 注册 / 卸载 ───────────────────────────────────────────────────────────
if (PLUGIN) {
  const cfg = PLUGIN.config ? PLUGIN.config() || {} : {};
  if ((cfg.renderer || "plugin") === "plugin") {
    STATE.renderer_on = guard(() => {
      PLUGIN.setTemplate("picker", render_picker);
      return true;
    }, false);
  }
}

// ============================ node 自检导出 ============================
// 只导出纯逻辑（路径/行拆分/样式映射）；engine 加载时 `module` 未定义。
if (typeof module !== "undefined" && module.exports) {
  module.exports = {
    to_abs,
    view,
    normalize,
    files_only,
    split_name_dir,
    severity_style,
    status_style,
  };
}
