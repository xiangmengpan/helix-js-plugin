// commandline 渲染层测试：圆角框/布局、选中行整条高亮、doc、尾部滚动。
//
// 运行:node --test plugins/commandline/tests/*.test.js
'use strict';
const sharedText = require('../../tools/text.js');

const { test } = require('node:test');
const assert = require('node:assert/strict');

const MANIFEST = require('../plugin.json');
const DEFAULTS = Object.fromEntries(
  Object.entries(MANIFEST.contributes.settings).map(([k, v]) => [k, v.default]),
);

const ops = [];
let renderer = null;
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
    renderer = fn;
  },
  draw: {
    rect: (x, y, w, h, opts) => ops.push({ kind: 'rect', x, y, w, h, opts }),
    text: (x, y, t, opts) => ops.push({ kind: 'text', x, y, t, opts }),
    fill: (x, y, w, h, opts) => ops.push({ kind: 'fill', x, y, w, h, opts }),
    hline: (x, y, len, opts) => ops.push({ kind: 'hline', x, y, len, opts }),
    done: () => {
      ops.push({ kind: 'done' });
      return 'done';
    },
  },
};

global.definePlugin = (spec) => {
  if (spec.settings) global.helix.define_config(spec.name, spec.settings);
  if (spec.onUnload || spec.permissions || spec.deps) {
    global.helix.plugin(spec.name, {
      onUnload: spec.onUnload,
      permissions: spec.permissions,
      deps: spec.deps,
    });
  }
  return {
    state: spec.state || {},
    config: () => (global.helix.get_config ? global.helix.get_config(spec.name) : {}) || {},
    textWidth: (s) =>
      global.helix.text && global.helix.text.width ? global.helix.text.width(s) : String(s).length,
    textTruncate: (s, w) =>
      global.helix.text && global.helix.text.truncate
        ? global.helix.text.truncate(s, w)
        : String(s).slice(0, w),
    textPad: (s, w) => sharedText.pad(s, w),
    textTailFit: (s, w) => sharedText.tailFit(s, w),
    textEllipsis: (s, w) => sharedText.ellipsis(s, w),
    setPromptRender: (fn) => global.helix.set_prompt_render(fn),
    draw: {
      rect: (...args) => global.helix.draw.rect(...args),
      fill: (...args) => global.helix.draw.fill(...args),
      text: (...args) => global.helix.draw.text(...args),
      hline: (...args) => global.helix.draw.hline(...args),
      done: () => global.helix.draw.done(),
    },
  };
};

global.helix.define_config("commandline", MANIFEST.contributes.settings);

require('../plugin.js');

function render(overrides) {
  ops.length = 0;
  renderer(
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

function textOf(t) {
  return Array.isArray(t) ? t.map((s) => s.text).join('') : String(t || '');
}

test('圆角框 + 标题 + 候选 + doc + 底部提示', () => {
  render({
    line: 'sp',
    cursor: 2,
    completions: [
      { text: 'split', style: null, doc: 'Open the file in a horizontal split.' },
      { text: 'vsplit', style: null, doc: 'Open the file in a vertical split.' },
    ],
    selected: 0,
  });

  const rect = ops.find((o) => o.kind === 'rect');
  assert.equal(rect.opts.border, 'round');
  assert.equal(rect.opts.style, 'ui.virtual');
  assert.equal(rect.opts.fill, 'ui.background');
  assert.ok(rect.opts.title[0].text.includes(': command'), rect.opts.title[0].text);
  // 2 行候选 + 分隔线 + doc + 输入 + 上下边框 = 7
  assert.equal(rect.h, 7);
  assert.equal(rect.y, 23);

  const input = ops.find((o) => o.kind === 'text' && o.y === 28);
  assert.ok(textOf(input.t).startsWith('> sp'), textOf(input.t));

  const hint = ops.find((o) => o.kind === 'text' && o.y === 29);
  assert.equal(hint.opts.style, 'ui.text.inactive');
  assert.ok(textOf(hint.t).includes('Tab complete · Enter run · Esc cancel'), textOf(hint.t));
});

test('选中行 fill 与所有 span 都用 ui.text.focus', () => {
  render({
    line: 's',
    cursor: 1,
    completions: [
      { text: 'split', style: 'ui.text', doc: '水平分屏' },
      { text: 'vsplit', style: 'ui.text', doc: '垂直分屏' },
    ],
    selected: 0,
  });

  const fill = ops.find((o) => o.kind === 'fill');
  assert.ok(fill, '选中行应有填充');
  assert.equal(fill.opts.style, 'ui.text.focus');

  const row = ops.find((o) => o.kind === 'text' && o.y === fill.y);
  assert.ok(Array.isArray(row.t));
  for (const span of row.t) {
    assert.equal(span.style, 'ui.text.focus', JSON.stringify(span));
  }
  assert.ok(textOf(row.t).includes('split'));
  assert.ok(textOf(row.t).includes('水平分屏'));
});

test('选中的候选 doc 优先于输入行 doc', () => {
  render({
    line: 's',
    cursor: 1,
    doc: 'typed doc',
    completions: [{ text: 'split', style: null, doc: 'selected doc' }],
    selected: 0,
  });
  const doc = ops.find((o) => o.kind === 'text' && textOf(o.t).includes('selected doc'));
  assert.ok(doc, '应显示选中候选的 doc');
  assert.ok(!ops.some((o) => o.kind === 'text' && textOf(o.t).includes('typed doc')));
});

test('空候选时压缩为 3 行', () => {
  render({ line: 'foo', cursor: 3 });
  const rect = ops.find((o) => o.kind === 'rect');
  assert.equal(rect.h, 3);
  assert.equal(rect.y, 27);
  const hint = ops.find((o) => o.kind === 'text' && o.y === 29);
  assert.ok(textOf(hint.t).includes('Tab complete'));
});

test('长中文输入显示尾部，光标不压右边框', () => {
  const line = '中'.repeat(80);
  render({ width: 60, line, cursor: dw(line) });
  const prompt = ops.find((o) => o.kind === 'text' && o.y === 28 && Array.isArray(o.t));
  const visible = prompt.t[1].text;
  assert.ok(visible.length > 0);
  assert.ok(line.endsWith(visible), `应显示尾部: ${visible}`);
  assert.ok(dw(visible) <= 53, `可见文本不超预算: ${dw(visible)}`);

  const cursor = ops.find((o) => o.kind === 'text' && o.t === '▏');
  assert.ok(cursor.x <= 60 - 3, `光标越界: x=${cursor.x}`);
  assert.equal(cursor.x, 4 + dw(visible));
});

test('文件候选 style 透传', () => {
  render({
    line: 'src/',
    cursor: 4,
    completions: [{ text: 'src/main.rs', style: 'ui.text.directory', doc: null }],
    selected: null,
  });
  const row = ops.find((o) => o.kind === 'text' && textOf(o.t).includes('src/main.rs'));
  assert.ok(row.t.some((s) => s.style === 'ui.text.directory'));
});
