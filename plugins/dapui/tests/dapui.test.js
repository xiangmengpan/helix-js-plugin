// dapui node 级测试 —— 变量树懒加载 / 底部 REPL·Output 双 tab / 状态栏段 / 键位穿透。
// 运行:node --test plugins/dapui/tests/dapui.test.js
// 原理:插件顶层直接用 `helix.*`，所以 require 之前注入最小桩；桩里的 `helix.dap.*`
//      返回立刻 resolve 的 Promise（异步链路用 `await tick()` 等一拍）。
'use strict';

const { test, beforeEach } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');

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
      list: () => (o.current_doc ? [{ id: 7, path: o.current_doc.path }] : []),
      current: () => (o.current_doc ? 7 : null),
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
    set_virtual_text: (...args) => calls.vt.push({ args }),
    set_highlight: (path, sr, sc, er, ec, style) =>
      calls.highlights.push({ path, sr, sc, er, ec, style }),
    set_theme: (obj) => calls.theme.push(obj),
    get_style: (scope) => (o.styles && o.styles[scope]) || null,
    dap: {
      sessions: () => (o.sessions ? o.sessions() : []),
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

beforeEach(() => {
  delete global.helix;
});

// ── 变量树 ──

test('自动展开不抢焦点(默认),focus_on_auto_open = true 才抢', async () => {
  const focused = [];
  const mk = (cfg) =>
    load({
      cfg,
      sessions: () => [stopped],
      frames: () => [{ id: 11, name: 'main', source: '/tmp/m.rs', line: 1, column: 0 }],
      scopes: () => [],
      panes: () => [{ id: 0, kind: 'EditorView', focused: true }],
      focus: (id) => focused.push(id),
    });
  const a = mk({});
  a.calls.handlers['dap-stopped']();
  await tick();
  await tick();
  // 现在开面板前会先 focus_editor（锚点：面板要裂在**编辑区**上，而不是当前焦点所在的那半块），
  // 开完再 focus_editor 一次（不抢焦点）⇒ 允许重复，但**绝不能**焦点跑进面板 id
  assert.ok(focused.length >= 1, '面板出现时至少要把焦点放回编辑器一次');
  assert.ok(
    focused.every((id) => id === 0),
    `焦点必须留在编辑器（不能被面板抢走）: ${JSON.stringify(focused)}`,
  );
  assert.equal(a.calls.panels.length, 2, 'full 布局打开右栏 + 底部');

  focused.length = 0;
  const b = mk({ focus_on_auto_open: true });
  b.calls.handlers['dap-stopped']();
  await tick();
  await tick();
  // 抢焦点模式下也不再"开完把焦点送回编辑器"；开之前的锚点调用（id 0）允许存在
  assert.ok(
    !focused.includes(b.api.T.panel_id),
    `抢焦点时不应该把焦点送进编辑器: ${JSON.stringify(focused)}`,
  );
});

test('命中停止 ⇒ 自动开右侧面板 + 树里出现栈帧/作用域', async () => {
  const { calls, api } = load({
    cfg: { max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/main.rs', line: 41, column: 0 }],
    scopes: () => [{ name: 'Local', variablesReference: 100, expensive: false }],
    variables: () => [{ name: 'x', value: '42', variablesReference: 0 }],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  assert.equal(calls.panels.length, 2, '默认 first_stop ⇒ full 布局开右栏 + 底部');
  assert.equal(calls.panels[0].side, 'right', '变量树在右侧');
  const labels = api.T.nodes.map((n) => n.label);
  assert.ok(labels.some((l) => l.includes('main')), `应有栈帧: ${JSON.stringify(labels)}`);
  assert.ok(labels.some((l) => l.includes('Local')), `应有作用域: ${JSON.stringify(labels)}`);
});

test('展开节点只拉一次 variables(再展开用缓存)', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/main.rs', line: 0, column: 0 }],
    scopes: () => [{ name: 'Local', variablesReference: 100, expensive: false }],
    variables: () => [{ name: 'x', value: '1', variablesReference: 0 }],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const scope = api.T.nodes.find((n) => n.label === 'Local');
  api.T.cursor = api.T.nodes.indexOf(scope);
  api.key_tree({ name: 'l' });
  await tick();
  assert.equal(calls.variables.length, 1, '第一次展开拉一次');
  assert.equal(calls.variables[0][0], 100, '请求的 reference');
  api.key_tree({ name: 'h' });
  const scope2 = api.T.nodes.find((n) => n.label === 'Local');
  api.T.cursor = api.T.nodes.indexOf(scope2);
  api.key_tree({ name: 'l' });
  await tick();
  assert.equal(calls.variables.length, 1, '第二次展开命中缓存');
});

test('增量 flatten：展开/折叠只改可见段，不整树重建', async () => {
  const vars = [
    { name: 'a', value: '1', type: 'int', variablesReference: 0 },
    { name: 'b', value: '2', type: 'int', variablesReference: 0 },
    { name: 'c', value: '3', type: 'int', variablesReference: 0 },
  ];
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/main.rs', line: 0, column: 0 }],
    scopes: () => [{ name: 'Local', variablesReference: 100 }],
    variables: () => vars,
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const scope = api.T.nodes.find((n) => n.label === 'Local');
  assert.ok(scope, '应有 Local 作用域');
  const before = api.T.rebuilds;

  api.T.cursor = api.T.nodes.indexOf(scope);
  api.key_tree({ name: 'l' });
  await tick();
  assert.equal(api.T.rebuilds, before, '展开不应触发全量 flatten');
  const at = api.T.nodes.indexOf(scope);
  assert.deepEqual(
    api.T.nodes.slice(at + 1, at + 4).map((n) => n.label),
    ['a', 'b', 'c'],
    '子节点应插在作用域后面',
  );
  assert.equal(api.T.cursor, at, '光标应留在展开的节点上');

  api.key_tree({ name: 'h' });
  assert.equal(api.T.rebuilds, before, '折叠不应触发全量 flatten');
  assert.ok(!api.T.nodes.includes(api.T.cache[scope.id][0]), '折叠后子节点应移出可见列表');

  api.T.cursor = api.T.nodes.indexOf(scope);
  api.key_tree({ name: 'l' });
  assert.equal(api.T.rebuilds, before, '命中缓存再展开也不应全量重建');
  assert.equal(api.T.nodes.indexOf(scope) + 1, api.T.nodes.indexOf(api.T.cache[scope.id][0]));
});

test('树排版：名字/值/类型三段分开（值里不再带 :类型）', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2, panel_size: 40 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 7 }],
    variables: () => [
      { name: 'buf', value: 'hello world and more', type: 'char[64]', variablesReference: 0 },
      { name: 'n', value: '42', type: 'int', variablesReference: 0 },
    ],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const buf = api.T.nodes.find((n) => n.label === 'buf');
  assert.ok(buf, '应有 buf 节点');
  assert.equal(buf.value, 'hello world and more', 'value 只存值，不带 :类型');
  assert.equal(buf.type, 'char[64]', 'type 独立字段');
  // 渲染出来的两行里，类型都在（截断后也留可见片段）
  calls.draws.length = 0;
  api.render_tree(null, { width: 60, height: 14 });
  const text = calls.draws.map((d) => (typeof d.t === 'string' ? d.t : JSON.stringify(d.t))).join('\n');
  assert.ok(/char\[64\]/.test(text) || /char/.test(text), `类型应出现在渲染结果: ${text.slice(0, 200)}`);
});

test('树排版：长值截断并标出还剩多少字符', () => {
  const { api } = load({ cfg: {} });
  const long = 'x'.repeat(80);
  const got = api.fit_value(long, 20);
  assert.ok(got.length < long.length, '应截断');
  assert.ok(/\(\+\d+\)$/.test(got), `应带 (+N) 提示: ${got}`);
});

test('监视失败：值列只显示 `?`，原因放右侧提示（不撑爆一行）', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', labels: 'en' },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 7 }],
    variables: () => [],
    // 求值失败：模拟"换了个程序，老监视表达式不存在了"
    // 桩约定：返回 `Error` 实例 ⇒ 变成 rejected promise（跟真机一致）
    eval: () => new Error("Error: <user expression 1>:1:1: use of undeclared identifier 'v'"),
  });
  api.T.watches = ['v'];
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const w = api.T.nodes.find((n) => n.kind === 'var' && n.label === 'v');
  assert.ok(w, '应有监视节点');
  assert.equal(w.value, '?', '值位置只放 ?');
  // hint 会被 `short_err` 压到 40 字以内，测关键词就够
  assert.ok(/undeclared/.test(String(w.hint)), `原因应在 hint: ${w.hint}`);
  assert.equal(w.error, true);
});

test('作用域展开后为空 ⇒ 标 (empty)，不让人以为还在加载', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 1 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Globals', variablesReference: 9 }],
    variables: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const globals = api.T.nodes.find((n) => n.label === 'Globals');
  assert.ok(globals, '应有 Globals 节点');
  api.T.cursor = api.T.nodes.indexOf(globals);
  api.key_tree({ name: 'l' });
  await tick();
  await tick();
  const g2 = api.T.nodes.find((n) => n.label === 'Globals');
  assert.equal(g2.hint, '(empty)', `空作用域应有 (empty) 标记: ${g2.hint}`);
});

test('just_my_code：单步落到工作区外 ⇒ 自动 stepOut；断点停库里不动', async () => {
  const outside = [
    { id: 1, name: 'core::iter::sum', source: '/root/.rustup/toolchains/x/library/core/src/iter.rs', line: 5, column: 0 },
  ];
  // ① 单步（reason=step）⇒ 发 stepOut，且不渲染这一帧
  let ctx = load({
    cfg: { open_on: 'off', just_my_code: true },
    cwd: '/tmp/proj',
    sessions: () => [stopped],
    frames: () => outside,
    scopes: () => [],
  });
  ctx.calls.handlers['dap-stopped']({ id: 1, reason: 'step', thread_id: 1 });
  await tick();
  await tick();
  assert.ok(
    ctx.calls.reqs.some(([m]) => m === 'stepOut'),
    `应自动 stepOut: ${JSON.stringify(ctx.calls.reqs)}`,
  );

  // ② 断点停在库里 ⇒ 原地停，不许自动跳走
  ctx = load({
    cfg: { open_on: 'off', just_my_code: true },
    cwd: '/tmp/proj',
    sessions: () => [stopped],
    frames: () => outside,
    scopes: () => [],
  });
  ctx.calls.handlers['dap-stopped']({ id: 1, reason: 'breakpoint', thread_id: 1 });
  await tick();
  await tick();
  assert.ok(
    !ctx.calls.reqs.some(([m]) => m === 'stepOut'),
    '断点停在库代码里不应自动跳走',
  );
});

test('树搜索：命中递归保留祖先、光标跳到命中项、n 循环', async () => {
  const vars = [
    { name: 'alpha', value: '1', type: 'int', variablesReference: 0 },
    { name: 'beta', value: '2', type: 'int', variablesReference: 0 },
  ];
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/proj/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 7 }],
    variables: () => vars,
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  api.T.filter = 'beta';
  api.flatten();
  const labels = api.T.nodes.map((n) => n.label);
  assert.ok(labels.includes('beta'), `应保留命中项: ${JSON.stringify(labels)}`);
  assert.ok(!labels.includes('alpha'), '非命中项应被过滤');
  assert.ok(labels.includes('Locals'), '祖先要保留（否则命中项看不到）');
  // 光标跳转 + 循环（只有一处命中 ⇒ n 原地）
  const idx = api.T.nodes.findIndex((n) => n.label === 'beta');
  api.T.cursor = 0;
  assert.equal(api.jump_match(1), 'handled');
  assert.equal(api.T.cursor, idx, 'n 应跳到命中项');
});

test('值里重复类型名 ⇒ 简化（`Point @ 0x…` → `…`）', () => {
  const { api } = load({ cfg: {} });
  // lldb 常见形态：值 = 类型名 + 地址
  assert.equal(api.trim_value('rsdbg::Point @ 0x7fffffffea88', 'rsdbg::Point'), '…');
  // 值就是类型名（Vec 的 summary）
  assert.equal(api.trim_value('alloc::vec::Vec<int, Global>', 'alloc::vec::Vec<int, Global>'), '…');
  // 有真实内容 ⇒ 保留（去掉重复的类型前缀）
  assert.equal(api.trim_value('rsdbg::Point { x: 1, y: 2 }', 'rsdbg::Point'), '{ x: 1, y: 2 }');
  // 跟类型无关的值 ⇒ 原样
  assert.equal(api.trim_value('42', 'int'), '42');
  assert.equal(api.trim_value('hello', ''), 'hello');
});

test('栈帧名：demangle 后缩短成 main/add；重名加模块；mangled 折叠进系统帧', async () => {
  const { api } = load({ cfg: {} });
  // 缩短规则
  assert.equal(api.frame_display('rsdbg::main', 'short'), 'main');
  assert.equal(api.frame_display('rsdbg::Point::len', 'short'), 'len');
  assert.equal(api.frame_display('rsdbg::Point::len', 'keeper'), 'Point::len');
  assert.equal(api.frame_display('rsdbg::add', 'full'), 'rsdbg::add');
  // 泛型 / hash / 闭包
  assert.equal(api.frame_display('core::ptr::drop_in_place<alloc::vec::Vec<u8>>', 'short'), 'drop_in_place');
  assert.equal(api.frame_display('rsdbg::add::h1234567890abcdef', 'short'), 'add');
  assert.equal(api.frame_display('rsdbg::main::{closure#0}', 'short'), 'main');
  // C++ 的 operator<< 不能被当成泛型剥掉
  assert.equal(api.frame_display('std::ostream::operator<<', 'short'), 'operator<<');
  // mangled ⇒ 当系统帧
  assert.equal(api.looks_mangled('_RNvCs1TQt3UJmI7b_5rsdbg4main'), true);
  assert.equal(api.looks_mangled('_ZN5rsdbg3addE'), true);
  assert.equal(api.looks_mangled('rsdbg::add'), false);
});

test('栈帧：mangled 的帧即使有源码也折叠进系统帧', async () => {
  const frames = [
    { id: 1, name: 'rsdbg::main', source: '/tmp/rsdbg/src/main.rs', line: 8, column: 0 },
    { id: 2, name: '_RNvCs1TQt3UJmI7b_5rsdbg4main', source: '/tmp/x/function.rs', line: 250, column: 0 },
  ];
  const { calls, api } = load({
    cfg: { open_on: 'off' },
    sessions: () => [stopped],
    frames: () => frames,
    scopes: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const labels = api.T.nodes.map((n) => n.label);
  assert.ok(labels.some((l) => l.startsWith('main')), `应有 main: ${JSON.stringify(labels)}`);
  assert.ok(
    labels.some((l) => /system frames/.test(l)),
    `mangled 帧应折叠: ${JSON.stringify(labels)}`,
  );
  assert.ok(!labels.some((l) => l.startsWith('_R')), '不应出现原始 mangled 名');
});

test('分组名语言：labels = zh-CN 时针局部/全局是中文', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 1, labels: 'zh-CN' },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [
      { name: 'Locals', variablesReference: 7 },
      { name: 'Globals', variablesReference: 8 },
    ],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const labels = api.T.nodes.map((n) => n.label);
  assert.ok(labels.includes('局部'), `应有「局部」: ${JSON.stringify(labels)}`);
  assert.ok(labels.includes('全局'), `应有「全局」: ${JSON.stringify(labels)}`);
});

test('max_nodes 截断 + 截断提示', async () => {
  const many = Array.from({ length: 30 }, (_, i) => ({
    name: 'v' + i,
    value: String(i),
    variablesReference: 0,
  }));
  const { calls, api } = load({
    cfg: { open_on: 'off', max_nodes: 10, max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/main.rs', line: 0, column: 0 }],
    scopes: () => [{ name: 'Local', variablesReference: 100, expensive: false }],
    variables: () => many,
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const scope = api.T.nodes.find((n) => n.label === 'Local');
  api.T.cursor = api.T.nodes.indexOf(scope);
  api.key_tree({ name: 'l' });
  await tick();
  assert.ok(api.T.nodes.length <= 11, `节点应被压住: ${api.T.nodes.length}`);
  assert.ok(api.T.nodes.some((n) => n.label.includes('truncated')), '应有截断提示');
});

// ── t / f：切线程与栈帧（只影响本面板的查看/求值） ──

test('展开非当前帧节点 ⇒ 用 scopes(frame) 取作用域(不是 variables)', async () => {
  const frames = [
    // 路径要在桩工作区 `/tmp/proj` 里（否则按"工作区外 = 系统帧"被折叠）
    { id: 11, name: 'main', source: '/tmp/proj/m.rs', line: 10, column: 0 },
    { id: 12, name: 'inner', source: '/tmp/proj/m.rs', line: 20, column: 0 },
  ];
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => frames,
    scopes: (frame) => (frame === 12 ? [{ name: 'Args', variablesReference: 200 }] : []),
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const node = api.T.nodes.find((n) => n.frame === 12);
  assert.ok(node, `应有内层帧节点: ${JSON.stringify(api.T.nodes.map((n) => n.label))}`);
  api.T.cursor = api.T.nodes.indexOf(node);
  calls.scopes.length = 0;
  api.key_tree({ name: 'l' });
  await tick();
  assert.deepEqual(calls.scopes, [12], '按帧 id 拉 scopes');
  assert.deepEqual(calls.variables, [], '不该去调 variables(帧没有 variablesReference)');
  assert.ok(api.T.nodes.some((n) => n.label === 'Args'), '作用域进了树');
});

test('既无 ref 也无 frame 的节点展开 ⇒ 变不可展开,不抛', () => {
  const { api } = load({ cfg: {}, sessions: () => [] });
  const node = { id: 'x', depth: 0, label: 'x', value: '', expandable: true, expanded: false };
  api.T.nodes = [node];
  api.expand_node(node, 0);
  assert.equal(node.expandable, false, '没有可展开内容 ⇒ 摘掉 expandable');
  assert.equal(node.loading, false, '不该停在 loading 态');
});

// ── 底部面板：REPL / Output ──

test('底部面板:三个 tab 手绘 + Tab 循环 + 命令直达', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  api.open_bottom('repl');
  assert.equal(calls.panels[0].side, 'bottom', 'REPL/Output/Breakpoints 在底部');
  calls.draws.length = 0;
  api.render_bottom(null, { width: 80, height: 12 });
  let texts = calls.draws.map((d) => d.t).join('|');
  assert.ok(texts.includes('▸REPL'), `tab 条应标出当前 tab: ${texts}`);
  assert.ok(texts.includes('Output'), `tab 条应有 Output: ${texts}`);
  assert.ok(texts.includes('Breakpoints'), `tab 条应有 Breakpoints: ${texts}`);
  // Tab 循环 REPL → Output → Breakpoints → REPL
  api.key_bottom({ name: 'Tab' });
  assert.equal(api.B.tab, 'output');
  api.key_bottom({ name: 'Tab' });
  assert.equal(api.B.tab, 'breakpoints');
  api.key_bottom({ name: 'Tab' });
  assert.equal(api.B.tab, 'repl');
  // REPL 页里数字是**输入**（要能写 `1+1`）
  api.B.input = '';
  api.key_bottom({ name: '3' });
  assert.equal(api.B.input, '3', 'REPL 页里 3 应作为输入');
  assert.equal(api.B.tab, 'repl', 'REPL 页里 3 不应切页');
  // 其它页切页走 Tab 或命令（不再有 1/2/3 快捷键）
  api.B.input = '';
  api.key_bottom({ name: 'Tab' }); // → output
  assert.equal(api.B.tab, 'output');
  api.key_bottom({ name: '3' });
  assert.equal(api.B.tab, 'output', 'Output 页里 3 不再直达断点页');
  calls.commands['dapui-breakpoints']();
  assert.equal(api.B.tab, 'breakpoints');
  // Esc = 回编辑器(面板保留)：不关面板
  api.key_bottom({ name: 'Esc' });
  assert.deepEqual(calls.closed, [], 'Esc 不该关面板');
  // q(非 REPL 页) = 关面板
  api.key_bottom({ name: 'q' });
  assert.deepEqual(calls.closed, [1]);
});

test('REPL: 输入 → Enter 求值,结果进转录', async () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  api.open_bottom('repl');
  for (const ch of 'total') api.key_bottom({ name: ch });
  assert.equal(api.B.input, 'total');
  api.key_bottom({ name: 'Enter' });
  await tick();
  assert.deepEqual(calls.eval, ['total']);
  const last = api.B.transcript[api.B.transcript.length - 1];
  assert.match(last.text, /total => 1 \(i32\)/, `求值结果: ${last.text}`);
});

test('REPL: 求值失败 ⇒ 一行红字，不抛', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    eval: () => new Error('no such symbol'),
  });
  api.open_bottom('repl');
  for (const ch of 'foo') api.key_bottom({ name: ch });
  api.key_bottom({ name: 'Enter' });
  await tick();
  const last = api.B.transcript[api.B.transcript.length - 1];
  assert.match(last.text, /!!/, `错误行: ${last.text}`);
  assert.match(last.text, /no such symbol/);
  assert.equal(last.style, 'error');
});

test('REPL: ↑↓ 翻历史', () => {
  const { api } = load({ cfg: {}, sessions: () => [stopped] });
  api.open_bottom('repl');
  api.B.history = ['a', 'b'];
  api.key_bottom({ name: 'Up' });
  assert.equal(api.B.input, 'b', '最近的一条');
  api.key_bottom({ name: 'Up' });
  assert.equal(api.B.input, 'a');
  api.key_bottom({ name: 'Down' });
  assert.equal(api.B.input, 'b');
});

test('Output: 多行块按行拆开、半行拼接、环形上限', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  api.open_bottom('output');
  // 一个块里有多行 ⇒ 拆成多条（以前会粘成一行，面板里就不换行了）
  calls.handlers['dap-output']({ id: 1, category: 'build', output: 'a\nb\n' });
  assert.deepEqual(
    api.B.output.map((l) => l.text),
    ['a', 'b'],
  );
  // 半行：下一块接上
  calls.handlers['dap-output']({ id: 1, category: 'build', output: 'cc ' });
  calls.handlers['dap-output']({ id: 1, category: 'build', output: 'hello.c\n' });
  assert.equal(api.B.output.at(-1).text, 'cc hello.c');
  // 环形上限 + 跟随
  for (let i = 0; i < 520; i++) calls.handlers['dap-output']({ id: 1, output: 'line' + i + '\n' });
  assert.equal(api.B.output.length, 500, '环形上限');
  assert.equal(api.B.follow, true, '默认跟随尾部');
  api.key_bottom({ name: 'k' });
  assert.equal(api.B.follow, false, '翻看后停跟随');
  api.key_bottom({ name: 'G' });
  assert.equal(api.B.follow, true, 'G 回尾部并恢复跟随');
});

test('Output: 默认全部会话；s 循环过滤；构建输出（id=0）始终可见', () => {
  const first = { ...stopped, id: 1 };
  const other = { ...stopped, id: 2, active: false };
  const { calls, api } = load({ cfg: {}, sessions: () => [first, other] });
  api.open_bottom('output');
  calls.handlers['dap-output']({ id: 1, output: 'one\n' });
  calls.handlers['dap-output']({ id: 2, output: 'two\n' });
  calls.handlers['dap-output']({ id: 0, category: 'build', output: 'build\n' });
  assert.deepEqual(api.visible_output().map((l) => l.text), ['one', 'two', 'build']);
  assert.equal(api.B.out_session, null);

  // s：全部 → #1 → #2 → 全部；构建输出始终在
  calls.commands['dapui-output-session']();
  assert.equal(api.B.out_session, 1);
  assert.deepEqual(api.visible_output().map((l) => l.text), ['one', 'build']);
  calls.commands['dapui-output-session']();
  assert.equal(api.B.out_session, 2);
  assert.deepEqual(api.visible_output().map((l) => l.text), ['two', 'build']);
  calls.commands['dapui-output-session']();
  assert.equal(api.B.out_session, null);
  assert.deepEqual(api.visible_output().map((l) => l.text), ['one', 'two', 'build']);

  // 切活动会话不再隐含改变输出过滤
  first.active = false;
  other.active = true;
  assert.deepEqual(api.visible_output().map((l) => l.text), ['one', 'two', 'build']);

  // 新会话 created 只清它自己的旧行，不碰别的
  calls.handlers['dap-session']({ kind: 'created', id: 2 });
  assert.deepEqual(api.visible_output().map((l) => l.text), ['one', 'build']);
});

test('Output: 会话结束自动回「全部」；命令可指定 all|id', () => {
  const first = { ...stopped, id: 1, active: false };
  const second = { ...stopped, id: 2, active: true };
  const { calls, api } = load({ cfg: {}, sessions: () => [first, second] });
  calls.handlers['dap-output']({ id: 1, output: 'one\n' });
  calls.handlers['dap-output']({ id: 2, output: 'two\n' });
  api.open_bottom('output');
  api.B.out_session = 2;
  assert.deepEqual(api.visible_output().map((l) => l.text), ['two']);

  calls.handlers['dap-terminated']({ id: 2 });
  assert.equal(api.B.out_session, null, '被过滤的会话结束 ⇒ 回全部');
  assert.ok(
    api.B.output.some((l) => l.text === 'two'),
    '结束会话的输出仍保留可回看',
  );

  // 指定不存在的会话：只显示全局构建输出；再按 s 回到全部
  api.B.out_session = 99;
  assert.deepEqual(api.visible_output(), []);
  calls.commands['dapui-output-session']();
  assert.equal(api.B.out_session, null);

  const cmd = load({ cfg: {}, args: ['2'], sessions: () => [stopped] });
  cmd.calls.commands['dapui-output-session']();
  assert.equal(cmd.api.B.out_session, 2);
  const all = load({ cfg: {}, args: ['all'], sessions: () => [stopped] });
  all.api.B.out_session = 2;
  all.calls.commands['dapui-output-session']();
  assert.equal(all.api.B.out_session, null);
});

test('底部面板挂独立 dapui.bottom 作用域', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [] });
  api.open_bottom('output');
  const bottom = calls.panels.find((p) => p.side === 'bottom');
  assert.equal(bottom.scope, 'dapui.bottom');
});

test('Output: stderr 用 error 样式', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  calls.handlers['dap-output']({ id: 1, category: 'stderr', output: 'boom\n' });
  assert.equal(api.B.output[0].text, 'boom', '去掉尾部换行');
  assert.equal(api.B.output[0].style, 'error');
});

// ── 状态栏段 / 键位 / 断点 ──

test('状态栏段:无会话 ⇒ null;停止 ⇒ #id ⏸ t<thread>', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [] });
  assert.equal(calls.statusline.name, 'dap');
  assert.equal(api.statusline_segment(), null);
  assert.equal(calls.statusline.fn(), null, '经核心取的段函数同一行为');
});

test('状态栏段:停止时带线程', () => {
  const { api } = load({
    cfg: {},
    sessions: () => [stopped],
    layout_get: () => ({ workspace: 'user' }),
  });
  const seg = api.statusline_segment();
  assert.equal(
    seg.text,
    '#1 \uf04c 42 main t1',
    'full 模式：帧行 + 函数 + 线程',
  );
  assert.equal(seg.style, 'error');
});

test('状态栏段:status_style=compact 只报会话+线程', () => {
  const { api } = load({
    cfg: { status_style: 'compact' },
    sessions: () => [stopped],
    layout_get: () => ({ workspace: 'user' }),
  });
  assert.equal(api.statusline_segment().text, '#1 \uf04c t1');
});

test('面板里 F5/F9/F10/F11 直接执行调试命令', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  api.key_tree({ name: 'F5' });
  api.key_tree({ name: 'F9' });
  api.key_tree({ name: 'F10' });
  api.key_tree({ name: 'F10', shift: true });
  api.key_tree({ name: 'F11' });
  api.key_tree({ name: 'F11', shift: true });
  api.key_tree({ name: 'r', alt: true });
  api.key_bottom({ name: 'F10' });
  assert.deepEqual(calls.ran, [
    'dap_start_or_continue',
    'dap_toggle_breakpoint',
    'dap_next',
    'dap_step_back',
    'dap_step_in',
    'dap_step_out',
    'dap_restart_frame',
    'dap_next',
  ]);
});

test('修饰键穿透:ctrl 组合 ignore,C-\\ 回主区,未映射键穿透', () => {
  const { api } = load({ cfg: {}, sessions: () => [] });
  assert.equal(api.key_tree({ ctrl: true, name: 'y' }), 'ignore');
  assert.equal(api.key_tree({ ctrl: true, name: '\\' }), 'handled');
  assert.equal(api.key_tree({ ctrl: true, name: '4' }), 'handled', 'C-4 与 C-\\ 同码');
  assert.equal(api.key_bottom({ ctrl: true, name: 'y' }), 'ignore');
  assert.equal(api.key_tree({ name: 'z' }), 'ignore');
});

test('断点页:行号 +1、带徽标,空态不空白', () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.rs', line: 3, verified: true, condition: 'x>1' }],
  });
  api.open_bottom('breakpoints');
  assert.equal(api.B.tab, 'breakpoints');
  calls.draws.length = 0;
  api.render_bottom(null, { width: 120, height: 12 });
  // 富文本段数组 ⇒ 拼接后再断言
  const texts = calls.draws
    .map((d) => (typeof d.t === 'string' ? d.t : d.t.map((sp) => sp.text).join('')))
    .join('|');
  assert.ok(/a\.rs:4/.test(texts), `行号应 +1（路径取末两段）: ${texts}`);
  assert.ok(texts.includes('●'), `verified 徽标: ${texts}`);
  assert.ok(texts.includes('条件: x>1'), `条件列: ${texts}`);
  assert.ok(texts.includes('a 动作'), `键位提示: ${texts}`);
});

test('断点页:d 删除 / Enter 跳转', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.rs', line: 3, verified: true }],
  });
  api.open_bottom('breakpoints');
  api.key_breakpoints({ name: 'Enter' });
  assert.deepEqual(calls.opened, [['/tmp/a.rs', { row: 3 }]], 'Enter 跳到断点行(0 起始)');
  calls.commands['dapui-breakpoint-delete']();
  await tick();
  assert.deepEqual(calls.rmbp, [['/tmp/a.rs', 3]], 'd 调 remove_breakpoint(0 起始行)');
});

test('断点页:c 改条件时把 log/hit 原样带上(核心是整组覆盖)', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.rs', line: 3, verified: true, log: 'x is {x}', hit: '5' }],
  });
  api.open_bottom('breakpoints');
  calls.commands['dapui-breakpoint-condition']();
  assert.ok(calls.popup, 'c 应弹输入层（picker 收不到纯字符键）');
  type_into(calls.popup, 'x>1'); // 字符由核心 input 节点消费
  press_enter(calls.popup);
  await tick();
  assert.deepEqual(calls.setbp, [
    ['/tmp/a.rs', 3, { column: null, condition: 'x>1', log: 'x is {x}', hit: '5' }],
  ]);
});

test('断点页:l 改日志消息(空串 = 清除该项)', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.rs', line: 0, verified: false, condition: 'n>2', log: 'old' }],
  });
  api.open_bottom('breakpoints');
  calls.commands['dapui-breakpoint-log']();
  for (let i = 0; i < 3; i++) type_into(calls.popup, { backspace: true });
  press_enter(calls.popup);
  await tick();
  assert.deepEqual(calls.setbp, [['/tmp/a.rs', 0, { column: null, condition: 'n>2', log: null, hit: null }]]);
});

test(':dapui-focus 无参数:编辑器 → 树 → 底 → 编辑器', () => {
  const focused = [];
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    panes: () => [{ id: 0, kind: 'EditorView', focused: true }],
    focus: (x) => focused.push(x),
  });
  api.open_tree();            // 树 id 1
  api.open_bottom('output');  // 底 id 2
  api.focus_editor();
  focused.length = 0;
  calls.commands['dapui-focus']();
  calls.commands['dapui-focus']();
  calls.commands['dapui-focus']();
  calls.commands['dapui-focus']();
  assert.deepEqual(focused, ['panel:1', 'panel:2', 0, 'panel:1'], '编辑器→树→底→编辑器→树');
});

test(':dapui-focus bottom|tree:直达指定面板(没开就开)', () => {
  // bottom:没开底部 ⇒ 打开并聚焦
  const b = load({
    cfg: {},
    sessions: () => [stopped],
    args: ['bottom'],
    panes: () => [{ id: 0, kind: 'EditorView' }],
  });
  b.api.open_tree();
  b.calls.commands['dapui-focus']();
  assert.equal(b.api.B.tab, 'repl', '没开底部 ⇒ 用上次记住的页(默认 repl)打开');
  assert.ok(b.calls.panels.some((p) => p.side === 'bottom'));

  // tree:已开 ⇒ 只聚焦
  const focused = [];
  const t = load({
    cfg: {},
    sessions: () => [stopped],
    args: ['tree'],
    panes: () => [{ id: 0, kind: 'EditorView' }],
    focus: (x) => focused.push(x),
  });
  t.api.open_tree();
  focused.length = 0;
  t.calls.commands['dapui-focus']();
  assert.deepEqual(focused, ['panel:1']);
});

test(':dapui-focus:面板已开 ⇒ focus_panel(实例 id);没开 ⇒ 先开', () => {
  const focused = [];
  const a = load({
    cfg: {},
    sessions: () => [stopped],
    panes: () => [{ id: 0, kind: 'EditorView', focused: true }],
    focus: (x) => focused.push(x),
  });
  a.api.open_tree();
  a.calls.commands['dapui-focus']();
  assert.deepEqual(
    focused.filter((x) => typeof x === 'string'),
    ['panel:1'],
    '按面板实例 id 聚焦（open_panel 返回 1）',
  );

  focused.length = 0;
  const b = load({ cfg: {}, sessions: () => [stopped], panes: () => [{ id: 0, kind: 'EditorView' }] });
  b.calls.commands['dapui-focus']();
  assert.equal(b.calls.panels.length, 1, '没开就先开');
});

test('面板不接管会话键:n/s/o/c/p/b/t/f/S/v/T/r/l 全部 ignore（冒泡给编辑器同一张表）', () => {
  const { api } = load({ cfg: {}, sessions: () => [stopped] });
  for (const k of ['n', 's', 'o', 'c', 'p', 'b', 't', 'f', 'S', 'v', 'T', 'r', 'R', 'K']) {
    assert.equal(api.key_tree({ name: k }), 'ignore', `${k} 必须冒泡（面板不是第二套键位表）`);
  }
  // 例外：`l` 在树里是"展开节点"（j/k/h/l 导航），这是面板**唯一**自留的同形键
  assert.equal(api.key_tree({ name: 'l' }), 'handled');
});

test('w/W:监视表达式（add → 顶部 Watches 组 + eval；W 清空）', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [],
    eval: (expr) => ({ result: expr === 'x' ? '42' : '?', type: 'int' }),
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  // 加监视：ask_text 弹层 → 输入 x → Enter
  calls.commands['dapui-watch']();
  assert.ok(calls.popup, 'w 应弹输入层');
  type_into(calls.popup, 'x'); // 单字符由核心 input 节点消费
  press_enter(calls.popup);
  await tick();
  await tick();
  await tick();
  assert.deepEqual(calls.eval, ['x'], '监视表达式被求值');
  assert.equal(api.T.watches.length, 1);
  const group = api.T.nodes.find((n) => n.id === 'watches');
  const watch = api.T.nodes.find((n) => n.id === 'w0');
  assert.ok(group, `应有 Watches 组: ${JSON.stringify(api.T.nodes.map((n) => n.label))}`);
  assert.match(watch.value, /42/, `监视值: ${watch.value}`);
  // 清空
  calls.commands['dapui-clear-watches']();
  assert.equal(api.T.watches.length, 0);
});

test('B:选中变量加/删数据断点（dataBreakpointInfo → setDataBreakpoints）', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [{ ...stopped, caps: { dataBreakpoints: true } }],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Local', variablesReference: 100 }],
    variables: () => [{ name: 'x', value: '42', variablesReference: 0 }],
    request: (method) => {
      if (method === 'dataBreakpointInfo') {
        return { dataId: 'd1', description: 'x', accessTypes: ['write'] };
      }
      return {};
    },
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const x = api.T.nodes.find((n) => n.label === 'x');
  api.T.cursor = api.T.nodes.indexOf(x);
  calls.commands['dapui-data-breakpoint']();
  await tick();
  await tick();
  const info = calls.reqs.find(([m]) => m === 'dataBreakpointInfo');
  assert.deepEqual(info[1], { variablesReference: 100, name: 'x', frameId: 11 });
  const set = calls.reqs.find(([m]) => m === 'setDataBreakpoints');
  assert.deepEqual(set[1], { breakpoints: [{ dataId: 'd1', accessType: 'write' }] });
  assert.equal(api.data_bps_for(1).length, 1);
  const row = api.bp_list().find((b) => b.kind === 'data');
  assert.equal(row.name, 'x', '断点页应显示数据断点');
  assert.equal(row.accessType, 'write');

  // Breakpoints 页 c：改 accessType 并重推。
  api.B.tab = 'breakpoints';
  api.B.bp_cursor = api.bp_list().findIndex((b) => b.kind === 'data');
  calls.commands['dapui-breakpoint-condition']();
  assert.ok(calls.dialog, '应弹访问类型选择');
  calls.dialog.on_pick(['read']);
  await tick();
  const changed = calls.reqs.filter(([m]) => m === 'setDataBreakpoints').pop();
  assert.deepEqual(changed[1], { breakpoints: [{ dataId: 'd1', accessType: 'read' }] });

  // 再按一次 B：同一个 dataId ⇒ 删除，并推送空表。
  calls.commands['dapui-data-breakpoint']();
  await tick();
  await tick();
  const last = calls.reqs.filter(([m]) => m === 'setDataBreakpoints').pop();
  assert.deepEqual(last[1], { breakpoints: [] });
  assert.equal(api.data_bps_for(1).length, 0);
});

test('变量路径:作用域 → 嵌套变量逐层拼接', () => {
  const { api } = load({});
  const group = { id: 'variables', depth: 0, kind: 'group' };
  const scopes = api.map_scopes([{ name: 'Local', variablesReference: 100 }], group);
  assert.deepEqual(scopes[0].path, ['Local']);
  const vars = api.map_variables(
    [{ name: 'self', value: '{…}', variablesReference: 200 }],
    scopes[0],
  );
  assert.deepEqual(vars[0].path, ['Local', 'self']);
  const fields = api.map_variables(
    [{ name: 'field', value: '1', variablesReference: 0 }],
    vars[0],
  );
  assert.deepEqual(fields[0].path, ['Local', 'self', 'field']);
});

test('B:嵌套变量按完整路径持久化并可再次删除', async () => {
  const { calls, api } = load({
    cwd: '/tmp/proj',
    sessions: () => [{ ...stopped, caps: { dataBreakpoints: true } }],
    request: (method) => {
      if (method === 'dataBreakpointInfo') {
        return { dataId: 'd9', description: 'field', accessTypes: ['write'] };
      }
      return {};
    },
  });
  const node = {
    kind: 'var',
    label: 'field',
    path: ['Local', 'self', 'field'],
    parent_ref: 200,
  };
  api.toggle_data_breakpoint(node);
  await tick();
  await tick();
  const info = calls.reqs.find(([m]) => m === 'dataBreakpointInfo');
  assert.deepEqual(info[1], { variablesReference: 200, name: 'field', frameId: undefined });
  const spec = api.data_specs_for({ name: 'lldb-dap' })[0];
  assert.deepEqual(spec.path, ['Local', 'self', 'field']);
  // 落盘的也是 path（不再写 scope + name）
  const saved = calls.writes.find(([p]) => String(p).endsWith('.helix/breakpoints.json'));
  const entry = JSON.parse(saved[1]).find((b) => b.kind === 'data');
  assert.deepEqual(entry.path, ['Local', 'self', 'field']);
  assert.equal(entry.scope, undefined);
  assert.equal(entry.name, undefined);

  // 同一个路径再按一次 ⇒ 删除
  api.toggle_data_breakpoint(node);
  await tick();
  await tick();
  assert.equal(api.data_specs_for({ name: 'lldb-dap' }).length, 0);
  assert.equal(api.data_bps_for(1).length, 0);
});

test('数据断点恢复:嵌套路径逐层解析；失败在 Output 提示', async () => {
  const store = JSON.stringify([
    { kind: 'data', adapter: 'lldb-dap', path: ['Local', 'self', 'field'], accessType: 'write' },
    { kind: 'data', adapter: 'lldb-dap', path: ['Local', 'self', 'missing'], accessType: 'read' },
    { kind: 'data', adapter: 'lldb-dap', path: ['Global', 'x'], accessType: 'write' },
  ]);
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    cwd: '/tmp/proj',
    files: { '/tmp/proj/.helix/breakpoints.json': store },
    sessions: () => [{ ...stopped, caps: { dataBreakpoints: true } }],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [
      { name: 'Local', variablesReference: 100 },
      { name: 'Global', variablesReference: 300 },
    ],
    variables: (ref) => {
      if (ref === 100) return [{ name: 'self', value: '{…}', variablesReference: 200 }];
      if (ref === 200) return [{ name: 'field', value: '7', variablesReference: 0 }];
      if (ref === 300) return [{ name: 'x', value: '1', variablesReference: 0 }];
      return [];
    },
    request: (method, params) => {
      if (method === 'dataBreakpointInfo') {
        if (params.name === 'field') return { dataId: 'd9', accessTypes: ['write'] };
        if (params.name === 'x') return { dataId: 'd10', accessTypes: ['write'] };
      }
      return {};
    },
  });
  calls.handlers['startup']();
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const infos = calls.reqs.filter(([m]) => m === 'dataBreakpointInfo').map(([, p]) => p);
  assert.deepEqual(
    infos.find((p) => p.name === 'field'),
    { variablesReference: 200, name: 'field', frameId: 11 },
    '嵌套变量应先取父 ref',
  );
  assert.deepEqual(
    infos.find((p) => p.name === 'x'),
    { variablesReference: 300, name: 'x', frameId: 11 },
    '同名变量按作用域路径取对 ref',
  );
  const set = calls.reqs.find(([m]) => m === 'setDataBreakpoints');
  assert.deepEqual(set[1], {
    breakpoints: [
      { dataId: 'd9', accessType: 'write' },
      { dataId: 'd10', accessType: 'write' },
    ],
  });
  assert.deepEqual(api.data_bps_for(1)[0].path, ['Local', 'self', 'field']);
  const skip = api.B.output.find((o) => o.text.includes('跳过 Local.self.missing'));
  assert.ok(skip, `应有跳过提示: ${JSON.stringify(api.B.output.map((o) => o.text))}`);
  assert.equal(skip.style, 'error');
});

test('数据断点恢复:兼容旧 scope + name 格式', async () => {
  const store = JSON.stringify([
    { kind: 'data', adapter: 'lldb-dap', scope: 'Local', name: 'x', accessType: 'read' },
  ]);
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    cwd: '/tmp/proj',
    files: { '/tmp/proj/.helix/breakpoints.json': store },
    sessions: () => [{ ...stopped, caps: { dataBreakpoints: true } }],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Local', variablesReference: 100 }],
    variables: () => [{ name: 'x', value: '1', variablesReference: 0 }],
    request: (method) => {
      if (method === 'dataBreakpointInfo') return { dataId: 'd1', accessTypes: ['write'] };
      return {};
    },
  });
  calls.handlers['startup']();
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const info = calls.reqs.find(([m]) => m === 'dataBreakpointInfo');
  assert.deepEqual(info[1], { variablesReference: 100, name: 'x', frameId: 11 });
  const set = calls.reqs.find(([m]) => m === 'setDataBreakpoints');
  assert.deepEqual(set[1], { breakpoints: [{ dataId: 'd1', accessType: 'read' }] });
  assert.deepEqual(api.data_bps_for(1)[0].path, ['Local', 'x']);
});

test('M/L:已加载模块与源码走 Picker（caps 门控）', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off' },
    sessions: () => [
      { ...stopped, caps: { modules: true, loadedSources: true } },
    ],
    request: (method) => {
      if (method === 'modules') {
        return { modules: [{ name: 'main', path: '/tmp/main', version: '1' }] };
      }
      if (method === 'loadedSources') {
        return { sources: [{ name: 'main.rs', path: '/tmp/main.rs' }] };
      }
      return {};
    },
  });

  api.open_modules_picker();
  assert.equal(calls.picker.n, 'dapui-modules');
  const modules = await calls.picker.o.items();
  assert.deepEqual(modules[0].cells, ['main', '/tmp/main', '1']);
  calls.picker.o.action(modules[0].payload);
  assert.deepEqual(calls.opened[0][0], '/tmp/main');

  api.open_loaded_sources_picker();
  assert.equal(calls.picker.n, 'dapui-loaded-sources');
  const sources = await calls.picker.o.items();
  assert.deepEqual(sources[0].cells, ['main.rs', '/tmp/main.rs']);
  calls.picker.o.action(sources[0].payload);
  assert.deepEqual(calls.opened[1][0], '/tmp/main.rs');
});

test('栈帧分组:无源码的折叠成"系统帧"一行,当前帧永远第一个', async () => {
  const frames = [
    { id: 11, name: 'add', source: '/tmp/hello.c', line: 3, column: 0 },
    { id: 12, name: 'main', source: '/tmp/hello.c', line: 7, column: 0 },
    { id: 13, name: '__libc_start_call_main', source: null, line: 0, column: 0 },
    { id: 14, name: '_start', source: null, line: 0, column: 0 },
  ];
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => frames,
    scopes: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const callstack = api.T.roots.find((n) => n.id === 'callstack');
  const labels = (callstack ? callstack.children : []).map((n) => n.label);
  assert.match(labels[0], /add/, '当前帧在 Call Stack 第一');
  assert.ok(
    labels.some((l) => /system frames/.test(l)),
    `默认英文标签下应有系统帧分组: ${JSON.stringify(labels)}`,
  );
  assert.ok(!labels.some((l) => l.includes('__libc_start')), '系统帧不直接铺在顶层');
});

test('反汇编/内存:caps 门控', () => {
  const { calls } = load({ cfg: {}, sessions: () => [stopped], args: ['0x1000'] });
  calls.commands['dapui-disassemble']();
  assert.match(calls.echo, /不支持反汇编/);
  calls.commands['dapui-memory']();
  assert.match(calls.echo, /不支持读内存/);
  assert.equal(calls.popup, null);
});

test('指令断点/内存:base64 与 hexdump', () => {
  const { api } = load({ cfg: {} });
  const bytes = [0x48, 0x65, 0x6c, 0x6c, 0x6f, 0x00, 0xff];
  assert.equal(api.b64_encode(bytes), 'SGVsbG8A/w==');
  assert.deepEqual(api.b64_decode('SGVsbG8A/w=='), bytes);
  const lines = api.hexdump_lines(bytes, '0x1000');
  assert.match(lines[0], /^0x00001000/);
  assert.match(lines[0], /48 65 6c 6c 6f 00 ff/);
  assert.match(lines[0], /\|Hello\.\.\|/);
});

test('反汇编:Enter 切换指令断点并持久化；Breakpoints 页可删', async () => {
  const session = {
    ...stopped,
    caps: { disassemble: true, instructionBreakpoints: true },
  };
  const flat = (n) => {
    if (typeof n === 'string') return n;
    if (!n) return '';
    if (typeof n.text === 'string') return n.text;
    if (Array.isArray(n)) return n.map(flat).join('');
    if (Array.isArray(n.children)) return n.children.map(flat).join('');
    if (typeof n.children === 'string') return n.children;
    return '';
  };
  const { calls, api } = load({
    cfg: { open_on: 'off' },
    cwd: '/tmp/proj',
    args: ['0x1000'],
    sessions: () => [session],
    request: (method) => {
      if (method === 'disassemble') {
        return {
          instructions: [
            { address: '0x0ff0', instruction: 'nop' },
            { address: '0x1000', instruction: 'mov eax, ebx', symbol: 'main' },
            { address: '0x1004', instruction: 'ret' },
          ],
        };
      }
      return {};
    },
  });
  calls.commands['dapui-disassemble']();
  await tick();
  assert.ok(calls.popup, '应打开反汇编弹层');
  const text = () => flat(calls.popup.render());
  assert.match(text(), /mov eax, ebx/);
  assert.match(text(), /2\/3/, '光标应落在请求地址那条');

  calls.popup.onKey({ name: 'Enter' });
  await tick();
  const set = calls.reqs.find(([m]) => m === 'setInstructionBreakpoints');
  assert.deepEqual(set[1], { breakpoints: [{ instructionReference: '0x1000' }] });
  assert.deepEqual(
    api.instr_specs_for(session).map((s) => s.address),
    ['0x1000'],
  );
  const saved = calls.writes.find(([p]) => String(p).endsWith('.helix/breakpoints.json'));
  assert.equal(
    JSON.parse(saved[1]).find((b) => b.kind === 'instruction').address,
    '0x1000',
  );

  // Breakpoints 页出现 ⌖ 行，d 删除并重推空表
  api.B.tab = 'breakpoints';
  const row = api.bp_list().find((b) => b.kind === 'instruction');
  assert.ok(row, '断点页应有指令断点行');
  api.B.bp_cursor = api.bp_list().findIndex((b) => b.kind === 'instruction');
  calls.commands['dapui-breakpoint-delete']();
  await tick();
  const last = calls.reqs.filter(([m]) => m === 'setInstructionBreakpoints').pop();
  assert.deepEqual(last[1], { breakpoints: [] });
  assert.equal(api.instr_specs_for(session).length, 0);
});

test('反汇编:无地址时用当前帧 instructionPointerReference', async () => {
  const session = { ...stopped, caps: { disassemble: true } };
  const { calls } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [session],
    frames: () => [
      {
        id: 11,
        name: 'main',
        source: '/tmp/m.c',
        line: 3,
        column: 0,
        instructionPointerReference: '0xdead',
      },
    ],
    scopes: () => [],
    request: (method) => {
      if (method === 'disassemble') {
        return { instructions: [{ address: '0xdead', instruction: 'ret' }] };
      }
      return {};
    },
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  calls.commands['dapui-disassemble']();
  await tick();
  const req = calls.reqs.find(([m]) => m === 'disassemble');
  assert.equal(req[1].memoryReference, '0xdead');
});

test('指令断点:停止后重新推送', async () => {
  const session = {
    ...stopped,
    caps: { instructionBreakpoints: true },
  };
  const store = JSON.stringify([
    { kind: 'instruction', adapter: 'lldb-dap', address: '0x2000' },
  ]);
  const { calls } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    cwd: '/tmp/proj',
    files: { '/tmp/proj/.helix/breakpoints.json': store },
    sessions: () => [session],
    frames: () => [],
    scopes: () => [],
  });
  calls.handlers['startup']();
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const set = calls.reqs.find(([m]) => m === 'setInstructionBreakpoints');
  assert.deepEqual(set[1], { breakpoints: [{ instructionReference: '0x2000' }] });
});

test('内存:readMemory 十六进制视图；w 写内存', async () => {
  const session = {
    ...stopped,
    caps: { memory: true, writeMemory: true },
  };
  const flat = (n) => {
    if (typeof n === 'string') return n;
    if (!n) return '';
    if (typeof n.text === 'string') return n.text;
    if (Array.isArray(n)) return n.map(flat).join('');
    if (Array.isArray(n.children)) return n.children.map(flat).join('');
    if (typeof n.children === 'string') return n.children;
    return '';
  };
  const { calls } = load({
    cfg: { open_on: 'off' },
    args: ['0x2000', '32'],
    sessions: () => [session],
    request: (method, params) => {
      if (method === 'readMemory') {
        return {
          address: params.memoryReference,
          data: params.memoryReference === '0x3000' ? 'QUI=' : 'SGVsbG8=',
        };
      }
      return {};
    },
  });
  calls.commands['dapui-memory']();
  await tick();
  assert.ok(calls.popup, '应打开内存弹层');
  const mempopup = calls.popup; // ask_text（w）会把 calls.popup 换成 prompt
  const text = () => flat(mempopup.render());
  assert.match(text(), /0x00002000/);
  assert.match(text(), /\|Hello\|/);

  calls.popup.onKey({ name: 'w' });
  assert.ok(calls.dialog && calls.dialog.on_submit, 'w 应打开写内存输入');
  calls.dialog.on_submit('0x3000 41 42');
  await tick();
  const write = calls.reqs.find(([m]) => m === 'writeMemory');
  assert.deepEqual(write[1], {
    memoryReference: '0x3000',
    offset: 0,
    data: 'QUI=',
  });
  const reads = calls.reqs.filter(([m]) => m === 'readMemory');
  assert.equal(reads.at(-1)[1].memoryReference, '0x3000', '写后刷新新地址');
  assert.match(text(), /\|AB\|/);
});

test('bottom_page:停止时按配置打开底部对应页', async () => {
  for (const [cfgv, tab] of [
    [{ layout: 'console', bottom_page: 'output' }, 'output'],
    [{ layout: 'console', bottom_page: 'breakpoints' }, 'breakpoints'],
    [{ layout: 'console', bottom_page: 'repl' }, 'repl'],
    [{ layout: 'console', open_on: 'off' }, null],
  ]) {
    const { calls, api } = load({ cfg: { max_depth: 0, ...cfgv }, sessions: () => [stopped] });
    calls.handlers['dap-stopped']();
    await tick();
    await tick();
    if (tab === null) {
      assert.equal(calls.panels.length, 0, 'off ⇒ 不开底部');
    } else {
      assert.equal(calls.panels[0].side, 'bottom', JSON.stringify(cfgv));
      assert.equal(api.B.tab, tab, JSON.stringify(cfgv));
    }
  }
});

test('REPL:括号没配平 ⇒ Enter 续行，不立刻求值', async () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  assert.equal(api.unclosed_brackets('foo('), true);
  assert.equal(api.unclosed_brackets('foo({"a": 1})'), false);
  assert.equal(api.unclosed_brackets('"("'), false, '字符串里的括号不算');
  api.B.tab = 'repl';
  api.B.input = 'foo({';
  api.key_bottom({ name: 'Enter' });
  assert.equal(api.B.input, 'foo({\n', '应续行');
  assert.equal(api.B.more, true);
  assert.deepEqual(calls.eval, [], '还没求值');
});

test('REPL:C-l 清转录', async () => {
  const { api } = load({ cfg: {}, sessions: () => [stopped] });
  api.B.tab = 'repl';
  api.B.transcript.push({ text: 'a => 1', style: null });
  assert.equal(api.key_bottom({ name: 'l', ctrl: true }), 'handled');
  assert.equal(api.B.transcript.length, 0);
});

test('REPL:历史持久化（读 $HOME 下的缓存文件；求值后落盘）', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    home: '/home/test',
    history: 'x\ny\nx\n',
  });
  api.repl_history_load();
  assert.equal(calls.reads[0], '/home/test/.cache/helix/dapui-repl-history');
  assert.deepEqual(api.B.history, ['y', 'x'], '去重保序');
  api.B.tab = 'repl';
  api.B.input = 'z + 1';
  api.key_bottom({ name: 'Enter' });
  await tick();
  assert.equal(calls.writes.length, 1);
  assert.deepEqual(calls.writes[0][0], '/home/test/.cache/helix/dapui-repl-history');
  assert.match(calls.writes[0][1], /z \+ 1/);
});


test('变量分页：拿满一页挂「更多」，展开它拉下一页并追加', async () => {
  const page = (start, n) =>
    Array.from({ length: n }, (_, i) => ({
      name: `v${start + i}`,
      value: String(start + i),
      type: 'int',
      variablesReference: 0,
    }));
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: (ref, id, start) => {
      start = start || 0;
      // 第 0 页给满 200（模拟"还有更多"），第 200 页给 3 个
      return page(start, start === 0 ? 200 : 3);
    },
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  assert.ok(
    calls.variables.some((v) => v && v[2] === 0 && v[3] === 200),
    `请求应带 start=0/count=200: ${JSON.stringify(calls.variables.slice(0, 3))}`,
  );
  const more = api.T.nodes.find((n) => String(n.label).startsWith('… 更多'));
  assert.ok(more, `应有「更多」节点: ${api.T.nodes.length}`);
  api.T.cursor = api.T.nodes.findIndex((n) => n.id === more.id);
  api.key_tree({ name: 'l' });
  await tick();
  await tick();
  const labels = api.T.nodes.map((n) => n.label);
  assert.ok(labels.includes('v200'), `追加下一页后应有 v200: ${labels.slice(-3)}`);
});

test('监视持久化：加/删落盘，下次启动读回（须显式 persist_watches = true）', async () => {
  const { calls, api } = load({
    cfg: { persist_watches: true },
    sessions: () => [stopped],
    home: '/home/test',
    history: 'x\ny\n',
  });
  // 读回（与 REPL 历史同一个 $HOME 解析器；这里读的是 dapui-watches）
  api.watches_load();
  // 现在按**工作区**分文件（`dapui-watches-<slug>`）
  assert.ok(
    calls.reads.some((p) => String(p).includes('dapui-watches-')),
    `应读按工作区分区的持久化文件: ${JSON.stringify(calls.reads)}`,
  );
  assert.deepEqual(api.T.watches, ['x', 'y']);
  // 落盘
  api.watches_save();
  const w = calls.writes.find(([p]) => String(p).includes('dapui-watches-'));
  assert.ok(w, '应写入持久化文件');
  assert.equal(w[1], 'x\ny\n');
});

test('变量分页：adapter 忽略 start ⇒ 不追加重复项、也不再挂「更多」', async () => {
  const page = (n) =>
    Array.from({ length: n }, (_, i) => ({
      name: `v${i}`,
      value: String(i),
      type: 'int',
      variablesReference: 0,
    }));
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => page(200), // 无论 start 都同一批 = 不支持分页的 adapter
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const more = api.T.nodes.find((n) => String(n.label).startsWith('… 更多'));
  assert.ok(more, '首屏应挂「更多」');
  api.T.cursor = api.T.nodes.findIndex((n) => n.id === more.id);
  api.key_tree({ name: 'l' });
  await tick();
  await tick();
  const dups = api.T.nodes.filter((n) => n.label === 'v0').length;
  assert.equal(dups, 1, '重复项不应入树');
  assert.ok(
    api.T.nodes.some((n) => String(n.label).includes('不支持分页')),
    '应给出"adapter 不支持分页"的说明',
  );
});

test('多会话：每个会话一个节点，当前展开、其余折叠；Enter 切会话', async () => {
  const s1 = { ...stopped, id: 1, active: true, thread: 1 };
  const s2 = { ...stopped, id: 2, active: false, thread: 5 };
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0, show_all_sessions: true },
    sessions: () => [s1, s2],
    frames: (thread) =>
      thread === 1
        ? [{ id: 11, name: 'add', source: '/tmp/m.c', line: 3, column: 0 }]
        : [{ id: 21, name: 'loop', source: '/tmp/n.c', line: 7, column: 0 }],
    scopes: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const labels = api.T.nodes.map((n) => n.label);
  assert.ok(labels.some((l) => l.startsWith('#1')), `应有 #1: ${JSON.stringify(labels)}`);
  assert.ok(labels.some((l) => l.startsWith('#2')), `应有 #2: ${JSON.stringify(labels)}`);
  // 当前会话展开（能看到 add 帧），另一个折叠（只有提示行）
  assert.ok(labels.some((l) => l.includes('add')), '当前会话应展开');
  assert.ok(!labels.some((l) => l.includes('loop')), '另一个会话默认折叠');
  // 选中 #2 按 Enter ⇒ 切会话
  const idx = api.T.nodes.findIndex((n) => String(n.label).startsWith('#2'));
  api.T.cursor = idx;
  api.key_tree({ name: 'Enter' });
  await tick();
  await tick();
  assert.deepEqual(calls.switched, [2], '应切到会话 2');
});

test('单会话时不加会话节点（零回归）', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'add', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  assert.ok(!api.T.nodes.some((n) => String(n.label).startsWith('#1')), '单会话不包一层');
  assert.ok(api.T.nodes.some((n) => n.label.includes('add')));
});

test('REPL 补全：Tab 拉候选并补第一个，再 Tab 循环，打字清掉', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    request: (method, params) => {
      assert.equal(method, 'completions');
      return { targets: [{ label: 'alpha' }, { label: 'beta' }] };
    },
  });
  api.B.tab = 'repl';
  api.B.input = 'al';
  assert.equal(api.key_bottom({ name: 'Tab' }), 'handled');
  await tick();
  await tick();
  assert.equal(calls.reqs.length, 1, '应发一次 completions');
  assert.equal(calls.reqs[0][1].column, 3, 'column 是 1-based 的行尾');
  assert.equal(api.B.input, 'alpha', '首次 Tab 补第一个');
  api.key_bottom({ name: 'Tab' });
  assert.equal(api.B.input, 'beta', '再 Tab 循环到第二个');
  api.key_bottom({ name: 'Tab', shift: true });
  assert.equal(api.B.input, 'alpha', 'Shift-Tab 往回');
  api.key_bottom({ name: 'x' });
  assert.equal(api.B.comp.items.length, 0, '继续打字清候选');
});

test('REPL 补全：请求期间继续打字，迟到的候选不能覆盖新输入', async () => {
  let resolve_req;
  const { api } = load({
    cfg: {},
    sessions: () => [stopped],
    request: () =>
      new Promise((resolve) => {
        resolve_req = resolve;
      }),
  });
  api.B.tab = 'repl';
  api.B.input = 'al';
  assert.equal(api.key_bottom({ name: 'Tab' }), 'handled');
  // 请求还没回来，用户继续输入
  api.key_bottom({ name: 'x' });
  assert.equal(api.B.input, 'alx');
  resolve_req({ targets: [{ label: 'alpha' }] });
  await tick();
  await tick();
  assert.equal(api.B.input, 'alx', '迟到的候选不应覆盖新输入');
  assert.equal(api.B.comp.items.length, 0, '过期候选也不该进候选表');
});

test('REPL 补全：请求期间切换栈帧，迟到候选也不能应用', async () => {
  let resolve_req;
  const { api } = load({
    cfg: {},
    sessions: () => [stopped],
    request: () =>
      new Promise((resolve) => {
        resolve_req = resolve;
      }),
  });
  api.T.ctx = { id: 1, frame: 11 };
  api.B.tab = 'repl';
  api.B.input = 'al';
  assert.equal(api.key_bottom({ name: 'Tab' }), 'handled');
  api.T.ctx.frame = 99; // 另一个栈帧
  resolve_req({ targets: [{ label: 'alpha' }] });
  await tick();
  await tick();
  assert.equal(api.B.input, 'al', '旧帧候选不应覆盖当前输入');
  assert.equal(api.B.comp.items.length, 0, '旧帧候选不应进候选表');
});

test('断点行标记：●/◯ 画在当前文档的断点行首', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', breakpoint_marks: true },
    breakpoints: [
      { path: '/tmp/a.c', line: 1, verified: true },
      { path: '/tmp/a.c', line: 3, verified: false },
    ],
    current_doc: { path: '/tmp/a.c' },
  });
  api.refresh_breakpoint_marks();
  const marks = calls.vt
    .filter((c) => (c.args || []).length >= 4)
    .map((c) => [c.args[1], c.args[3]]);
  assert.deepEqual(marks, [[1, '●'], [3, '◯']]);
});

test('REPL：Esc 有输入先清空，空输入才回编辑器', async () => {
  const { api } = load({ cfg: {}, sessions: () => [stopped] });
  api.B.tab = 'repl';
  api.B.input = 'x + 1';
  assert.equal(api.key_bottom({ name: 'Esc' }), 'handled');
  assert.equal(api.B.input, '', '应先清输入');
});

test('构建输出流式：第一行到达就开底部并切到 Output', async () => {
  const { calls, api } = load({ cfg: { open_on: 'off' }, sessions: () => [] });
  calls.handlers['dap-output']({ id: 0, category: 'build', output: '[build] Compiling foo\n' });
  assert.ok(calls.panels.some((p) => p.side === 'bottom'), '应自动开底部');
  assert.equal(api.B.tab, 'output');
  assert.ok(api.B.output.some((l) => String(l.text).includes('Compiling foo')));
  // stderr 也走同一条路
  calls.handlers['dap-output']({ id: 0, category: 'stderr', output: 'error: boom\n' });
  assert.ok(api.B.output.some((l) => String(l.text).includes('boom')));
});

test('locals_summary:当前帧 Locals 的一行摘要（树头部显示）', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'add', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [
      { name: 'Locals', variablesReference: 77 },
      { name: 'Globals', variablesReference: 78 },
    ],
    variables: (ref) =>
      ref === 77
        ? [
            { name: 'a', value: '2', type: 'int', variablesReference: 0 },
            { name: 'b', value: '3', type: 'int', variablesReference: 0 },
          ]
        : [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  assert.equal(api.locals_summary(6), 'a=2 b=3');
});

test('/ 过滤：只留命中项与其祖先，且自动展开', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => [
      { name: 'alpha', value: '1', type: 'int', variablesReference: 0 },
      { name: 'beta', value: '2', type: 'int', variablesReference: 0 },
    ],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  // 展开 Locals 让变量进 nodes
  const idx = api.T.nodes.findIndex((n) => n.label === 'Locals');
  api.T.cursor = idx;
  api.key_tree({ name: 'l' });
  await tick();
  await tick();
  assert.ok(api.T.nodes.some((n) => n.label === 'alpha'));
  // 过滤 beta
  api.key_tree({ name: '/' });
  assert.ok(calls.popup, '/ 应弹输入层');
  type_into(calls.popup, 'b'); // 单字符由核心 input 节点消费
  press_enter(calls.popup);
  const labels = api.T.nodes.map((n) => n.label);
  assert.ok(labels.includes('beta'), `应留 beta: ${JSON.stringify(labels)}`);
  assert.ok(!labels.includes('alpha'), `应过滤掉 alpha: ${JSON.stringify(labels)}`);
});

test('y:复制变量值到寄存器', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => [{ name: 'x', value: '42', type: 'int', variablesReference: 0 }],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const idx = api.T.nodes.findIndex((n) => n.label === 'x');
  api.T.cursor = idx;
  calls.commands['dapui-copy-value']();
  assert.deepEqual(calls.regs, ['42'], 'copy 命令应把原始值写进寄存器');
});

test('d:在监视项上删掉那一条（其它节点不接管）', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [],
    eval: () => ({ result: '7', type: 'int' }),
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  api.T.watches.push('a', 'b');
  api.load_roots();
  await tick();
  await tick();
  const idx = api.T.nodes.findIndex((n) => n.id === 'w1');
  assert.ok(idx >= 0, '应有 w1');
  api.T.cursor = idx;
  calls.commands['dapui-delete-watch']();
  assert.deepEqual(api.T.watches, ['a'], '删掉第二条');
  // 非监视节点 ⇒ 不接管
  api.T.cursor = 0;
  assert.equal(api.key_tree({ name: 'd' }), 'ignore');
});

test('e:改变量值 ⇒ setVariable(父 ref, 名字, 新值)', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => [{ name: 'x', value: '1', type: 'int', variablesReference: 0 }],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const idx = api.T.nodes.findIndex((n) => n.label === 'x');
  assert.ok(idx >= 0, `应有变量 x: ${JSON.stringify(api.T.nodes.map((n) => n.label))}`);
  api.T.cursor = idx;
  calls.commands['dapui-set-value']();
  assert.ok(calls.popup, '应弹输入层');
  // 初值是原始值 "1"：删掉再输（退格与字符都由核心 input 节点消费）
  type_into(calls.popup, { backspace: true });
  type_into(calls.popup, '42');
  press_enter(calls.popup);
  await tick();
  assert.equal(calls.reqs.length, 1);
  const [method, params] = calls.reqs[0];
  assert.equal(method, 'setVariable');
  assert.equal(params.variablesReference, 77, '父作用域的 variablesReference');
  assert.equal(params.name, 'x');
  assert.equal(params.value, '42');
});

test('断点页:未验证时把 adapter 的 message 也显示出来', () => {
  const { api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.c', line: 0, verified: false, message: 'no executable' }],
  });
  const parts = api.bp_parts({
    path: '/tmp/a.c',
    line: 0,
    verified: false,
    message: 'no executable',
  });
  assert.equal(parts.mark, '◯', '未验证 = ◯');
  assert.equal(parts.note, 'no executable', '未验证的原因要带上');
  assert.equal(parts.where, 'tmp/a.c:1', '路径取末两段 + 行号 +1');
});

test('readonly_on_stop:停止上锁 / 继续解锁(走 :read-only,不重复置位)', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0, readonly_on_stop: 'all' },
    sessions: () => [stopped],
  });
  calls.handlers['dap-stopped']();
  await tick();
  assert.deepEqual(calls.ran, ['readonly:true:all'], '停止 ⇒ 上锁');
  calls.handlers['dap-stopped']();
  await tick();
  assert.deepEqual(calls.ran, ['readonly:true:all'], '重复停止不重复上锁');
  calls.handlers['dap-continued']();
  await tick();
  assert.deepEqual(calls.ran, ['readonly:true:all', 'readonly:false:all'], '继续 ⇒ 解锁');
  calls.handlers['dap-continued']();
  await tick();
  assert.equal(calls.ran.length, 2, '已经解锁后不再动');
});

test('readonly_on_stop = off ⇒ 完全不动只读状态', async () => {
  const { calls } = load({ cfg: { open_on: 'off', readonly_on_stop: 'off' }, sessions: () => [stopped] });
  calls.handlers['dap-stopped']();
  await tick();
  assert.deepEqual(calls.ran, []);
});

test('e:异常断点过滤器 ⇒ 委托核心多选弹层（items/initial 映射正确）', async () => {
  const withFilters = {
    ...stopped,
    filters: [
      { filter: 'cpp_catch', label: 'C++ Catch', default: false },
      { filter: 'cpp_throw', label: 'C++ Throw', default: true },
    ],
  };
  const { calls, api } = load({
    cfg: {},
    sessions: () => [withFilters],
    breakpoints: [{ path: '/tmp/a.rs', line: 0, verified: true }],
  });
  api.open_bottom('breakpoints');
  calls.commands['dapui-exception-filters']();
  assert.ok(calls.dialog, 'e 应打开核心多选弹层');
  assert.equal(calls.dialog.multi, true, '多选');
  assert.deepEqual(
    calls.dialog.items,
    [
      { label: 'C++ Catch', value: 'cpp_catch' },
      { label: 'C++ Throw', value: 'cpp_throw' },
    ],
    'label/value 原样映射',
  );
  assert.deepEqual(calls.dialog.initial, ['cpp_throw'], '默认勾选项作为 initial');
  // 核心确认后把选中值交回插件 ⇒ 设到 adapter
  calls.dialog.on_pick(['cpp_throw', 'cpp_catch']);
  await tick();
  assert.deepEqual(calls.excfilters, [['cpp_throw', 'cpp_catch']], '默认值 + 新勾选');
});

test('e:adapter 没有过滤器 ⇒ 只提示,不弹层', () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.rs', line: 0, verified: true }],
  });
  api.open_bottom('breakpoints');
  calls.commands['dapui-exception-filters']();
  assert.equal(calls.popup, null);
});

// 树面板的 Esc 已**交给核心**（作用域声明 `esc: "blur"`）⇒ 插件侧返回 ignore，不再自己挪焦点。
// 理由：同一个语义只留一处实现（见 docs/superpowers/plans/2026-11-04-panel-keybinding-scopes.md）。
test('树面板 Esc 交给核心：插件返回 ignore（不再自己 focus_editor）', () => {
  const focused = [];
  const { api } = load({
    cfg: {},
    sessions: () => [stopped],
    panes: () => [{ id: 7, kind: 'EditorView', focused: false }],
    focus: (id) => focused.push(id),
  });
  assert.equal(
    api.key_tree({ name: 'Esc' }),
    'ignore',
    'Esc 由核心按 esc:"blur" 处理，插件不该再消费',
  );
  assert.deepEqual(focused, [], '插件不再自己挪焦点');
  // 底部面板没有绑作用域 ⇒ 仍由插件处理；C-4 是全局快捷方式，不变
  assert.equal(api.key_bottom({ name: 'Esc' }), 'handled', '底部面板 Esc 仍由插件回编辑器');
  assert.equal(api.key_tree({ ctrl: true, name: '4' }), 'handled');
  assert.deepEqual(focused, [7, 7], '两次都落到 EditorView 的真实 id');
});

test('没有 pane.list() 时回退到 0(老行为)—— 底部面板与 C-4 仍走这条路', () => {
  const focused = [];
  const { api } = load({ cfg: {}, sessions: () => [stopped], focus: (id) => focused.push(id) });
  api.key_bottom({ name: 'Esc' });
  assert.deepEqual(focused, [0]);
});

test('命令齐了:dapui / dapui-repl / dapui-output / dapui-breakpoints / dapui-close', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  for (const name of [
    'dapui',
    'dapui-repl',
    'dapui-output',
    'dapui-breakpoints',
    'dapui-close',
    'dapui-focus',
    'dapui-menu',
    'dapui-help',
    'dapui-watch',
    'dapui-set-value',
    'dapui-copy-value',
    'dapui-copy-subtree',
    'dapui-expand-branch',
    'dapui-select-toggle',
    'dapui-select-copy',
    'dapui-session-rename',
    'dapui-session-pin',
    'dapui-session-close',
    'dapui-clear-failed-watches',
    'dapui-breakpoint-toggle',
    'dapui-breakpoint-mark',
    'dapui-breakpoint-toggle-marked',
    'dapui-breakpoint-delete-marked',
    'dapui-breakpoint-filter-file',
    'dapui-output-open',
    'dapui-breakpoint-condition',
    'dapui-output-filter',
    'dapui-output-copy-all',
    'dapui-repl-clear',
  ]) {
    assert.equal(typeof calls.commands[name], 'function', `命令 ${name} 应注册`);
  }
  calls.commands['dapui-repl']();
  assert.equal(calls.panels[0].side, 'bottom');
  calls.commands['dapui-breakpoints']();
  assert.equal(api.B.tab, 'breakpoints', ':dapui-breakpoints 开底部断点页');
});

// ── 当前执行行高亮（规格里 "D 面" 的另一半） ──

test('命中停止 ⇒ 高亮当前执行行（默认开）', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/main.rs', line: 41, column: 0 }],
    scopes: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const hl = calls.highlights || [];
  assert.equal(hl.length, 1, `应有一条高亮: ${JSON.stringify(hl)}`);
  assert.equal(hl[0].path, '/tmp/main.rs');
  assert.equal(hl[0].sr, 41, '高亮从执行行开始');
  assert.equal(hl[0].er, 42, '整行（行尾独占）');
  assert.equal(hl[0].sc, 0);
  assert.equal(hl[0].ec, 0);
  assert.ok(hl[0].style, `要有 scope: ${hl[0].style}`);
});

test('highlight_current_line = false ⇒ 不写高亮', async () => {
  const { calls } = load({
    cfg: { open_on: 'off', max_depth: 0, highlight_current_line: false },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/main.rs', line: 41, column: 0 }],
    scopes: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  assert.deepEqual(calls.highlights || [], [], '不该有高亮调用');
});

test('scope 解析：主题没定义 ⇒ 从 cursorline 底色派生并注册', async () => {
  const { calls } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/main.rs', line: 5, column: 0 }],
    scopes: () => [],
    styles: { 'ui.cursorline.primary': { bg: '#222222' } },
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  assert.deepEqual(
    calls.theme,
    [{ 'dap.current-line': { bg: '#222222' } }],
    `应派生并注册 scope: ${JSON.stringify(calls.theme)}`,
  );
  assert.equal(calls.highlights[0].style, 'dap.current-line');
});

test('换主题 ⇒ 派生 scope 缓存失效并重新解析', async () => {
  const styles = { 'ui.cursorline.primary': { bg: '#111111' } };
  const { calls } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/main.rs', line: 1, column: 0 }],
    scopes: () => [],
    styles,
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  assert.equal(calls.theme.length, 1);
  // 模拟换主题：底色变了 + 触发 theme-change
  styles['ui.cursorline.primary'] = { bg: '#333333' };
  calls.handlers['theme-change']();
  delete calls.theme; // 清空记录再看下一次
  calls.theme = [];
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  assert.deepEqual(
    calls.theme.pop(),
    { 'dap.current-line': { bg: '#333333' } },
    '换主题后应按新底色重算并覆盖注册',
  );
});

test('继续执行 ⇒ 清装饰（含高亮），不是只清内联值', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/main.rs', line: 2, column: 0 }],
    scopes: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const before = calls.vt.length;
  api.close_bottom && api.close_bottom();
  calls.handlers['dap-continued']();
  const last = calls.vt[calls.vt.length - 1];
  assert.ok(
    calls.vt.length > before,
    `继续执行应再发一次 Clear: ${JSON.stringify(calls.vt)}`,
  );
  assert.equal(last.args.length, 1, 'Clear = 只传 path（VT + highlight 一起清）');
  assert.equal(last.args[0], '/tmp/main.rs');
  assert.equal(api.T.ctx, null, '上下文清空');
});

// ─────────────────── 弹窗自适应终端（popup_box） ───────────────────
// 由来：`ask_text`/`ask_multi`/`ask_choice` 早先写死 64×6 / 60×18 / 60×16 ⇒
// 小终端底部被切、大终端浪费（`ask_multi` 更是在 20 行以上的终端也硬截到 18 行）。
test('popup_box:大终端不缩水，但不超过视口', () => {
  const { api } = load();
  // 80×24 视口要 70×30 ⇒ 高度被视口夹到 20（24-4），宽度夹到 76
  const box = api.popup_box(70, 30);
  assert.equal(box.width, 70, '宽度没超视口就不动它');
  assert.equal(box.height, 20, '高度必须 ≤ 视口-4');
});

test('popup_box:小终端跟着收窄（26×10）', () => {
  const { api } = load({ viewport: () => [26, 10] });
  const box = api.popup_box(60, 18);
  assert.ok(box.width <= 22, `宽度要 ≤ 视口-4: ${box.width}`);
  assert.ok(box.height <= 6, `高度要 ≤ 视口-4: ${box.height}`);
  assert.ok(box.width >= 20 && box.height >= 3, `别夹成 0: ${JSON.stringify(box)}`);
});

test('popup_box:拿不到视口（旧二进制/夹具 0×0）⇒ 退回 80×24 的旧行为', () => {
  const { api } = load({ viewport: () => [0, 0] });
  const box = api.popup_box(60, 10);
  assert.deepEqual(box, { width: 60, height: 10 }, '没有视口信息时不该改尺寸');
});

// ─────────────── 弹窗**接线**：三个弹层真的走 popup_box + 窗口化 ───────────────
// 上面三条只测了 `popup_box` 的数学；这里钉"每个弹窗都确实用了它、而且内容不会溢出"。
// 驱动方式：直接用导出的 `ask_text` / `ask_multi` / `ask_choice`（都是 `helix.export` 过的，
// 别的插件也能调），再拿桩截到的 `calls.popup` 检查尺寸与渲染结果。

test('ask_text 委托给核心弹窗（渲染/尺寸/输入都归核心）', () => {
  const { calls, api } = load({ viewport: () => [30, 10] });
  let submitted = null;
  api.ask_text('搜索变量', 'init', (v) => {
    submitted = v;
  });
  assert.ok(calls.dialog, 'ask_text 应走 helix.dialog.prompt');
  assert.equal(calls.dialog.title, '搜索变量');
  assert.equal(calls.dialog.value, 'init', '初值透传（引擎权威地维护后续编辑）');
  // 提交：核心调 on_submit ⇒ 插件转发给调用方并回焦面板
  calls.dialog.on_submit('typed');
  assert.equal(submitted, 'typed');
});

test('ask_text 在旧二进制（没有 helix.dialog）里降级为一句提示，不抛错', () => {
  const { calls, api } = load({ noDialog: true });
  api.ask_text('x', '', () => {});
  assert.equal(calls.dialog, undefined, '不该尝试打开弹窗');
  // 桩的 `echo` 存在 `calls.echo`（单槽，与真实状态栏一致）
  const said = String(calls.echo || "");
  assert.ok(
    said.includes('helix.dialog.prompt'),
    `应给出可见提示: ${said}`,
  );
});

test('ask_multi / ask_choice 委托核心列表（窗口化与键位都在核心）', () => {
  const { calls, api } = load({ viewport: () => [80, 20] });

  // 多选：items / initial 原样映射，on_pick 交回选中值
  let done = null;
  api.ask_multi(
    '异常断点',
    [{ label: 'A', value: 'a' }, { label: 'B', value: 'b' }],
    new Set(['b']),
    (v) => {
      done = v;
    },
  );
  assert.equal(calls.dialog.multi, true);
  assert.deepEqual(calls.dialog.items, [
    { label: 'A', value: 'a' },
    { label: 'B', value: 'b' },
  ]);
  assert.deepEqual(calls.dialog.initial, ['b']);
  calls.dialog.on_pick(['a', 'b']);
  assert.deepEqual(done, ['a', 'b']);

  // 单选：核心交回数组，插件取第一个
  let picked = 'unset';
  api.ask_choice('选一个', [{ label: 'X', value: 'x' }], (v) => {
    picked = v;
  });
  assert.equal(calls.dialog.multi, false);
  calls.dialog.on_pick(['x']);
  assert.equal(picked, 'x');
});

test('onUnload:撤销只读/装饰并清状态', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', readonly_on_stop: 'all' },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  assert.ok(api.T.ctx, 'stop 后应有 ctx');
  assert.ok(calls.plugin.opts.onUnload, '插件应声明 onUnload');
  calls.plugin.opts.onUnload();
  assert.deepEqual(
    calls.ran.filter((x) => x.startsWith('readonly')),
    ['readonly:true:all', 'readonly:false:all'],
    'onUnload 应撤销只读'
  );
  assert.equal(api.T.ctx, null, 'onUnload 应清 ctx');
});

test('迟到的 stack_frames 不覆盖 continued 后的状态', async () => {
  let resolve_frames;
  const pending = new Promise((r) => (resolve_frames = r));
  const { calls, api } = load({
    cfg: { open_on: 'off' },
    sessions: () => [stopped],
    stack_frames: () => pending,
  });
  calls.handlers['dap-stopped']();
  await tick(); // 请求已发，仍在 pending
  calls.handlers['dap-continued'](); // epoch++ / ctx=null
  resolve_frames([{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }]);
  await tick();
  await tick();
  assert.equal(api.T.ctx, null, 'continued 之后旧帧响应必须丢弃');
  assert.equal(api.T.nodes.length, 0, '树不应被旧响应重新填充');
});

// ── 布局 preset / 右侧 section ──

const one_frame = () => [{ id: 11, name: 'main', source: '/tmp/m.rs', line: 1, column: 0 }];

test('layout preset: full 开右栏+底部, compact 只右栏, console 只底部', async () => {
  const want = [
    ['full', 2, 'right'],
    ['compact', 1, 'right'],
    ['console', 1, 'bottom'],
  ];
  for (const [layout, count, firstSide] of want) {
    const { calls, api } = load({
      cfg: { layout, max_depth: 0 },
      sessions: () => [stopped],
      frames: one_frame,
      scopes: () => [],
    });
    calls.handlers['dap-stopped']();
    await tick();
    await tick();
    assert.equal(api.layout_name(), layout);
    assert.equal(calls.panels.length, count, `${layout} 面板数`);
    assert.equal(calls.panels[0].side, firstSide, `${layout} 第一块位置`);
    if (layout === 'full') {
      assert.equal(calls.panels[1].side, 'bottom');
      assert.equal(api.B.tab, 'output', 'full 默认 Output 页');
    }
    if (layout === 'compact') assert.equal(api.B.panel_id, null);
    if (layout === 'console') assert.equal(api.T.panel_id, null);
  }
});

test(':dapui-layout 在 full/compact/console 间循环', async () => {
  const { calls, api } = load({
    cfg: { layout: 'full', max_depth: 0 },
    sessions: () => [stopped],
    frames: one_frame,
    scopes: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  assert.equal(api.layout_name(), 'full');

  calls.commands['dapui-layout']();
  assert.equal(api.layout_name(), 'compact');
  assert.ok(calls.closed.length >= 1, 'full→compact 应关掉底部');

  calls.commands['dapui-layout']();
  assert.equal(api.layout_name(), 'console');
  assert.equal(api.T.panel_id, null, 'console 只留底部');
  assert.equal(api.B.tab, 'output');

  calls.commands['dapui-layout']();
  assert.equal(api.layout_name(), 'full');
});

test('右栏 section: Call Stack / Variables 可用 Tab 跳转', async () => {
  const { calls, api } = load({
    cfg: { layout: 'compact', max_depth: 0 },
    sessions: () => [stopped],
    frames: one_frame,
    scopes: () => [{ name: 'Locals', variablesReference: 7 }],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();

  const sections = api.T.nodes.filter((n) => n.section).map((n) => n.label);
  assert.deepEqual(sections, ['Call Stack', 'Variables']);

  assert.equal(api.key_tree({ name: 'Tab' }), 'handled');
  assert.equal(api.T.nodes[api.T.cursor].label, 'Variables');
  assert.equal(api.key_tree({ name: 'S-Tab' }), 'handled');
  assert.equal(api.T.nodes[api.T.cursor].label, 'Call Stack');
});

test('open_on = "start" 在会话创建时展开 full 布局', async () => {
  const { calls } = load({
    cfg: { layout: 'full', open_on: 'start' },
    sessions: () => [stopped],
    frames: one_frame,
    scopes: () => [],
  });
  calls.handlers['dap-session']({ kind: 'created', id: 1 });
  await tick();
  await tick();
  assert.equal(calls.panels.length, 2, '会话一创建就打开右栏 + 底部');
  assert.equal(calls.panels[0].side, 'right');
  assert.equal(calls.panels[1].side, 'bottom');
});

test('断点页:h 改命中条件(把 condition/log 原样带上)', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.rs', line: 3, verified: true, condition: 'x>1', hit: '5' }],
  });
  api.open_bottom('breakpoints');
  calls.commands['dapui-breakpoint-hit']();
  type_into(calls.popup, { backspace: true }); // 清掉预填的 5
  type_into(calls.popup, '10');
  press_enter(calls.popup);
  await tick();
  assert.deepEqual(calls.setbp, [
    ['/tmp/a.rs', 3, { column: null, condition: 'x>1', log: null, hit: '10' }],
  ]);
});

test('断点页:Space 禁用保留条件/命中/日志', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [
      {
        path: '/tmp/a.rs',
        line: 3,
        verified: true,
        condition: 'x>1',
        hit: '5',
        log: null,
        enabled: true,
      },
    ],
  });
  api.open_bottom('breakpoints');
  calls.commands['dapui-breakpoint-toggle']();
  await tick();
  assert.deepEqual(calls.setbp, [
    ['/tmp/a.rs', 3, { column: null, condition: 'x>1', log: null, hit: '5', enabled: false }],
  ]);
});

test(':dapui-eval 求值结果进弹层（带类型与复制提示）', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    args: ['1+1'],
    eval: () => ({ result: '42', type: 'i32' }),
  });
  await calls.commands['dapui-eval']();
  await tick();
  assert.ok(calls.popup, '应打开结果弹层');
  const text = JSON.stringify(calls.popup.render());
  assert.match(text, /42/);
  assert.match(text, /i32/);
  assert.match(text, /复制/);
});

test('函数断点:a / :dapui-function-breakpoint 添加并推送 setFunctionBreakpoints', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    args: ['my_fn'],
  });
  await calls.commands['dapui-function-breakpoint']();
  await tick();
  assert.deepEqual(api.T.fnBreakpoints, ['my_fn']);
  assert.deepEqual(calls.reqs, [
    ['setFunctionBreakpoints', { breakpoints: [{ name: 'my_fn' }] }],
  ]);
  const row = api.bp_list().find((b) => b.kind === 'function');
  assert.equal(row.name, 'my_fn');
  assert.equal(api.bp_parts(row).mark, 'ƒ');
});

test('函数断点按 adapter 隔离；切会话不串表', () => {
  let active = 1;
  const sessions = () => [
    { ...stopped, id: 1, name: 'lldb-dap', active: active === 1 },
    { ...stopped, id: 2, name: 'debugpy', active: active === 2 },
  ];
  const { api } = load({ cfg: {}, sessions });

  api.sync_fn_breakpoints();
  api.T.fnBreakpoints.push('rust_fn');

  active = 2;
  api.sync_fn_breakpoints();
  assert.deepEqual(api.T.fnBreakpoints, [], '新 adapter 不应继承函数断点');
  api.T.fnBreakpoints.push('js_fn');

  active = 1;
  api.sync_fn_breakpoints();
  assert.deepEqual(api.T.fnBreakpoints, ['rust_fn']);
  active = 2;
  api.sync_fn_breakpoints();
  assert.deepEqual(api.T.fnBreakpoints, ['js_fn']);
});

test('监视表达式按 adapter 隔离；切会话恢复', () => {
  let active = 1;
  const sessions = () => [
    { ...stopped, id: 1, name: 'lldb-dap', active: active === 1 },
    { ...stopped, id: 2, name: 'debugpy', active: active === 2 },
  ];
  const { api } = load({ cfg: {}, sessions });

  api.sync_watches();
  api.T.watches.push('rust_var');
  active = 2;
  api.sync_watches();
  assert.deepEqual(api.T.watches, [], '新 adapter 不应继承监视');
  api.T.watches.push('js_var');
  active = 1;
  api.sync_watches();
  assert.deepEqual(api.T.watches, ['rust_var']);
  active = 2;
  api.sync_watches();
  assert.deepEqual(api.T.watches, ['js_var']);
});

test('异常过滤器选择按会话记住（再次打开保留上次勾选）', () => {
  const session = {
    ...stopped,
    id: 1,
    filters: [
      { filter: 'uncaught', label: 'Uncaught', default: true },
      { filter: 'caught', label: 'Caught', default: false },
    ],
  };
  const { calls, api } = load({ cfg: {}, sessions: () => [session] });
  api.B.tab = 'breakpoints';
  calls.commands['dapui-exception-filters']();
  assert.deepEqual(calls.dialog.initial, ['uncaught']);
  calls.dialog.on_pick(['caught']);
  calls.commands['dapui-exception-filters']();
  assert.deepEqual(calls.dialog.initial, ['caught']);
});

test(':dapui-exception-condition 走 filterOptions', async () => {
  const session = {
    ...stopped,
    id: 1,
    filters: [{ filter: 'uncaught', label: 'Uncaught', default: true, supportsCondition: true }],
  };
  const { calls } = load({
    cfg: {},
    sessions: () => [session],
    args: ['uncaught', 'err.code == 1'],
  });
  calls.commands['dapui-exception-condition']();
  await tick();
  const req = calls.reqs.find(([m]) => m === 'setExceptionBreakpoints');
  assert.deepEqual(req[1], {
    filters: ['uncaught'],
    filterOptions: [{ filterId: 'uncaught', condition: 'err.code == 1' }],
  });
});

test('E:异常过滤器编辑器（回显/切换/条件/应用）', async () => {
  const session = {
    ...stopped,
    id: 1,
    filters: [
      { filter: 'uncaught', label: 'Uncaught', default: true, supportsCondition: true },
      { filter: 'caught', label: 'Caught', default: false },
    ],
  };
  const { calls, api } = load({ cfg: {}, sessions: () => [session], cwd: '/tmp/proj' });
  api.B.tab = 'breakpoints';
  calls.commands['dapui-exception-editor']();
  assert.ok(calls.popup, 'E 应打开异常过滤器弹层');

  const flat = (n) => {
    if (typeof n === 'string') return n;
    if (!n) return '';
    if (typeof n.text === 'string') return n.text;
    if (Array.isArray(n)) return n.map(flat).join('');
    if (Array.isArray(n.children)) return n.children.map(flat).join('');
    if (typeof n.children === 'string') return n.children;
    return '';
  };
  const text = () => flat(calls.popup.render());
  assert.match(text(), /\[x\] Uncaught/);
  assert.match(text(), /\[ \] Caught/);

  // Space 在 caught 上打开；uncaught 保持
  calls.popup.onKey({ name: 'j' });
  calls.popup.onKey({ name: 'Space' });
  assert.match(text(), /\[x\] Caught/);
  // 不支持 condition ⇒ c 只提示
  calls.popup.onKey({ name: 'c' });
  assert.match(calls.echo, /不支持条件/);
  assert.equal(calls.dialog, undefined, '不支持的过滤器不应弹条件输入');

  // 回到 uncaught，c 打开核心 prompt；提交后回到编辑器
  calls.popup.onKey({ name: 'k' });
  calls.popup.onKey({ name: 'c' });
  assert.ok(calls.dialog && calls.dialog.on_submit, 'c 应打开核心 prompt');
  assert.match(calls.dialog.title, /Uncaught/);
  calls.dialog.on_submit('err.code == 1');
  assert.match(text(), /⟨err\.code == 1⟩/);

  // Enter 应用：filters 两个都开，条件随 filterOptions 发出
  calls.popup.onKey({ name: 'Enter' });
  await tick();
  const req = calls.reqs.find(([m]) => m === 'setExceptionBreakpoints');
  assert.deepEqual(req[1], {
    filters: ['uncaught', 'caught'],
    filterOptions: [{ filterId: 'uncaught', condition: 'err.code == 1' }],
  });
  assert.equal(calls.closedPopup, 1, '应用后应关闭弹层');
  const saved = calls.writes
    .map(([, text]) => {
      try {
        return JSON.parse(text);
      } catch (e) {
        return [];
      }
    })
    .flat()
    .find((x) => x && x.kind === 'exception' && x.adapter === 'lldb-dap');
  assert.ok(saved, '异常过滤器应写入 breakpoints.json');
  assert.deepEqual(saved.filters, ['uncaught', 'caught']);
  assert.equal(saved.conditions.uncaught, 'err.code == 1');

  // 再打开：回显条件；清空后重发不带 filterOptions
  calls.commands['dapui-exception-editor']();
  assert.match(text(), /⟨err\.code == 1⟩/);
  calls.popup.onKey({ name: 'c' });
  assert.ok(calls.dialog && calls.dialog.on_submit);
  calls.dialog.on_submit('');
  assert.doesNotMatch(text(), /⟨/);
  calls.popup.onKey({ name: 'Enter' });
  await tick();
  const last = calls.excfilters[calls.excfilters.length - 1];
  assert.deepEqual(last, ['uncaught', 'caught']);
});

test('异常停止: exceptionInfo 进 Output，并可用 :dapui-exception 查看', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    request: (method) =>
      method === 'exceptionInfo'
        ? { exceptionId: 'EX1', description: 'boom', details: 'at foo.rs:10' }
        : {},
  });
  calls.handlers['dap-stopped']({
    id: 1,
    reason: 'exception',
    thread_id: 1,
    text: 'uncaught',
    description: 'uncaught exception',
  });
  await tick();
  await tick();
  assert.ok(
    calls.reqs.some(([m]) => m === 'exceptionInfo'),
    '异常停止应请求 exceptionInfo',
  );
  assert.ok(
    api.B.output.some((l) => l.text.includes('[stop]') && l.text.includes('uncaught')),
    JSON.stringify(api.B.output),
  );
  assert.ok(
    api.B.output.some((l) => l.text.includes('[exception] EX1')),
    JSON.stringify(api.B.output),
  );

  await calls.commands['dapui-exception']();
  await tick();
  assert.ok(calls.popup, '应打开异常详情弹层');
  const text = JSON.stringify(calls.popup.render());
  assert.match(text, /boom/);
  assert.match(text, /foo\.rs:10/);
});


test(':dapui-layout 把 preset 存到 .helix/dapui-layout.json', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [], args: ['compact'], cwd: '/tmp/proj' });
  calls.commands['dapui-layout']();
  assert.ok(
    calls.writes.some(([p, text]) => p === '/tmp/proj/.helix/dapui-layout.json' && text.includes('compact')),
    JSON.stringify(calls.writes),
  );
  assert.equal(api.layout_name(), 'compact');
});

test('startup 读取 .helix/dapui-layout.json 恢复 preset', () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [],
    cwd: '/tmp/proj',
    files: {
      '/tmp/proj/.helix/dapui-layout.json': JSON.stringify({ layout: 'console' }),
    },
  });
  calls.handlers['startup']();
  assert.equal(api.layout_name(), 'console');
});

test('startup 恢复布局文件里的尺寸与底部页', () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [],
    cwd: '/tmp/proj',
    viewport: () => [200, 40],
    files: {
      '/tmp/proj/.helix/dapui-layout.json': JSON.stringify({
        layout: 'console',
        panel_size: 55,
        bottom_size: 15,
        bottom_page: 'repl',
      }),
    },
  });
  calls.handlers['startup']();
  assert.equal(api.bottom_rows(), 15);
  api.open_tree();
  assert.equal(calls.panels[0].size, 55);
  api.open_bottom();
  assert.equal(api.B.tab, 'repl');
});

test(':dapui-resize 调整并持久化树宽/底部高度', () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [],
    cwd: '/tmp/proj',
    viewport: () => [200, 40],
    args: ['tree', '60'],
  });
  calls.commands['dapui-resize']();
  assert.ok(
    calls.writes.some(
      ([p, text]) =>
        p === '/tmp/proj/.helix/dapui-layout.json' &&
        text.includes('"panel_size": 60'),
    ),
    JSON.stringify(calls.writes),
  );
  api.open_tree();
  assert.equal(calls.panels[0].size, 60);

  const bottom = load({
    cfg: {},
    sessions: () => [],
    cwd: '/tmp/proj',
    viewport: () => [200, 40],
    args: ['bottom', '15'],
  });
  bottom.calls.commands['dapui-resize']();
  assert.equal(bottom.api.bottom_rows(), 15);
});

test('e:监视表达式用 setExpression（没有 variablesReference）', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2, persist_watches: false },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => [],
    eval: () => ({ result: '5', type: 'i32' }),
  });
  api.T.watches = ['total'];
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const idx = api.T.nodes.findIndex((n) => n.id === 'w0');
  assert.ok(idx >= 0, '监视节点应在树里');
  api.T.cursor = idx;
  calls.commands['dapui-set-value']();
  type_into(calls.popup, { backspace: true });
  type_into(calls.popup, '42');
  press_enter(calls.popup);
  await tick();
  assert.deepEqual(calls.exprs, [['total', '42', 11]], '应走 setExpression(expr,value,frame)');
});

test('dap-invalidated(variables) ⇒ 清缓存并重建树', async () => {
  const { calls } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => [{ name: 'x', value: '1', type: 'int', variablesReference: 0 }],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const before = calls.scopes.length;
  calls.handlers['dap-invalidated']({ id: 1, areas: ['variables'] });
  await tick();
  assert.ok(calls.scopes.length > before, '应重新请求 scopes');
});

test('dap-process ⇒ Output 里记录进程名与 PID', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  calls.handlers['dap-process']({ id: 1, name: 'myprog', system_process_id: 4242 });
  const text = api.B.output.map((e) => e.text).join('\n');
  assert.match(text, /myprog/);
  assert.match(text, /pid 4242/);
});

test('断点页:有列号的断点显示为 path:line:col', () => {
  const { api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.rs', line: 3, column: 7, verified: true }],
  });
  const b = api.bp_list().find((x) => x.path === '/tmp/a.rs');
  assert.ok(b, '断点应在列表里');
  assert.match(api.bp_parts(b).where, /a\.rs:4:7$/);
});

test('debug workspace + statusline 未加载 ⇒ dap 状态栏段兜底', () => {
  const { api } = load({
    cfg: {},
    sessions: () => [stopped],
    layout_get: () => ({ workspace: 'debug' }),
  });
  const seg = api.statusline_segment();
  assert.ok(seg, 'statusline 不在时不能返回 null');
  assert.match(seg.text, /#1/);
});

test('debug workspace + statusline 已加载 ⇒ dap 段让位给 DBG(...) 徽标', () => {
  const { api } = load({
    cfg: {},
    sessions: () => [stopped],
    layout_get: () => ({ workspace: 'debug' }),
    loaded_plugins: () => ['statusline/plugin.js'],
  });
  assert.equal(api.statusline_segment(), null);
});

test('dap-module 事件增量维护模块缓存（M 先用缓存）', async () => {
  const session = { ...stopped, caps: { modules: true } };
  const { calls, api } = load({ cfg: {}, sessions: () => [session] });
  calls.handlers['dap-module']({
    id: 1,
    reason: 'new',
    module: { id: '7', name: 'libfoo.so', path: '/tmp/libfoo.so', version: '1.0' },
  });
  api.open_modules_picker();
  assert.equal(calls.picker.n, 'dapui-modules');
  const rows = calls.picker.o.items();
  assert.equal(rows.length, 1);
  assert.equal(rows[0].cells[0], 'libfoo.so');
  assert.equal(rows[0].payload[0], '/tmp/libfoo.so');

  calls.handlers['dap-module']({ id: 1, reason: 'removed', module: { id: '7' } });
  const after = await calls.picker.o.items();
  assert.equal(after.length, 0, 'removed 后缓存应清掉');
});

test('dap-loaded-source 事件增量维护源码缓存（L 先用缓存）', async () => {
  const session = { ...stopped, caps: { loadedSources: true } };
  const { calls, api } = load({ cfg: {}, sessions: () => [session] });
  calls.handlers['dap-loaded-source']({
    id: 1,
    reason: 'new',
    source: { name: 'a.c', path: '/tmp/a.c', sourceReference: 3 },
  });
  api.open_loaded_sources_picker();
  assert.equal(calls.picker.n, 'dapui-loaded-sources');
  const rows = calls.picker.o.items();
  assert.equal(rows.length, 1);
  assert.equal(rows[0].cells[0], 'a.c');
  assert.equal(rows[0].payload[0], '/tmp/a.c');

  calls.handlers['dap-loaded-source']({
    id: 1,
    reason: 'removed',
    source: { name: 'a.c', path: '/tmp/a.c', sourceReference: 3 },
  });
  const after = await calls.picker.o.items();
  assert.equal(after.length, 0, 'removed 后缓存应清掉');
});

test('断点页 L：breakpointLocations 选列后写入断点', async () => {
  const session = { ...stopped, caps: { breakpointLocations: true } };
  const { calls, api } = load({
    cfg: {},
    sessions: () => [session],
    breakpoints: [{ path: '/tmp/a.rs', line: 3, verified: true, condition: 'x>1' }],
    breakpoint_locations: () => [
      { line: 3, column: 5 },
      { line: 3, column: 9 },
    ],
  });
  api.open_bottom('breakpoints');
  calls.commands['dapui-breakpoint-locations']();
  await tick();
  assert.deepEqual(calls.bplocs[0].slice(0, 2), ['/tmp/a.rs', 3]);
  assert.ok(calls.dialog, '多个位置应弹选择层');
  calls.dialog.on_pick([1]);
  await tick();
  assert.equal(calls.setbp.length, 1);
  assert.equal(calls.setbp[0][1], 3);
  assert.equal(calls.setbp[0][2].column, 9);
  assert.equal(calls.setbp[0][2].condition, 'x>1');
});

test('反汇编：n/p 翻页按当前窗口中心重拉', async () => {
  const session = { ...stopped, caps: { disassemble: true } };
  const ins = Array.from({ length: 120 }, (_, i) => ({
    address: '0x' + (1000 + i * 4).toString(16),
    instruction: 'nop',
  }));
  const { calls, api } = load({
    cfg: {},
    sessions: () => [session],
    request: (method, params) => {
      if (method === 'disassemble') return { instructions: ins };
      return { value: params && params.value };
    },
  });
  api.open_disassembly(session, '0x3e8');
  await tick();
  assert.equal(calls.reqs.at(-1)[1].memoryReference, '0x3e8');
  calls.popup.onKey({ name: 'n' });
  await tick();
  // 120 条窗口、每次前进半窗口(60 条) ⇒ 1000 + 60*4 = 1240 = 0x4d8
  assert.equal(calls.reqs.at(-1)[1].memoryReference, '0x4d8');
});

test('内存：n/p 按当前地址翻页', async () => {
  const session = { ...stopped, caps: { memory: true } };
  const { calls, api } = load({
    cfg: {},
    sessions: () => [session],
    request: (method, params) => {
      if (method === 'readMemory') {
        return { address: params.memoryReference, data: api.b64_encode([0, 1, 2, 3]) };
      }
      return {};
    },
  });
  api.open_memory(session, '0x1000', 16);
  await tick();
  assert.equal(calls.reqs.at(-1)[1].memoryReference, '0x1000');
  calls.popup.onKey({ name: 'n' });
  await tick();
  assert.equal(calls.reqs.at(-1)[1].memoryReference, '0x1010');
});


test('异常过滤器按 adapter 持久化，新会话自动恢复', () => {
  const store = '/tmp/proj/.helix/breakpoints.json';
  const session = {
    ...stopped,
    filters: [
      { filter: 'uncaught', label: 'Uncaught', default: true, supportsCondition: true },
      { filter: 'caught', label: 'Caught', default: false },
    ],
  };
  const { calls, api } = load({
    cfg: {},
    sessions: () => [session],
    cwd: '/tmp/proj',
    files: {
      [store]: JSON.stringify([
        {
          kind: 'exception',
          adapter: 'lldb-dap',
          filters: ['uncaught'],
          conditions: { uncaught: 'x > 1' },
        },
      ]),
    },
  });
  api.breakpoints_load();
  calls.handlers['dap-session']({ id: 1, kind: 'created', name: 'lldb-dap' });
  api.B.tab = 'breakpoints';
  calls.commands['dapui-exception-editor']();
  const flat = (n) => {
    if (typeof n === 'string') return n;
    if (!n) return '';
    if (typeof n.text === 'string') return n.text;
    if (Array.isArray(n)) return n.map(flat).join('');
    if (Array.isArray(n.children)) return n.children.map(flat).join('');
    return '';
  };
  const text = flat(calls.popup.render());
  assert.match(text, /\[x\] Uncaught/);
  assert.match(text, /⟨x > 1⟩/);
  assert.match(text, /\[ \] Caught/);
});

test('Output: console 用暗色，Y 复制全部可见输出', async () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  calls.handlers['dap-output']({ id: 1, category: 'console', output: 'hello\nworld\n' });
  assert.equal(api.B.output[0].style, 'ui.virtual');
  api.B.tab = 'output';
  calls.commands['dapui-output-copy-all']();
  assert.equal(calls.regs.at(-1), 'hello\nworld');
  assert.match(calls.echo, /2 行/);
});

test('Output: output_timestamps 只作用于 Output，REPL 不受影响', () => {
  const { api } = load({ cfg: { output_timestamps: true } });
  const ts = new Date(2020, 0, 1, 3, 4, 5).getTime();
  assert.equal(api.output_line_text({ text: 'hello', ts }), '03:04:05 hello');
  // 默认关：原样返回
  const off = load({ cfg: {} });
  assert.equal(off.api.output_line_text({ text: 'hello', ts }), 'hello');
});

test('变量排序：name / value / type，value 按数值', () => {
  const parent = { id: 'p', depth: 0, ref: 1 };
  const vars = [
    { name: 'b', value: '10', type: 'int', variablesReference: 0 },
    { name: 'a', value: '2', type: 'str', variablesReference: 0 },
  ];
  let { api } = load({ cfg: { sort_variables: 'name' } });
  assert.deepEqual(api.map_variables(vars, parent).map((n) => n.label), ['a', 'b']);

  ({ api } = load({ cfg: { sort_variables: 'value' } }));
  assert.deepEqual(api.map_variables(vars, parent).map((n) => n.label), ['a', 'b']);

  ({ api } = load({ cfg: { sort_variables: 'type' } }));
  assert.deepEqual(api.map_variables(vars, parent).map((n) => n.label), ['b', 'a']);
});

test('变量排序：more 节点永远排在末尾', () => {
  const { api } = load({ cfg: { sort_variables: 'name' } });
  const parent = { id: 'p', depth: 0, ref: 1 };
  const list = api.map_variables(
    [{ name: 'b', value: '2', variablesReference: 0 }],
    parent,
  );
  list.push({ id: 'p/more@1', label: '… 更多', more: { ref: 1, start: 1 } });
  const sorted = api.sort_var_nodes(list);
  assert.equal(sorted.at(-1).more !== undefined, true);
  assert.equal(sorted[0].label, 'b');
});

test(':dapui-sort-variables 可运行时切换', () => {
  let r = load({ cfg: { sort_variables: 'none' }, args: ['value'] });
  r.calls.commands['dapui-sort-variables']();
  assert.equal(r.api.sort_mode(), 'value');

  r = load({ cfg: { sort_variables: 'value' }, args: [] });
  r.calls.commands['dapui-sort-variables'](); // 无参数 = 循环
  assert.equal(r.api.sort_mode(), 'type');
});

test('变量树 z：全部折叠并回到根', () => {
  const { api } = load({ cfg: {}, sessions: () => [stopped] });
  api.T.roots = [
    {
      id: 'r',
      depth: 0,
      label: 'root',
      expanded: true,
      children: [{ id: 'c', depth: 1, label: 'x', value: '', kind: 'var' }],
    },
  ];
  api.T.cursor = 1;
  api.collapse_all();
  assert.equal(api.T.roots[0].expanded, false);
  assert.equal(api.T.cursor, 0);
  assert.deepEqual(api.T.nodes.map((n) => n.id), ['r']);
});

test('断点页 y：复制 path:line:col', () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.c', line: 3, column: 7, verified: true }],
  });
  api.open_bottom('breakpoints');
  calls.commands['dapui-breakpoint-copy']();
  assert.equal(calls.regs.at(-1), '/tmp/a.c:4:7');
});

test('反汇编/内存/断点类走 typed API', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    request: (method) => {
      if (method === 'disassemble') return { instructions: [{ address: '0x1', instruction: 'nop' }] };
      if (method === 'readMemory') return { address: '0x1', data: 'AA==' };
      if (method === 'dataBreakpointInfo') return { dataId: 'd', description: 'x' };
      return { breakpoints: [] };
    },
  });
  const ins = await api.dap_disassemble('0x1', 2, 0, -8);
  assert.equal(ins[0].instruction, 'nop');
  const mem = await api.dap_read_memory('0x1', 8, 0);
  assert.equal(mem.data, 'AA==');
  await api.dap_write_memory('0x1', 'AA==', 0);
  const info = await api.dap_data_breakpoint_info(100, 'x', 11);
  assert.equal(info.dataId, 'd');
  await api.dap_set_data_breakpoints([{ dataId: 'd' }]);
  await api.dap_set_function_breakpoints([{ name: 'f' }]);
  await api.dap_set_instruction_breakpoints([{ instructionReference: '0x1' }]);
  assert.deepEqual(calls.typed, [
    'disassemble',
    'read_memory',
    'write_memory',
    'data_breakpoint_info',
    'set_data_breakpoints',
    'set_function_breakpoints',
    'set_instruction_breakpoints',
  ]);
});

test('旧二进制缺 typed API 时回退 request', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    noTypedDap: true,
    request: (method) => {
      if (method === 'disassemble') return { instructions: [{ address: '0x1', instruction: 'nop' }] };
      if (method === 'readMemory') return { address: '0x1', data: 'AA==' };
      if (method === 'dataBreakpointInfo') return { dataId: 'd', description: 'x' };
      return { breakpoints: [] };
    },
  });
  const ins = await api.dap_disassemble('0x1', 2, 0, -8);
  assert.equal(ins[0].instruction, 'nop');
  await api.dap_read_memory('0x1', 8, 0);
  await api.dap_write_memory('0x1', 'AA==', 0);
  await api.dap_data_breakpoint_info(100, 'x', 11);
  await api.dap_set_data_breakpoints([{ dataId: 'd' }]);
  await api.dap_set_function_breakpoints([{ name: 'f' }]);
  await api.dap_set_instruction_breakpoints([{ instructionReference: '0x1' }]);
  assert.deepEqual(
    calls.reqs.map(([m]) => m),
    [
      'disassemble',
      'readMemory',
      'writeMemory',
      'dataBreakpointInfo',
      'setDataBreakpoints',
      'setFunctionBreakpoints',
      'setInstructionBreakpoints',
    ],
  );
});

// ── 彻底模式：面板只导航，业务走菜单/命令 ──

test('彻底模式：树面板不再绑定业务单键', () => {
  const { api } = load({ cfg: {}, sessions: () => [stopped] });
  for (const k of ['w', 'W', 'B', 'y', 'd', 'e', 'E', 'M', 'L', 'I', 'O', 'P', 'z', 'n', 'N']) {
    assert.equal(api.key_tree({ name: k }), 'ignore', `${k} 不应再被树接管`);
  }
  assert.equal(api.key_tree({ name: '/' }), 'handled', '搜索仍在');
  assert.equal(api.key_tree({ name: '?' }), 'handled', '帮助仍在');
});

test('彻底模式：a 菜单按树节点生成动作并派发命令', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => [{ name: 'x', value: '42', type: 'int', variablesReference: 0 }],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const x = api.T.nodes.find((n) => n.label === 'x');
  api.T.cursor = api.T.nodes.indexOf(x);
  api.key_tree({ name: 'a' });
  assert.ok(calls.dialog, '应打开动作菜单');
  const vals = calls.dialog.items.map((it) => it.value);
  assert.ok(vals.includes('dapui-watch'), '应能加监视');
  assert.ok(vals.includes('dapui-set-value'), '变量应能设值');
  assert.ok(vals.includes('dapui-copy-value'), '应能复制值');
  calls.dialog.on_pick(['dapui-set-value']);
  assert.deepEqual(calls.ran, ['dapui-set-value'], '菜单应派发命令');
});

test('彻底模式：断点页 a 菜单只列断点动作', () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.c', line: 3, verified: true }],
  });
  api.open_bottom('breakpoints');
  api.key_bottom({ name: 'a' });
  assert.ok(calls.dialog, '应打开断点动作菜单');
  const vals = calls.dialog.items.map((it) => it.value);
  assert.ok(vals.includes('dapui-breakpoint-toggle'));
  assert.ok(vals.includes('dapui-breakpoint-open'));
  assert.ok(vals.includes('dapui-exception-filters'));
  calls.dialog.on_pick(['dapui-breakpoint-copy']);
  assert.deepEqual(calls.ran, ['dapui-breakpoint-copy']);
});

test('彻底模式：REPL 里 a/?/q 是普通输入', () => {
  const { api } = load({ cfg: {}, sessions: () => [stopped] });
  api.open_bottom('repl');
  api.B.input = '';
  for (const ch of ['a', '?', 'q']) api.key_bottom({ name: ch });
  assert.equal(api.B.input, 'a?q');
  assert.equal(api.B.tab, 'repl');
});

test('彻底模式：过滤匹配用 ]/[ 跳转', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => [
      { name: 'alpha', value: '1', type: 'int', variablesReference: 0 },
      { name: 'beta', value: '2', type: 'int', variablesReference: 0 },
    ],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  api.T.filter = 'beta';
  api.flatten();
  api.T.cursor = 0;
  assert.equal(api.key_tree({ name: ']' }), 'handled');
  assert.equal(api.T.nodes[api.T.cursor].label, 'beta');
});

test('彻底模式：? 交给核心 debug-help', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  api.key_tree({ name: '?' });
  api.open_bottom('output');
  api.key_bottom({ name: '?' });
  assert.deepEqual(calls.ran, ['debug-help', 'debug-help']);
});

test('监视求值回包不再全量 flatten', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => [],
    eval: () => ({ result: '1', type: 'int' }),
  });
  api.T.watches = ['x'];
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const group = api.T.roots.find((r) => r.id === 'watches');
  const before = api.T.rebuilds;
  api.refresh_watches(group);
  await tick();
  assert.equal(api.T.rebuilds, before, '监视 eval 回包只改字段，不应重建树');
});

test('彻底模式：作用域只声明导航键，不碰全局调试键', () => {
  const scopes = {};
  const keymap = {
    scope: (name, spec) => {
      scopes[name] = Object.keys(spec.keys).sort();
    },
    resolve: () => null,
  };
  load({ cfg: {}, sessions: () => [], keymap });
  assert.deepEqual(scopes['dapui'], [
    '[', ']', '/', '?', 'Down', 'Enter', 'G', 'Left', 'Right', 'S-Tab',
    'Tab', 'Up', 'V', 'a', 'g', 'h', 'j', 'k', 'l', 'q',
  ].sort());
  assert.deepEqual(scopes['dapui.bottom'], [
    '/', '?', 'Down', 'Enter', 'G', 'S-Tab', 'Tab', 'Up', 'a', 'g', 'j', 'k', 'm', 'q',
  ].sort());
  const coreDebug = new Set(['n', 's', 'o', 'c', 'p', 'b', 'e', 'E', 'v', 't', 'f', 'S', 'r', 'T', 'D', 'K', 'R']);
  for (const name of ['dapui', 'dapui.bottom']) {
    for (const k of scopes[name]) {
      assert.ok(!coreDebug.has(k), `${name} 不应覆盖全局调试键 ${k}`);
    }
  }
});

// ── P1：树/输出/断点批量 ──

test('copy-subtree：复制整棵子树（带缩进/值/类型）', () => {
  const { calls, api } = load({ cfg: {} });
  const grand = { id: 'g', depth: 2, label: 'z', value: '3', type: 'int' };
  const child = {
    id: 'c', depth: 1, label: 'x', value: '1', type: 'int', children: [grand], expanded: true,
  };
  const root = {
    id: 'r', depth: 0, label: 'obj', value: '{...}', type: 'Point', children: [child], expanded: true,
  };
  api.T.nodes = [root, child, grand];
  api.T.cursor = 0;
  calls.commands['dapui-copy-subtree']();
  assert.equal(
    calls.regs.at(-1),
    'obj = {...} : Point\n  x = 1 : int\n    z = 3 : int',
  );
});

test('expand-branch：递归展开已加载后代', () => {
  const { calls, api } = load({ cfg: {} });
  const grand = { id: 'g', depth: 2, label: 'z', value: '3' };
  const child = {
    id: 'c', depth: 1, label: 'x', value: '1', loaded: true, expandable: true,
    expanded: false, children: [grand],
  };
  const root = {
    id: 'r', depth: 0, label: 'obj', value: '', loaded: true, expandable: true,
    expanded: false, children: [child],
  };
  api.T.nodes = [root];
  api.T.cursor = 0;
  calls.commands['dapui-expand-branch']();
  assert.deepEqual(api.T.nodes.map((n) => n.label), ['obj', 'x', 'z']);
});

test('clear-failed-watches：只删失败项', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [] });
  api.T.watches = ['bad', 'ok'];
  api.T.roots = [
    {
      id: 'watches', depth: 0, expanded: true, children: [
        { id: 'w0', depth: 1, kind: 'var', is_watch: true, label: 'bad', error: true },
        { id: 'w1', depth: 1, kind: 'var', is_watch: true, label: 'ok' },
      ],
    },
  ];
  calls.commands['dapui-clear-failed-watches']();
  assert.deepEqual(api.T.watches, ['ok']);
});

test('Output：Enter/命令跳转到 path:line', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  api.B.tab = 'output';
  api.B.output = [{ id: 1, text: 'error at /tmp/a.c:4:7' }];
  api.B.scroll = 0;
  assert.equal(api.key_bottom({ name: 'Enter' }), 'handled');
  assert.deepEqual(calls.opened.at(-1), ['/tmp/a.c', { row: 3, col: 6 }]);
  api.B.output = [{ id: 1, text: 'main (/tmp/b.c:12)' }];
  calls.commands['dapui-output-open']();
  assert.deepEqual(calls.opened.at(-1), ['/tmp/b.c', { row: 11, col: 0 }]);
});

test('断点页：m 标记 + 批量启停/删除', async () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [
      { path: '/tmp/a.c', line: 1, verified: true },
      { path: '/tmp/a.c', line: 3, verified: true },
    ],
  });
  api.open_bottom('breakpoints');
  api.key_breakpoints({ name: 'm' });
  api.key_breakpoints({ name: 'j' });
  api.key_breakpoints({ name: 'm' });
  assert.equal(api.B.bp_marks.size, 2);
  calls.commands['dapui-breakpoint-toggle-marked']();
  await tick();
  assert.equal(calls.setbp.length, 2, '两个标记断点都应重发');
  assert.deepEqual(calls.setbp.map((x) => x[2].enabled), [false, false]);
  calls.commands['dapui-breakpoint-delete-marked']();
  await tick();
  assert.equal(calls.rmbp.length, 2, '两个标记断点都应删除');
  assert.equal(api.B.bp_marks.size, 0);
});

test('断点页：按当前文件过滤', () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    current_doc: { path: '/tmp/a.c' },
    breakpoints: [
      { path: '/tmp/a.c', line: 1, verified: true },
      { path: '/tmp/b.c', line: 2, verified: true },
    ],
  });
  api.open_bottom('breakpoints');
  assert.equal(api.bp_visible_list().length, 2);
  calls.commands['dapui-breakpoint-filter-file']();
  assert.equal(api.B.bp_filter, '/tmp/a.c');
  assert.deepEqual(api.bp_visible_list().map((b) => b.path), ['/tmp/a.c']);
  calls.commands['dapui-breakpoint-filter-file']();
  assert.equal(api.B.bp_filter, null);
  assert.equal(api.bp_visible_list().length, 2);
});

// ── P2：树多选 / 会话管理 ──

test('变量树 V 多选：j 扩选，批量复制/加监视', async () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 2 },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/m.c', line: 3, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => [
      { name: 'x', value: '1', type: 'int', variablesReference: 0 },
      { name: 'y', value: '2', type: 'int', variablesReference: 0 },
    ],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  const x = api.T.nodes.findIndex((n) => n.label === 'x');
  assert.ok(x >= 0);
  api.T.cursor = x;
  api.key_tree({ name: 'V' });
  assert.ok(api.T.multi, '应进入多选');
  api.key_tree({ name: 'j' });
  assert.equal(api.T.multi.selected.size, 2, 'j 应扩选到第二项');
  calls.commands['dapui-select-copy']();
  const text = calls.regs.at(-1);
  assert.match(text, /x = 1/);
  assert.match(text, /y = 2/);
  calls.commands['dapui-select-watch']();
  await tick();
  assert.deepEqual(api.T.watches, ['x', 'y']);
});

test('会话管理：重命名 / 固定 / 关闭', async () => {
  const s1 = { ...stopped, id: 1, active: true, thread: 1 };
  const s2 = { ...stopped, id: 2, active: false, thread: 5 };
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0, show_all_sessions: true },
    sessions: () => [s1, s2],
    frames: (thread) =>
      thread === 1
        ? [{ id: 11, name: 'add', source: '/tmp/m.c', line: 3, column: 0 }]
        : [{ id: 21, name: 'loop', source: '/tmp/n.c', line: 7, column: 0 }],
    scopes: () => [],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();

  const pick2 = () => {
    const idx = api.T.nodes.findIndex((n) => String(n.label).startsWith('#2'));
    assert.ok(idx >= 0, `应有会话 #2: ${JSON.stringify(api.T.nodes.map((n) => n.label))}`);
    api.T.cursor = idx;
  };

  pick2();
  calls.commands['dapui-session-rename']();
  assert.ok(calls.dialog && calls.dialog.on_submit, '应弹重命名输入');
  calls.dialog.on_submit('rust');
  await tick();
  await tick();
  assert.ok(
    api.T.nodes.some((n) => String(n.label).startsWith('#2') && n.label.includes('rust')),
    `重命名应反映到树: ${JSON.stringify(api.T.nodes.map((n) => n.label))}`,
  );

  pick2();
  calls.commands['dapui-session-pin']();
  await tick();
  await tick();
  assert.ok(
    api.T.nodes.some((n) => String(n.label).startsWith('#2') && n.label.includes('★')),
    '固定后标签应有星标',
  );

  pick2();
  calls.commands['dapui-session-close']();
  assert.ok(calls.dialog && calls.dialog.on_ok, '关闭前应确认');
  calls.dialog.on_ok();
  await tick();
  assert.deepEqual(calls.terminated, [2]);
});
