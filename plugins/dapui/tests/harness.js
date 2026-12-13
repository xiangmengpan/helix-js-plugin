// dapui node 测试公共桩：host / load / tick / stopped fixture。
'use strict';

const assert = require("node:assert/strict");
const path = require("node:path");

const PLUGIN = path.join(__dirname, '..', 'plugin.js');
const tick = () => new Promise((r) => setTimeout(r, 0));

function make_host(opts) {
  const o = opts || {};
  const calls = {
    variables: [],
    eval: [],
    panels: [],
    closed: [],
    draws: [],
    statusline: null,
    commands: {},
    handlers: {},
    picker: null,
    exported: null,
    highlights: [],
    vt: [],
    theme: [],
    frames: [],
    scopes: [],
    opened: [],
    popup: null,
    setbp: [],
    rmbp: [],
    bplocs: [],
    switched: [],
    frames_switched: [],
    terminated: [],
    excfilters: [],
    steps: [],
    ran: [],
    reqs: [],
    exprs: [],
    regs: [],
    layout: [],
    reads: [],
    writes: [],
    ran_async: [],
    typed: [],
    termOpen: [],
    termShows: [],
    termClears: [],
    termKills: [],
    termReplies: [],
    terms: [],
  };
  const host = {
    plugin(name, opts) {
      calls.plugin = { name, opts };
    },
    define_config() {},
    get_config() {
      return o.cfg || {};
    },
    on(name, fn) {
      calls.handlers[name] = fn;
    },
    register_command(name, fn) {
      calls.commands[name] = fn;
    },
    register_statusline_segment(name, fn) {
      calls.statusline = { name, fn };
    },
    export(obj) {
      calls.exported = obj;
    },
    echo(msg) {
      calls.echo = msg;
    },
    open_panel(opts) {
      calls.panels.push(opts);
      return calls.panels.length; // 1-based 面板 id
    },
    close_panel(id) {
      calls.closed.push(id);
    },
    // 视口可配：弹窗自适应尺寸要靠它（早先写死 80×24 ⇒ 小终端路径测不到）
    viewport: o.viewport || (() => [80, 24]),
    // just-my-code 判"源码在不在工作区"要用；默认给个假工作区
    cwd: () => o.cwd || '/tmp/proj',
    text: {
      // 测试桩：显示宽度按字符数算（CJK 双宽的行为在真机上验，这里只测结构）
      width: (s) => String(s).length,
      truncate: (s, w) => String(s).slice(0, w),
      pad: (s, w) => String(s).padEnd(w),
    },
    draw: {
      text: (x, y, t, o2) => calls.draws.push({ x, y, t, style: o2 && o2.style }),
      rect: (x, y, w, h, o2) => calls.draws.push({ rect: [x, y, w, h], title: o2 && o2.title }),
      hline: () => {},
      vline: () => {},
      fill: () => {},
      push_clip: () => {},
      push_scroll: () => {},
      pop: () => {},
      done: () => 'DONE',
    },
    picker: {
      define: (n, o2) => (calls.picker = { n, o: o2 }),
      run: () => {},
    },
    command_args: () => o.args || [],
    loaded_plugins: () => (o.loaded_plugins ? o.loaded_plugins() : []),
    keymap: o.keymap,
    run_command: (name) => {
      calls.ran.push(name);
      return true;
    },
    layout: {
      get: () => {
        calls.layout.push('get');
        return o.layout_get ? o.layout_get() : '{}';
      },
      restore: (json) => {
        calls.layout.push('restore:' + json);
      },
    },
    run_async: (cmd) => {
      calls.ran_async.push(cmd);
      return Promise.resolve(o.home || '/home/test');
    },
    run: (cmd) => {
      calls.ran_async.push(cmd);
      return o.home || '/home/test';
    },
    // 跨平台家目录（插件已从 `helix.run('printf %s "$HOME"')` 换成它）
    home_dir: () => o.home || '/home/test',
    cwd: () => o.cwd || '',
    read_file: (path) => {
      calls.reads.push(path);
      if (o.files && Object.prototype.hasOwnProperty.call(o.files, path)) return o.files[path];
      if (o.history === undefined) throw new Error('ENOENT');
      return o.history;
    },
    write_file: (path, text) => {
      calls.writes.push([path, text]);
    },
    buffer: {
      list: () => (o.current_doc ? [{ id: 7, path: o.current_doc.path, language: o.current_doc.language || "rust" }] : [{ id: 7, path: null, language: o.language || "rust" }]),
      current: () => 7,
    },
    set_register: (text, reg) => {
      calls.regs.push(text);
    },
    set_readonly: (on, all) => {
      calls.ran.push(`readonly:${on}:${all ? 'all' : 'doc'}`);
    },
    pane: {
      list: () => (o.panes ? o.panes() : []),
      focus_dir: (id, dir) => {
        if (o.focus) o.focus(id + ":" + dir);
      },
      focus_panel: (id) => {
        if (o.focus) o.focus("panel:" + id);
      },
      focus: (id) => {
        if (o.focus) o.focus(id);
      },
    },
    open_popup: (opts) => {
      calls.popup = opts;
      return 1;
    },
    // 核心弹窗（ask_text 现在委托给它）；calls.popup 同时镜像一份，老用例照旧可读
    dialog: o.noDialog ? undefined : {
      prompt: (opts) => {
        calls.dialog = opts;
        calls.popup = opts;
        return 1;
      },
      confirm: (opts) => {
        calls.dialog = opts;
        return 1;
      },
      select: (opts) => {
        calls.dialog = opts;
        calls.popup = opts;
        return 1;
      },
    },
    // 单行 input 的 Enter 由**节点** onKey 收 ⇒ 弹层要自己关（核心 API）
    close_popup: (id) => {
      calls.closedPopup = id;
    },
    // 弹层里用的是组件树;测试只需要“能被调”
    el: (kind, children, opts) => ({ kind, children, opts }),
    open_file: (...args) => calls.opened.push(args),
    // 只有 o.terminal 才暴露 → 大多数既有用例的 bottom_tabs 不出现 Terminal。
    open_terminal: o.terminal
      ? (opts) => {
          calls.termOpen.push(opts);
          const id = 900 + calls.termOpen.length;
          calls.terms.push({ view_id: id, cmd: opts.cmd });
          // 模拟核心 Spawn 事件：onSpawn 在 pty 子进程起来后回调。
          if (typeof opts.onSpawn === 'function') opts.onSpawn(1234);
          return id;
        }
      : undefined,
    term_list: o.terminal ? () => calls.terms.slice() : undefined,
    term_show: o.terminal
      ? (id, visible) => {
          calls.termShows.push([id, visible]);
        }
      : undefined,
    term_clear: o.terminal
      ? (id) => {
          calls.termClears.push(id);
        }
      : undefined,
    term_kill: o.terminal
      ? (id) => {
          calls.termKills.push(id);
          calls.terms = calls.terms.filter((t) => t.view_id !== id);
        }
      : undefined,
    set_virtual_text: (...args) => calls.vt.push({ args }),
    set_highlight: (path, sr, sc, er, ec, style) =>
      calls.highlights.push({ path, sr, sc, er, ec, style }),
    set_theme: (obj) => calls.theme.push(obj),
    get_style: (scope) => (o.styles && o.styles[scope]) || null,
    dap: {
      sessions: () => (o.sessions ? o.sessions() : []),
      switch_frame: (frame) => {
        calls.frames_switched.push(frame);
        return Promise.resolve();
      },
      stack_frames: (thread, id) => {
        calls.frames.push([thread, id]);
        if (o.stack_frames) return o.stack_frames(thread);
        return Promise.resolve(o.frames ? o.frames(thread) : []);
      },
      scopes: (frame) => {
        calls.scopes.push(frame);
        return Promise.resolve(o.scopes ? o.scopes(frame) : []);
      },
      variables: (ref, id, start, count) => {
        calls.variables.push([ref, id, start, count]);
        const v = o.variables ? o.variables(ref, id, start, count) : [];
        return v instanceof Error ? Promise.reject(v) : Promise.resolve(v);
      },
      eval: (expr) => {
        calls.eval.push(expr);
        const v = o.eval ? o.eval(expr) : { result: '1', type: 'i32' };
        return v instanceof Error ? Promise.reject(v) : Promise.resolve(v);
      },
      set_expression: (expr, value, frame) => {
        calls.exprs.push([expr, value, frame]);
        return Promise.resolve({ value, type: 'i32', variablesReference: 0 });
      },
      modules: (start, count) => {
        const params = { startModule: start, moduleCount: count };
        calls.reqs.push(['modules', params]);
        const v = o.request ? o.request('modules', params) : [];
        return Promise.resolve(v).then((r) => (r && r.modules) || r || []);
      },
      loaded_sources: () => {
        const params = {};
        calls.reqs.push(['loadedSources', params]);
        const v = o.request ? o.request('loadedSources', params) : [];
        return Promise.resolve(v).then((r) => (r && r.sources) || r || []);
      },
      set_variable: (reference, name, value) => {
        const params = { variablesReference: reference, name, value };
        calls.reqs.push(['setVariable', params]);
        const v = o.request ? o.request('setVariable', params) : { value };
        return Promise.resolve(v);
      },
      completions: (text, column, frame) => {
        const params = { text, column, frameId: frame };
        calls.reqs.push(['completions', params]);
        const v = o.request ? o.request('completions', params) : [];
        return Promise.resolve(v).then((r) => (r && r.targets) || r || []);
      },
      exception_info: (thread) => {
        const params = { threadId: thread };
        calls.reqs.push(['exceptionInfo', params]);
        const v = o.request ? o.request('exceptionInfo', params) : {};
        return Promise.resolve(v);
      },
      disassemble: (reference, count, offset, instructionOffset) => {
        const params = {
          memoryReference: reference,
          offset: offset || 0,
          instructionOffset: instructionOffset || 0,
          instructionCount: count,
          resolveSymbols: true,
        };
        calls.reqs.push(['disassemble', params]);
        calls.typed.push('disassemble');
        const v = o.request ? o.request('disassemble', params) : [];
        return Promise.resolve(v).then((r) => (r && r.instructions) || r || []);
      },
      read_memory: (reference, count, offset) => {
        const params = { memoryReference: reference, offset: offset || 0, count };
        calls.reqs.push(['readMemory', params]);
        calls.typed.push('read_memory');
        const v = o.request ? o.request('readMemory', params) : {};
        return Promise.resolve(v);
      },
      write_memory: (reference, data, offset) => {
        const params = { memoryReference: reference, offset: offset || 0, data };
        calls.reqs.push(['writeMemory', params]);
        calls.typed.push('write_memory');
        const v = o.request ? o.request('writeMemory', params) : {};
        return Promise.resolve(v);
      },
      data_breakpoint_info: (reference, name, frame) => {
        const params = { variablesReference: reference, name, frameId: frame };
        calls.reqs.push(['dataBreakpointInfo', params]);
        calls.typed.push('data_breakpoint_info');
        const v = o.request ? o.request('dataBreakpointInfo', params) : {};
        return Promise.resolve(v);
      },
      set_data_breakpoints: (breakpoints) => {
        const params = { breakpoints };
        calls.reqs.push(['setDataBreakpoints', params]);
        calls.typed.push('set_data_breakpoints');
        const v = o.request ? o.request('setDataBreakpoints', params) : [];
        return Promise.resolve(v).then((r) => (r && r.breakpoints) || r || []);
      },
      set_function_breakpoints: (breakpoints) => {
        const params = { breakpoints };
        calls.reqs.push(['setFunctionBreakpoints', params]);
        calls.typed.push('set_function_breakpoints');
        const v = o.request ? o.request('setFunctionBreakpoints', params) : [];
        return Promise.resolve(v).then((r) => (r && r.breakpoints) || r || []);
      },
      set_instruction_breakpoints: (breakpoints) => {
        const params = { breakpoints };
        calls.reqs.push(['setInstructionBreakpoints', params]);
        calls.typed.push('set_instruction_breakpoints');
        const v = o.request ? o.request('setInstructionBreakpoints', params) : [];
        return Promise.resolve(v).then((r) => (r && r.breakpoints) || r || []);
      },
      reply_run_in_terminal: (id, seq, result) => {
        calls.termReplies.push([id, seq, result]);
        return Promise.resolve();
      },
      request: (method, params) => {
        calls.reqs.push([method, params]);
        const v = o.request ? o.request(method, params) : { value: params && params.value };
        return v instanceof Error ? Promise.reject(v) : Promise.resolve(v);
      },
      threads: (id) => Promise.resolve(o.threads ? o.threads(id) : []),
      next: () => {
        calls.steps.push('next');
        return Promise.resolve();
      },
      step_in: () => {
        calls.steps.push('step_in');
        return Promise.resolve();
      },
      step_out: () => {
        calls.steps.push('step_out');
        return Promise.resolve();
      },
      continue: () => {
        calls.steps.push('continue');
        return Promise.resolve();
      },
      pause: () => {
        calls.steps.push('pause');
        return Promise.resolve();
      },
      switch_session: (id) => {
        calls.switched.push(id);
        return Promise.resolve();
      },
      terminate: (id) => {
        calls.terminated.push(id);
        return Promise.resolve();
      },
      set_exception_breakpoints: (filters) => {
        calls.excfilters.push(filters);
        return Promise.resolve();
      },
      set_breakpoint: (...args) => {
        calls.setbp.push(args);
        return Promise.resolve();
      },
      breakpoint_locations: (path, row, opts) => {
        calls.bplocs.push([path, row, opts]);
        const v = o.breakpoint_locations
          ? o.breakpoint_locations(path, row, opts)
          : [];
        return Promise.resolve(v);
      },
      remove_breakpoint: (...args) => {
        calls.rmbp.push(args);
        return Promise.resolve();
      },
      list_breakpoints: () => o.breakpoints || [],
    },
  };
  if (o.noTypedDap) {
    for (const name of [
      'disassemble',
      'read_memory',
      'write_memory',
      'data_breakpoint_info',
      'set_data_breakpoints',
      'set_function_breakpoints',
      'set_instruction_breakpoints',
    ]) {
      delete host.dap[name];
    }
  }
  return { host, calls };
}

/// 模拟引擎对 `el("input")` 的编辑：单字符/退格由**核心**路由到 input 节点，
/// 不走弹窗 onKey。桩里就把它等效成"追加字符 + 调 onChange"。
function type_into(popup, text) {
  // 核心弹窗（dialog.prompt）：值由核心维护，桩里直接改传入的 value 再触发回调
  if (popup && popup.on_submit && !popup.render) {
    const v = String(popup.value || "");
    popup.value = text && text.backspace ? v.slice(0, -1) : v + text;
    return popup.value;
  }
  const kids = (n) => (Array.isArray(n) ? n : []);
  const find = (n) => {
    if (!n || typeof n !== "object") return null;
    if (n.kind === "input") return n;
    for (const c of kids(n.children)) {
      const hit = find(c);
      if (hit) return hit;
    }
    return null;
  };
  const tree = popup.render();
  const input = find(tree);
  assert.ok(input, "弹窗里应有 input 节点");
  // 叶子节点的属性放第二个参数 ⇒ 桩里落在 children（不是 opts）
  // `helix.el("input", {…})` ⇒ 属性在第二参（桩里落在 children）；写成 `el("input", [], {…})` 则在 opts
  const props =
    input.children && !Array.isArray(input.children) ? input.children : (input.opts || {});
  const next =
    text && text.backspace
      ? String(props.value || "").slice(0, -1) // 退格由核心处理：删掉最后一个字符
      : String(props.value || "") + text;
  if (typeof props.onChange === "function") props.onChange(next);
  return next;
}

/// Enter：焦点在 input 时核心把它路由给**节点**的 onKey（不到弹窗）
function press_enter(popup) {
  if (popup && popup.on_submit && !popup.render) {
    popup.on_submit(popup.value || "");
    return "close";
  }
  const find = (n) => {
    if (!n || typeof n !== "object") return null;
    if (n.kind === "input") return n;
    for (const c of Array.isArray(n.children) ? n.children : []) {
      const hit = find(c);
      if (hit) return hit;
    }
    return null;
  };
  const input = find(popup.render());
  const props = input && !Array.isArray(input.children) ? input.children : null;
  if (props && typeof props.onKey === "function") return props.onKey({ name: "Enter" });
  return popup.onKey({ name: "Enter" });
}

function load(opts) {
  const { host, calls } = make_host(opts);
  global.helix = host;
  delete require.cache[require.resolve(PLUGIN)];
  require(PLUGIN);
  return { calls, api: calls.exported };
}

const stopped = {
  id: 1,
  name: 'lldb-dap',
  state: 'stopped',
  active: true,
  thread: 1,
  frame: { id: 11, name: 'main', line: 41, column: 0 },
};


module.exports = { make_host, load, tick, type_into, press_enter, stopped };
