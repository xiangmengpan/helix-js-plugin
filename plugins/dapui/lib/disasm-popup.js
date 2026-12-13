// dapui/lib/disasm-popup.js —— 反汇编浮层 / :dapui-disassemble / :dapui-memory。
(function () {
  function create(deps) {
    const {
      helix, say, err_msg, dap_disassemble, DISASM_COUNT, same_instr,
      find_instr_spec, toggle_instruction_breakpoint, frame_instruction_pointer,
      active_session, ask_text, memory_show,
    } = deps;
const DISASM_VIEW = 16;

/** 反汇编弹层：Enter 切换该地址的指令断点，`o` 打开source位置。 */
function open_disassembly(session, address) {
  address = String(address || "").trim();
  if (!session) return say("no debug session");
  if (!(session.caps && session.caps.disassemble)) {
    return say("this adapter does not support disassembly");
  }
  if (!address) return say("no disassembly address");
  let instructions = [];
  let cursor = 0;
  let center = address;
  let loading = true;
  let error = "";
  let popup_id = 0;
  const close = () => {
    try {
      helix.close_popup(popup_id);
    } catch (e) {
      /* ignore */
    }
  };
  const fetch = (target) => {
    center = String(target || center || address || "").trim();
    loading = true;
    error = "";
    dap_disassemble(center, DISASM_COUNT, 0, -8).then((list) => {
      instructions = list || [];
        loading = false;
        if (instructions.length === 0) error = "(no disassembly result)";
        const at = instructions.findIndex((it) => same_instr(it.address, center));
        cursor = at >= 0 ? at : 0;
      })
      .catch((e) => {
        loading = false;
        error = err_msg(e);
      });
  };
  const page = (dir) => {
    if (instructions.length === 0) return fetch(address);
    const step = Math.max(1, Math.floor(DISASM_COUNT / 2));
    const at = Math.max(0, Math.min(instructions.length - 1, cursor + dir * step));
    const target = instructions[at] && instructions[at].address;
    if (target) fetch(target);
  };
  const follow_ip = () => {
    frame_instruction_pointer(session)
      .then((ip) => {
        if (ip) fetch(ip);
        else say("current frame has no instructionPointerReference");
      })
      .catch((e) => say("failed to read instruction address: " + err_msg(e)));
  };
  fetch(address);
  popup_id = helix.open_popup({
    render: () => {
      const lines = [];
      if (loading) {
        lines.push(helix.el("text", "loading…", { style: "ui.virtual" }));
      } else if (error) {
        lines.push(helix.el("text", error, { style: "ui.virtual" }));
      } else {
        const half = Math.floor(DISASM_VIEW / 2);
        const from = Math.max(
          0,
          Math.min(cursor - half, Math.max(0, instructions.length - DISASM_VIEW)),
        );
        const to = Math.min(instructions.length, from + DISASM_VIEW);
        for (let i = from; i < to; i += 1) {
          const it = instructions[i];
          const selected = i === cursor;
          const mark = find_instr_spec(session, it.address) ? "●" : " ";
          const symbol = it.symbol ? `  ${it.symbol}` : "";
          lines.push(
            helix.el(
              "text",
              `${selected ? "▸" : " "}${mark} ${it.address || ""}  ${it.instruction || ""}${symbol}`,
              { style: selected ? "ui.selection" : "ui.text" },
            ),
          );
        }
        lines.push(
          helix.el(
            "text",
            `${instructions.length ? `${cursor + 1}/${instructions.length} · ` : ""}` +
              "Enter toggle breakpoint · o source · C-d/C-u page · i follow IP · C-r refresh · Esc close",
            { style: "ui.help" },
          ),
        );
      }
      return helix.el("box", lines, {
        border: "round",
        title: ` disassembly ${center} `,
      });
    },
    onKey: (k) => {
      const name = k && k.name;
      if (name === "q" || name === "Esc") return "close";
      if (name === "j" || name === "Down") {
        if (cursor < instructions.length - 1) cursor += 1;
        return "handled";
      }
      if (name === "k" || name === "Up") {
        cursor = Math.max(0, cursor - 1);
        return "handled";
      }
      if (name === "g") {
        cursor = 0;
        return "handled";
      }
      if (name === "G") {
        cursor = Math.max(0, instructions.length - 1);
        return "handled";
      }
      if ((k.ctrl && name === "d") || name === "PageDown") {
        page(1);
        return "handled";
      }
      if ((k.ctrl && name === "u") || name === "PageUp") {
        page(-1);
        return "handled";
      }
      if (name === "i") {
        follow_ip();
        return "handled";
      }
      if (name === "r") {
        const it = instructions[cursor];
        fetch((it && it.address) || center);
        return "handled";
      }
      if (name === "Enter") {
        const it = instructions[cursor];
        if (it) toggle_instruction_breakpoint(session, it.address);
        return "handled";
      }
      if (name === "o") {
        const it = instructions[cursor];
        const loc = it && it.location;
        if (loc && loc.path) {
          helix.open_file(loc.path, { row: Math.max(0, (it.line || 1) - 1) });
        } else {
          say("this instruction has no source location");
        }
        return "handled";
      }
      return "ignore";
    },
  });
  return close;
}

/** `:dapui-disassemble [address]`；无地址用当前帧的 instructionPointerReference。 */
function cmd_disassemble() {
  const session = active_session();
  if (!session) return say("no debug session");
  if (!(session.caps && session.caps.disassemble)) {
    return say("this adapter does not support disassembly");
  }
  let address = "";
  try {
    address = String((helix.command_args() || [])[0] || "").trim();
  } catch (e) {
    /* ignore */
  }
  if (address) return open_disassembly(session, address);
  frame_instruction_pointer(session)
    .then((ip) => {
      if (ip) open_disassembly(session, ip);
      else {
        ask_text("Disassembly address", "", (v) =>
          open_disassembly(session, String(v || "").trim()),
        );
      }
    })
    .catch((e) => say("failed to get stack frames: " + err_msg(e)));
}

/** `:dapui-memory [address] [count]`；无地址用当前帧 IP。 */
function cmd_memory() {
  const session = active_session();
  if (!session) return say("no debug session");
  if (!(session.caps && session.caps.memory)) {
    return say("this adapter does not support memory reads");
  }
  let args = [];
  try {
    args = helix.command_args() || [];
  } catch (e) {
    /* ignore */
  }
  const address = String(args[0] || "").trim();
  const count = Math.floor(Number(args[1])) || 512;
  if (address) return memory_show(address, count);
  frame_instruction_pointer(session)
    .then((ip) => {
      if (ip) memory_show(ip, count);
      else ask_text("Memory address", "", (v) => memory_show(v, count));
    })
    .catch((e) => say("failed to get stack frames: " + err_msg(e)));
}


    return { open_disassembly, cmd_disassemble, cmd_memory };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
