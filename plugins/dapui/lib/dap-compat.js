// dapui/lib/dap-compat.js —— typed API 优先、旧核心 request 回退。
(function () {
  function create({ helix }) {
// 新版 typed API 优先；旧二进制回退到 request（同一响应形状）。
function dap_modules(start, count) {
  if (helix.dap.modules) return helix.dap.modules(start, count);
  return helix.dap
    .request("modules", { startModule: start, moduleCount: count })
    .then((r) => (r && r.modules) || []);
}

function dap_loaded_sources() {
  if (helix.dap.loaded_sources) return helix.dap.loaded_sources();
  return helix.dap.request("loadedSources", {}).then((r) => (r && r.sources) || []);
}

function dap_set_variable(reference, name, value) {
  if (helix.dap.set_variable) return helix.dap.set_variable(reference, name, value);
  return helix.dap.request("setVariable", {
    variablesReference: reference,
    name,
    value,
  });
}

function dap_completions(text, column, frame) {
  if (helix.dap.completions) return helix.dap.completions(text, column, frame);
  const params = { text, column };
  if (frame !== null && frame !== undefined) params.frameId = frame;
  return helix.dap.request("completions", params).then((r) => (r && r.targets) || []);
}

function dap_exception_info(thread) {
  if (helix.dap.exception_info) return helix.dap.exception_info(thread);
  return helix.dap.request("exceptionInfo", { threadId: thread });
}

function dap_disassemble(reference, count, offset, instructionOffset) {
  if (helix.dap.disassemble) {
    return helix.dap.disassemble(reference, count, offset, instructionOffset);
  }
  return helix.dap
    .request("disassemble", {
      memoryReference: reference,
      offset: offset || 0,
      instructionOffset: instructionOffset || 0,
      instructionCount: count,
      resolveSymbols: true,
    })
    .then((r) => (r && r.instructions) || []);
}

function dap_read_memory(reference, count, offset) {
  if (helix.dap.read_memory) return helix.dap.read_memory(reference, count, offset);
  return helix.dap.request("readMemory", {
    memoryReference: reference,
    offset: offset || 0,
    count,
  });
}

function dap_write_memory(reference, data, offset) {
  if (helix.dap.write_memory) return helix.dap.write_memory(reference, data, offset);
  return helix.dap.request("writeMemory", {
    memoryReference: reference,
    offset: offset || 0,
    data,
  });
}

function dap_data_breakpoint_info(reference, name, frame) {
  if (helix.dap.data_breakpoint_info) {
    return helix.dap.data_breakpoint_info(reference, name, frame);
  }
  return helix.dap.request("dataBreakpointInfo", {
    variablesReference: reference,
    name,
    frameId: frame,
  });
}

function dap_set_data_breakpoints(list) {
  if (helix.dap.set_data_breakpoints) return helix.dap.set_data_breakpoints(list);
  return helix.dap.request("setDataBreakpoints", { breakpoints: list });
}

function dap_set_function_breakpoints(list) {
  if (helix.dap.set_function_breakpoints) return helix.dap.set_function_breakpoints(list);
  return helix.dap.request("setFunctionBreakpoints", { breakpoints: list });
}

function dap_set_instruction_breakpoints(list) {
  if (helix.dap.set_instruction_breakpoints) {
    return helix.dap.set_instruction_breakpoints(list);
  }
  return helix.dap.request("setInstructionBreakpoints", { breakpoints: list });
}


    return {
      dap_modules,
      dap_loaded_sources,
      dap_set_variable,
      dap_completions,
      dap_exception_info,
      dap_disassemble,
      dap_read_memory,
      dap_write_memory,
      dap_data_breakpoint_info,
      dap_set_data_breakpoints,
      dap_set_function_breakpoints,
      dap_set_instruction_breakpoints,
    };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
