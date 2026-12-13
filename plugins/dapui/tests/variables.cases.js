// dapui node tests (split): variables
'use strict';

const { test, beforeEach } = require('node:test');
const assert = require('node:assert/strict');
const { make_host, load, tick, type_into, press_enter, stopped } = require('./harness');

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
    cfg: { open_on: 'off' },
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

test('Rust 类型短名：变量树显示 Vec<u8>/RawVec/NonNull', () => {
  const { api } = load({ cfg: {} });
  assert.equal(api.short_rust_type('alloc::string::String'), 'String');
  assert.equal(
    api.short_rust_type('alloc::vec::Vec<unsigned char, alloc::alloc::Global>'),
    'Vec<u8>',
  );
  assert.equal(
    api.short_rust_type('alloc::raw_vec::RawVec<unsigned char, alloc::alloc::Global>'),
    'RawVec<u8>',
  );
  assert.equal(
    api.short_rust_type('core::ptr::non_null::NonNull<unsigned char>'),
    'NonNull<u8>',
  );
  assert.equal(api.short_rust_type('core::marker::PhantomData<unsigned char>'), 'PhantomData<u8>');
  assert.equal(
    api.short_rust_type('alloc::vec::Vec<rsdbg::Point, alloc::alloc::Global>'),
    'Vec<rsdbg::Point>',
  );
  assert.equal(
    api.short_rust_type('alloc::boxed::Box<rsdbg::Point, alloc::alloc::Global>'),
    'Box<rsdbg::Point>',
  );
  assert.equal(
    api.short_rust_type(
      'std::collections::hash::map::HashMap<String, alloc::vec::Vec<u8, alloc::alloc::Global>, std::collections::hash::map::RandomState>',
    ),
    'HashMap<String, Vec<u8>>',
  );
});

test('Rust Vec/slice/array：类型识别和长度显示', async () => {
  const { api, calls } = load({
    cfg: {},
    eval: (expr) => ({ result: expr === 'nums.len' ? '3' : '0' }),
  });
  assert.deepEqual(api.rust_sequence_kind('alloc::vec::Vec<int, alloc::alloc::Global>'), { kind: 'vec' });
  assert.deepEqual(api.rust_sequence_kind('&[u8]'), { kind: 'slice' });
  assert.deepEqual(api.rust_sequence_kind('unsigned char[3]'), { kind: 'array', len: 3 });

  api.T.ctx = { id: 1, frame: 7 };
  const nodes = api.map_variables(
    [{
      name: 'nums',
      value: 'alloc::vec::Vec<int, alloc::alloc::Global> @ 0x1234',
      type: 'alloc::vec::Vec<int, alloc::alloc::Global>',
      variablesReference: 2,
    }],
    { id: 'Locals', depth: 0, path: ['Locals'] },
  );
  await tick();
  assert.equal(nodes[0].value, '[3]');
  assert.deepEqual(calls.eval, [
    'nums.len',
    'nums.buf.inner.ptr.pointer.pointer',
    'nums.buf.ptr.pointer',
  ]);
});

test('Rust Vec：读取前几个 primitive 元素', async () => {
  const bytes = Buffer.alloc(12);
  bytes.writeInt32LE(1, 0);
  bytes.writeInt32LE(2, 4);
  bytes.writeInt32LE(3, 8);
  const { api } = load({
    cfg: {},
    eval: (expr) =>
      expr === 'nums.len' ? { result: '3' } : { result: '$0 = 0x1000' },
    request: () => ({ data: bytes.toString('base64') }),
  });
  api.T.ctx = { id: 1, frame: 7 };
  const nodes = api.map_variables(
    [{ name: 'nums', type: 'alloc::vec::Vec<int, alloc::alloc::Global>', variablesReference: 2 }],
    { id: 'Locals', depth: 0, path: ['Locals'] },
  );
  await tick();
  await tick();
  assert.equal(nodes[0].value, '[1, 2, 3]');
});

test('Rust Option：变体内部标量值', async () => {
  const { api } = load({
    cfg: {},
    variables(ref) {
      if (ref === 1) return [{ name: '$variants$', variablesReference: 10 }];
      if (ref === 10) {
        return [
          { name: '$variant$0', type: 'core::option::Option::None<String>', variablesReference: 11 },
          { name: '$variant$', type: 'core::option::Option::Some<i32>', variablesReference: 12 },
        ];
      }
      if (ref === 11) return [{ name: '$discr$', value: '2' }];
      if (ref === 12) return [{ name: 'value', variablesReference: 13 }];
      if (ref === 13) return [{ name: '__0', value: '42', variablesReference: 0 }];
      return [];
    },
  });
  api.T.ctx = { id: 1, frame: 7 };
  const nodes = api.map_variables(
    [{ name: 'opt', type: 'core::option::Option<i32>', variablesReference: 1 }],
    { id: 'Locals', depth: 0, path: ['Locals'] },
  );
  await tick();
  await tick();
  assert.equal(nodes[0].value, 'Some(42)');
});

test('Rust Option/Result：discr 与变体名映射', async () => {
  const { api } = load({ cfg: {} });
  assert.equal(api.variant_active_first('0'), true); // Ok
  assert.equal(api.variant_active_first('2'), false); // Some
  assert.equal(api.variant_active_first('93824992271837'), false); // Err
  assert.equal(api.variant_from_type('core::option::Option::Some<String>'), 'Some');
  assert.equal(api.variant_from_type('core::result::Result::Err<i32>'), 'Err');
});

test('Rust Option：按 $discr$ 选 None/Some', async () => {
  const { api } = load({
    cfg: {},
    variables(ref) {
      if (ref === 1) return [{ name: '$variants$', variablesReference: 10 }];
      if (ref === 10) {
        return [
          { name: '$variant$0', type: 'core::option::Option::None<String>', variablesReference: 11 },
          { name: '$variant$', type: 'core::option::Option::Some<String>', variablesReference: 12 },
        ];
      }
      if (ref === 11) return [{ name: '$discr$', value: '9223372036854775808' }];
      return [];
    },
  });
  assert.equal(api.variant_active_first('9223372036854775808'), true);
  assert.equal(api.variant_from_type('core::option::Option::None<String>'), 'None');
  api.T.ctx = { id: 1, frame: 7 };
  const nodes = api.map_variables(
    [{ name: 'opt', type: 'core::option::Option<String>', variablesReference: 1 }],
    { id: 'Locals', depth: 0, path: ['Locals'] },
  );
  await tick();
  await tick();
  assert.equal(nodes[0].value, 'None');
});

test('Rust HashMap：显示条目数摘要', async () => {
  const { api, calls } = load({
    cfg: {},
    eval: () => ({ result: '(unsigned long) $0 = 1' }),
  });
  assert.equal(
    api.rust_map_kind('std::collections::hash::map::HashMap<&str, int, RandomState>'),
    'hash',
  );
  assert.equal(api.rust_map_expr('map', 'hash'), 'map.base.table.table.items');
  assert.equal(api.rust_map_kind('alloc::collections::btree::map::BTreeMap<&str, i32, Global>'), 'btree');
  assert.equal(api.rust_map_expr('map', 'btree'), 'map.length');
  api.T.ctx = { id: 1, frame: 7 };
  const nodes = api.map_variables(
    [{
      name: 'map',
      value: 'map @ 0x1234',
      type: 'std::collections::hash::map::HashMap<&str, int, std::hash::random::RandomState>',
      variablesReference: 2,
    }],
    { id: 'Locals', depth: 0, path: ['Locals'] },
  );
  await tick();
  assert.equal(nodes[0].value, '{1}');
  assert.deepEqual(calls.eval, ['map.base.table.table.items']);
});

test('Rust Rc/Arc：识别 inner value 表达式', async () => {
  const { api, calls } = load({
    cfg: {},
    eval: () => ({ result: '(alloc::string::String) $0 = { ... pointer = (pointer = "rc") ... }' }),
  });
  assert.equal(api.rust_smart_kind('alloc::rc::Rc<alloc::string::String, alloc::alloc::Global>'), 'rc');
  assert.equal(api.rust_smart_expr('rc', 'rc'), 'rc.ptr.pointer->value');
  assert.equal(api.rust_smart_kind('alloc::boxed::Box<i32, Global>'), 'box');
  assert.equal(api.rust_smart_expr('boxed', 'box'), '*boxed');
  api.T.ctx = { id: 1, frame: 7 };
  const nodes = api.map_variables(
    [{
      name: 'rc',
      value: 'alloc::rc::Rc<...> @ 0x1234',
      type: 'alloc::rc::Rc<alloc::string::String, alloc::alloc::Global>',
      variablesReference: 2,
    }],
    { id: 'Locals', depth: 0, path: ['Locals'] },
  );
  await tick();
  assert.equal(nodes[0].value, '"rc"');
  assert.deepEqual(calls.eval, ['rc.ptr.pointer->value']);
});

test('pretty 语言开关：未列出的语言不跑 Rust 美化', async () => {
  const { api } = load({
    cfg: { pretty: ["cpp"] },
    language: 'rust',
    eval: () => ({ result: '3' }),
  });
  assert.deepEqual(api.pretty_languages(), ['cpp']);
  assert.equal(api.pretty_enabled('rust'), false);
  assert.equal(api.pretty_enabled('cpp'), true);
  assert.equal(api.short_var_type('unsigned long', 'cpp'), 'unsigned long');
  assert.equal(api.short_var_type('unsigned long', 'rust'), 'usize');
  assert.equal(api.short_cpp_type('std::vector<int>'), 'vector<int>');
  const nodes = api.map_variables(
    [{ name: 'nums', type: 'alloc::vec::Vec<int, alloc::alloc::Global>', variablesReference: 2 }],
    { id: 'Locals', depth: 0, path: ['Locals'] },
  );
  await tick();
  assert.equal(nodes[0].value, '');
});

test('Rust lldb20 Box 裸指针识别', () => {
  const { api } = load({ cfg: { pretty: ["rust"] }, language: 'rust' });
  assert.equal(api.rust_smart_kind('*mut i32'), 'box');
  assert.equal(api.rust_smart_kind('Box<i32>'), 'box');
});

test('C++ string_view 摘要', () => {
  const { api } = load({ cfg: { pretty: ["cpp"] }, language: 'cpp' });
  assert.equal(api.cpp_string_kind('std::string_view'), 'string');
  assert.equal(api.extract_cpp_string('(_M_len = 5, _M_str = "hello")'), 'hello');
});

test('C++ optional/variant 摘要', () => {
  const { api } = load({ cfg: { pretty: ["cpp"] }, language: 'cpp' });
  assert.equal(api.cpp_optional_kind('std::optional<int>'), 'optional');
  assert.deepEqual(api.extract_cpp_optional('Has Value=true { Value = 42 }'), {
    engaged: true,
    value: '42',
  });
  assert.deepEqual(api.extract_cpp_optional('Has Value=false'), {
    engaged: false,
    value: null,
  });
  assert.equal(api.cpp_variant_kind('std::variant<int, std::string>'), 'variant');
  assert.equal(
    api.extract_cpp_variant('Active Type = std::string { Value = "yo" }').active,
    'std::string',
  );
});

test('Go/Python/JS 容器长度摘要', () => {
  const { api } = load({ cfg: { pretty: ["go", "python", "javascript"] } });
  assert.equal(api.go_container_kind('[]int'), 'slice');
  assert.equal(api.go_container_kind('map[string]int'), 'map');
  assert.equal(api.python_container_kind('list'), 'list');
  assert.equal(api.python_container_kind('dict'), 'dict');
  assert.equal(api.js_container_kind('Array'), 'array');
  assert.equal(api.js_container_kind('Object'), 'object');
});

test('C++ vector 长度摘要', () => {
  const { api } = load({ cfg: { pretty: ["cpp"] }, language: 'cpp' });
  assert.equal(api.cpp_sequence_kind('std::vector<int>'), 'seq');
  assert.equal(api.cpp_sequence_kind('int[3]'), 'array');
  assert.equal(api.cpp_sequence_kind('std::map<int,int>'), 'map');
  const nodes = api.map_variables(
    [{
      name: 'xs',
      type: 'std::vector<int>',
      value: 'std::vector<int> of size 3',
      indexedVariables: 3,
      variablesReference: 2,
    }],
    { id: 'Locals', depth: 0, path: ['Locals'] },
  );
  assert.equal(nodes[0].value, '[3]');
});

test('C++ std::string 摘要', () => {
  const { api } = load({ cfg: { pretty: ["cpp"] }, language: 'cpp' });
  assert.equal(api.cpp_string_kind('std::string'), 'string');
  assert.equal(api.cpp_string_kind('const char*'), 'cstr');
  assert.equal(api.extract_cpp_string('(std::string) "hello"'), 'hello');
  const nodes = api.map_variables(
    [{ name: 's', type: 'std::string', value: '(std::string) "hello"', variablesReference: 2 }],
    { id: 'Locals', depth: 0, path: ['Locals'] },
  );
  assert.equal(nodes[0].value, '"hello"');
  assert.equal(nodes[0].type, 'string');
});

test('Rust String/&str pretty：提取 summary 字符串', () => {
  const { api } = load({ cfg: {} });
  assert.equal(api.rust_string_kind('alloc::string::String'), 'string');
  assert.equal(api.rust_string_kind('&str'), 'str');
  assert.equal(api.rust_string_kind('&String'), 'string');
  assert.equal(api.rust_string_kind('&mut String'), 'string');
  assert.equal(api.rust_string_kind('alloc::vec::Vec<u8>'), null);
  assert.deepEqual(api.rust_string_exprs('buf', 'alloc::string::String'), [
    'buf.vec.buf.inner.ptr.pointer',
    'buf.vec.buf.ptr.pointer',
    'buf.vec.ptr.pointer',
  ]);
  assert.deepEqual(api.rust_string_exprs('text', '&str'), ['text.data_ptr', 'text']);
  assert.equal(api.extract_rust_string('(pointer = "hello")'), 'hello');
  assert.equal(api.extract_rust_string('0x0000 "hello"'), 'hello');
  assert.equal(api.extract_rust_string('(data_ptr = "hello", length = 5)'), 'hello');
  assert.equal(api.extract_rust_string('pointer = "line\\nnext"'), 'line\nnext');
});

test('Rust String：异步 evaluate 后显示字符串内容', async () => {
  const { api, calls } = load({
    cfg: {},
    eval: (expr) => ({ result: expr === 'buf.vec.buf.inner.ptr.pointer' ? '(pointer = "hello")' : '' }),
  });
  api.T.ctx = { id: 1, frame: 7 };
  const nodes = api.map_variables(
    [{
      name: 'buf',
      value: 'alloc::string::String @ 0x1234',
      type: 'alloc::string::String',
      variablesReference: 2,
    }],
    { id: 'Locals', depth: 0, path: ['Locals'] },
  );
  await tick();
  assert.equal(nodes[0].value, '"hello"');
  assert.equal(nodes[0].raw, 'hello');
  assert.deepEqual(calls.eval, ['buf.vec.buf.inner.ptr.pointer']);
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

