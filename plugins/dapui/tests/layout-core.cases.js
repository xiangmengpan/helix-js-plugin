// dapui node tests (split): layout
'use strict';

const { test, beforeEach } = require('node:test');
const assert = require('node:assert/strict');
const { make_host, load, tick, type_into, press_enter, stopped } = require('./harness');

beforeEach(() => {
  delete global.helix;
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
  assert.match(text, /copy/);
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
  assert.match(calls.echo, /does not support conditions/);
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

test('单步停止不往 Output 写红色 [stop] step over', async () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  calls.handlers['dap-stopped']({
    id: 1,
    reason: 'step',
    thread_id: 1,
    text: 'step over',
  });
  await tick();
  assert.ok(
    !api.B.output.some((l) => l.text.includes('[stop]') && l.text.includes('step over')),
    `step 是正常流程，不该刷 Output: ${JSON.stringify(api.B.output)}`,
  );
});

test('断点停止的 [stop] 用暗色，不再当 error', async () => {
  const { calls, api } = load({ cfg: {}, sessions: () => [stopped] });
  calls.handlers['dap-stopped']({
    id: 1,
    reason: 'breakpoint',
    thread_id: 1,
    text: 'breakpoint 1.1',
  });
  await tick();
  const line = api.B.output.find((l) => l.text.includes('[stop]'));
  assert.ok(line, `断点停止仍应留一条信息: ${JSON.stringify(api.B.output)}`);
  assert.equal(line.style, 'ui.virtual');
  assert.notEqual(line.style, 'error');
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

