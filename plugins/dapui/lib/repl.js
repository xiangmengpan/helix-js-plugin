// dapui/lib/repl.js —— REPL 历史持久化、多行判断、转录追加。
(function () {
  function create({ B, helix, output_cap }) {
const REPL_FS = { path: null };

/**
 * 懒加载历史（第一次打开 REPL 页时；**同步**读——`run_async` 的 promise 在插件
 * 初始化/页面切换这些时机不一定泵得到，实测 then/catch 都不进，会静默丢历史）。
 * 家目录用 `helix.home_dir()`（跨平台，不经过 shell）；要的是"现在就确定"，不要 promise。
 */
function repl_history_load() {
  if (B.hist_loaded) return;
  B.hist_loaded = true;
  try {
    const home = String(helix.home_dir() || "").trim();
    if (!home) return;
    REPL_FS.path = `${home}/.cache/helix/dapui-repl-history`;
    const text = helix.read_file(REPL_FS.path);
    const lines = String(text || "")
      .split("\n")
      .map((l) => l.trimEnd().split("\\n").join("\n")) // 还原多行转义
      .filter(Boolean);
    const seen = new Set();
    const uniq = [];
    for (let i = lines.length - 1; i >= 0; i--) {
      if (seen.has(lines[i])) continue;
      seen.add(lines[i]);
      uniq.unshift(lines[i]);
    }
    B.history = uniq.slice(-200);
  } catch (e) {
    /* 首次运行没有这个文件：正常（也就没有历史） */
  }
}

/** 落盘（最多 200 条）。写失败不影响调试。 */
function repl_history_save() {
  if (!REPL_FS.path) return;
  try {
    const text = B.history
      .slice(-200)
      .map((e) => String(e).split("\n").join("\\n")) // 多行表达式压成一行（`\n` 转义）
      .join("\n");
    helix.write_file(REPL_FS.path, text + "\n");
  } catch (e) {
    /* ignore */
  }
}

/** 括号是否还没配平（决定 Enter 是"续行"还是"求值"）。忽略字符串内容。 */
function unclosed_brackets(text) {
  let depth = 0;
  let quote = null;
  for (const ch of text) {
    if (quote) {
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === "(" || ch === "[" || ch === "{") depth++;
    else if (ch === ")" || ch === "]" || ch === "}") depth--;
  }
  return depth > 0 || text.endsWith("\\");
}

function repl_push(text, style) {
  B.transcript.push({ text, style: style || null });
  if (B.transcript.length > output_cap()) B.transcript.shift();
}


    return { repl_history_load, repl_history_save, unclosed_brackets, repl_push };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
