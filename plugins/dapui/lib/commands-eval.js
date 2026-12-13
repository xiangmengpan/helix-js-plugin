// dapui/lib/commands-eval.js —— eval / exception / modules 命令。
(function () {
  function register(COMMANDS, deps) {
    const {
      helix, T, say, err_msg, active_session, exception_details_text,
      open_modules_picker, open_loaded_sources_picker, ask_text,
    } = deps;

/** 单行/多行结果的只读浮层：y 复制，Esc/q 关闭。 */
function show_eval(result) {
  const text = result && result.result !== undefined ? String(result.result) : "";
  const type = result && result.type ? String(result.type) : "";
  const lines = text.split("\n");
  let popup_id = 0;
  const close = () => {
    try { helix.close_popup(popup_id); } catch (e) { /* ignore */ }
  };
  popup_id = helix.open_popup({
    render: () =>
      helix.el("box", [
        ...lines.map((line) => helix.el("text", line)),
        ...(type ? [helix.el("text", "type: " + type, { style: "ui.virtual" })] : []),
        helix.el("text", "y copy · Esc close", { style: "ui.help" }),
      ], { border: "round", title: " eval " }),
    onKey: (k) => {
      if (k.name === "y" || k.name === "Y") {
        helix.set_register(text);
        close();
        return "handled";
      }
      if (k.name === "Esc" || k.name === "q") return "close";
      return "handled";
    },
  });
}

function show_exception() {
  const info = T.exceptionInfo;
  if (!info) return say("no exception details (not an exception stop, or the adapter does not support exceptionInfo)");
  const head = [info.exceptionId, info.description].filter(Boolean).join(": ");
  const lines = [head, ...exception_details_text(info).split("\n")].filter(
    (l) => l && l.trim(),
  );
  let popup_id = 0;
  const close = () => {
    try { helix.close_popup(popup_id); } catch (e) { /* ignore */ }
  };
  popup_id = helix.open_popup({
    render: () =>
      helix.el("box", [
        ...lines.map((line) => helix.el("text", line)),
        helix.el("text", "y copy · Esc close", { style: "ui.help" }),
      ], { border: "round", title: " exception " }),
    onKey: (k) => {
      if (k.name === "y" || k.name === "Y") {
        helix.set_register(lines.join("\n"));
        close();
        return "handled";
      }
      if (k.name === "Esc" || k.name === "q") return "close";
      return "handled";
    },
  });
}

COMMANDS.register("dapui-exception", () => show_exception(), "Show details for the latest exception stop (exceptionInfo)");

COMMANDS.register("dapui-eval", async () => {
  const session = active_session();
  if (!session) return say("no debug session; press F5 to start");
  let expr = "";
  try {
    expr = (helix.command_args() || []).join(" ").trim();
  } catch (e) {
    /* ignore */
  }
  if (!expr) {
    ask_text("Evaluate expression", "", (v) => {
      const text = String(v || "").trim();
      if (!text) return;
      eval_and_show(text);
    });
    return;
  }
  eval_and_show(expr);
});

function eval_and_show(expr) {
  const frame = (T.ctx && T.ctx.frame) || (active_session() && active_session().frame && active_session().frame.id) || undefined;
  helix.dap
    .eval(expr, frame)
    .then((result) => show_eval(result))
    .catch((e) => say("evaluation failed: " + err_msg(e)));
}

COMMANDS.register(
  "dapui-modules",
  () => open_modules_picker(),
  "View modules loaded by the adapter (DAP modules)",
);

COMMANDS.register(
  "dapui-loaded-sources",
  () => open_loaded_sources_picker(),
  "View sources loaded by the adapter (DAP loadedSources)",
);


  }
  if (typeof module !== "undefined" && module.exports) module.exports = { register };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ register });
})();
