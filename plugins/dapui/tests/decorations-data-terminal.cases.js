// dapui node tests (split): decorations-popup
'use strict';

const { test, beforeEach } = require('node:test');
const assert = require('node:assert/strict');
const { make_host, load, tick, type_into, press_enter, stopped } = require('./harness');

beforeEach(() => {
  delete global.helix;
});

// ── 状态栏段 / 键位 / 断点 ──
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
  const more = api.T.nodes.find((n) => String(n.label).startsWith('… more'));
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
  const more = api.T.nodes.find((n) => String(n.label).startsWith('… more'));
  assert.ok(more, '首屏应挂「更多」');
  api.T.cursor = api.T.nodes.findIndex((n) => n.id === more.id);
  api.key_tree({ name: 'l' });
  await tick();
  await tick();
  const dups = api.T.nodes.filter((n) => n.label === 'v0').length;
  assert.equal(dups, 1, '重复项不应入树');
  assert.ok(
    api.T.nodes.some((n) => String(n.label).includes('does not support paging')),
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

// Esc 完全无动作：焦点留在面板。回编辑器用 C-\ / C-4（或 F6 / q）。
test('树/底部 Esc 完全无动作（不退回编辑器）', () => {
  const focused = [];
  const { api } = load({
    cfg: {},
    sessions: () => [stopped],
    panes: () => [{ id: 7, kind: 'EditorView', focused: false }],
    focus: (id) => focused.push(id),
  });
  assert.equal(api.key_tree({ name: 'Esc' }), 'handled', '树 Esc 由插件吞掉');
  assert.equal(api.key_bottom({ name: 'Esc' }), 'handled', '底部 Esc 由插件吞掉');
  assert.deepEqual(focused, [], 'Esc 不再挪焦点');
  assert.equal(api.key_tree({ ctrl: true, name: '4' }), 'handled');
  assert.deepEqual(focused, [7], 'C-4 仍回编辑器');
});

test('没有 pane.list() 时 C-4 回退到 0(老行为)', () => {
  const focused = [];
  const { api } = load({ cfg: {}, sessions: () => [stopped], focus: (id) => focused.push(id) });
  api.key_bottom({ ctrl: true, name: '4' });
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

test('dap-run-in-terminal：打开 Terminal、argv/cwd/env 原样传给 pty 并回复', () => {
  const { calls, api } = load({ cfg: { open_on: 'off' }, terminal: true });
  calls.handlers['dap-run-in-terminal']({
    id: 1,
    seq: 7,
    cwd: '/tmp/proj',
    args: ['/bin/sh', '-c', 'echo hi'],
    env: { TERM: 'xterm-256color', DROP: null },
    title: 'Debuggee',
  });
  assert.equal(api.B.tab, 'terminal');
  assert.equal(calls.termOpen.length, 1);
  assert.deepEqual(calls.termOpen[0].cmd, ['/bin/sh', '-c', 'echo hi']);
  assert.equal(calls.termOpen[0].cwd, '/tmp/proj');
  assert.deepEqual(calls.termOpen[0].env, { TERM: 'xterm-256color', DROP: null });
  assert.equal(calls.termOpen[0].embed, api.B.panel_id);
  assert.deepEqual(
    calls.termReplies,
    [[1, 7, { process_id: 1234 }]],
    'spawn 成功后带 process_id 回复 adapter',
  );
});

test('dap-run-in-terminal：argsCanBeInterpretedByShell 用 shell 字符串', () => {
  const { calls } = load({ cfg: { open_on: 'off' }, terminal: true });
  calls.handlers['dap-run-in-terminal']({
    id: 1,
    seq: 7,
    cwd: '/tmp',
    args: ['echo', '$HOME'],
    args_can_be_interpreted_by_shell: true,
  });
  assert.equal(calls.termOpen[0].cmd, 'echo $HOME');
});

test('dap-run-in-terminal：两个会话保留两个终端，active 切到最新', () => {
  const { calls, api } = load({ cfg: { open_on: 'off' }, terminal: true });
  calls.handlers['dap-run-in-terminal']({
    id: 1,
    seq: 7,
    cwd: '/tmp',
    args: ['/bin/sh', '-c', 'true'],
  });
  const first = api.B.terminal_id;
  calls.handlers['dap-run-in-terminal']({
    id: 2,
    seq: 8,
    cwd: '/tmp',
    args: ['/bin/sh', '-c', 'true'],
  });
  assert.equal(calls.termOpen.length, 2);
  assert.deepEqual(api.B.terminal_ids, [first, api.B.terminal_id]);
  assert.notEqual(api.B.terminal_id, first, '最新 debuggee 成为 active');
  assert.deepEqual(calls.termKills, [], '不能拿 view_id 调 term_kill');
});

test(':dapui-terminal-switch 在多终端间切换', () => {
  const { calls, api } = load({ cfg: { open_on: 'off' }, terminal: true });
  calls.handlers['dap-run-in-terminal']({
    id: 1,
    seq: 7,
    cwd: '/tmp',
    args: ['/bin/sh', '-c', 'true'],
  });
  const first = api.B.terminal_id;
  calls.handlers['dap-run-in-terminal']({
    id: 2,
    seq: 8,
    cwd: '/tmp',
    args: ['/bin/sh', '-c', 'true'],
  });
  calls.commands['dapui-terminal-switch']();
  assert.equal(calls.dialog.title, 'Terminal session');
  calls.dialog.on_pick([first]);
  assert.equal(api.B.terminal_id, first);
  assert.deepEqual(calls.termShows.at(-1), [first, true]);
});

test('term-activity：隐藏终端有输出时自动切回 Terminal', () => {
  const { calls, api } = load({ cfg: { open_on: 'off' }, terminal: true });
  calls.handlers['dap-run-in-terminal']({
    id: 1,
    seq: 7,
    cwd: '/tmp',
    args: ['/bin/sh', '-c', 'true'],
  });
  const id = api.B.terminal_id;
  calls.commands['dapui-output']();
  assert.equal(api.B.tab, 'output');
  calls.handlers['term-activity'](id);
  assert.equal(api.B.tab, 'terminal');
  assert.equal(api.B.terminal_id, id);
  assert.deepEqual(calls.termShows.at(-1), [id, true]);
});

test('term-activity：terminal_auto_switch=false 不切页', () => {
  const { calls, api } = load({
    cfg: { open_on: 'off', terminal_auto_switch: false },
    terminal: true,
  });
  calls.handlers['dap-run-in-terminal']({
    id: 1,
    seq: 7,
    cwd: '/tmp',
    args: ['/bin/sh', '-c', 'true'],
  });
  const id = api.B.terminal_id;
  calls.commands['dapui-output']();
  calls.handlers['term-activity'](id);
  assert.equal(api.B.tab, 'output');
});

test('dap-run-in-terminal：空 argv 直接回 error，不 spawn', () => {
  const { calls } = load({ cfg: { open_on: 'off' }, terminal: true });
  calls.handlers['dap-run-in-terminal']({ id: 2, seq: 8, args: [] });
  assert.equal(calls.termOpen.length, 0);
  assert.match(calls.termReplies[0][2].error, /empty argv/);
});

test('dap-run-in-terminal：已有 Terminal 时替换为 debuggee pty（不误用 term_kill）', () => {
  const { calls, api } = load({ cfg: { open_on: 'off' }, terminal: true });
  calls.commands['dapui-terminal']();
  const old = api.B.terminal_id;
  calls.handlers['dap-run-in-terminal']({
    id: 3,
    seq: 9,
    cwd: '/tmp',
    args: ['/bin/sh', '-c', 'true'],
  });
  assert.deepEqual(calls.termKills, [], 'view_id 不能传给 term_kill（它要 pty_id）');
  assert.equal(calls.termOpen.length, 2, '重新 open_terminal；核心 attach 时替换旧组件');
  assert.notEqual(api.B.terminal_id, old);
  assert.equal(calls.termReplies.at(-1)[2].error, undefined);
});

test('Terminal 页：首次 embed，切走隐藏、切回显示不重新 spawn', () => {
  const { calls, api } = load({ cfg: { open_on: 'off' }, terminal: true });
  calls.commands['dapui-terminal']();
  assert.equal(api.B.tab, 'terminal');
  assert.equal(calls.termOpen.length, 1, '首次进入 spawn 一个 pty');
  assert.equal(calls.termOpen[0].embed, api.B.panel_id, '终端嵌入 dapui bottom panel');
  assert.equal(calls.termOpen[0].top, 2, '顶部留 2 行给 tab 条');
  assert.equal(api.B.terminal_id, 901);

  calls.commands['dapui-output']();
  assert.equal(api.B.tab, 'output');
  assert.deepEqual(calls.termShows.at(-1), [901, false], '切走只隐藏，不杀 pty');

  calls.commands['dapui-terminal']();
  assert.equal(api.B.tab, 'terminal');
  assert.deepEqual(calls.termShows.at(-1), [901, true], '切回复用同一个终端');
  assert.equal(calls.termOpen.length, 1, '不应重新 spawn');
});

test('Terminal 页在 tab 条里可见', () => {
  const { calls } = load({ cfg: { open_on: 'off' }, terminal: true });
  calls.commands['dapui-terminal']();
  calls.draws.length = 0;
  calls.panels[0].render(null, { width: 80, height: 12 });
  assert.ok(
    calls.draws.some((d) => d.t && String(d.t).includes('Terminal')),
    'tab 条应包含 Terminal',
  );
});

test('Terminal Normal 模式 Tab 切页（Insert 的 Tab 在核心直通 pty）', () => {
  const { calls, api } = load({ cfg: { open_on: 'off' }, terminal: true });
  calls.commands['dapui-terminal']();
  assert.equal(api.key_bottom({ name: 'Tab' }), 'handled');
  assert.equal(api.B.tab, 'repl');
  assert.deepEqual(calls.termShows.at(-1), [901, false]);
});

test('没有 term_show 的旧核心不显示 Terminal 页', () => {
  const { calls } = load({ cfg: { open_on: 'off' }, terminal: true });
  // 模拟旧核心：open_terminal 存在但没有 term_show
  global.helix.term_show = undefined;
  calls.commands['dapui-terminal']();
  assert.equal(calls.termOpen.length, 0, '旧核心不应尝试 spawn 内嵌终端');
});

