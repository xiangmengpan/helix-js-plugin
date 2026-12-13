// dapui node tests (split): layout
'use strict';

const { test, beforeEach } = require('node:test');
const assert = require('node:assert/strict');
const { make_host, load, tick, type_into, press_enter, stopped } = require('./harness');

beforeEach(() => {
  delete global.helix;
});

// ── 当前执行行高亮（规格里 "D 面" 的另一半） ──

const one_frame = () => [{ id: 11, name: 'main', source: '/tmp/m.rs', line: 1, column: 0 }];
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

test('反汇编：C-d/C-u 翻页按当前窗口中心重拉', async () => {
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
  assert.equal(calls.popup.onKey({ name: 'n' }), 'ignore', 'n 应冒泡给调试步进');
  calls.popup.onKey({ name: 'd', ctrl: true });
  await tick();
  // 120 条窗口、每次前进半窗口(60 条) ⇒ 1000 + 60*4 = 1240 = 0x4d8
  assert.equal(calls.reqs.at(-1)[1].memoryReference, '0x4d8');
});

test('内存：C-d/C-u 按请求地址翻页', async () => {
  const session = { ...stopped, caps: { memory: true } };
  const { calls, api } = load({
    cfg: {},
    args: ['0x1000', '16'],
    sessions: () => [session],
    request: (method, params) => {
      if (method === 'readMemory') {
        // 模拟 adapter 返回固定段基址：分页仍应按请求地址前进。
        return { address: '0x1000', data: api.b64_encode([0, 1, 2, 3]) };
      }
      return {};
    },
  });
  calls.commands['dapui-memory']();
  await tick();
  assert.equal(calls.reqs.at(-1)[1].memoryReference, '0x1000');
  assert.equal(api.key_bottom({ name: 'n' }), 'ignore', 'n 应冒泡给调试步进');
  api.key_bottom({ name: 'd', ctrl: true });
  await tick();
  assert.equal(calls.reqs.at(-1)[1].memoryReference, '0x1010');
  api.key_bottom({ name: 'd', ctrl: true });
  await tick();
  assert.equal(calls.reqs.at(-1)[1].memoryReference, '0x1020');
  api.key_bottom({ name: 'u', ctrl: true });
  await tick();
  assert.equal(calls.reqs.at(-1)[1].memoryReference, '0x1010');
});

test('反汇编：底栏变矮时光标行仍留在可视区', () => {
  const session = { ...stopped, caps: { disassemble: true } };
  const ins = Array.from({ length: 40 }, (_, i) => ({
    address: '0x' + (1000 + i * 4).toString(16),
    instruction: 'nop',
  }));
  const { calls, api } = load({
    cfg: {},
    sessions: () => [session],
    request: () => ({ instructions: ins }),
  });
  api.B.tab = 'disasm';
  api.B.disasm.instructions = ins;
  api.B.disasm.cursor = 20;
  calls.draws.length = 0;
  api.render_bottom(null, { width: 80, height: 8 });
  const selected = calls.draws.filter((d) => d.style === 'ui.selection');
  assert.equal(selected.length, 1, '光标行应被画出来并高亮');
  assert.match(String(selected[0].t), /^▸/, '高亮行应带光标标记');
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
  assert.match(calls.echo, /2 output lines/);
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

test('彻底模式：? 打开 :keys picker', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  api.key_tree({ name: '?' });
  api.open_bottom('output');
  api.key_bottom({ name: '?' });
  assert.deepEqual(calls.ran, ['keys', 'keys']);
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
    '/', '?', 'Down', 'Enter', 'G', 'S-Tab', 'Tab', 'Up', 'a', 'g', 'j', 'k', 'm', 'q', 'space',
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

// ── hydra / 断点页行内切换 ──

test(':dapui-hydra 打开单键菜单并执行 n → dap_next', () => {
  const { calls } = load({ cfg: {}, sessions: () => [stopped] });
  calls.commands['dapui-hydra']();
  assert.ok(calls.popup, 'hydra 应打开弹层');
  const text = JSON.stringify(calls.popup.render());
  assert.ok(text.includes('next'), `hydra 应列出 next: ${text}`);
  assert.ok(text.includes('Debug hydra'), `hydra 应有标题: ${text}`);
  assert.equal(calls.popup.onKey({ name: 'n' }), 'handled');
  assert.ok(calls.ran.includes('dap_next'), 'n 应执行 dap_next');
});

test(':dapui-hydra Esc 关闭；无会话时提供 launch', () => {
  let { calls } = load({ cfg: {}, sessions: () => [stopped] });
  calls.commands['dapui-hydra']();
  assert.equal(calls.popup.onKey({ name: 'Esc' }), 'close');

  ({ calls } = load({ cfg: {}, sessions: () => [] }));
  calls.commands['dapui-hydra']();
  const text = JSON.stringify(calls.popup.render());
  assert.ok(text.includes('launch'), `无会话也应能启动: ${text}`);
});

test('断点页 Space 直接启用/禁用当前断点', () => {
  const { calls, api } = load({
    cfg: {},
    sessions: () => [stopped],
    breakpoints: [{ path: '/tmp/a.rs', line: 3, verified: true, enabled: true }],
  });
  api.open_bottom('breakpoints');
  calls.setbp.length = 0;
  assert.equal(api.key_breakpoints({ name: ' ' }), 'handled');
  assert.equal(calls.setbp.length, 1, 'Space 应触发 set_breakpoint');
  assert.equal(calls.setbp[0][2].enabled, false, '已启用的断点应被禁用');
});

test(':dapui-inline-values 运行时开关', async () => {
  let { calls, api } = load({
    cfg: { max_depth: 2 },
    args: ['on'],
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/proj/m.rs', line: 2, column: 0 }],
    scopes: () => [{ name: 'Locals', variablesReference: 77 }],
    variables: () => [{ name: 'a', value: '2', type: 'int', variablesReference: 0 }],
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  await tick();
  calls.vt.length = 0;
  calls.commands['dapui-inline-values']();
  assert.ok(
    calls.vt.some((v) => JSON.stringify(v).includes('a=2')),
    `inline on 应写行尾虚拟文本: ${JSON.stringify(calls.vt)}`,
  );

  ({ calls, api } = load({ cfg: {}, args: ['off'] }));
  api.T.ctx = { source: '/tmp/x.rs', line: 0 };
  calls.vt.length = 0;
  calls.commands['dapui-inline-values']();
  assert.equal(calls.vt.at(-1).args.length, 1, 'inline off 应清掉虚拟文本');
});

test('反汇编 tab：打开/渲染/C-d 翻页/Enter 指令断点', async () => {
  const session = {
    ...stopped,
    caps: { disassemble: true, instructionBreakpoints: true },
  };
  const { calls, api } = load({
    cfg: { open_on: 'off' },
    sessions: () => [session],
    frames: () => [
      {
        id: 11,
        name: 'main',
        source: '/tmp/proj/m.rs',
        line: 2,
        column: 0,
        instructionPointerReference: '0x1000',
      },
    ],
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
  api.T.ctx = { id: session.id, thread: 1, frame: 11 };
  calls.commands['dapui-disassembly']();
  await tick();
  assert.equal(api.B.tab, 'disasm', '命令应切到反汇编 tab');
  calls.draws.length = 0;
  api.render_bottom(null, { width: 100, height: 12 });
  const text = calls.draws
    .map((d) => (typeof d.t === 'string' ? d.t : ''))
    .join('\n');
  assert.ok(text.includes('Disassembly'), `tab 条应出现 Disassembly: ${text}`);
  assert.ok(text.includes('mov eax, ebx'), `应画出反汇编: ${text}`);

  // 真实 Shift-Tab 形状：从 Disassembly 反向应回到 Breakpoints，再正向回 Disassembly。
  api.key_bottom({ name: 'Tab', shift: true });
  assert.equal(api.B.tab, 'breakpoints');
  api.key_bottom({ name: 'Tab' });
  assert.equal(api.B.tab, 'disasm');

  calls.draws.length = 0;
  api.render_bottom(null, { width: 100, height: 12 });
  const body = calls.draws.map((d) => (typeof d.t === 'string' ? d.t : '')).join('\n');
  assert.ok(body.includes('mov eax, ebx'), `反汇编内容: ${body}`);

  const before = calls.reqs.filter(([m]) => m === 'disassemble').length;
  assert.equal(api.key_bottom({ name: 'n' }), 'ignore', 'n 应冒泡给调试步进');
  api.key_bottom({ name: 'd', ctrl: true });
  await tick();
  assert.ok(
    calls.reqs.filter(([m]) => m === 'disassemble').length > before,
    'C-d 应翻页重新取反汇编',
  );

  api.key_bottom({ name: 'Enter' });
  await tick();
  const set = calls.reqs.find(([m]) => m === 'setInstructionBreakpoints');
  assert.ok(set, 'Enter 应设置指令断点');
});

test('dap-stopped 保持原焦点：从树里单步不会踢回编辑器', async () => {
  const seen = [];
  const { calls, api } = load({
    cfg: { open_on: 'first_stop' },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/proj/m.rs', line: 2, column: 0 }],
    focus: (id) => seen.push(id),
  });
  api.open_tree();
  api.open_tree(); // 第二次 = 面板已存在，聚焦并 note_focus("tree")
  seen.length = 0;
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  assert.ok(seen.includes('panel:1'), `应把焦点还给树面板: ${JSON.stringify(seen)}`);
  assert.ok(!seen.includes(0), '不应把焦点踢回编辑器');
});

test('dap-stopped 编辑器聚焦时仍按旧行为 focus_editor', async () => {
  const seen = [];
  const { calls } = load({
    cfg: { open_on: 'first_stop' },
    sessions: () => [stopped],
    frames: () => [{ id: 11, name: 'main', source: '/tmp/proj/m.rs', line: 2, column: 0 }],
    focus: (id) => seen.push(id),
  });
  seen.length = 0;
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  assert.ok(seen.includes(0), `编辑器聚焦时应保持旧行为: ${JSON.stringify(seen)}`);
});
