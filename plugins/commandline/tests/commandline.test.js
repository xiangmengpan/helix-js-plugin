// commandline 渲染层测试：共享 plugin.ui 基线（圆角框/标题/选中行/输入/底栏）。
//
// 运行:node --test plugins/commandline/tests/*.test.js
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');

const MANIFEST = require('../plugin.json');
const DEFAULTS = Object.fromEntries(
  Object.entries(MANIFEST.contributes.settings).map(([k, v]) => [k, v.default]),
);

let renderer = null;
let rendererCalls = 0;
let config = {};

function dw(s) {
  return Array.from(String(s)).reduce(
    (n, ch) => n + (/[\u1100-\uffff]/.test(ch) ? 2 : 1),
    0,
  );
}
function cut(s, width) {
  const out = [];
  let used = 0;
  for (const ch of String(s)) {
    const w = dw(ch);
    if (used + w > width) break;
    out.push(ch);
    used += w;
  }
  return out.join('');
}

global.helix = {
  plugin() {},
  define_config(name, schema) {
    config = { name, schema };
  },
  get_config: () => Object.assign({}, DEFAULTS, config.values || {}),
  text: { width: (s) => dw(s), truncate: (s, w) => cut(s, w) },
  set_prompt_render(fn) {
    rendererCalls++;
    renderer = fn;
  },
  el: (type, children, props) => Object.assign({ type, children: children || [] }, props || {}),
};

const { createDefinePlugin } = require('../../tools/test_host.js');

global.definePlugin = createDefinePlugin({
  plugin: (spec, base, h) => ({
    ...base,
    setPromptRender: (fn) => h.set_prompt_render(fn),
    el: (type, children, opts) => h.el(type, children, opts),
  }),
});

global.helix.define_config('commandline', MANIFEST.contributes.settings);

function loadPlugin(cfg) {
  config = { values: Object.assign({}, cfg || {}) };
  renderer = null;
  rendererCalls = 0;
  delete require.cache[require.resolve('../plugin.js')];
  require('../plugin.js');
}

loadPlugin();

function render(overrides) {
  return renderer(
    Object.assign(
      {
        width: 80,
        height: 30,
        prefix: ':',
        line: '',
        cursor: 0,
        suggestion: null,
        doc: null,
        completions: [],
        selected: null,
      },
      overrides || {},
    ),
  );
}

function spansOf(node) {
  if (!node) return [];
  if (node.type === 'text') return Array.isArray(node.children) ? node.children : [];
  return [];
}

function lineText(node) {
  return spansOf(node).map((s) => s.text || '').join('');
}

function spansWidth(spans) {
  return spans.reduce((n, s) => n + dw(s.text || ''), 0);
}

function findBox(tree) {
  if (!tree) return null;
  if (tree.type === 'box') return tree;
  for (const child of tree.children || []) {
    const box = findBox(child);
    if (box) return box;
  }
  return null;
}

test('共享 box 基线：圆角框 + 标题 + 候选 + doc + 输入 + 底栏', () => {
  const tree = render({
    line: 'sp',
    cursor: 2,
    completions: [
      { text: 'split', style: null, doc: 'Open the file in a horizontal split.' },
      { text: 'vsplit', style: null, doc: 'Open the file in a vertical split.' },
    ],
    selected: 0,
  });

  assert.equal(tree.type, 'col', '整块锚定到区域底部');
  assert.equal(tree.children.length, 30 - 8 + 1);
  const box = findBox(tree);
  assert.equal(box.border, 'round');
  assert.equal(box.style, 'ui.virtual');
  assert.equal(box.title[0].style, 'ui.text');
  assert.ok(box.title[0].text.includes(': command'), box.title[0].text);
  // 2 行候选 + 分隔线 + doc + 输入 + 底栏 + 上下边框 = 8
  assert.equal(box.height, 8);

  const input = box.children.find((n) => lineText(n).includes('> sp'));
  assert.ok(input, '输入行应存在');
  const cursor = spansOf(input).find((s) => s.text === '▏');
  assert.equal(cursor.style, 'ui.selection');

  const footer = box.children[box.children.length - 1];
  for (const span of spansOf(footer)) assert.equal(span.style, 'ui.text.inactive');
  assert.ok(lineText(footer).includes('Tab complete · Enter run · Esc cancel'));
});

test('选中行整条 ui.text.focus，铺满边框内区', () => {
  const tree = render({
    line: 's',
    cursor: 1,
    completions: [
      { text: 'split', style: 'ui.text', doc: '水平分屏' },
      { text: 'vsplit', style: 'ui.text', doc: '垂直分屏' },
    ],
    selected: 0,
  });
  const box = findBox(tree);
  const row = box.children.find((n) => lineText(n).includes('split'));
  const spans = spansOf(row);
  for (const span of spans) {
    assert.equal(span.style, 'ui.text.focus', JSON.stringify(span));
  }
  assert.ok(lineText(row).includes('▸ split'));
  assert.ok(lineText(row).includes('水平分屏'));
  assert.equal(spansWidth(spans), 80 - 2, '选中行铺满内区');
});

test('选中的候选 doc 优先于输入行 doc', () => {
  const tree = render({
    line: 's',
    cursor: 1,
    doc: 'typed doc',
    completions: [{ text: 'split', style: null, doc: 'selected doc' }],
    selected: 0,
  });
  const box = findBox(tree);
  const lines = box.children.map(lineText).join('\n');
  assert.ok(lines.includes('selected doc'));
  assert.ok(!lines.includes('typed doc'));
});

test('空候选时压缩为 4 行', () => {
  const tree = render({ line: 'foo', cursor: 3 });
  assert.equal(tree.children.length, 30 - 4 + 1);
  const box = findBox(tree);
  assert.equal(box.height, 4);
  const footer = box.children[box.children.length - 1];
  assert.ok(lineText(footer).includes('Tab complete'));
});

test('长中文输入显示尾部，光标不越右边框', () => {
  const line = '中'.repeat(80);
  const w = 60;
  const tree = render({ width: w, line, cursor: dw(line) });
  const box = findBox(tree);
  const input = box.children.find((n) => spansOf(n).some((s) => s.text === '▏'));
  assert.ok(input);
  const spans = spansOf(input);
  const visible = spans
    .filter((s) => s.style === 'ui.text' || s.style === 'ui.selection')
    .map((s) => s.text)
    .join('')
    .replace('▏', '');
  assert.ok(visible.length > 0);
  assert.ok(line.endsWith(visible), `应显示尾部: ${visible}`);
  assert.ok(spansWidth(spans) <= w - 2, `不越过边框: ${spansWidth(spans)}`);
});

test('文件候选 style 透传（非选中行）', () => {
  const tree = render({
    line: 'src/',
    cursor: 4,
    completions: [{ text: 'src/main.rs', style: 'ui.text.directory', doc: null }],
    selected: null,
  });
  const box = findBox(tree);
  const row = box.children.find((n) => lineText(n).includes('src/main.rs'));
  assert.ok(spansOf(row).some((s) => s.style === 'ui.text.directory'));
});

test('renderer=core 时不注册 set_prompt_render，默认 plugin 注册', () => {
  loadPlugin({ renderer: 'core' });
  assert.equal(renderer, null);
  assert.equal(rendererCalls, 0);
  loadPlugin();
  assert.ok(renderer);
  assert.equal(rendererCalls, 1);
});
