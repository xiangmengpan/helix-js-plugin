// dapui/lib/instruction-breakpoints.js —— 指令断点持久化/同步。
(function () {
  function create({ INSTR_BP_SPECS, dap_set_instruction_breakpoints, say, err_msg, breakpoints_save, helix, T }) {
function instr_specs_for(session) {
  if (!session) return [];
  return INSTR_BP_SPECS.filter((s) => !s.adapter || s.adapter === session.name);
}

function same_instr(a, b) {
  return String(a || "").toLowerCase() === String(b || "").toLowerCase();
}

function find_instr_spec(session, address) {
  return INSTR_BP_SPECS.find(
    (s) => (!s.adapter || s.adapter === session.name) && same_instr(s.address, address),
  );
}

function send_instruction_breakpoints(session, msg) {
  if (!session) return;
  if (!(session.caps && session.caps.instructionBreakpoints)) return;
  const specs = instr_specs_for(session);
  dap_set_instruction_breakpoints(
      specs.map((s) => ({ instructionReference: String(s.address) })),
    )
    .then(() => {
      if (msg) say(msg);
    })
    .catch((e) => say("failed to set instruction breakpoint: " + err_msg(e)));
}

function toggle_instruction_breakpoint(session, address) {
  if (!session || !address) return;
  if (!(session.caps && session.caps.instructionBreakpoints)) {
    return say("this adapter does not support instruction breakpoints");
  }
  const at = INSTR_BP_SPECS.findIndex(
    (s) => (!s.adapter || s.adapter === session.name) && same_instr(s.address, address),
  );
  if (at >= 0) {
    INSTR_BP_SPECS.splice(at, 1);
    breakpoints_save();
    send_instruction_breakpoints(session, `deleted instruction breakpoint ${address}`);
  } else {
    INSTR_BP_SPECS.push({ adapter: session.name, address: String(address) });
    breakpoints_save();
    send_instruction_breakpoints(session, `instruction breakpoint: ${address}`);
  }
}

function restore_instruction_breakpoints(session) {
  if (!session || instr_specs_for(session).length === 0) return;
  send_instruction_breakpoints(session);
}

function frame_instruction_pointer(session) {
  const thread = session && session.thread;
  if (thread === null || thread === undefined) return Promise.resolve(null);
  return helix.dap.stack_frames(thread).then((frames) => {
    const frame = (frames || []).find((f) => f.id === (T.ctx && T.ctx.frame));
    return (frame && frame.instructionPointerReference) || null;
  });
}

    return { instr_specs_for, same_instr, find_instr_spec, send_instruction_breakpoints, toggle_instruction_breakpoint, restore_instruction_breakpoints, frame_instruction_pointer };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
