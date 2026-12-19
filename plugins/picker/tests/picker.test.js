// picker node 级测试 —— 路径纪律 + 行格式辅助。
//
// 运行:node --test plugins/picker/tests/*.test.js
'use strict';
const sharedText = require('../../tools/text.js');

const { test } = require('node:test');
const assert = require('node:assert/strict');

// ── helix 最小桩（须在 require 之前就位：plugin.js 顶层会调 plugin / picker.define）──
const st = { cwd: '/proj/sub' };
global.helix = {
  plugin() {},
  define_config() {},
  register_command() {},
  picker: { define() {}, run() {} },
  echo() {},
  get_config: () => ({}),
  cwd: () => st.cwd,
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

const {
  to_abs,
  view,
  normalize,
  files_only,
  split_name_dir,
  severity_style,
  status_style,
} = require('../plugin.js');

test('to_abs:相对/./x 拼成绝对,绝对路径原样', () => {
  assert.equal(to_abs('a/b.rs', '/proj/sub'), '/proj/sub/a/b.rs');
  assert.equal(to_abs('./a/b.rs', '/proj/sub'), '/proj/sub/a/b.rs');
  assert.equal(to_abs('/etc/hosts', '/proj/sub'), '/etc/hosts', '已绝对 ⇒ 不要再拼前缀');
  assert.equal(to_abs('a.rs', ''), 'a.rs', '拿不到 cwd ⇒ 至少不要拼出 /a.rs');
});

test('normalize:字符串行与 {path|name} 行都归一化成**绝对**', () => {
  st.cwd = '/proj/sub';
  assert.deepEqual(normalize(['a.rs', './b/c.rs', '/abs/d.rs']), [
    '/proj/sub/a.rs',
    '/proj/sub/b/c.rs',
    '/abs/d.rs',
  ]);
  assert.deepEqual(normalize([{ path: './x/y.rs' }, { name: 'z.rs' }, null, 42]), [
    '/proj/sub/x/y.rs',
    '/proj/sub/z.rs',
  ]);
  assert.deepEqual(normalize(null), [], '形状不符 ⇒ 空表而不是抛错');
});

test('files_only:目录条目不进入文件 picker', () => {
  const entries = ['a.rs', { path: 'dir', is_dir: true }, { path: 'b.rs', is_dir: false }, null];
  assert.deepEqual(files_only(entries), ['a.rs', { path: 'b.rs', is_dir: false }, null]);
});

test('normalize:显式 prefix 在异步结果回来后才用，不受期间 :cd 影响', () => {
  st.cwd = '/proj/sub';
  const items = normalize(['src/main.rs'], '/proj/sub');
  st.cwd = '/elsewhere';
  assert.deepEqual(items, ['/proj/sub/src/main.rs']);
});

test('to_abs:Windows 盘符/UNC 不重复拼 cwd', () => {
  assert.equal(to_abs('C:\\proj\\a.rs', '/proj'), 'C:\\proj\\a.rs');
  assert.equal(to_abs('\\\\server\\share\\a.rs', '/proj'), '\\\\server\\share\\a.rs');
});

test('view:只削当前 cwd 前缀(cwd 之外的保持绝对)', () => {
  st.cwd = '/proj/sub';
  // 这个函数在 plugin.js 内部用 cwd_view；用 to_abs/normalize 只能间接覆盖。这里只测
  // 相对形式直接传入时的行为。
  assert.equal(view('a/b.rs'), 'a/b.rs');
  assert.equal(view('/abs/a.rs'), '/abs/a.rs');
});

test('split_name_dir:文件名与弱化目录分开', () => {
  assert.deepEqual(split_name_dir('config.md  docs/api/'), ['config.md', 'docs/api/']);
  assert.deepEqual(split_name_dir('README.md'), ['README.md', '']);
  assert.deepEqual(split_name_dir(''), ['', '']);
});

test('severity_style:诊断等级映射到主题 scope', () => {
  assert.equal(severity_style('ERROR'), 'error');
  assert.equal(severity_style('WARN'), 'warning');
  assert.equal(severity_style('INFO'), 'info');
  assert.equal(severity_style('HINT'), 'hint');
  assert.equal(severity_style('unknown'), 'ui.text');
});

test('status_style:git 修改状态符号映射到 diff scope', () => {
  assert.equal(status_style('~'), 'diff.delta');
  assert.equal(status_style('+'), 'diff.plus');
  assert.equal(status_style('-'), 'diff.minus');
  assert.equal(status_style('→'), 'diff.delta.moved');
  assert.equal(status_style('!'), 'diff.delta.conflict');
  assert.equal(status_style('?'), 'ui.text');
});
