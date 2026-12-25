// filetree 纯窗口/几何决策（由入口 helix.load('./lib/view.js') 加载）。
'use strict';

/// 纯逻辑:可见窗口。返回 `[{ row, idx }]`,`idx` = **内容行号**(与屏幕无关)
function window_rows(rows, top, list_h) {
  const out = [];
  const end = Math.min(rows.length, top + list_h);
  for (let idx = Math.max(0, top); idx < end; idx++) out.push({ row: rows[idx], idx });
  return out;
}

/// 纯逻辑:让光标可见的滚动位置(= 内容第 top 行顶到窗口上沿)。
/// 以光标为中心,再夹到 `[0, total - list_h]`;列表装得下时恒为 0。
function scroll_top(cursor, total, list_h) {
  if (list_h <= 0 || total <= list_h) return 0;
  const centered = cursor - Math.floor(list_h / 2);
  return Math.max(0, Math.min(centered, total - list_h));
}

const HEADER_H = 2; // 头 + 分隔线（find 模式多一行查询行）

// 头部高度随模式变：查询行插在"头"与"分隔线"之间
function header_h(panel) {
  return HEADER_H + (panel.mode === "tree" ? 0 : 1);
}


/// 帮助弹窗的**尺寸决策**（纯函数，便于 node 测）。
///
/// 输入：内容行数、最长行宽（cell）、视口宽高；输出：弹窗宽高 + 内容区高度 + 要不要滚动。
/// 规则：宽度/高度都**不超过视口**（边框各留 1 格 + 上下留 2 行余量），
/// 内容放不下 ⇒ `need_scroll`，由调用方套 `helix.el("scroll", …)`。
function help_geometry(line_count, widest_cell, vw, vh, title_cell) {
  const CHROME = 4; // 标题行 + footer 行 + 上下边框
  const width = Math.min(
    Math.max(title_cell || 24, widest_cell + 2) + 4,
    Math.max(20, vw - 4),
  );
  const max_body = Math.max(3, vh - CHROME - 2);
  const need_scroll = line_count > max_body;
  const body_h = Math.min(Math.max(line_count, 1), max_body);
  return { width, height: body_h + CHROME, body_h, need_scroll };
}


const API = { window_rows, scroll_top, HEADER_H, header_h, help_geometry };
if (typeof helix !== 'undefined' && helix.export) helix.export(API);
if (typeof module !== 'undefined' && module.exports) module.exports = API;
