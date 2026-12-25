// which-key 纯布局/几何工具（由入口 helix.load('./lib/layout.js') 加载）。
'use strict';

/** 某个角上的提示框矩形(宽高按文本行数/最长行估算,与核心的 Info 尺寸同一口径)。 */
function box_at(position, w, h, vw, vh) {
  if (position === "center") {
    return {
      x: Math.max(0, Math.floor((vw - Math.min(w, vw)) / 2)),
      y: Math.max(0, Math.floor((vh - Math.min(h, vh)) / 2)),
      w: Math.min(w, vw),
      h: Math.min(h, vh),
    };
  }
  const x = position.endsWith("right") ? Math.max(0, vw - w) : 0;
  const y = position.startsWith("bottom") ? Math.max(0, vh - h) : 0;
  return { x, y, w: Math.min(w, vw), h: Math.min(h, vh) };
}

function overlap_area(a, b) {
  const dx = Math.min(a.x + a.w, b.x + b.w) - Math.max(a.x, b.x);
  const dy = Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y);
  return dx > 0 && dy > 0 ? dx * dy : 0;
}

/** line 模式:只列键名的**一行**（浮层用,宽度小到几乎不可能冲突）。 */
function key_bar(lines, max) {
  const keys = lines
    .map((l) => l.split(/\s{2,}/)[0].trim())
    .filter(Boolean)
    .slice(0, max && max > 0 ? max : 24);
  return keys.join(" ");
}

function display_width(s) {
  return helix.text.width(String(s ?? ''));
}

/** 解析一个尺寸上限：绝对值与可选视口百分比取更小值。 */
function resolve_max_dim(cfg, abs_key, pct_key, viewport, fallback) {
  const abs = Number(cfg && cfg[abs_key]);
  const base = Number.isFinite(abs) && abs > 0 ? abs : fallback;
  const pct = Number(cfg && cfg[pct_key]);
  if (Number.isFinite(pct) && pct > 0) {
    return Math.max(1, Math.min(base, Math.floor((viewport * pct) / 100)));
  }
  return Math.max(1, base);
}

function truncate_to(s, width) {
  if (width <= 0) return "";
  return helix.text.truncate(String(s ?? ''), width);
}

function pad_to(s, width) {
  const w = display_width(s);
  return w >= width ? s : s + " ".repeat(width - w);
}

/**
 * 把条目排成多列，返回**结构化行**（每格保留 key / desc，渲染时才能分别上色）。
 * 列数从多到少试，直到“列宽总和 + 间隔”塞得下；窄终端退化成 1 列并截断说明。
 */
function layout_rows(items, width, gap) {
  const n = items.length;
  if (!n) return [];
  const g = gap == null ? 2 : gap;
  const cells = items.map((it) => ({
    key: String(it.key || ""),
    desc: String(it.desc || ""),
  }));
  const max_cols = Math.max(1, Math.min(n, 6));
  for (let cols = max_cols; cols >= 1; cols--) {
    const key_widths = new Array(cols).fill(0);
    const desc_widths = new Array(cols).fill(0);
    for (let i = 0; i < n; i++) {
      const c = i % cols;
      key_widths[c] = Math.max(key_widths[c], display_width(cells[i].key));
      desc_widths[c] = Math.max(desc_widths[c], display_width(cells[i].desc));
    }
    let col_widths = key_widths.map(
      (kw, c) => kw + (desc_widths[c] ? 2 + desc_widths[c] : 0),
    );
    let total = col_widths.reduce((a, b) => a + b, 0) + g * (cols - 1);
    if (cols !== 1 && total > width) continue;
    if (cols === 1) {
      // 单列必须塞进给定宽度：先压说明，再压 key（key 很短，通常轮不到）。
      const avail_desc = Math.max(0, width - key_widths[0] - 2);
      desc_widths[0] = Math.min(desc_widths[0], avail_desc);
      col_widths[0] = key_widths[0] + (desc_widths[0] ? 2 + desc_widths[0] : 0);
      total = col_widths[0];
    }

    const rows = Math.ceil(n / cols);
    const out = [];
    for (let r = 0; r < rows; r++) {
      const row = [];
      for (let c = 0; c < cols; c++) {
        const i = r * cols + c;
        if (i >= n) break;
        let key = cells[i].key;
        let desc = cells[i].desc;
        if (display_width(key) > key_widths[c]) key = truncate_to(key, key_widths[c]);
        if (display_width(desc) > desc_widths[c]) desc = truncate_to(desc, desc_widths[c]);
        row.push({
          key: pad_to(key, key_widths[c]),
          desc: pad_to(desc, desc_widths[c]),
          has_desc: desc_widths[c] > 0,
        });
      }
      out.push(row);
    }
    return out;
  }
  // 理论上到不了这里（cols=1 永远成立），保底仍返回单列。
  return cells.map((c) => [{ key: c.key, desc: c.desc, has_desc: !!c.desc }]);
}

function row_width(row, gap) {
  let w = 0;
  for (let i = 0; i < row.length; i++) {
    if (i) w += gap == null ? 2 : gap;
    w += display_width(row[i].key);
    if (row[i].has_desc) w += 2 + display_width(row[i].desc);
  }
  return w;
}

function row_spans(row, gap) {
  const spans = [];
  const g = gap == null ? 2 : gap;
  for (let i = 0; i < row.length; i++) {
    if (i) spans.push({ text: " ".repeat(g) });
    spans.push({ text: row[i].key, style: "ui.text.directory" });
    if (row[i].has_desc) {
      spans.push({ text: "  " + row[i].desc, style: "ui.virtual" });
    }
  }
  return spans;
}

// ── 插件作用域键位（B 阶段）─────────────────────────────────────────────
// 面板/弹层里的键位表在 `helix.keymap`（与 `?` 帮助、`:keys` 同源）。which-key 只多提供
// **一个统一入口** `:which-key`：不用记每个插件自己把帮助放在哪个键上。
// 弹层尺寸按视口算（与 filetree 的弹窗同一套做法），放不下就滚动。
function scope_box(line_count, widest, vw, vh, title_w) {
  const CHROME = 3; // 标题 + footer + 上下边框
  const width = Math.min(Math.max(title_w || 24, widest + 2) + 4, Math.max(20, vw - 4));
  const max_body = Math.max(3, vh - CHROME - 2);
  return {
    width,
    height: Math.min(Math.max(line_count, 1), max_body) + CHROME,
    body_h: Math.min(Math.max(line_count, 1), max_body),
    need_scroll: line_count > max_body,
  };
}


const API = {
  display_width, truncate_to, pad_to, resolve_max_dim, layout_rows, row_width, row_spans,
  box_at, overlap_area, key_bar, scope_box,
};
if (typeof helix !== 'undefined' && helix.export) helix.export(API);
if (typeof module !== 'undefined' && module.exports) module.exports = API;
