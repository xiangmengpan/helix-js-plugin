// dapui node tests (split): decorations-popup
'use strict';

const { test, beforeEach } = require('node:test');
const assert = require('node:assert/strict');
const { make_host, load, tick, type_into, press_enter, stopped } = require('./harness');

beforeEach(() => {
  delete global.helix;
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
  assert.equal(api.key_bottom({ ctrl: true, name: 'z' }), 'ignore');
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
  assert.ok(texts.includes('cond: x>1'), `条件列: ${texts}`);
  assert.ok(texts.includes('a actions'), `键位提示: ${texts}`);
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

test('dap-stopped 保持 C-w 聚焦的 dapui 面板（不依赖 FOCUS）', async () => {
  let apiRef;
  const focused = [];
  const { calls } = load({
    cfg: {},
    sessions: () => [stopped],
    // 模拟 C-w 已经把焦点放在 bottom（不经过 dapui 的 note_focus）
    panes: () => [
      {
        id: 2,
        kind: 'PluginPanel',
        focused: true,
        title: `panel ${apiRef.B.panel_id}`,
      },
    ],
    focus: (x) => focused.push(x),
  });
  apiRef = calls.exported;
  apiRef.open_bottom('output');
  focused.length = 0;
  calls.handlers['dap-stopped']({ id: 1, reason: 'breakpoint' });
  await tick();
  await tick();
  assert.ok(
    focused.includes('panel:' + apiRef.B.panel_id),
    `停止后应把焦点还给 bottom 面板，实得 ${JSON.stringify(focused)}`,
  );
});

test('dap-stopped 保持 C-w 聚焦的树（title 与 content_id 不是同一套编号）', async () => {
  let apiRef;
  const focused = [];
  const { calls } = load({
    cfg: {},
    sessions: () => [stopped],
    panes: () => [
      {
        id: 1,
        kind: 'PluginPanel',
        focused: true,
        // 真实核心：树 panel id=1，content_id=2（editor 占 content_id=1）
        title: `panel ${apiRef.T.panel_id}`,
      },
    ],
    focus: (x) => focused.push(x),
  });
  apiRef = calls.exported;
  apiRef.open_tree();
  focused.length = 0;
  calls.handlers['dap-stopped']({ id: 1, reason: 'breakpoint' });
  await tick();
  await tick();
  assert.ok(
    focused.includes('panel:' + apiRef.T.panel_id),
    `停止后应把焦点还给树，实得 ${JSON.stringify(focused)}`,
  );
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
    styles: { warning: 'warning', info: 'info', error: 'error' },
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
  const skip = api.B.output.find((o) => o.text.includes('skip Local.self.missing'));
  assert.ok(skip, `应有跳过提示: ${JSON.stringify(api.B.output.map((o) => o.text))}`);
  assert.equal(skip.style, 'warning');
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
    styles: { warning: 'warning', info: 'info', error: 'error' },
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
  assert.match(calls.echo, /does not support disassembly/);
  calls.commands['dapui-memory']();
  assert.match(calls.echo, /does not support memory reads/);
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

test('内存:readMemory 在底部 Memory tab 显示；w 写内存', async () => {
  const session = {
    ...stopped,
    caps: { memory: true, writeMemory: true },
  };
  const { calls, api } = load({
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
  const body = () => {
    calls.draws.length = 0;
    api.render_bottom(null, { width: 80, height: 12 });
    return calls.draws.map((d) => (typeof d.t === 'string' ? d.t : '')).join('\n');
  };

  calls.commands['dapui-memory']();
  await tick();
  assert.equal(api.B.tab, 'memory', '内存应在底部 tab');
  assert.equal(calls.panels[0].side, 'bottom', '内存不再用浮层');
  assert.match(body(), /0x00002000/);
  assert.match(body(), /\|Hello\|/);

  api.key_bottom({ name: 'w' });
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
  assert.match(body(), /\|AB\|/);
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

