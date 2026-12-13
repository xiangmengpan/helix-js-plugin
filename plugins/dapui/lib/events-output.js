// dapui/lib/events-output.js —— dap output / process / terminal 事件。
(function () {
  function create({
    helix,
    B,
    cfg,
    open_bottom,
    say,
    err_msg,
    output_push,
    output_feed,
    theme_style,
  }) {
    function register() {
      helix.on("dap-run-in-terminal", (payload) => {
        if (!payload) return;
        const id = payload.id;
        const seq = payload.seq;
        let replied = false;
        const reply = (result) => {
          if (replied) return;
          replied = true;
          try {
            helix.dap.reply_run_in_terminal(id, seq, result || {});
          } catch (e) {
            say("runInTerminal reply: " + err_msg(e));
          }
        };
        if (!Array.isArray(payload.args) || payload.args.length === 0) {
          reply({ error: "runInTerminal: empty argv" });
          return;
        }
        try {
          const cmd = payload.args_can_be_interpreted_by_shell
            ? payload.args.join(" ")
            : payload.args;
          open_bottom(
            "terminal",
            false,
            {
              cmd,
              cwd: payload.cwd || "",
              env: payload.env || undefined,
              label: `#${payload.id}${payload.title ? " " + payload.title : ""}`,
              onSpawn: (pid) => reply({ process_id: pid }),
              onExit: () => {
                if (!replied) reply({ error: "runInTerminal: terminal exited before spawn" });
              },
            },
            cfg().terminal_auto_focus !== false,
          );
          if (B.terminal_id === null) throw new Error("terminal did not start");
        } catch (e) {
          reply({ error: err_msg(e) });
        }
      });

      helix.on("term-activity", (viewId) => {
        if (cfg().terminal_auto_switch === false) return;
        if (B.tab === "terminal" && B.terminal_id === viewId && B.terminal_visible) return;
        if (!(B.terminal_ids || []).includes(viewId)) return;
        B.terminal_id = viewId;
        B.terminal_visible = true;
        open_bottom("terminal", false, null, cfg().terminal_auto_focus === true);
      });

      helix.on("dap-process", (payload) => {
        if (!payload) return;
        const sid = payload.id || 0;
        const pid =
          payload.system_process_id !== null && payload.system_process_id !== undefined
            ? ` (pid ${payload.system_process_id})`
            : "";
        output_push(`[process] ${payload.name || "?"}${pid}`, theme_style("info", "ui.virtual"), sid);
      });

      helix.on("dap-output", (payload) => {
        if (!payload) return;
        const style =
          payload.category === "stderr"
            ? "error"
            : payload.category === "console"
              ? "ui.virtual"
              : null;
        output_feed(payload.output, payload.category, style, payload.id || 0);
        if (payload.category === "build" || payload.category === "stderr") {
          try {
            if (B.panel_id === null) open_bottom("output", true);
            else if (B.tab !== "output") B.tab = "output";
          } catch (e) {
            /* 面板打不开不影响输出缓冲 */
          }
        }
      });
    }

    return { register };
  }

  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
