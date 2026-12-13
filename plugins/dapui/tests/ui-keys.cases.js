// dapui node tests (split): ui-keys
'use strict';

const { test, beforeEach } = require('node:test');
const assert = require('node:assert/strict');
const { make_host, load, tick, type_into, press_enter, stopped } = require('./harness');

beforeEach(() => {
  delete global.helix;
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
  // 真实 Shift-Tab 是 Tab+shift，不是字符串 "S-Tab"：反向也要走完整循环。
  api.key_bottom({ name: 'Tab', shift: true });
  assert.equal(api.B.tab, 'breakpoints');
  api.key_bottom({ name: 'Tab', shift: true });
  assert.equal(api.B.tab, 'output');
  api.key_bottom({ name: 'Tab', shift: true });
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

test('REPL：空格输入、C-y 复制、C-d/C-u 滚动', () => {
  const { calls, api } = load({ cfg: { open_on: 'off' }, sessions: () => [stopped] });
  api.open_bottom('repl');
  api.key_bottom({ name: 'Space' });
  api.key_bottom({ name: ' ' });
  assert.equal(api.B.input, '  ', 'Space 和 " " 都应作为空格输入');

  api.B.transcript = [
    { text: '(f) x', style: 'ui.virtual' },
    { text: '42', style: null },
    { text: 'old', style: 'ui.virtual' },
  ];
  api.key_bottom({ ctrl: true, name: 'y' });
  assert.equal(calls.regs.at(-1), '42', 'C-y 应复制最近一条结果');
  api.key_bottom({ ctrl: true, shift: true, name: 'y' });
  assert.equal(calls.regs.at(-1), '(f) x\n42\nold', 'C-S-y 应复制完整转录');

  api.B.repl_scroll = 0;
  api.key_bottom({ ctrl: true, name: 'u' });
  assert.ok(api.B.repl_scroll > 0, 'C-u 应向历史滚动');
  api.key_bottom({ ctrl: true, name: 'd' });
  assert.equal(api.B.repl_scroll, 0, 'C-d 应回到尾部');
});

test('Output：C-d/C-u 翻页 + y/Y 复制', () => {
  const { calls, api } = load({ cfg: { open_on: 'off' }, sessions: () => [stopped] });
  api.B.tab = 'output';
  api.B.body_rows = 5;
  api.B.output = [
    { text: 'a', style: null, sid: 1 },
    { text: 'b', style: null, sid: 1 },
    { text: 'c', style: null, sid: 1 },
    { text: 'd', style: null, sid: 1 },
    { text: 'e', style: null, sid: 1 },
    { text: 'f', style: null, sid: 1 },
  ];
  api.B.scroll = 0;
  api.key_bottom({ ctrl: true, name: 'u' });
  assert.equal(api.B.scroll, 4, 'C-u 应向上翻一页');
  api.key_bottom({ ctrl: true, name: 'd' });
  assert.equal(api.B.scroll, 0, 'C-d 应回到尾部');
  api.key_bottom({ name: 'y' });
  assert.equal(calls.regs.at(-1), 'f', 'y 应复制当前行');
  api.key_bottom({ name: 'Y' });
  assert.equal(calls.regs.at(-1), 'a\nb\nc\nd\ne\nf', 'Y 应复制全部可见输出');
});

test('Output：标记行和错误/警告/信息使用语义色', () => {
  const { calls, api } = load({
    cfg: { open_on: 'off' },
    sessions: () => [stopped],
    styles: { info: 'info', warning: 'warning', error: 'error' },
  });
  calls.handlers['dap-process']({ id: 1, name: 'prog' });
  calls.handlers['dap-stopped']({
    id: 1,
    reason: 'breakpoint',
    thread_id: 1,
    text: 'bp hit',
  });
  calls.handlers['dap-output']({
    id: 1,
    category: 'stdout',
    output: 'error: bad\nwarning: slow\ninfo: note\nplain\n',
  });
  const by = (needle) => api.B.output.find((e) => e.text.includes(needle));
  assert.equal(by('[process]').style, 'info');
  assert.equal(by('[stop]').style, 'warning');
  assert.equal(by('error: bad').style, 'error');
  assert.equal(by('warning: slow').style, 'warning');
  assert.equal(by('info: note').style, 'info');
  assert.equal(by('plain').style, null);
});

test('Output: stderr 用 error 样式', () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  calls.handlers['dap-output']({ id: 1, category: 'stderr', output: 'boom\n' });
  assert.equal(api.B.output[0].text, 'boom', '去掉尾部换行');
  assert.equal(api.B.output[0].style, 'error');
});

