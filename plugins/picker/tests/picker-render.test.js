// picker 渲染层测试：配色统一、查询光标不压边框、长查询显示尾部。
//
// 运行:node --test plugins/picker/tests/*.test.js
'use strict';
const sharedText = require('../../tools/text.js');

const { test } = require('node:test');
const assert = require('node:assert/strict');

const ops = [];
let renderer = null;

function dw(s) {
  return Array.from(String(s)).reduce(
    (n, ch) => n + (/[\u1100-\uffff]/.test(ch) ? 2 : 1),
    0,
  );
}

global.helix = {
  plugin() {},
  define_config() {},
  register_command() {},
  picker: { define() {}, run() {} },
  echo() {},
  get_config: () => ({}),
  cwd: () => '/proj',
  set_picker_render(fn) {
    renderer = fn;
  },
  text: {
    width: (s) => dw(s),
    truncate: (s, w) => String(s).slice(0, w),
  },
  draw: {
    rect: (x, y, w, h, opts) => ops.push({ kind: 'rect', x, y, w, h, opts }),
    text: (x, y, t, opts) => ops.push({ kind: 'text', x, y, t, opts }),
    hline: (x, y, len, opts) => ops.push({ kind: 'hline', x, y, len, opts }),
    fill: (x, y, w, h, opts) => ops.push({ kind: 'fill', x, y, w, h, opts }),
    vline: (x, y, len, opts) => ops.push({ kind: 'vline', x, y, len, opts }),
    push_clip: (x, y, w, h) => ops.push({ kind: 'push_clip', x, y, w, h }),
    pop: () => ops.push({ kind: 'pop' }),
    done: () => {
      ops.push({ kind: 'done' });
      return 'done';
    },
  },
};


global.definePlugin = (spec) => {
  if (spec.onUnload || spec.permissions || spec.deps) {
    global.helix.plugin(spec.name, {
      onUnload: spec.onUnload,
      permissions: spec.permissions,
      deps: spec.deps,
    });
  }
  const plugin = {
    state: spec.state || {},
    config: () => (global.helix.get_config ? global.helix.get_config(spec.name) : {}) || {},
    echo: (m) => global.helix.echo && global.helix.echo(m),
    cwd: () => (global.helix.cwd ? global.helix.cwd() : ''),
    textWidth: (s) =>
      global.helix.text && global.helix.text.width ? global.helix.text.width(s) : String(s).length,
    textTruncate: (s, w) =>
      global.helix.text && global.helix.text.truncate
        ? global.helix.text.truncate(s, w)
        : String(s).slice(0, w),
    path: {
      join: (...a) =>
        global.helix.path_join
          ? global.helix.path_join(...a)
          : a.filter(Boolean).join('/').replace(/\/+/g, '/'),
    },
    textPad: (s, w) => sharedText.pad(s, w),
    textTailFit: (s, w) => sharedText.tailFit(s, w),
    textEllipsis: (s, w) => sharedText.ellipsis(s, w),
    picker: {
      define: (name, opts) => global.helix.picker.define(name, opts),
      run: (name) => global.helix.picker.run(name),
    },
    fs: { readTree: (root) => global.helix.read_tree(root) },
    process: { runAsync: (cmd) => global.helix.run_async(cmd) },
    buffers: () => (global.helix.buffer && global.helix.buffer.list ? global.helix.buffer.list() : []),
    focusBuffer: (id) =>
      global.helix.buffer && global.helix.buffer.focus ? global.helix.buffer.focus(id) : false,
    openFile: (path, opts) => global.helix.open_file && global.helix.open_file(path, opts),
    documentSymbols: () => Promise.resolve([]),
    setCursor: (r, c) => global.helix.set_cursor && global.helix.set_cursor(r, c),
    commandArgs: () => (global.helix.command_args ? global.helix.command_args() : []),
    setPickerRender: (fn) => global.helix.set_picker_render && global.helix.set_picker_render(fn),
    draw: {
      rect: (...a) => global.helix.draw.rect(...a),
      fill: (...a) => global.helix.draw.fill(...a),
      text: (...a) => global.helix.draw.text(...a),
      hline: (...a) => global.helix.draw.hline(...a),
      vline: (...a) => global.helix.draw.vline(...a),
      push_clip: (...a) => global.helix.draw.push_clip(...a),
      pop: () => global.helix.draw.pop(),
      done: () => global.helix.draw.done(),
    },
  };
  for (const [name, entry] of Object.entries(spec.commands || {})) {
    const run = typeof entry === 'function' ? entry : entry.run;
    if (global.helix.register_command) {
      global.helix.register_command(name, (...args) => run(plugin.state, ...args), entry && entry.doc);
    }
  }
  return plugin;
};

require('../plugin.js');

function render(ctx) {
  ops.length = 0;
  const base = {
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
  renderer(Object.assign(base, ctx));
}

test('picker 边框统一用 ui.virtual + ui.background，内容裁到边框内', () => {
  render({ width: 40, height: 12 });

  const rect = ops.find((o) => o.kind === 'rect');
  assert.equal(rect.opts.style, 'ui.virtual', '边框不再用带 bg 的 ui.popup');
  assert.equal(rect.opts.fill, 'ui.background');
  assert.equal(rect.opts.title[0].style, 'ui.text', '标题和内容同底色');

  const clip = ops.find((o) => o.kind === 'push_clip');
  assert.ok(clip, '应给内容加裁剪区');
  assert.deepEqual([clip.x, clip.y, clip.w, clip.h], [1, 1, 38, 10]);
  assert.ok(ops.indexOf(rect) < ops.indexOf(clip), '先画边框，再裁内容');
  assert.ok(ops.some((o) => o.kind === 'pop'), '裁剪区应闭合');
  assert.equal(ops[ops.length - 1].kind, 'done');
});

test('长中文查询：显示尾部，光标停在右边框左侧 1 列', () => {
  const q = '这是一个非常非常长的中文搜索查询用来测试边框是否会被光标覆盖掉真的会吗';
  const cursor = dw(q);
  const w = 40;
  render({ width: w, height: 12, query: q, prompt_cursor: cursor });

  const query_op = ops.find(
    (o) => o.kind === 'text' && o.y === 1 && Array.isArray(o.t),
  );
  const visible = query_op.t[1].text;
  assert.ok(visible.length > 0, '长查询也应显示尾部');
  assert.ok(q.endsWith(visible), `应显示查询尾部: ${visible}`);
  assert.ok(dw(visible) <= w - 4 - 3, `可见文本不超预算: ${dw(visible)}`);

  const cursor_op = ops.find((o) => o.kind === 'text' && o.t === '▏');
  assert.ok(cursor_op, '应画出光标');
  assert.equal(cursor_op.x, 4 + dw(visible), '光标紧跟可见文本');
  assert.ok(cursor_op.x <= w - 3, `光标不能压右边框: x=${cursor_op.x}`);
});

test('短查询不截尾，光标位置不变', () => {
  render({ width: 40, height: 12, query: 'abc', prompt_cursor: 3 });
  const query_op = ops.find(
    (o) => o.kind === 'text' && o.y === 1 && Array.isArray(o.t),
  );
  assert.equal(query_op.t[1].text, 'abc');
  assert.equal(ops.find((o) => o.t === '▏').x, 7);
});

test('查询光标在中间时也不会越过右边框', () => {
  const q = '中'.repeat(80);
  render({ width: 30, height: 12, query: q, prompt_cursor: dw(q) });
  const cursor_op = ops.find((o) => o.kind === 'text' && o.t === '▏');
  assert.ok(cursor_op.x <= 30 - 3, `光标越界: x=${cursor_op.x}`);
});

test('选中行 fill 与所有 span 都用 ui.text.focus', () => {
  render({
    width: 60,
    height: 14,
    rows: [['src/main.rs'], ['a.rs']],
    matched: 2,
    total: 2,
    cursor: 0,
  });

  const fill = ops.find((o) => o.kind === 'fill' && o.y === 3);
  assert.ok(fill, '选中行应有整行填充');
  assert.equal(fill.opts.style, 'ui.text.focus');

  const row = ops.find((o) => o.kind === 'text' && o.y === 3);
  assert.ok(Array.isArray(row.t), '列表行应是多段文本');
  assert.ok(row.t.length >= 2, '应包含 marker + 文件名 + 路径');
  for (const span of row.t) {
    assert.equal(span.style, 'ui.text.focus', `选中行 span 必须同底色: ${JSON.stringify(span)}`);
  }
});

test('footer 用 ui.text.inactive，预览时带滚动提示', () => {
  render({ width: 80, height: 20, preview: true });
  const footer = ops.find((o) => o.kind === 'text' && o.y === 18);
  assert.ok(footer, '应有 footer');
  assert.equal(footer.opts.style, 'ui.text.inactive');
  const text = JSON.stringify(footer.t);
  assert.ok(text.includes('Enter open') && text.includes('Esc close'), text);
  assert.ok(text.includes('C-e/C-y scroll') && text.includes('C-t preview'), text);
});
