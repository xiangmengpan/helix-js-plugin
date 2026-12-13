// dapui/lib/repl-actions.js —— REPL 补全应用与 eval 提交。
(function () {
  function create({ B, T, helix, say, err_msg, dap_completions, flatten, repl_push, repl_history_save }) {
function repl_complete(backward) {
  const items = B.comp.items || [];
  if (items.length > 0) {
    const n = items.length;
    const idx = B.comp.idx < 0 ? 0 : (((B.comp.idx + (backward ? -1 : 1)) % n) + n) % n;
    B.comp.idx = idx;
    apply_completion(items[idx]);
    return;
  }
  const text = B.input;
  if (!text.trim()) return;
  const sid = T.ctx ? T.ctx.id : null;
  const frame = T.ctx ? T.ctx.frame : null;
  dap_completions(text, text.length + 1, frame)
    .then((targets) => {
      // 请求期间用户继续打字/切页/切会话 ⇒ 这份候选已经过期，别把新输入覆盖掉。
      if (B.tab !== "repl" || B.input !== text) return;
      if ((T.ctx ? T.ctx.id : null) !== sid) return;
      if ((T.ctx ? T.ctx.frame : null) !== frame) return;
      const list = targets || [];
      if (list.length === 0) {
        say("no completion candidates");
        return;
      }
      // lldb 会塞一个空候选（label/text 都空）⇒ 过滤掉，否则第一次 Tab 等于没反应
      const items = list.filter((t) => String(t.label || t.text || "").trim().length > 0);
      if (items.length === 0) {
        say("no usable completion candidates");
        return;
      }
      B.comp = { items, idx: -1 };
      repl_complete(backward);
      flatten();
    })
    .catch((e) => say("completion failed: " + err_msg(e)));
}

function apply_completion(item) {
  if (!item) return;
  // lldb 常把文档字符串塞进 `label`（`  s -- int &`），所以：`text` 优先、都空就别动输入框
  const text = item.text && String(item.text).trim() ? String(item.text) : "";
  // lldb 的 label 形如 `s -- int &`；插入时只取第一个词
  const word = String(item.label || "").trim().split(/\s+/)[0] || "";
  const cur = B.input.replace(/\n/g, "");
  // 谁"以当前输入为前缀"就用谁（lldb 的 `text` 有时给的是整行原文 ⇒ 不能盲用它）
  let rep = "";
  if (word && word.startsWith(cur)) rep = word;
  else if (text && text.startsWith(cur)) rep = text;
  else rep = word || text;
  if (!rep) return;
  B.input = rep;
}

function repl_eval() {
  const expr = B.input.trim();
  B.input = "";
  B.more = false;
  if (!expr) return;
  B.history.push(expr);
  repl_history_save();
  B.pos = -1;
  B.repl_scroll = 0;
  repl_push("(f) " + expr, "ui.virtual");
  const frame = T.ctx ? T.ctx.frame : undefined;
  helix.dap
    .eval(expr, frame)
    .then((r) => {
      repl_push(
        `${expr} => ${r && r.result !== null && r.result !== undefined ? r.result : ""}` +
          `${r && r.type ? " (" + r.type + ")" : ""}`,
      );
    })
    .catch((e) => {
      // 失败落在 REPL 里（不 echo：状态栏刷屏更烦）
      repl_push(`${expr} !! ${err_msg(e)}`, "error");
    });
}

    return { repl_complete, apply_completion, repl_eval };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
