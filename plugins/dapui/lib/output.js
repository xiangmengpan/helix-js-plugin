// dapui/lib/output.js —— Output 环形缓冲、会话过滤、状态着色。
(function () {
  function create({ B, output_cap, theme_style, helix, say }) {
    const OUT_PARTIAL = new Map();
/** 普通输出行按文本强度补色；显式 error 永远优先。 */
function output_line_style(text, base) {
  if (base === "error") return base;
  const t = String(text || "").trim();
  if (!t) return base || null;
  if (/^(error|fatal|panic|failed)\b/i.test(t)) return theme_style("error", "error");
  if (/^(warning|warn)\b/i.test(t)) return theme_style("warning", "ui.virtual");
  if (/^(info|note)\b/i.test(t)) return theme_style("info", "ui.virtual");
  if (/^(debug|trace)\b/i.test(t)) return "ui.virtual";
  return base || null;
}

/** 追加一段原始输出：按 `\n` 拆行；最后一段（可能是半行）留着等下一块。 */
function output_feed(chunk, category, style, sid) {
  // **CRLF 归一**：adapter 常给 `line0\r\nline1\r\n`；若把 `\r` 留在行里，
  // 面板 draw.text 画出来时光标会被拉回行首 ⇒ 后画的字覆盖前面的（看着像"没换行/乱码"）。
  const text = String(chunk || "").replace(/\r\n/g, "\n").replace(/\r/g, "");
  if (!text) return;
  const key = `${sid || 0}:${category || "stdout"}`;
  const buf = (OUT_PARTIAL.get(key) || "") + text;
  const parts = buf.split("\n");
  const tail = parts.pop(); // 末尾可能是没写完的一行
  for (const line of parts) output_push(line, output_line_style(line, style), sid);
  OUT_PARTIAL.set(key, tail || "");
}

/** 会话结束/切页时把缓存里的半行刷出来（否则最后一行会丢）。 */
function output_flush() {
  for (const [key, tail] of OUT_PARTIAL) {
    if (tail) {
      const sep = key.indexOf(":");
      const sid = Number(key.slice(0, sep)) || 0;
      output_push(tail, output_line_style(tail, key.slice(sep + 1) === "stderr" ? "error" : null), sid);
    }
  }
  OUT_PARTIAL.clear();
}

function output_push(text, style, sid) {
  B.output.push({ text, style: style || null, sid: sid || 0, ts: Date.now() });
  if (B.output.length > output_cap()) B.output.shift();
  if (B.follow) B.scroll = 0;
}

/// 当前应该显示的输出：默认全部（含全局 id 0 的构建/启动器输出）；
/// 选定会话后只看 `out_session` + 全局。
function visible_output() {
  if (B.out_session === null || B.out_session === undefined) return B.output;
  return B.output.filter((e) => e.sid === 0 || e.sid === B.out_session);
}

/** 可在 Output 页切换的会话 id（现有会话 + 缓冲里出现过的）。 */
function output_session_ids() {
  const ids = new Set();
  for (const s of helix.dap.sessions() || []) {
    if (s && s.id !== undefined && s.id !== null) ids.add(s.id);
  }
  for (const e of B.output) {
    if (e.sid) ids.add(e.sid);
  }
  return [...ids].sort((a, b) => a - b);
}

/** `s`：全部 → 会话 #1 → #2 → … → 全部。 */
function cycle_output_session() {
  const options = [null, ...output_session_ids()];
  const at = options.indexOf(B.out_session);
  B.out_session = options[(at + 1) % options.length];
  B.scroll = 0;
  B.follow = true;
  say(B.out_session === null ? "output: all" : `output: session #${B.out_session}`);
}

/** 当前会话输出再按 `/` 过滤串筛选（大小写不敏感）。 */
function output_view() {
  const all = visible_output();
  const needle = String(B.out_filter || "").trim().toLowerCase();
  if (!needle) return all;
  return all.filter((e) => String(e.text || "").toLowerCase().includes(needle));
}


    return {
      output_line_style,
      output_feed,
      output_flush,
      output_push,
      visible_output,
      output_session_ids,
      cycle_output_session,
      output_view,
    };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
