// dapui/lib/disasm.js —— Disassembly tab 的读取/跟随 IP/翻页。
(function () {
  function create({
    B,
    active_session,
    dap_disassemble,
    frame_instruction_pointer,
    err_msg,
    say,
    same_instr,
    DISASM_COUNT,
  }) {
function disasm_supported() {
  const session = active_session();
  return !!(session && session.caps && session.caps.disassemble);
}

function load_disasm(address) {
  const session = active_session();
  const st = B.disasm;
  if (!session || !(session.caps && session.caps.disassemble)) {
    st.error = "this adapter does not support disassembly";
    st.loading = false;
    return;
  }
  const target = String(address || st.center || st.address || "").trim();
  if (target) {
    st.center = target;
    st.address = target;
  }
  if (!st.center) {
    st.error = "no address";
    return;
  }
  st.loading = true;
  st.error = "";
  dap_disassemble(st.center, DISASM_COUNT, 0, -8)
    .then((list) => {
      st.instructions = list || [];
      st.loading = false;
      if (st.instructions.length === 0) st.error = "(no disassembly)";
      const at = st.instructions.findIndex((it) => same_instr(it.address, st.center));
      st.cursor = at >= 0 ? at : 0;
    })
    .catch((e) => {
      st.loading = false;
      st.error = err_msg(e);
    });
}

function follow_disasm_ip() {
  const session = active_session();
  if (!session) return say("no debug session");
  frame_instruction_pointer(session)
    .then((ip) => {
      if (ip) load_disasm(ip);
      else say("当前帧没有 instructionPointerReference");
    })
    .catch((e) => say("failed to get instruction pointer: " + err_msg(e)));
}

function page_disasm(dir) {
  const st = B.disasm;
  if (st.instructions.length === 0) {
    load_disasm();
    return;
  }
  const step = Math.max(1, Math.floor(DISASM_COUNT / 2));
  const at = Math.max(0, Math.min(st.instructions.length - 1, st.cursor + dir * step));
  const target = st.instructions[at] && st.instructions[at].address;
  if (target) load_disasm(target);
}


    function key_disasm(key, deps) {
      const { B, helix, say, cycle_bottom_tab, tab_direction, close_bottom, focus_editor, active_session, toggle_instruction_breakpoint } = deps;

  const name = key.name;
  if (name === "Tab" || name === "S-Tab") {
    cycle_bottom_tab(tab_direction(key));
    return "handled";
  }
  if (name === "q") {
    close_bottom();
    return "handled";
  }
  if (name === "?") {
    helix.run_command("keys");
    return "handled";
  }
  if (name === "a") {
    return say("disassembly: i follow IP · C-r refresh · Enter insn bp · o source · C-d/C-u page");
  }
  const st = B.disasm;
  if (name === "j" || name === "Down") {
    st.cursor = Math.min(Math.max(0, st.instructions.length - 1), st.cursor + 1);
    return "handled";
  }
  if (name === "k" || name === "Up") {
    st.cursor = Math.max(0, st.cursor - 1);
    return "handled";
  }
  if (name === "g") {
    st.cursor = 0;
    return "handled";
  }
  if (name === "G") {
    st.cursor = Math.max(0, st.instructions.length - 1);
    return "handled";
  }
  if ((key.ctrl && name === "d") || name === "PageDown") {
    page_disasm(1);
    return "handled";
  }
  if ((key.ctrl && name === "u") || name === "PageUp") {
    page_disasm(-1);
    return "handled";
  }
  if (name === "i") {
    follow_disasm_ip();
    return "handled";
  }
  if (name === "r") {
    const it = st.instructions[st.cursor];
    load_disasm((it && it.address) || st.center);
    return "handled";
  }
  if (name === "Enter") {
    const it = st.instructions[st.cursor];
    if (it) toggle_instruction_breakpoint(active_session(), it.address);
    return "handled";
  }
  if (name === "o") {
    const it = st.instructions[st.cursor];
    const loc = it && it.location;
    if (loc && loc.path) {
      helix.open_file(loc.path, { row: Math.max(0, (it.line || 1) - 1) });
    }
    return "handled";
  }
  if (name === "Esc") return focus_editor();
  return "ignore";
    }

    return { disasm_supported, load_disasm, follow_disasm_ip, page_disasm, key_disasm };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
