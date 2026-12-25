// which-key node 级测试 —— 配置面(language / show_docs / position)的纯 JS 行为。
// 运行:node --test plugins/which-key/tests/which-key.test.js
// 原理:插件不是 CommonJS 模块(顶层直接跑),所以 require 之前注入最小 `global.helix` 桩,
//      从 `onTemplate(kind, view)` 捕获 render,再拿自造 ctx 直接调它。
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const { createDefinePlugin, resolveScope } = require('../../tools/test_host.js');

const PLUGIN = path.join(__dirname, '..', 'plugin.js');
const MANIFEST = require('../plugin.json');
let capturedScopes = {};
const DEFAULTS = Object.fromEntries(
  Object.entries(MANIFEST.contributes.settings).map(([k, v]) => [k, v.default]),
);


function load(cfg, pane_mode, opts) {
  const o = opts || {};
  const cap = {
    hint: null,
    schema: null,
    exported: null,
    echoes: [],
    command: null,
    popup: null,
    closes: [],
    counts: { config: 0, frecency: 0, paneList: 0 },
    cfg: Object.assign({}, DEFAULTS, { mode: "box" }, cfg || {}),
    frecencyValues: o.frecency || {},
    revision: Object.assign({ config: 1, frecency: 1, panes: 1 }, o.revision || {}),
  };
  const pane = o.pane
    ? {
        ...o.pane,
        list: () => {
          cap.counts.paneList++;
          return o.pane.list();
        },
      }
    : o.pane;
  global.helix = {
    plugin() {},
    define_config(name, schema) {
      cap.schema = { name, schema };
    },
    // 旧性能/渲染测试显式按 box 行为跑；popup 用例自己传 mode。
    get_config: () => {
      cap.counts.config++;
      return Object.assign({}, cap.cfg);
    },
    revision: () => cap.revision,
    load: (rel) => require(path.resolve(__dirname, "..", rel)),
    export(obj) {
      cap.exported = obj;
    },
    pane,
    echo: (msg) => {
      cap.echoes.push(msg);
    },
    text: {
      truncate: (t, w) => String(t).slice(0, w),
      // 与宿主同一口径的近似：CJK/全角按 2 列算（测试只用到 ASCII/中文）。
      width: (t) =>
        Array.from(String(t)).reduce(
          (n, ch) => n + (/[\u1100-\uffff]/.test(ch) ? 2 : 1),
          0,
        ),
    },
    viewport: () => o.viewport || [80, 24],
    // v2：which-key 用它排候选（测试可通过 opts.frecency 注入）
    key_frecency: () => {
      cap.counts.frecency++;
      return cap.frecencyValues;
    },
    pane_mode,
    // ── 插件作用域键位（`:which-key`）的接线所需 ──
    register_command: (name, fn, doc) => {
      cap.commands = cap.commands || {};
      cap.commands[name] = { name, fn, doc };
      if (name === "which-key") cap.command = { name, fn, doc };
    },
    command_args: () => o.args || [],
    layout: o.layout ? { get: () => o.layout } : undefined,
    open_surface: (_kind, opts) => {
      cap.popup = opts;
      return 1;
    },
    close_popup: (id) => {
      cap.closes.push(id);
    },
    on: (name, fn) => {
      cap.on = { name, fn };
    },
    el: (kind, children, opts) => ({ kind, children: children || [], opts: opts || {} }),
    keymap: {
      active_scope: () => (o.scope === undefined ? null : o.scope),
      hints: (scope) => (o.hints ? o.hints(scope) : null),
      scope_entries: (scope) => (o.scope_entries ? o.scope_entries(scope) : []),
      resolve: (scope, key) => resolveScope(capturedScopes, scope, key),
    },
  };
  global.definePlugin = createDefinePlugin({
    onScopes: (scopes) => {
      capturedScopes = scopes;
    },
    plugin: (spec, base, h) => ({
      ...base,
      layout: () => (h.layout && h.layout.get ? h.layout.get() : null),
      paneList: () => (h.pane && h.pane.list ? h.pane.list() : []),
      paneModeKeymap: () => (h.pane_mode && h.pane_mode.keymap ? h.pane_mode.keymap() : null),
      viewport: () => (h.viewport ? h.viewport() : [80, 24]),
      keyFrecency: () => (h.key_frecency ? h.key_frecency() : null),
      inputBadges: () => (h.input_badges ? h.input_badges() : ''),
      el: (kind, children, opts) => h.el(kind, children, opts),
      openPopup: (opts) => h.open_surface("popup", opts),
      closePopup: (id) => h.close_popup(id),
      keymapActiveScope: () =>
        h.keymap && h.keymap.active_scope ? h.keymap.active_scope() : null,
      keymapScopeEntries: (scope) =>
        h.keymap && h.keymap.scope_entries ? h.keymap.scope_entries(scope) : [],
      keymapHints: (scope) => (h.keymap && h.keymap.hints ? h.keymap.hints(scope) : null),
      onTemplate: (kind, view) => { if (kind === "keymapHint") cap.hint = view; },
      commandArgs: () => (h.command_args ? h.command_args() : []),
    }),
  });
  global.helix.define_config("which-key", MANIFEST.contributes.settings);
  delete require.cache[require.resolve(PLUGIN)];
  require(PLUGIN);
  if ((cap.cfg.renderer || 'plugin') === 'plugin') {
    assert.ok(cap.hint, '插件应注册 keymapHint 模板');
  } else {
    assert.equal(cap.hint, null, 'renderer=core 不应注册 keymapHint 模板');
  }
  return cap;
}

// popup render 现在返回组件树（box → text），这里把它压平成文本行，方便断言内容。
function nodeText(n) {
  if (n == null) return '';
  if (typeof n === 'string') return n;
  if (Array.isArray(n)) return n.map(nodeText).join('');
  if (typeof n === 'object') {
    if (typeof n.text === 'string') return n.text;
    if (n.kind === 'text') return nodeText(n.children);
    if (Array.isArray(n.children)) return n.children.map(nodeText).join('\n');
  }
  return '';
}

function renderTree(cap, w, h) {
  return cap.popup.render(null, {
    width: w == null ? cap.popup.width : w,
    height: h == null ? cap.popup.height : h,
  });
}

function renderLines(cap, w, h) {
  const tree = renderTree(cap, w, h);
  if (tree && tree.kind === 'box') return tree.children.map(nodeText);
  if (Array.isArray(tree)) return tree.map(nodeText);
  return [nodeText(tree)];
}

function renderTitle(cap, w, h) {
  const tree = renderTree(cap, w, h);
  return nodeText(tree && tree.opts && tree.opts.title);
}

/** "d  跳转定义" → { d: "跳转定义" }(键与说明之间用两个空格分隔) */
function map(text) {
  const out = {};
  for (const line of text.split('\n')) {
    const i = line.indexOf('  ');
    if (i < 0) out[line.trim()] = '';
    else out[line.slice(0, i)] = line.slice(i + 2);
  }
  return out;
}

const goto = () => [
  { keys: 'd', doc: 'Goto definition' },
  { keys: 'Z', doc: 'Some engine doc' }, // CN 里没有 → 走 show_docs 的回退
];
const dap = () => [
  { keys: 'l', doc: 'Launch debug target' },
  { keys: 'b', doc: 'Toggle breakpoint' },
  { keys: 'v', doc: 'List variables' },
  { keys: 's', doc: 'Switch' },
  { keys: 'S', doc: 'Switch debug session' },
];

test('config schema 声明了 language(枚举 zh-CN / en,默认 en)', () => {
  const { name, schema } = load({}).schema;
  assert.equal(name, 'which-key');
  assert.deepEqual(schema.language.options, ['zh-CN', 'en']);
  assert.equal(schema.language.default, 'en');
  assert.equal(schema.show_docs.default, true);
  assert.equal(schema.position.default, 'bottom-right');
});

test('config schema 默认 popup 模式，且声明 popup 尺寸 / popup_position', () => {
  const { schema } = load({}).schema;
  assert.equal(schema.mode.default, 'popup');
  assert.deepEqual(schema.mode.options, ['popup', 'box', 'line', 'status', 'hintline']);
  assert.equal(schema.debug_workspace_mode.default, 'off');
  assert.deepEqual(schema.debug_workspace_mode.options, ['popup', 'box', 'line', 'status', 'hintline', 'off']);
  assert.equal(schema.popup_width.default, 98);
  assert.equal(schema.popup_height.default, 18);
  assert.equal(schema.popup_width_pct.default, 0);
  assert.equal(schema.popup_height_pct.default, 0);
  assert.equal(schema.popup_position.default, 'bottom');
  assert.deepEqual(schema.popup_position.options, ['bottom', 'center']);
});

test('resolve_max_dim：绝对值与百分比取更小值', () => {
  const { exported } = load({});
  const dim = exported.resolve_max_dim;
  assert.equal(dim({ popup_width: 91, popup_width_pct: 0 }, 'popup_width', 'popup_width_pct', 200, 91), 91);
  assert.equal(dim({ popup_width: 91, popup_width_pct: 45 }, 'popup_width', 'popup_width_pct', 200, 91), 90);
  assert.equal(dim({ popup_width: 91, popup_width_pct: 45 }, 'popup_width', 'popup_width_pct', 100, 91), 45);
  assert.equal(dim({ popup_height: 9, popup_height_pct: 18 }, 'popup_height', 'popup_height_pct', 50, 9), 9);
  assert.equal(dim({ popup_height: 9, popup_height_pct: 18 }, 'popup_height', 'popup_height_pct', 32, 9), 5);
});

test('默认(没写 language)= en:英文说明', () => {
  const { hint } = load({});
  assert.deepEqual(map(hint({ title: 'Goto', entries: goto() }).text), {
    d: 'Goto definition',
    Z: 'Some engine doc',
  });
});

test('language = "zh-CN":中文说明', () => {
  const { hint } = load({ language: 'zh-CN', show_docs: true });
  assert.deepEqual(map(hint({ title: 'Goto', entries: goto() }).text), {
    d: '跳转定义',
    Z: 'Some engine doc',
  });
});

test('language = "en":直接用引擎 doc,一个中文都不出现', () => {
  const { hint } = load({ language: 'en' });
  const out = hint({ title: 'Goto', entries: goto() });
  assert.deepEqual(map(out.text), { d: 'Goto definition', Z: 'Some engine doc' });
  assert.ok(!/[\u4e00-\u9fff]/.test(out.text), `不该有中文: ${out.text}`);
});

test('language = "en" 时 show_docs 不参与判断(en 下英文说明必显示)', () => {
  const { hint } = load({ language: 'en', show_docs: false });
  assert.deepEqual(map(hint({ title: 'Goto', entries: goto() }).text), {
    d: 'Goto definition',
    Z: 'Some engine doc',
  });
});

test('zh-CN + show_docs = false:未命中的键只留键名', () => {
  const { hint } = load({ language: 'zh-CN', show_docs: false });
  assert.deepEqual(map(hint({ title: 'Goto', entries: goto() }).text), {
    d: '跳转定义',
    Z: '',
  });
});

// ── 前缀标题必须与引擎里的 keymap 名一致 ──
// 引擎给的标题是 `{ "Debug (experimental)" ... }` 里的名字(default.rs),不是"Debug"。
// 写错 → 前缀丢失 → 退回**单键**匹配 → 整张表的中文全是别人的(v → 进入选择模式、
// b → 后退一词)。这条钉住它。
test('space G 子菜单(标题 "Debug (experimental)")显示 DAP 中文', () => {
  const { hint } = load({ language: 'zh-CN' });
  assert.deepEqual(map(hint({ title: 'Debug (experimental)', entries: dap() }).text), {
    l: '启动调试',
    b: '切换断点',
    v: '变量视图',
    s: '切换线程/栈帧',
    S: '切换调试会话',
  });
});

test('space G s 子菜单(标题 "Switch")显示切换线程/栈帧', () => {
  const { hint } = load({ language: 'zh-CN' });
  const out = map(
    hint({
      title: 'Switch',
      entries: [
        { keys: 't', doc: 'Switch current thread' },
        { keys: 'f', doc: 'Switch stack frame' },
      ],
    }).text
  );
  assert.deepEqual(out, { t: '切换线程', f: '切换栈帧' });
});

test('平级模式:引擎的 keymap() 按 language 选 desc / desc_en', () => {
  const pm = {
    keymap: () => ({
      mode: 'C-p',
      keys: [{
        key: 'h j k l',
        desc: '聚焦(左/下/上/右)',
        desc_en: 'focus (left/down/up/right)',
        enabled: true,
      }],
    }),
  };
  let cap = load({ language: 'zh-CN' }, pm);
  assert.equal(
    cap.hint({ title: 'C-p', entries: [{ keys: 'x', doc: 'close' }] }).text,
    'h j k l'.padEnd(12) + ' 聚焦(左/下/上/右)',
  );
  cap = load({ language: 'en' }, pm);
  assert.equal(
    cap.hint({ title: 'C-p', entries: [{ keys: 'x', doc: 'close' }] }).text,
    'h j k l'.padEnd(12) + ' focus (left/down/up/right)',
  );
});

test('avoid_panels:右侧面板 ⇒ 提示挪到左边', () => {
  const rightPanel = { id: 1, kind: 'PluginPanel', area: { x: 60, y: 0, w: 20, h: 24 } };
  const { hint } = load({ position: 'bottom-right' }, undefined, {
    pane: { list: () => [{ id: 0, kind: 'EditorView', area: { x: 0, y: 0, w: 60, h: 24 } }, rightPanel] },
    viewport: [80, 24],
  });
  const out = hint({ title: 'Goto', entries: goto() });
  assert.equal(out.position, 'bottom-left', `右侧被占 ⇒ 左下: ${out.position}`);
});

test('avoid_panels:右侧+底部都被占 ⇒ 左上', () => {
  const panels = [
    { id: 1, kind: 'PluginPanel', area: { x: 60, y: 0, w: 20, h: 18 } },
    { id: 2, kind: 'PluginPanel', area: { x: 60, y: 18, w: 20, h: 6 } },
  ];
  // 让底部整条也被占：再加一个横跨的面板
  panels.push({ id: 3, kind: 'PluginPanel', area: { x: 0, y: 20, w: 80, h: 4 } });
  const { hint } = load({ position: 'bottom-right' }, undefined, {
    pane: { list: () => panels },
    viewport: [80, 24],
  });
  assert.equal(hint({ title: 'Goto', entries: goto() }).position, 'top-left');
});

test('avoid_panels = false ⇒ 完全按配置', () => {
  const { hint } = load({ position: 'bottom-right', avoid_panels: false }, undefined, {
    pane: { list: () => [{ id: 1, kind: 'PluginPanel', area: { x: 60, y: 0, w: 20, h: 24 } }] },
    viewport: [80, 24],
  });
  assert.equal(hint({ title: 'Goto', entries: goto() }).position, 'bottom-right');
});

test('没有 pane API / 没有插件面板 ⇒ 保持配置位置(向后兼容)', () => {
  for (const pane of [undefined, { list: () => [] }]) {
    const { hint } = load({ position: 'top-right' }, undefined, { pane, viewport: [80, 24] });
    assert.equal(hint({ title: 'Goto', entries: goto() }).position, 'top-right');
  }
});

test('max_lines:超出就收成「前 n-1 行 + … 还有 N 个键」', () => {
  const many = Array.from({ length: 25 }, (_, i) => ({ keys: 'k' + i, doc: 'doc' + i }));
  const { hint } = load({ max_lines: 5, language: 'zh-CN' }, undefined, { pane: { list: () => [] } });
  const out = hint({ title: 'Goto', entries: many });
  const lines = out.text.split('\n');
  assert.equal(lines.length, 5, `应有 5 行: ${lines.length}`);
  assert.match(lines[4], /还有 21 个键/, lines[4]);
});

test('max_lines = 0 ⇒ 不限行数', () => {
  const many = Array.from({ length: 25 }, (_, i) => ({ keys: 'k' + i, doc: 'doc' + i }));
  const { hint } = load({ max_lines: 0 }, undefined, { pane: { list: () => [] } });
  assert.equal(hint({ title: 'Goto', entries: many }).text.split('\n').length, 25);
});

test('mode = "line" ⇒ 1 行浮层(只列键名) + 状态栏带说明摘要', () => {
  const entries = Array.from({ length: 9 }, (_, i) => ({ keys: 'k' + i, doc: '说明' + i }));
  const cap = load({ mode: 'line' }, undefined, { pane: { list: () => [] } });
  const out = cap.hint({ title: 'Goto', entries });
  assert.equal(typeof out.text, 'string', '必须返回文本(→ 1 行浮层,不会被消息盖掉)');
  assert.equal(out.text.split('\n').length, 1, '只有一行');
  assert.ok(!out.text.includes('说明'), '浮层只放键名: ' + out.text);
  assert.match(out.text, /^k0 k1 k2/, out.text);
  assert.equal(cap.echoes.length, 1, '状态栏另有一行带说明的摘要');
  assert.match(cap.echoes[0], /^Goto ▸ k0 说明0/);
  // sticky 每次按键都会重算 ⇒ 状态栏不重复刷屏（浮层反正每帧重画）
  cap.hint({ title: 'Goto', entries });
  assert.equal(cap.echoes.length, 1, '相同内容不重复 echo');
});

test('mode = "hintline" ⇒ 返回 hintline 位置，不画浮层', () => {
  const entries = [{ keys: 'l', doc: 'Launch' }];
  const cap = load({ mode: 'hintline' }, undefined, { pane: { list: () => [] } });
  const out = cap.hint({ title: 'Debug', prefix: 'space G', entries });
  assert.equal(out.position, 'hintline');
  assert.match(out.text, /l/);
  assert.equal(cap.popup, null);
});

test('mode = "status" ⇒ 完全不出浮层({hide:true}),只有状态栏', () => {
  const entries = [{ keys: 'd', doc: '跳转定义' }];
  const cap = load({ mode: 'status' }, undefined, { pane: { list: () => [] } });
  assert.deepEqual(cap.hint({ title: 'Goto', entries }), { hide: true });
  assert.match(cap.echoes[0], /Goto ▸ d 跳转定义/);
});

test('debug 工作区：暂停提示也走 hintline', () => {
  const cap = load(
    { mode: 'popup', debug_workspace_mode: 'hintline', on_debug_hint: 'status' },
    undefined,
    { layout: { workspace: 'debug' } },
  );
  const out = cap.hint({ title: 'Debug', entries: [{ keys: 'n', doc: 'Next' }] });
  assert.equal(out.position, 'hintline');
  assert.equal(cap.echoes.length, 0, '不应再抢状态栏');
});

test('debug 工作区：debug_workspace_mode 覆盖 mode；普通工作区仍用 popup', () => {
  const entries = [{ keys: 'l', doc: 'Launch' }];
  let cap = load(
    { mode: 'popup', debug_workspace_mode: 'status' },
    undefined,
    { layout: { workspace: 'debug' } },
  );
  assert.deepEqual(cap.hint({ title: 'Debug', prefix: 'space G', entries }), { hide: true });
  assert.match(cap.echoes[0], /Debug ▸ l Launch/, `应只写状态栏: ${cap.echoes}`);
  assert.equal(cap.popup, null, 'debug 工作区不应打开浮层');

  cap = load(
    { mode: 'popup', debug_workspace_mode: 'status' },
    undefined,
    { layout: { workspace: 'user' } },
  );
  cap.hint({ title: 'Debug', prefix: 'space G', entries });
  assert.ok(cap.popup, '普通工作区仍应走 popup');
});

test('debug 工作区：debug_workspace_mode = "off" 完全不提示', () => {
  const cap = load(
    { mode: 'popup', debug_workspace_mode: 'off' },
    undefined,
    { layout: { workspace: 'debug' } },
  );
  const out = cap.hint({
    title: 'Debug',
    prefix: 'space G',
    entries: [{ keys: 'l', doc: 'Launch' }],
  });
  assert.deepEqual(out, { hide: true });
  assert.equal(cap.echoes.length, 0, 'off 不应写状态栏');
  assert.equal(cap.popup, null, 'off 不应打开浮层');
});

test('debug 工作区默认 off：Debug 与前缀提示都隐藏', () => {
  const cap = load({ mode: 'popup' }, undefined, { layout: { workspace: 'debug' } });
  assert.deepEqual(
    cap.hint({ title: 'Debug', entries: [{ keys: 'n', doc: 'Next' }] }),
    { hide: true },
  );
  assert.deepEqual(
    cap.hint({ title: 'space', prefix: 'space', entries: [{ keys: 'f', doc: 'file' }] }),
    { hide: true },
  );
  assert.equal(cap.echoes.length, 0);
  assert.equal(cap.popup, null);
});

test('position 取自配置;没有 entries 时返回 null', () => {
  const { hint } = load({ position: 'center' });
  assert.equal(hint({ title: 'Goto', entries: goto() }).position, 'center');
  assert.equal(hint({ title: 'Goto', entries: [] }), null);
});

test('g 菜单的 a/c/r 是 goto 语义,不是 space 前缀的意思', () => {
  const { hint } = load({ language: 'zh-CN' });
  const out = map(
    hint({
      title: 'Goto',
      prefix: 'g',
      entries: [
        { keys: 'a', doc: 'Goto last accessed file' },
        { keys: 'c', doc: 'Goto window center' },
        { keys: 'r', doc: 'Goto reference' },
        // 有前缀但中文表没有 `g x` ⇒ 用真实 doc，不再回退根键位的 `x`。
        { keys: 'x', doc: 'Extend line below' },
      ],
    }).text
  );
  assert.deepEqual(out, {
    a: '上次访问文件',
    c: '窗口中间',
    r: '跳转引用',
    x: 'Extend line below',
  });
});

// CN 是**对象字面量**:同一个键写两遍时后写者静默覆盖前者,而覆盖的方向往往就是错的
// (曾经 g a 先写成「上次访问文件」、后面又写成 space 的「代码操作」⇒ g 菜单显示错的)。
// 这类错没有任何运行时症状,所以只能在源码上钉死。
test('CN 表里没有重复键(重复 = 静默覆盖 = 描述错)', () => {
  const src = require('node:fs').readFileSync(path.join(__dirname, '..', 'lib', 'i18n.js'), 'utf8');
  const body = src.split('const CN = {')[1].split('\n};')[0];
  const keys = [...body.matchAll(/"((?:[^"\\]|\\.)*)"\s*:/g)].map((m) => m[1]);
  assert.ok(keys.length > 150, `CN 解析应当拿到上百个键,实际 ${keys.length}`);
  const seen = new Map();
  const dups = [];
  for (const k of keys) {
    if (seen.has(k)) dups.push(k);
    seen.set(k, true);
  }
  assert.deepEqual(dups, [], `CN 里有重复键(后写覆盖前者): ${dups.join(', ')}`);
});

test('box 模式是核心 Info 文本回退（返回 text/position，不打开 plugin popup）', () => {
  const cap = load({ mode: 'box', language: 'en', min_entries: 0 });
  const out = cap.hint({
    title: 'space',
    prefix: 'space',
    entries: [{ keys: 'f', doc: 'Files' }],
  });
  assert.equal(cap.popup, null, 'box 模式不应打开插件 popup');
  assert.equal(typeof out.text, 'string');
  assert.ok(out.text.includes('f') && out.text.includes('Files'), out.text);
  assert.ok(out.position, '仍返回核心 Info 定位');
});

test('v2：截断文案要指路「（:keys 看全部）」', () => {
  const cap = load({ language: 'zh-CN', mode: 'box', max_lines: 3 });
  const entries = Array.from({ length: 12 }, (_, i) => ({ keys: 'k' + i, doc: 'cmd ' + i }));
  const got = cap.hint({ title: 'Space', entries });
  assert.ok(got && got.text, '应返回浮层文本');
  assert.ok(
    String(got.text).includes('（:keys 看全部）'),
    `截断行应指路 :keys: ${JSON.stringify(got.text)}`,
  );
});

test('v2：min_entries ⇒ 当前层子键太少就不弹', () => {
  const cap = load({ language: 'zh-CN', mode: 'box', min_entries: 3 });
  const got = cap.hint({ title: 'Space', entries: [{ keys: 'f', doc: 'Files' }] });
  assert.deepEqual(got, { hide: true }, '少于 min_entries 应不显示');
  // 够数就正常显示
  const ok = cap.hint({
    title: 'Space',
    entries: [
      { keys: 'f', doc: 'Files' },
      { keys: 'b', doc: 'Buffers' },
      { keys: 'g', doc: 'Changed files' },
    ],
  });
  assert.ok(ok && ok.text, '够了就应该显示');
});

test('v2：按 helix.key_frecency() 重排（高频键排前面）', () => {
  const cap = load(
    { language: 'en', mode: 'line', sort_by_frecency: true, min_entries: 0 },
    undefined,
    { frecency: { g: 50, f: 1, b: 5 } },
  );
  const got = cap.hint({
    title: 'Space',
    entries: [
      { keys: 'f', doc: 'file' },
      { keys: 'b', doc: 'buffer' },
      { keys: 'g', doc: 'changed' },
    ],
  });
  assert.ok(got && got.text, '应有提示文本');
  const bar = String(got.text);
  const iG = bar.indexOf('g');
  const iB = bar.indexOf('b');
  const iF = bar.indexOf('f');
  assert.ok(iG < iB && iB < iF, `应按频次降序: ${bar}`);
});

test('调试命中提示：on_debug_hint=off 什么都不画、status 只 echo、full 按 mode', () => {
  const entries = [
    { keys: 'n', doc: 'Next' },
    { keys: 'c', doc: 'Continue' },
  ];
  // off ⇒ 一个格子都不占（hide），也不 echo
  let cap = load({ language: 'zh-CN', mode: 'box', on_debug_hint: 'off' });
  let got = cap.hint({ title: 'Debug', entries });
  assert.deepEqual(got, { hide: true });
  assert.equal(cap.echoes.length, 0, 'off 不应写状态栏');

  // status ⇒ 只写一行状态栏（hide，但 echo 有内容）
  cap = load({ language: 'zh-CN', mode: 'box', on_debug_hint: 'status' });
  got = cap.hint({ title: 'Debug', entries });
  assert.deepEqual(got, { hide: true });
  assert.ok(cap.echoes.some((m) => String(m).includes('单步跳过')), `应 echo 中文摘要: ${cap.echoes}`);

  // full ⇒ 走常规路径（box 模式有正文）
  cap = load({ language: 'zh-CN', mode: 'box', on_debug_hint: 'full' });
  got = cap.hint({ title: 'Debug', entries });
  assert.ok(got && got.text, `full 应有正文: ${JSON.stringify(got)}`);
});

// ───────────── 插件作用域键位：`:which-key`（B 阶段） ─────────────
// 由来：面板/弹层的键位表在 `helix.keymap`（与 `?` 帮助、`:keys` 同源），
// which-key 只多给一个**统一入口** —— 不用记每个插件把帮助放在哪个键上。
const SCOPE_HINTS = 'q  关闭面板\nj  下移\nk  上移\n?  显示键位';

test(':which-key 注册成命令', () => {
  const cap = load({});
  assert.equal(cap.command.name, 'which-key');
  assert.ok(cap.command.doc.includes('插件层'));
});

test(':which-key 在插件层里弹窗显示作用域表', () => {
  const cap = load({ language: 'zh-CN' }, null, { scope: 'filetree', hints: () => SCOPE_HINTS });
  assert.equal(cap.command.fn(), true, '应弹出弹窗');
  assert.ok(cap.popup, '应调 openSurface');
  const text = JSON.stringify(renderTree(cap));
  assert.ok(text.includes('关闭面板'), `内容应来自作用域表: ${text}`);
  assert.ok(text.includes('[plugins.filetree.keys] 可改'), '标题要点明新写法');
});

test(':which-key 不在插件层 ⇒ 状态栏一句话，不弹窗', () => {
  const cap = load({ language: 'zh-CN' }, null, { scope: null });
  assert.equal(cap.command.fn(), false);
  assert.equal(cap.popup, null, '不该弹窗');
  assert.ok(cap.echoes.at(-1).includes('不在插件层'), cap.echoes.at(-1));
});

test(':which-key 作用域没有键位表 ⇒ 提示而不是空弹窗', () => {
  const cap = load({ language: 'zh-CN' }, null, { scope: 'empty', hints: () => null });
  assert.equal(cap.command.fn(), false);
  assert.ok(cap.echoes.at(-1).includes('没有可显示'), cap.echoes.at(-1));
});

test('scope_box:小终端收窄并标记滚动', () => {
  const { scope_box } = load({}).exported;
  const big = scope_box(30, 40, 120, 40, 30);
  assert.equal(big.need_scroll, false);
  const small = scope_box(30, 40, 80, 20, 30);
  assert.equal(small.need_scroll, true);
  assert.ok(small.height <= 20, `高度 ≤ 视口: ${small.height}`);
});

// ───────── 前缀键提示里带上「当前插件层的键位」（在插件层里也能触发）─────────
// 面板是非模态的：未绑定的前缀键（如 `space`）会冒泡给编辑器触发 which-key。
// 那时提示里**追加**一段作用域表 —— 既看 space 子表，也看"这个面板里还能按什么"。
const SCOPE_TABLE = 'q  关闭面板\nj  下移';

test('前缀键提示：插件层里追加作用域段（不替换原生表）', () => {
  // `language: "en"`：不把 doc 换成中文表，这里要断言"原生那几行还在"
  const cap = load({ mode: 'box', language: 'en' }, null, {
    scope: 'filetree',
    hints: () => SCOPE_TABLE,
  });
  const out = cap.hint({ title: 'space', entries: goto() });
  const lines = out.text.split('\n');
  assert.ok(
    lines.some((l) => l.includes('Goto definition')),
    `原生子表仍在: ${out.text}`,
  );
  assert.ok(
    lines.some((l) => l.includes('filetree panel keys')),
    `应追加作用域段: ${out.text}`,
  );
  assert.ok(lines.some((l) => l.includes('关闭面板')), '作用域键位应在里面');
});

test('前缀键提示：不在插件层时**不**追加任何东西', () => {
  const cap = load({ mode: 'box' }, null, { scope: null });
  const out = cap.hint({ title: 'space', entries: goto() });
  assert.ok(!out.text.includes('面板键位'), `不该有作用域段: ${out.text}`);
});

test('popup 高度按内容收缩，不再固定留 18 行空白', () => {
  const cap = load({ mode: 'popup' }, null, {});
  cap.hint({ title: 'space', entries: goto() });
  assert.ok(cap.popup, '应打开 popup');
  assert.ok(cap.popup.height <= 6, `少条目时应收缩，实得 ${cap.popup.height}`);
});

test('popup 在小视口内收缩而不溢出', () => {
  const cap = load({ mode: 'popup', min_entries: 1, language: 'en' }, null, {
    viewport: [10, 4],
  });
  cap.hint({ title: 'g', entries: goto() });
  assert.ok(cap.popup, '应打开 popup');
  assert.ok(cap.popup.width >= 1 && cap.popup.width <= 8, `width=${cap.popup.width}`);
  assert.ok(cap.popup.height >= 1 && cap.popup.height <= 4, `height=${cap.popup.height}`);
});

test('show_scope_keys = false ⇒ 关掉追加（只看原生表）', () => {
  const cap = load({ mode: 'box', show_scope_keys: false }, null, {
    scope: 'filetree',
    hints: () => SCOPE_TABLE,
  });
  const out = cap.hint({ title: 'space', entries: goto() });
  assert.ok(!out.text.includes('面板键位'), `配置关掉后不该追加: ${out.text}`);
});

test('status 模式：作用域段也进那一行摘要', () => {
  const cap = load({ mode: 'status', language: 'zh-CN' }, null, { scope: 'panel', hints: () => SCOPE_TABLE });
  cap.hint({ title: 'space', entries: goto() });
  const line = cap.echoes.at(-1);
  assert.ok(line.includes('panel 面板键位'), `状态栏摘要应含作用域段: ${line}`);
});

test('原生子表很长时，截断只截原生表 —— 作用域段必须留着', () => {
  // 实测踩过：space 有 60 个子键，`cap_lines` 把 "… 还有 N 个键" 放在末尾，
  // 追加在后面的作用域段就被一起截掉了（面板键位一行都看不到）。
  const many = Array.from({ length: 60 }, (_, i) => ({ keys: `k${i}`, doc: `doc${i}` }));
  const cap = load({ mode: 'box', max_lines: 6, language: 'zh-CN' }, null, {
    scope: 'filetree',
    hints: () => SCOPE_TABLE,
  });
  const out = cap.hint({ title: 'space', entries: many });
  assert.ok(out.text.includes('还有'), `原生表应被截断: ${out.text}`);
  assert.ok(
    out.text.includes('filetree 面板键位') && out.text.includes('关闭面板'),
    `作用域段不能被截断挤掉: ${out.text}`,
  );
});


test('popup 模式：底部分页、C-f/C-b 翻页、其他键 close+ignore', () => {
  // 说明很长 ⇒ 多列排不下，强制 1 列，才能稳定拿到 5 页。
  const many = Array.from({ length: 25 }, (_, i) => ({
    keys: 'k' + i,
    doc: 'cmd' + i + ' ' + 'x'.repeat(70),
  }));
  const cap = load(
    { mode: 'popup', popup_height: 8, min_entries: 1, language: 'en' },
    null,
    { viewport: [80, 24] },
  );
  const ret = cap.hint({ title: 'g', entries: many });
  assert.deepEqual(ret, { hide: true }, 'popup 模式不再画 autoinfo');
  assert.equal(cap.popup.position, 'bottom');
  assert.equal(cap.popup.layer, 'which-key');
  assert.ok(cap.popup.width <= 80, `宽度应夹在视口内: ${cap.popup.width}`);
  assert.equal(renderTitle(cap), ' g ');

  // popup 总高 8：边框 2 + footer 1 ⇒ 每页 5 条，共 5 页。
  const p1 = renderLines(cap);
  assert.match(p1.at(-1), /^1\/5 .*C-f\/C-b.*Esc close$/);
  assert.equal(p1.length, 6);

  assert.equal(cap.popup.onKey({ name: 'f', ctrl: true }), 'handled');
  assert.ok(cap.closes.length >= 1, 'C-f 重开前应先关闭旧实例（避免注册泄漏）');
  const p2 = renderLines(cap);
  assert.match(p2.at(-1), /^2\/5 /);

  assert.equal(cap.popup.onKey({ name: 'b', ctrl: true }), 'handled');
  const p1again = renderLines(cap);
  assert.match(p1again.at(-1), /^1\/5 /);

  // Tab 不再翻页：普通模式按“非翻页键”关闭并透传。
  assert.equal(cap.popup.onKey({ name: 'Tab', shift: false }), 'ignore');
  assert.ok(cap.closes.length >= 1, 'Tab 应 close_popup 后透传');

  assert.equal(cap.popup.onKey({ name: 'x', shift: false }), 'ignore');
  assert.ok(cap.closes.length >= 1, '非翻页键应 close_popup 后透传');
});

test('popup footer 固定在底行：末页不足一页也补空行', () => {
  const entries = Array.from({ length: 6 }, (_, i) => ({
    keys: 'k' + i,
    doc: 'cmd' + i,
  }));
  const cap = load(
    { mode: 'popup', popup_width: 16, popup_height: 7, min_entries: 1, language: 'en' },
    null,
    { viewport: [80, 24] },
  );
  cap.hint({ title: 'g', prefix: 'g', entries });

  const first = renderLines(cap);
  assert.equal(first.length, 5, '第一页 = 4 行内容 + footer');
  // footer 用弱化色
  const tree = renderTree(cap);
  assert.equal(
    tree.children[tree.children.length - 1].opts.style,
    'ui.text.inactive',
    'footer 应使用 ui.text.inactive',
  );

  assert.equal(cap.popup.onKey({ name: 'f', ctrl: true }), 'handled');
  const second = renderLines(cap);
  assert.equal(second.length, 5, '末页 = 2 行内容 + 2 空行 + footer');
  assert.ok(second.at(-1).includes('2/2'), second.join('\n'));
});

test('单页 Pane 提示：C-f 不关闭提示', () => {
  const pm = {
    keymap: () => ({
      mode: 'C-p',
      title: 'C-p',
      keys: [{ key: 'h', desc: '聚焦左侧', enabled: true }],
    }),
  };
  const cap = load({ mode: 'popup', min_entries: 1, language: 'en' }, pm, {
    viewport: [80, 24],
  });
  cap.hint({ title: 'C-p', entries: [] });
  assert.ok(cap.popup, 'Pane 提示应打开');
  const before = cap.closes.length;
  assert.equal(cap.popup.onKey({ name: 'f', ctrl: true }), 'handled');
  assert.equal(cap.closes.length, before, '单页时 C-f 不应关闭 Pane 提示');
});

test('popup 默认最大 98×18；百分比与绝对值取更小值', () => {
  const many = Array.from({ length: 20 }, (_, i) => ({
    keys: 'k' + i,
    doc: 'cmd' + i + ' ' + 'x'.repeat(200),
  }));
  const cap = load({ mode: 'popup', min_entries: 1, language: 'en' }, null, {
    viewport: [200, 50],
  });
  cap.hint({ title: 'g', entries: many });
  assert.equal(cap.popup.width, 98);
  assert.equal(cap.popup.height, 18);

  const pct = load(
    {
      mode: 'popup',
      min_entries: 1,
      language: 'en',
      popup_width_pct: 45,
      popup_height_pct: 18,
    },
    null,
    { viewport: [100, 32] },
  );
  pct.hint({ title: 'g', entries: many });
  assert.equal(pct.popup.width, 45);
  assert.equal(pct.popup.height, 5);
});

test('popup 模式：单条目不再隐藏', () => {
  const cap = load(
    { mode: 'popup', popup_height: 8, min_entries: 1, language: 'en' },
    null,
    { viewport: [80, 24] },
  );
  assert.deepEqual(cap.hint({ title: 'g', entries: [{ keys: 'd', doc: 'debug' }] }), {
    hide: true,
  });
  const lines = renderLines(cap);
  assert.deepEqual(lines, ['d  debug', '', 'Esc close']);
});

test('popup footer 跟随 language：zh-CN 仍显示中文', () => {
  const cap = load(
    { mode: 'popup', popup_height: 8, min_entries: 1, language: 'zh-CN' },
    null,
    { viewport: [80, 24] },
  );
  cap.hint({ title: 'g', entries: [{ keys: 'zz', doc: 'debug' }] });
  assert.deepEqual(renderLines(cap), ['zz  debug', '', 'Esc 关闭']);
});

test('Window 菜单：C-w/space w 用正确中文，不回退根键位', () => {
  const entries = [
    { keys: 'C-w, w', doc: 'Goto next window' },
    { keys: 'C-s, s', doc: 'Horizontal bottom split' },
    { keys: 'C-v, v', doc: 'Vertical right split' },
    { keys: 'H', doc: 'Swap with left split' },
    { keys: 'C-h, h, left', doc: 'Goto left split' },
  ];
  for (const prefix of ['C-w', 'space w']) {
    const cap = load(
      { mode: 'popup', min_entries: 1, language: 'zh-CN' },
      null,
      { viewport: [120, 36] },
    );
    cap.hint({ title: 'Window', prefix, entries });
    const text = renderLines(cap).join('\n');
    for (const want of ['下一个窗口', '下分屏', '右分屏', '与左窗口交换', '聚焦左窗口']) {
      assert.ok(text.includes(want), `prefix=${prefix} 应含 ${want}: ${text}`);
    }
    for (const wrong of ['保存选择', '前进一词', '屏幕顶行']) {
      assert.ok(!text.includes(wrong), `prefix=${prefix} 不应含 ${wrong}: ${text}`);
    }
  }
});

test('Window 菜单 box 模式同样不串味', () => {
  const { hint } = load({ mode: 'box', min_entries: 1, language: 'zh-CN' });
  const out = hint({
    title: 'Window',
    prefix: 'space w',
    entries: [{ keys: 'C-s, s', doc: 'Horizontal bottom split' }],
  });
  assert.deepEqual(map(out.text), { 'C-s, s': '下分屏' });
});

test('space 菜单的 K / A-c 有中文映射，不再用长英文把列数从 4 压回 2', () => {
  // 引擎里 K=keys_help(49 列)、A-c=toggle_line_comments(33 列)。缺中文映射时
  // 两条英文分别撑宽两列，3 列需要 111 > 91-2，只能退成 2 列。
  const entries = Array.from({ length: 27 }, (_, i) => ({
    keys: 'k' + i,
    doc: 'cmd' + i,
  }));
  entries.push({ keys: 'K', doc: 'Show the full keymap of the current layer (:keys)' });
  entries.push({ keys: 'A-c', doc: 'Line comment/uncomment selections' });
  const cap = load(
    { mode: 'popup', popup_width: 91, popup_height: 18, min_entries: 1, language: 'zh-CN' },
    null,
    { viewport: [200, 50] },
  );
  cap.hint({ title: 'space', prefix: 'space', entries });
  const text = renderLines(cap).join('\n');
  assert.ok(text.includes('显示当前层全部键位'), text);
  assert.ok(text.includes('整行注释/取消注释'), text);
  assert.ok(!text.includes('Show the full keymap'), text);
  assert.ok(!text.includes('Line comment/uncomment'), text);
  // 补映射后 29 条能排 4 列 → 8 行 → 高 11；缺映射时是 2 列 → 15 行 → 高 18。
  assert.ok(cap.popup.height < 15, `应恢复到多列，实得高度 ${cap.popup.height}`);
});

test('LazyVim 外观：圆角边框 + 标题 + 键/说明双色', () => {
  const cap = load(
    { mode: 'popup', popup_height: 8, min_entries: 1, language: 'en' },
    null,
    { viewport: [120, 36] },
  );
  cap.hint({ title: 'space', prefix: 'space', entries: [{ keys: 'c', doc: 'comment' }] });
  const tree = renderTree(cap);
  assert.equal(tree.kind, 'box');
  assert.equal(tree.opts.border, 'round', 'LazyVim 圆角边框');
  assert.equal(tree.opts.style, 'ui.popup', '弹层用主题 ui.popup 表面（背景由行基样式兜底）');
  assert.equal(renderTitle(cap), ' space ');
  const body = tree.children[0];
  assert.ok(
    body.children.some((s) => s.style === 'ui.text.directory'),
    '键名用强调色',
  );
  assert.ok(
    body.children.some((s) => s.style === 'ui.virtual'),
    '说明用弱化色',
  );
});

test('popup 多列：宽终端把短条目并排，窄终端退回 1 列', () => {
  const entries = Array.from({ length: 12 }, (_, i) => ({
    keys: 'k' + i,
    doc: 'd' + i,
  }));
  const wide = load(
    { mode: 'popup', popup_height: 12, min_entries: 1, language: 'en' },
    null,
    { viewport: [120, 30] },
  );
  wide.hint({ title: 'g', prefix: 'g', entries });
  const wideLines = renderLines(wide);
  assert.ok(
    wideLines.some((l) => l.includes('k0') && l.includes('k1')),
    `宽终端应并排: ${JSON.stringify(wideLines)}`,
  );

  const narrow = load(
    { mode: 'popup', popup_height: 20, min_entries: 1, language: 'en' },
    null,
    { viewport: [20, 30] },
  );
  narrow.hint({ title: 'g', prefix: 'g', entries });
  const narrowLines = renderLines(narrow);
  assert.ok(
    narrowLines.slice(0, -1).every((l) => !(l.includes('k0') && l.includes('k1'))),
    `窄终端应退回 1 列: ${JSON.stringify(narrowLines)}`,
  );
});

test('popup 标题用真实键序列：space / g', () => {
  const cap = load(
    { mode: 'popup', popup_height: 8, min_entries: 1, language: 'en' },
    null,
    { viewport: [80, 24] },
  );
  cap.hint({ title: 'Space', prefix: 'space', entries: [{ keys: 'f', doc: 'Files' }] });
  assert.equal(renderTitle(cap), ' space ');
});

test('popup 模式：只有插件作用域表（没有原生 entries）也显示', () => {
  const cap = load(
    { mode: 'popup', popup_height: 8, min_entries: 3, language: 'en' },
    null,
    { scope: 'filetree', hints: () => 'q  关闭面板' },
  );
  assert.deepEqual(cap.hint({ title: 'space', prefix: 'space', entries: [] }), {
    hide: true,
  });
  assert.ok(cap.popup, '作用域表应打开 popup');
  const lines = renderLines(cap);
  assert.ok(lines.some((l) => l.includes('关闭面板')), lines.join('\n'));
});

test('Pane 子前缀：标题跟随 C-p r / C-p y，且保留 Pane 模式', () => {
  const pm = {
    keymap: () => ({
      mode: 'C-p r',
      title: 'C-p r',
      keys: [
        { key: 'h / l', desc: '宽度 -5% / +5%', enabled: true },
        { key: 'Esc', desc: '返回 Pane 主表', enabled: true },
      ],
    }),
  };
  const cap = load(
    { mode: 'popup', popup_height: 8, min_entries: 1, language: 'en' },
    pm,
    { viewport: [80, 24] },
  );
  cap.hint({ title: 'C-p r', entries: [] });
  assert.equal(cap.popup.keep_pane_mode, true, 'Pane 模式下 popup 不能退模式');
  assert.equal(renderTitle(cap), ' C-p r ');
  const lines = renderLines(cap);
  assert.ok(lines.some((l) => l.includes('h / l')), lines.join('\n'));
});

test('popup 模式：Debug 的 off/status 不弹浮层，full 才弹', () => {
  const entries = [
    { keys: 'c', doc: 'Continue' },
    { keys: 'b', doc: 'Toggle breakpoint' },
  ];
  for (const policy of ['off', 'status']) {
    const cap = load(
      { mode: 'popup', on_debug_hint: policy, min_entries: 1, language: 'en' },
      null,
      { viewport: [80, 24] },
    );
    assert.deepEqual(cap.hint({ title: 'Debug', entries }), { hide: true });
    assert.equal(cap.popup, null, `on_debug_hint=${policy} 不应打开 popup`);
  }
  const full = load(
    { mode: 'popup', on_debug_hint: 'full', min_entries: 1, language: 'en' },
    null,
    { viewport: [80, 24] },
  );
  assert.deepEqual(full.hint({ title: 'Debug', entries }), { hide: true });
  assert.ok(full.popup, 'on_debug_hint=full 应打开 popup');
  assert.equal(full.popup.position, 'bottom');
});

test('popup_position = "center" 仍可切回屏幕正中', () => {
  const cap = load(
    { mode: 'popup', popup_position: 'center', min_entries: 1, language: 'en' },
    null,
    { viewport: [80, 24] },
  );
  cap.hint({ title: 'g', entries: [{ keys: 'd', doc: 'debug' }] });
  assert.equal(cap.popup.position, 'center');
});

test('Debug 同名不混淆：space G 子菜单弹窗，暂停时的 Debug 仍走 status', () => {
  const submenu = load(
    { mode: 'popup', on_debug_hint: 'status', min_entries: 1, language: 'en' },
    null,
    { viewport: [80, 24] },
  );
  submenu.hint({
    title: 'Debug',
    prefix: '<space>G',
    entries: [
      { keys: 'l', doc: 'Launch' }, // `space G` 菜单独有
      { keys: 'c', doc: 'Continue' },
    ],
  });
  assert.ok(submenu.popup, '普通 DAP 子菜单应弹窗（不能按暂停提示压成 status）');

  const paused = load(
    { mode: 'popup', on_debug_hint: 'status', min_entries: 1, language: 'en' },
    null,
    { viewport: [80, 24] },
  );
  paused.hint({
    title: 'Debug',
    entries: [
      { keys: 'c', doc: 'Continue' },
      { keys: 'n', doc: 'Next' },
    ],
  });
  assert.equal(paused.popup, null, '暂停时接管的 Debug 仍按 on_debug_hint=status 不弹窗');
  assert.ok(paused.echoes.length > 0, 'status 策略应写状态栏');
});

test('popup 模式：平级模式退出（Normal）会关闭浮层', () => {
  const cap = load(
    { mode: 'popup', min_entries: 1, language: 'en' },
    null,
    { viewport: [80, 24] },
  );
  assert.equal(cap.on.name, 'pane-mode-change');
  cap.hint({ title: 'C-p', entries: [{ keys: 'h', doc: 'focus left' }] });
  assert.ok(cap.popup, '进入 Pane 模式应打开 popup');
  cap.on.fn('Normal');
  assert.ok(cap.closes.length >= 1, '退出 Pane 模式应 close_popup');
});

test('默认 renderer=plugin；renderer=core 不注册 keymapHint 模板', () => {
  assert.equal(DEFAULTS.renderer, 'plugin');
  const core = load({ renderer: 'core' });
  assert.equal(core.hint, null);
  const plugin = load({ renderer: 'plugin' });
  assert.ok(plugin.hint);
});

test(':which-key 作用域弹层与主弹层同色基线（正文/底栏不用旧 ui.popup/ui.help）', () => {
  const rows = [{ keys: 'q', doc: '关闭面板', docEn: 'close panel', command: null }];
  const cap = load({ language: 'en' }, null, {
    scope: 'filetree',
    scope_entries: () => rows,
  });
  cap.command.fn();
  const tree = renderTree(cap);
  const dump = JSON.stringify(tree);
  assert.ok(!dump.includes('"ui.help"'), dump);
  assert.equal(tree.kind, 'box');
  assert.equal(tree.opts.style, 'ui.popup', '弹层表面使用主题 ui.popup');
  const line = tree.children[0];
  assert.ok(line.children.some((s) => s.style === 'ui.text.directory'), dump);
  assert.ok(line.children.some((s) => s.style === 'ui.virtual'), dump);
  assert.ok(!line.children.some((s) => s.style === 'ui.popup'), dump);
  const footer = tree.children[tree.children.length - 1];
  assert.equal(footer.opts.style, 'ui.text.inactive');
});

test('作用域键位：language 选 doc / docEn（:which-key 与追加段一致）', () => {
  const rows = [
    { keys: 'q', doc: '关闭面板', docEn: 'close panel', command: null },
    { keys: 'j', doc: '下移', docEn: 'down', command: null },
  ];
  let cap = load({ language: 'en' }, null, {
    scope: 'filetree',
    scope_entries: () => rows,
  });
  cap.command.fn();
  let text = JSON.stringify(renderTree(cap));
  assert.ok(text.includes('close panel'), text);
  assert.ok(!text.includes('关闭面板'), text);

  cap = load({ language: 'zh-CN' }, null, {
    scope: 'filetree',
    scope_entries: () => rows,
  });
  cap.command.fn();
  text = JSON.stringify(renderTree(cap));
  assert.ok(text.includes('关闭面板'), text);
  assert.ok(!text.includes('close panel'), text);
});

test(':which-key-language 运行时切换（不写盘）', () => {
  const rows = [{ keys: 'q', doc: '关闭面板', docEn: 'close panel', command: null }];
  const cap = load({ language: 'en' }, null, {
    scope: 'filetree',
    scope_entries: () => rows,
  });
  assert.ok(cap.commands['which-key-language'], '应注册 :which-key-language');
  cap.command.fn();
  assert.ok(JSON.stringify(renderTree(cap)).includes('close panel'));

  cap.commands['which-key-language'].fn(); // 无参数 = 切换
  assert.ok(cap.echoes.at(-1).includes('zh-CN'), cap.echoes.at(-1));
  cap.command.fn();
  const text = JSON.stringify(renderTree(cap));
  assert.ok(text.includes('关闭面板'), text);
  assert.ok(!text.includes('close panel'), text);
});


// ────────────────────── Row 7: 版本化缓存 ──────────────────────
test('配置按 revision().config 缓存：同版本不重复取配置', () => {
  const cap = load({ language: 'en', mode: 'box' });
  const ctx = { title: 'space', entries: [{ keys: 'f', doc: 'Files' }] };
  const first = cap.hint(ctx);
  assert.ok(first && first.text, '首帧应有提示');
  const calls = cap.counts.config;
  cap.hint(ctx);
  cap.hint(ctx);
  assert.equal(cap.counts.config, calls, '同版本重复渲染不再调用 get_config');

  cap.cfg.mode = 'status';
  cap.revision.config = 2;
  const out = cap.hint(ctx);
  assert.equal(cap.counts.config, calls + 1, '版本变化才重取配置');
  assert.deepEqual(out, { hide: true }, '新配置 mode=status 生效');
});

test('frecency 按 revision().frecency 缓存：版本变化才重排', () => {
  const cap = load(
    { language: 'en', mode: 'line', sort_by_frecency: true, min_entries: 0 },
    null,
    { frecency: { f: 50, g: 1 } },
  );
  const entries = [
    { keys: 'g', doc: 'Goto' },
    { keys: 'f', doc: 'File' },
  ];
  const first = cap.hint({ title: 'Goto', entries });
  assert.equal(first.text, 'f g');
  const calls = cap.counts.frecency;
  assert.equal(calls, 1);
  cap.hint({ title: 'Goto', entries });
  assert.equal(cap.counts.frecency, calls, '同版本复用 frecency 缓存');

  cap.frecencyValues = { g: 50, f: 1 };
  cap.revision.frecency = 2;
  const second = cap.hint({ title: 'Goto', entries });
  assert.equal(cap.counts.frecency, calls + 1, '版本变化才重新取统计');
  assert.equal(second.text, 'g f');
});

test('面板几何按 revision().panes 缓存：版本变化才重取 pane.list', () => {
  let listCalls = 0;
  const pane = {
    list: () => {
      listCalls++;
      return [{ kind: 'PluginPanel', area: { x: 60, y: 18, w: 20, h: 6 } }];
    },
  };
  const cap = load({ mode: 'box', position: 'bottom-right' }, null, { pane, viewport: [80, 24] });
  const ctx = { title: 'Goto', entries: [{ keys: 'g', doc: 'Goto' }] };
  cap.hint(ctx);
  const calls = cap.counts.paneList;
  assert.ok(calls >= 1, '首帧读取过 pane 清单');
  assert.equal(listCalls, calls);
  cap.hint(ctx);
  cap.hint(ctx);
  assert.equal(cap.counts.paneList, calls, '同版本复用面板几何缓存');

  cap.revision.panes = 2;
  cap.hint(ctx);
  assert.equal(cap.counts.paneList, calls + 1, '版本变化才重新读取 pane 清单');
});
