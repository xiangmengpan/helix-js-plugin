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
  set_picker_render(fn) {
    rendererCalls++;
    renderer = fn;
  },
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
    setPickerRender: (fn) => h.set_picker_render && h.set_picker_render(fn),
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

test('使用共享 plugin.ui 基线：round 边框 + ui.virtual + ui.text 标题', () => {
  const tree = render({ width: 60, height: 14 });
  assert.equal(tree.type, 'box');
  assert.equal(tree.border, 'round');
  assert.equal(tree.style, 'ui.virtual');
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

test('renderer=core 时不注册 set_picker_render，核心原生渲染为回退', () => {
  loadPlugin({ renderer: 'core' });
  assert.equal(renderer, null);
  assert.equal(rendererCalls, 0);
  loadPlugin({ renderer: 'plugin' });
  assert.ok(renderer);
});
