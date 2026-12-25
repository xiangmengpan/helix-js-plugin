// picker 渲染层测试：共享 plugin.ui 基线（圆角框/标题/选中/底栏/滚动条）。
//
// 运行:node --test plugins/picker/tests/*.test.js
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const sharedText = require('../../tools/text.js');

let renderer = null;
let rendererCalls = 0;
let config = { renderer: 'plugin' };

global.helix = {
  plugin() {},
  define_config() {},
  register_command() {},
  picker: { define() {}, run() {} },
  echo() {},
  get_config: () => Object.assign({ renderer: 'plugin' }, config),
  cwd: () => '/proj',
  text: {
    width: (s) => sharedText.width(s),
    truncate: (s, w) => sharedText.truncate(s, w),
    pad: (s, w, opts) => sharedText.pad(s, w, opts),
  },
  el: (type, children, props) => Object.assign({ type, children: children || [] }, props || {}),
};

const { createDefinePlugin } = require('../../tools/test_host.js');

global.definePlugin = createDefinePlugin({
  plugin: (spec, base, h) => ({
    ...base,
    cwd: () => (h.cwd ? h.cwd() : ''),
    path: {
      join: (...a) =>
        h.path_join ? h.path_join(...a) : a.filter(Boolean).join('/').replace(/\/+/g, '/'),
    },
    picker: {
      define: (name, opts) => h.picker.define(name, opts),
      run: (name) => h.picker.run(name),
    },
    fs: { readTree: (root) => h.read_tree(root) },
    process: { runAsync: (cmd) => h.run_async(cmd) },
    buffers: () => (h.buffer && h.buffer.list ? h.buffer.list() : []),
    focusBuffer: (id) => (h.buffer && h.buffer.focus ? h.buffer.focus(id) : false),
    openFile: (path, opts) => h.open_file && h.open_file(path, opts),
    documentSymbols: () => Promise.resolve([]),
    setCursor: (r, c) => h.set_cursor && h.set_cursor(r, c),
    commandArgs: () => (h.command_args ? h.command_args() : []),
    onTemplate: (kind, view) => {
      if (kind === "picker") {
        rendererCalls++;
        renderer = view;
      }
    },
    el: (type, children, opts) => h.el(type, children, opts),
  }),
});

function loadPlugin(cfg) {
  config = cfg || { renderer: 'plugin' };
  renderer = null;
  rendererCalls = 0;
  delete require.cache[require.resolve('../plugin.js')];
  require('../plugin.js');
}

loadPlugin();

function render(ctx) {
  const base = {
    width: 60,
    height: 14,
    title: 'files',
    query: '',
    prompt_cursor: 0,
    rows: [],
    matched: 0,
    total: 0,
    cursor: 0,
    offset: 0,
    running: false,
    preview: false,
  };
  return renderer(Object.assign(base, ctx));
}

function spansOf(node) {
  if (!node) return [];
  if (node.type === 'text') return Array.isArray(node.children) ? node.children : [];
  if (node.type === 'row') return spansOf(node.children[0]);
  return [];
}

function lineText(node) {
  const spans = spansOf(node);
  return spans.map((s) => (s && typeof s === 'object' ? s.text || '' : String(s))).join('');
}

function spansWidth(spans) {
  return spans.reduce((n, s) => n + sharedText.width(s.text || ''), 0);
}

test('使用共享 plugin.ui 基线：round 边框 + ui.popup 表面 + ui.text 标题', () => {
  const tree = render({ width: 60, height: 14 });
  assert.equal(tree.type, 'box');
  assert.equal(tree.border, 'round');
  assert.equal(tree.style, 'ui.popup');
  assert.equal(tree.width, 60);
  assert.equal(tree.height, 14);
  assert.equal(tree.title[0].style, 'ui.text');
  assert.ok(tree.title[0].text.includes('picker · files'), tree.title[0].text);
  // prompt + 分隔线 + list_h(9) + footer = height - 2
  assert.equal(tree.children.length, 12);
});

test('输入光标使用 ui.selection，长中文查询显示尾部且不越界', () => {
  const q = '这是一个非常非常长的中文搜索查询用来测试边框是否会被光标覆盖掉真的会吗';
  const w = 40;
  const tree = render({ width: w, height: 12, query: q, prompt_cursor: sharedText.width(q) });
  const prompt = tree.children[0];
  const spans = spansOf(prompt);
  const cursor = spans.find((s) => s.text === '▏');
  assert.ok(cursor, '应画出光标');
  assert.equal(cursor.style, 'ui.selection');
  const visible = spans.filter((s) => s.style === 'ui.text').map((s) => s.text).join('');
  assert.ok(visible.length > 0, '长查询也应显示尾部');
  assert.ok(q.endsWith(visible), `应显示查询尾部: ${visible}`);
  assert.ok(spansWidth(spans) <= w - 2, `行宽不越过边框: ${spansWidth(spans)}`);
});

test('短查询不截尾，光标紧跟可见文本', () => {
  const tree = render({ width: 40, height: 12, query: 'abc', prompt_cursor: 3 });
  const spans = spansOf(tree.children[0]);
  const cursorIdx = spans.findIndex((s) => s.text === '▏');
  assert.ok(cursorIdx >= 0);
  assert.equal(spans.slice(0, cursorIdx).map((s) => s.text).join(''), ' > abc');
});

test('选中行整行 ui.text.focus，标记 ▸，铺满边框内区', () => {
  const w = 60;
  const tree = render({
    width: w,
    height: 14,
    rows: [['src/main.rs'], ['a.rs']],
    matched: 2,
    total: 2,
    cursor: 0,
  });
  const selected = tree.children[2];
  const selSpans = spansOf(selected);
  assert.ok(lineText(selected).startsWith(' ▸ main.rs  src/'), lineText(selected));
  for (const span of selSpans) {
    assert.equal(span.style, 'ui.text.focus', `选中行 span 必须同底色: ${JSON.stringify(span)}`);
  }
  assert.equal(spansWidth(selSpans), w - 2, '选中行铺满内区');

  const other = spansOf(tree.children[3]);
  assert.ok(other.some((s) => s.text === '  '), '非选中行保留空白标记');
  assert.ok(other.some((s) => s.style === 'ui.text'), '非选中行保留内容样式');
});

test('grep 源标题下路径和行号使用路径/弱化样式', () => {
  const tree = render({
    width: 80,
    height: 14,
    title: 'grep',
    rows: [['src/a.rs:1:  let a = 1;'], ['src/b.rs:7:  let b = 2;']],
    matched: 2,
    total: 2,
    cursor: 0,
  });
  const other = spansOf(tree.children[3]);
  assert.ok(
    other.some((s) => s.style === 'ui.text.directory' && s.text === 'src/'),
    JSON.stringify(other)
  );
  assert.ok(
    other.some((s) => s.style === 'ui.virtual' && s.text === ':7'),
    JSON.stringify(other)
  );
  assert.ok(
    other.some((s) => s.style === 'ui.virtual' && s.text.includes('let b = 2;')),
    JSON.stringify(other)
  );
});

test('footer 使用 ui.text.inactive，预览时带滚动提示', () => {
  const tree = render({ width: 80, height: 20, preview: true });
  const footer = tree.children[tree.children.length - 1];
  const spans = spansOf(footer);
  assert.ok(spans.length > 0);
  for (const span of spans) assert.equal(span.style, 'ui.text.inactive');
  const text = lineText(footer);
  assert.ok(text.includes('Enter') && text.includes('Esc'), text);
  assert.ok(text.includes('C-e/C-y scroll') && text.includes('C-t preview'), text);
});

test('溢出时列表带滚动条（█ 当前位置 / │ 轨道）', () => {
  const rows = [['f00'], ['f01'], ['f02']];
  const tree = render({
    width: 40,
    height: 10,
    rows,
    matched: 20,
    total: 20,
    cursor: 5,
    offset: 5,
  });
  const rowNodes = tree.children.slice(2, 5);
  assert.equal(rowNodes[0].type, 'row');
  const chars = rowNodes.map((row) => {
    const bar = row.children[1];
    return spansOf(bar).map((s) => s.text).join('');
  });
  assert.deepEqual(chars, ['│', '█', '│']);
});

test('ibuffer kind 渲染分组头/列头/标记/选中行/底栏', () => {
  const tree = render({
    kind: 'ibuffer',
    title: 'ibuffer',
    width: 80,
    height: 18,
    query: 'a',
    prompt_cursor: 1,
    columns: ['Name', 'Kind', 'Path / Title'],
    rows: [
      ['▼ Buffers (2)'],
      ['a.txt', 'buffer', 'a.txt'],
      ['b.txt', 'buffer', 'b.txt'],
      ['▼ Terminals (1)'],
      ['term', 'terminal', 'hidden'],
    ],
    rows_meta: [
      { kind: 'group', group: 'Buffers' },
      { kind: 'item', group: 'Buffers', selected: true, current: true, modified: true },
      { kind: 'item', group: 'Buffers', marked: true },
      { kind: 'group', group: 'Terminals' },
      { kind: 'item', group: 'Terminals' },
    ],
    matched: 3,
    total: 3,
    footer_left: '2 buffers · 1 hidden · 0 visible · 1 marked',
    hints: [
      { keys: 'Enter', label: 'open' },
      { keys: 'k', label: 'close' },
      { keys: 'q', label: 'quit' },
    ],
  });
  assert.equal(tree.type, 'box');
  assert.equal(tree.title[0].style, 'ui.text');
  assert.ok(tree.title[0].text.includes('ibuffer'), tree.title[0].text);

  const header = tree.children[2];
  assert.ok(lineText(header).includes('Name'), lineText(header));
  assert.ok(lineText(header).includes('Path / Title'), lineText(header));

  const group = tree.children[3];
  assert.ok(lineText(group).includes('▼ Buffers (2)'), lineText(group));
  assert.ok(spansOf(group).every((s) => s.style === 'ui.picker.header'));

  const selected = tree.children[4];
  assert.ok(lineText(selected).startsWith(' ▸ a.txt'), lineText(selected));
  assert.ok(lineText(selected).includes('●'), lineText(selected));
  assert.ok(spansOf(selected).every((s) => s.style === 'ui.text.focus'));

  const marked = tree.children[5];
  assert.ok(lineText(marked).includes('*'), lineText(marked));
  assert.ok(
    spansOf(marked).some((s) => s.style === 'special'),
    '已标记行使用 marked 样式',
  );

  const hidden = tree.children[7];
  assert.ok(lineText(hidden).includes('◌'), lineText(hidden));
  assert.ok(
    spansOf(hidden).some((s) => s.style === 'ui.text.inactive'),
    '隐藏行使用 hidden 样式',
  );

  const footer = tree.children[tree.children.length - 1];
  const footerText = lineText(footer);
  assert.ok(footerText.includes('[3/3]'), footerText);
  assert.ok(footerText.includes('2 buffers · 1 hidden'), footerText);
  assert.ok(footerText.includes('Enter open'), footerText);
  const footerSpans = spansOf(footer);
  assert.ok(footerSpans.some((s) => s.style === 'ui.text.inactive'));
});

test('ibuffer 样式角色可通过配置覆盖', () => {
  loadPlugin({
    renderer: 'plugin',
    ibuffer: { styles: { selected: 'ui.selection', group: 'ui.text', marked: 'warning' } },
  });
  const tree = render({
    kind: 'ibuffer',
    width: 70,
    height: 14,
    rows: [
      ['▼ Buffers (2)'],
      ['a.txt', 'buffer', 'a.txt'],
      ['b.txt', 'buffer', 'b.txt'],
    ],
    rows_meta: [
      { kind: 'group', group: 'Buffers' },
      { kind: 'item', group: 'Buffers', selected: true },
      { kind: 'item', group: 'Buffers', marked: true },
    ],
    matched: 2,
    total: 2,
  });
  const group = tree.children[3];
  assert.ok(spansOf(group).every((s) => s.style === 'ui.text'));
  const selected = tree.children[4];
  assert.ok(spansOf(selected).every((s) => s.style === 'ui.selection'));
  const marked = tree.children[5];
  assert.ok(
    spansOf(marked).some((s) => s.style === 'warning'),
    'marked 覆盖应生效',
  );
  loadPlugin();
});

test('renderer=core 时不注册 picker 模板，核心原生渲染为回退', () => {
  loadPlugin({ renderer: 'core' });
  assert.equal(renderer, null);
  assert.equal(rendererCalls, 0);
  loadPlugin({ renderer: 'plugin' });
  assert.ok(renderer);
});
