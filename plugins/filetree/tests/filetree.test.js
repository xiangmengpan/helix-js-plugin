// filetree node 级测试 —— 渲染用的两个**纯逻辑**(窗口切片 / 滚动位置)。
//
// 运行:node --test plugins/filetree/tests/filetree.test.js
//      (node ≥ 24 不接受目录参数;零依赖 node:test)
//
// 为什么只测这两个:roll 自己的 draw 代码依赖 `helix.draw`(引擎侧),端到端由
// `helix-term` 的集成测试覆盖;而"窗口算错一格就整棵树错位"这类错,全部落在
// `window_rows` / `scroll_top` 这两个纯函数上 ⇒ 在这里钉死。
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');

let capturedKeymapScopes = {};

// helix 最小桩(plugin.js 顶层会调 helix.plugin / define_config / path_join)
// 注:`path_join` 是 2026-10 才加进加载期路径的(IS_WINDOWS 判定),之前没写进桩 ⇒ 本文件
// 整份 require 就抛错(测试红但没人复跑)。桩里按 POSIX 语义实现就够了,与真实主机无关。
global.helix = {
  plugin() {},
  define_config() {},
  register_command() {},
  echo() {},
  // persist=true：让 save_state/load_state 的**接线**也被测到（下面用内存文件系统兜住写盘）
  get_config: () => ({ persist: true }),
  plugins_dir: () => '/cfg/plugins',
  write_plugin_file: (rel, text) => {
    global.__state_file = text;
    return '/cfg/plugins/' + rel;
  },
  read_file: () => {
    if (global.__state_file === undefined) throw new Error('ENOENT');
    return global.__state_file;
  },
  icons: { dir: () => '▸', file: () => '·' },
  // ── `?` 帮助弹窗（接线用例用）──
  // 视口/提示表都可从用例里改：`global.__viewport` / `global.__hints`
  viewport: () => global.__viewport || [120, 40],
  open_popup: (opts) => {
    global.__popup = opts;
    return 1;
  },
  // 单行 input 的 Enter 由**节点** onKey 收 ⇒ 弹层要自己关（核心 API）
  close_popup: (id) => {
    global.__closed_popup = id;
  },
  // 核心弹窗（prompt/confirm 现在委托给它）
  dialog: {
    prompt: (opts) => {
      global.__dialog = { kind: "prompt", ...opts };
      return 1;
    },
    confirm: (opts) => {
      global.__dialog = { kind: "confirm", ...opts };
      return 1;
    },
  },
  el: (kind, children, opts) => ({ kind, children: children || [], opts: opts || {} }),
  text: {
    // 够用的 cell 宽度：ASCII 1、CJK 2（与真实 `helix.text.width` 同口径）
    width: (t) =>
      [...String(t)].reduce((n, ch) => n + (ch.codePointAt(0) > 0x2e80 ? 2 : 1), 0),
  },
  // 只给 `hints`（`?` 弹窗要用）；**不给 `resolve`** ⇒ tree_action 走插件自带兜底表，
  // 与"旧二进制没有 helix.keymap"完全同路径 —— 正是这组接线用例要覆盖的那条。
  keymap: {
    hints: (scope) => (global.__hints ? global.__hints(scope) : null),
    resolve: (scope, key) => {
      const sc = capturedKeymapScopes[scope];
      if (!sc || !sc.keys) return undefined;
      const nm = key && key.name !== undefined ? String(key.name) : String(key);
      const aliases = [nm, nm === 'Esc' ? 'esc' : nm, `<${nm === 'Esc' ? 'esc' : nm}>`];
      for (const alias of aliases) {
        if (Object.prototype.hasOwnProperty.call(sc.keys, alias)) {
          const entry = sc.keys[alias];
          return typeof entry === 'string' ? { action: entry } : entry;
        }
      }
      return null;
    },
  },
  read_dir: () => [],
  path_join: (a, b) => (b === '' ? a + '/' : a.replace(/\/+$/, '') + '/' + b),
  path_name: (p) => String(p).split('/').pop() || null,
  path_parent: (p) => String(p).replace(/\/?[^/]+$/, '') || null,
  on() {},          // 注册期只登记事件,node 侧空转
  export() {},
  // 加载期就会调 `picker.define`（注册 `:filetree-find` 的源）⇒ 桩必须有
  picker: { define() {}, run() {} },
  draw: {},         // render 在 node 侧不跑(端到端归集成测试)
};

// 新声明式 SDK：node 侧只需把命令/事件注册照旧接到 stub 上；不跑 surfaces。
global.definePlugin = (spec) => {
  capturedKeymapScopes = spec.keymapScopes || {};
  const commands = spec.commands || {};
  for (const name of Object.keys(commands)) {
    const entry = commands[name];
    const run = typeof entry === 'function' ? entry : entry.run;
    global.helix.register_command(name, run, typeof entry === 'object' ? entry.doc : undefined);
  }
  for (const [name, run] of Object.entries(spec.events || {})) {
    global.helix.on(name, (...args) => run({}, ...args));
  }
  if (spec.exports && global.helix.export) global.helix.export(spec.exports);
  const toStubEl = (node) => {
    if (node == null) return node;
    if (typeof node === 'string') return { kind: 'text', children: node, opts: {} };
    if (Array.isArray(node)) return { kind: 'col', children: node.map(toStubEl), opts: { gap: 0 } };
    const base = { kind: node.type, opts: {} };
    if (node.type === 'text') {
      base.children = node.text;
      base.opts.style = node.style;
      return base;
    }
    if (node.type === 'scroll') {
      base.opts = { height: node.height, offset: node.offset };
      base.children = (node.children || []).map(toStubEl);
      return base;
    }
    if (node.children) base.children = node.children.map(toStubEl);
    return base;
  };
  const plugin = {
    state: spec.state || {},
    handles: {},
    config: () => (global.helix.get_config ? global.helix.get_config(spec.name) : {}) || {},
    prompt(opts) {
      global.__dialog = { kind: 'prompt', ...opts };
      return 1;
    },
    confirm(opts) {
      global.__dialog = { kind: 'confirm', ...opts };
      return 1;
    },
    openSurface(key, options) {
      const def = (spec.surfaces || {})[key];
      const state = options && options.state !== undefined ? options.state : plugin.state;
      const opts = Object.assign({}, (def && def.options) || {}, options || {});
      delete opts.state;
      const callbacks = Object.assign({}, opts, {
        render: () =>
          toStubEl(
            def.render(state, plugin, {
              width: opts.width,
              height: opts.height,
            }),
          ),
        onKey: (key) => {
          const out = def.onInput ? def.onInput(key, state) : 'pass';
          if (out && typeof out === 'object') {
            return out.outcome === 'pass' ? 'ignore' : out.outcome || 'handled';
          }
          return out === 'pass' ? 'ignore' : out;
        },
      });
      const id = def.kind === 'popup' ? global.helix.open_popup(callbacks) : 1;
      return id;
    },
    closeSurface(id) {
      if (global.helix.close_panel) global.helix.close_panel(id);
    },
    path: {
      join: (...a) => global.helix.path_join(...a),
      parent: (p) => global.helix.path_parent(p),
      name: (p) => global.helix.path_name(p),
    },
    cwd: () => (global.helix.cwd ? global.helix.cwd() : null),
    buffers: () => (global.helix.buffer && global.helix.buffer.list ? global.helix.buffer.list() : []),
    currentBuffer: () =>
      global.helix.buffer && global.helix.buffer.current ? global.helix.buffer.current() : null,
    diagnostics: () => (global.helix.diagnostics ? global.helix.diagnostics() : null),
    layout: () => (global.helix.layout ? global.helix.layout.get() : null),
    viewport: () => (global.helix.viewport ? global.helix.viewport() : [120, 40]),
    icons: {
      file: (n) => global.helix.icons.file(n),
      dir: (e) => global.helix.icons.dir(e),
      diagnostic: () => '',
    },
    echo: (t) => global.helix.echo(String(t ?? '')),
    openFile: (p, o) => global.helix.open_file && global.helix.open_file(p, o),
    closePanel: (id) => {
      if (global.helix.close_panel) global.helix.close_panel(id);
    },
    closePopup: (id) => {
      if (global.helix.close_popup) global.helix.close_popup(id);
    },
    focusEditor: () => {
      if (global.helix.pane && global.helix.pane.focus) global.helix.pane.focus(0);
    },
    pluginsDir: () => (global.helix.plugins_dir ? global.helix.plugins_dir() : null),
    commandArgs: () => (global.helix.command_args ? global.helix.command_args() : []),
    runCommand: (n, c) => global.helix.run_command && global.helix.run_command(n, c),
    textWidth: (t) =>
      global.helix.text && global.helix.text.width
        ? global.helix.text.width(t)
        : String(t).length,
    defer: (fn, ms) => (global.helix.defer ? global.helix.defer(fn, ms) : null),
    cancelDefer: (id) => {
      if (global.helix.cancel_defer) global.helix.cancel_defer(id);
    },
    fuzzy: {
      session: (items) => global.helix.fuzzy.session(items),
      run: (id, q, o) => global.helix.fuzzy.run(id, q, o),
      drop: (id) => global.helix.fuzzy.drop(id),
    },
    picker: {
      define: (name, config) => global.helix.picker.define(name, config),
      run: (name) => global.helix.picker.run(name),
    },
    keymapResolve: (scope, key) =>
      global.helix.keymap && global.helix.keymap.resolve
        ? global.helix.keymap.resolve(scope, key)
        : undefined,
    keymapHints: (scope) =>
      global.helix.keymap && global.helix.keymap.hints
        ? global.helix.keymap.hints(scope)
        : null,
    fs: {
      readDir: (d) => global.helix.read_dir(d),
      readTree: (r, o) => global.helix.read_tree(r, o),
      readFile: (p) => global.helix.read_file(p),
      writeFile: (p, c) => global.helix.write_file(p, c),
      mkdir: (p) => global.helix.mkdir_async(p),
      writePluginFile: (rel, text) => global.helix.write_plugin_file(rel, text),
    },
    process: {
      run: (c) => global.helix.run(c),
      runAsync: (c) => global.helix.run_async(c),
    },
  };
  return plugin;
};

const {
  window_rows, scroll_top, match_name, filter_rows, highlight_segments, flat_items,
  literal_hits, grep_groups, grep_rows,
  compile_filter, dsl_hit, match_tree, glob_to_regex, parse_git_status, git_letter, is_no_match,
  list_files,
  opened_marker, worst_severity, diag_hit, diag_mark, new_panel, G,
  target_panel, panel_for_path, close_panel,
  state_encode, state_decode, save_state, load_state, state_for_root,
  help_geometry, show_help, tree_action, prompt, confirm,
} = require('../plugin.js');
const api = { prompt, confirm };

/// Enter：焦点在 input 时核心把它路由给**节点**的 onKey（不到弹窗）
function press_enter(popup) {
  const find = (n) => {
    if (!n || typeof n !== "object") return null;
    if (n.kind === "input") return n;
    for (const c of Array.isArray(n.children) ? n.children : []) {
      const hit = find(c);
      if (hit) return hit;
    }
    return null;
  };
  const input = find(popup.render());
  const props = input && !Array.isArray(input.children) ? input.children : null;
  if (props && typeof props.onKey === "function") return props.onKey({ name: "Enter" });
  return popup.onKey({ name: "Enter" });
}

const rows = (n) => Array.from({ length: n }, (_, i) => ({ node: { path: 'p' + i }, depth: 0 }));

test('window_rows:按内容行号切片,idx 是内容坐标(不含屏幕偏移)', () => {
  const r = rows(10);
  assert.deepEqual(window_rows(r, 0, 3).map((x) => x.idx), [0, 1, 2]);
  assert.deepEqual(window_rows(r, 5, 3).map((x) => x.idx), [5, 6, 7]);
  // 到底了只给剩下的
  assert.deepEqual(window_rows(r, 8, 3).map((x) => x.idx), [8, 9]);
  // 空表 / 高度 0 不能炸
  assert.deepEqual(window_rows([], 0, 5), []);
  assert.deepEqual(window_rows(r, 0, 0), []);
  // 切出来的 row 就是原来那个对象(不能被复制,否则展开状态不同步)
  assert.equal(window_rows(r, 2, 1)[0].row, r[2]);
});

test('scroll_top:以光标为中心,夹在 [0, total-list_h]', () => {
  // 装得下 ⇒ 不滚
  assert.equal(scroll_top(0, 5, 10), 0);
  assert.equal(scroll_top(4, 5, 10), 0);
  // 顶部附近不滚(centered 为负)
  assert.equal(scroll_top(0, 100, 10), 0);
  assert.equal(scroll_top(3, 100, 10), 0);
  // 中间:光标大致居中
  assert.equal(scroll_top(15, 100, 10), 10);
  assert.equal(scroll_top(50, 100, 10), 45);
  // 底部:夹到最后 list_h 项
  assert.equal(scroll_top(99, 100, 10), 90);
  // 病态输入不炸
  assert.equal(scroll_top(0, 100, 0), 0);
});

test('窗口 + 滚动配合:光标永远落在可见窗口内', () => {
  const total = 37;
  const list_h = 6;
  const r = rows(total);
  for (const cursor of [0, 1, 5, 6, 7, 20, 33, 36]) {
    const top = scroll_top(cursor, total, list_h);
    const visible = window_rows(r, top, list_h).map((x) => x.idx);
    assert.ok(
      visible.includes(cursor),
      `光标 ${cursor} 应可见(top=${top}, 可见=${visible})`,
    );
    assert.equal(visible.length, Math.min(list_h, total - top), '窗口不能被撑破');
  }
});

// ============================ 搜索 / 过滤（P0）============================
//
// 为什么测这三个:`match_name`（匹配语义）、`filter_rows`（祖先保留 + 深度 + 树序）、
// `highlight_segments`（高亮分段）。渲染与按键路由归集成测试；这里钉住"算错一格就整棵树错位"
// 或"搜到了但缩进塌掉 / 祖先没了"这类纯逻辑错。

const n = (name, path, is_dir, children = null, expanded = false) => ({
  name, path, is_dir, expanded, children,
});

// /r
// ├─ src
// │  ├─ api
// │  │  └─ handler.rs
// │  └─ main.rs
// ├─ README.md
// └─ .git（空目录）
const fixture = () => n('r', '/r', true, [
  n('src', '/r/src', true, [
    n('api', '/r/src/api', true, [
      n('handler.rs', '/r/src/api/handler.rs', false),
    ]),
    n('main.rs', '/r/src/main.rs', false),
  ]),
  n('README.md', '/r/README.md', false),
  n('.git', '/r/.git', true, []),
], true);

const shape = (rows) => rows.map((r) => [r.node.name, r.depth]);

test('match_name:大小写不敏感的子序列,命中返回下标（贪心取最早）', () => {
  // "handler.rs": h0 a1 n2 d3 l4 e5 r6 .7 r8 s9
  assert.deepEqual(match_name('handler.rs', 'hrs'), [0, 6, 9]);
  assert.deepEqual(match_name('Handler.RS', 'hrs'), [0, 6, 9]);
  assert.deepEqual(match_name('abc', 'abc'), [0, 1, 2]);
  // 顺序不对 ⇒ 不命中（子序列不是"字符集合")
  assert.equal(match_name('abc', 'acb'), null);
  // 空查询不算命中（调用方在 query 为空时根本不走过滤路径）
  assert.equal(match_name('abc', ''), null);
});

test('filter_rows:命中节点的祖先全部保留,depth 保持真实层级', () => {
  const rows = filter_rows(fixture(), false, 'handler');
  assert.deepEqual(shape(rows), [['src', 0], ['api', 1], ['handler.rs', 2]]);
  // 祖先不高亮（hit=null），命中行给下标
  assert.equal(rows[0].hit, null);
  assert.equal(rows[1].hit, null);
  assert.deepEqual(rows[2].hit, [0, 1, 2, 3, 4, 5, 6]);
});

test('filter_rows:树序不减员 —— 多个命中按原顺序展开', () => {
  const rows = filter_rows(fixture(), false, 'rs');
  assert.deepEqual(shape(rows), [['src', 0], ['api', 1], ['handler.rs', 2], ['main.rs', 1]]);
});

test('filter_rows:隐藏目录跟随 show_hidden,不会靠搜索泄露 .git', () => {
  assert.deepEqual(filter_rows(fixture(), false, 'git'), []);
  assert.deepEqual(shape(filter_rows(fixture(), true, 'git')), [['.git', 0]]);
});

test('filter_rows:query 含 "/" 时按相对路径做子串匹配（不算自身,只钻内容）', () => {
  const rows = filter_rows(fixture(), false, 'src/api/');
  // src 与 api 都是"祖先行",真正命中只有 handler.rs
  assert.deepEqual(shape(rows), [['src', 0], ['api', 1], ['handler.rs', 2]]);
  assert.deepEqual(rows[2].hit, []); // 路径命中不高亮
});

test('filter_rows:空 query / 无命中都返回空表,不炸', () => {
  assert.deepEqual(filter_rows(fixture(), false, ''), []);
  assert.deepEqual(filter_rows(fixture(), false, 'zzzzzz'), []);
  assert.deepEqual(filter_rows(null, false, 'a'), []);
});

test('highlight_segments:连续命中合并成一段', () => {
  assert.deepEqual(highlight_segments('abc', [1]), [
    { text: 'a', hit: false }, { text: 'b', hit: true }, { text: 'c', hit: false },
  ]);
  assert.deepEqual(highlight_segments('abc', [0, 1]), [
    { text: 'ab', hit: true }, { text: 'c', hit: false },
  ]);
  // 无命中（含"仅祖先"与 tree 模式下的 undefined）→ 单段原文
  assert.deepEqual(highlight_segments('abc', []), [{ text: 'abc', hit: false }]);
  assert.deepEqual(highlight_segments('abc', undefined), [{ text: 'abc', hit: false }]);
  // 段拼回去必须与原名字逐字相等（高亮不能吞字/重复字）
  const segs = highlight_segments('handler.rs', match_name('handler.rs', 'hrs'));
  assert.equal(segs.map((s) => s.text).join(''), 'handler.rs');
});

// ============================ 全库索引（P1：rg --files + nucleo）============================
//
// 这三件事只能在这里钉：`flat_items` 的解析（CRLF/空行/根外路径）、全库行的**顺序来自 nucleo**
// 而不是树序、以及"同一 query 不重跑 nucleo"（`rows_for_view` 一次按键会被调好几次）。

test('flat_items:去空行/去 CR、按根算相对显示名,根外路径原样保留', () => {
  const raw = '/r/src/a.rs\r\n/r/b.rs\n\n  \n/other/x.rs\n';
  assert.deepEqual(flat_items(raw, '/r'), [
    { path: '/r/src/a.rs', rel: 'src/a.rs' },
    { path: '/r/b.rs', rel: 'b.rs' },
    { path: '/other/x.rs', rel: '/other/x.rs' }, // 不在根下：显示原路径（不猜）
  ]);
  assert.deepEqual(flat_items('', '/r'), []);
});

test('rows_for_view(全库):顺序来自 nucleo、会话只建一次、同一 query 不重跑、drop 释放', () => {
  const { rows_for_view, drop_flat } = require('../plugin.js');
  const calls = { session: 0, run: 0, drop: 0 };
  global.helix.fuzzy = {
    session: (items) => {
      calls.session++;
      assert.ok(items.every((i) => typeof i === 'string'), 'session 只收字符串');
      return 7;
    },
    // 故意让"后面的条目"排前面：断言顺序必须来自 nucleo，不是 items 顺序
    run: () => { calls.run++; return [{ index: 2, score: 9 }, { index: 0, score: 1 }]; },
    drop: (id) => { calls.drop++; assert.equal(id, 7); },
  };
  const panel = new_panel('/r');
  try {
    panel.root = '/r';
    panel.tree = fixture();
    panel.mode = 'find';
    panel.scope = 'all';
    panel.query = 'rs';
    panel.flat = {
      root: '/r',
      items: flat_items('/r/src/a.rs\n/r/b.rs\n/r/c.rs', '/r'),
      loading: false, error: null, sid: null, cache_key: null, cache_rows: [],
    };

    const rows1 = rows_for_view(panel);
    assert.deepEqual(rows1.map((r) => r.node.name), ['c.rs', 'src/a.rs'], '顺序 = nucleo 分数');
    assert.deepEqual(rows1[0].hit, match_name('c.rs', 'rs'), '全库行也要有高亮下标');
    assert.equal(rows1[0].depth, 0, '全库行是扁平的');

    rows_for_view(panel); // 第二次（同一个 query）⇒ 必须命中缓存
    assert.equal(calls.run, 1, '同一 query 不能重跑 nucleo');
    assert.equal(calls.session, 1, '会话只建一次');

    panel.query = 'c'; // 换 query ⇒ 重跑，但复用会话
    rows_for_view(panel);
    assert.equal(calls.run, 2);
    assert.equal(calls.session, 1);

    drop_flat(panel);
    assert.equal(calls.drop, 1, 'drop 要真的调 helix.fuzzy.drop');
    assert.equal(panel.flat, null);
  } finally {
    delete global.helix.fuzzy;
  }
});

test('rows_for_view:同一视图命中缓存，结构/隐藏开关变化后失效', () => {
  const { rows_for_view, make_tree } = require('../plugin.js');
  const panel = new_panel('/r');
  panel.tree = make_tree('/r', [
    { name: 'a', path: '/r/a', is_dir: false },
    { name: 'b', path: '/r/b', is_dir: false },
  ]);
  const first = rows_for_view(panel);
  assert.strictEqual(rows_for_view(panel), first, '同 key 应复用同一个数组');
  G.tree_version++;
  assert.notStrictEqual(rows_for_view(panel), first, '结构变化应重建');
  const second = rows_for_view(panel);
  G.show_hidden = !G.show_hidden;
  assert.notStrictEqual(rows_for_view(panel), second, '隐藏开关变化应重建');
  G.show_hidden = !G.show_hidden;
});

test('grep 防抖：连续输入取消上一个任务，到期只发一次 rg', () => {
  const { start_grep, cancel_grep_timer } = require('../plugin.js');
  const old = {
    defer: global.helix.defer,
    cancel: global.helix.cancel_defer,
    run_async: global.helix.run_async,
  };
  const timers = new Map();
  const cancelled = [];
  let nextId = 1;
  let runs = 0;
  global.helix.defer = (fn, ms) => {
    const id = nextId++;
    timers.set(id, { fn, ms });
    return id;
  };
  global.helix.cancel_defer = (id) => {
    cancelled.push(id);
    return timers.delete(id);
  };
  global.helix.run_async = () => {
    runs++;
    return new Promise(() => {}); // 永不兑现：只验证“发了一次”
  };
  try {
    const panel = new_panel('/r');
    panel.grep = { groups: [], loading: false, error: null, seq: 0 };
    panel.query = 'a';
    start_grep(panel);
    const first = panel.grep_timer;
    assert.equal(runs, 0, '未到期不应发 rg');
    assert.equal(timers.get(first).ms, 180);
    panel.query = 'ab';
    start_grep(panel);
    assert.deepEqual(cancelled, [first], '新输入应取消上一个任务');
    assert.equal(panel.grep_timer !== first, true);
    timers.get(panel.grep_timer).fn();
    assert.equal(runs, 1, '到期只发一次');
    assert.equal(panel.grep_timer, null, '执行后清掉任务 id');
    panel.grep = null;
    cancel_grep_timer(panel); // 无任务时也不该抛
  } finally {
    global.helix.defer = old.defer;
    global.helix.cancel_defer = old.cancel;
    global.helix.run_async = old.run_async;
  }
});

test('eager_load_once:大目录分批处理，不用一次递归冻住 UI', () => {
  const { eager_load_once, make_tree } = require('../plugin.js');
  const oldDefer = global.helix.defer;
  const oldReadDir = global.helix.read_dir;
  const timers = [];
  global.helix.defer = (fn) => {
    timers.push(fn);
    return timers.length;
  };
  global.helix.read_dir = () => [];
  try {
    const entries = [];
    for (let i = 0; i < 120; i++) {
      entries.push({ name: 'd' + i, path: '/r/d' + i, is_dir: true });
    }
    const panel = new_panel('/r');
    panel.tree = make_tree('/r', entries);
    eager_load_once(panel);
    assert.ok(timers.length > 0, '超过一批后应 defer 继续，而不是同步跑完');
    const before = panel.tree.children.filter((c) => c.children !== null).length;
    assert.ok(before < 120, `首帧只应加载一批,实得 ${before}`);

    for (let i = 0; i < 10 && timers.length; i++) {
      const batch = timers.splice(0);
      for (const fn of batch) fn();
    }
    assert.equal(timers.length, 0, '批次应终止');
    assert.ok(
      panel.tree.children.every((c) => c.children !== null),
      '最终所有目录都应补加载',
    );
  } finally {
    global.helix.defer = oldDefer;
    global.helix.read_dir = oldReadDir;
  }
});

test('rows_for_view(全库):空 query 给前 N 条且不高亮(还没输字,不是"全部命中")', () => {
  const { rows_for_view } = require('../plugin.js');
  const panel = new_panel('/r');
  try {
    panel.root = '/r';
    panel.tree = fixture();
    panel.mode = 'find';
    panel.scope = 'all';
    panel.query = '';
    panel.flat = {
      root: '/r',
      items: flat_items('/r/a.rs\n/r/b.rs', '/r'),
      loading: false, error: null, sid: null, cache_key: null, cache_rows: [],
    };
    const rows = rows_for_view(panel);
    assert.deepEqual(rows.map((r) => r.node.name), ['a.rs', 'b.rs']);
    assert.equal(rows[0].hit, null);
  } finally {
    // 无全局副作用
  }
});

// ============================ 内容搜索（P2：rg --json → 结果树）============================
//
// 这一段钉的是**解析**与**行形状**：`rg --json` 的 0 起始行号换算、事件类型过滤、
// 分组顺序、以及"文件行为父、命中行为子"的行形状（渲染与跳行都建立在它上面）。

test('literal_hits:每次字面出现都标上、大小写不敏感、重叠往后走', () => {
  assert.deepEqual(literal_hits('console.log(1)', 'console'), [0, 1, 2, 3, 4, 5, 6]);
  assert.deepEqual(literal_hits('Console.CONSOLE', 'console'), [0, 1, 2, 3, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14]);
  assert.deepEqual(literal_hits('aaaa', 'aa'), [0, 1, 2, 3]); // 匹配位置 0 与 2
  assert.equal(literal_hits('abc', 'zz'), null);
  assert.equal(literal_hits('abc', ''), null);
  assert.equal(literal_hits('', 'a'), null);
});

// rg --json 的一小段真实形状（begin/end/summary 与 match 混在一起；CRLF 行尾）
const rg_out = [
  '{"type":"begin","data":{"path":{"text":"/r/src/a.rs"}}}',
  '{"type":"match","data":{"path":{"text":"/r/src/a.rs"},"lines":{"text":"let console = 1;\\n"},"line_number":3,"submatches":[{"match":{"text":"console"},"start":4,"end":11}]}}',
  '{"type":"match","data":{"path":{"text":"/r/src/a.rs"},"lines":{"text":"console.log(2)\\r\\n"},"line_number":9}}',
  '{"type":"end","data":{"path":{"text":"/r/src/a.rs"}}}',
  '{"type":"match","data":{"path":{"text":"/r/b.rs"},"lines":{"text":"x console\\n"},"line_number":1}}',
  '{"type":"summary","data":{"elapsed_total":{"secs":0,"nanos":1}}}',
  '这不是 JSON（不该出现，但也不能弄死整个搜索）',
].join('\n');

test('grep_groups:按文件分组、行号换成 0 起始、只认 match 事件、CRLF 去掉', () => {
  const g = grep_groups(rg_out, '/r');
  assert.deepEqual(g.map((x) => x.rel), ['src/a.rs', 'b.rs']);
  assert.deepEqual(g[0].matches, [
    { line: 2, text: 'let console = 1;' },   // 3 → 2
    { line: 8, text: 'console.log(2)' },     // 9 → 8，且 \r\n 去掉
  ]);
  assert.deepEqual(g[1].matches, [{ line: 0, text: 'x console' }]);
});

test('grep_groups:单文件条数 / 总条数 / 总文件数都有上限(大仓库不炸)', () => {
  const g = grep_groups(rg_out, '/r', { files: 10, matches: 10, per_file: 1 });
  assert.deepEqual(g.map((x) => x.matches.length), [1, 1]);
  const only = grep_groups(rg_out, '/r', { files: 1, matches: 10, per_file: 5 });
  assert.equal(only.length, 1, '文件数上限生效');
  // 非 UTF-8 路径只有 bytes 形式 ⇒ 跳过（宁缺不编）
  const bytes_only = '{"type":"match","data":{"path":{"bytes":"/w=="},"lines":{"text":"x\\n"},"line_number":1}}';
  assert.deepEqual(grep_groups(bytes_only, '/r'), []);
  assert.deepEqual(grep_groups('', '/r'), []);
});

test('grep_rows:文件行为父(depth 0)、命中行为子(depth 1, 带 0 起始行号),折叠只留父行', () => {
  const { grep_rows } = require('../plugin.js');
  const panel = new_panel('/r');
  try {
    panel.mode = 'grep';
    panel.query = 'console';
    panel.grep = { groups: grep_groups(rg_out, '/r'), loading: false, error: null, seq: 1 };
    const rows = grep_rows(panel);
    assert.deepEqual(rows.map((r) => [r.depth, r.node.name]), [
      [0, 'src/a.rs'],
      [1, 'let console = 1;'],
      [1, 'console.log(2)'],
      [0, 'b.rs'],
      [1, 'x console'],
    ]);
    assert.equal(rows[0].node.line, undefined, '文件行没有行号（Enter 语义不同）');
    assert.equal(rows[1].node.line, 2, '行号必须 0 起始');
    assert.deepEqual(rows[1].hit, literal_hits('let console = 1;', 'console'));

    // 折叠第一个文件组 ⇒ 只剩父行（状态挂在 group 上）
    panel.grep.groups[0].expanded = false;
    assert.deepEqual(grep_rows(panel).map((r) => r.node.name), ['src/a.rs', 'b.rs', 'x console']);
  } finally {
    // 无全局副作用
  }
});

// ============================ 过滤表达式（P3：DSL + git 谓词）============================
//
// DSL 是"用户会直接看见"的东西：globs 的 `/` 语义（basename vs 相对路径）、`**/` 的零层、
// `!` 排除、`#` 谓词的口径。这些都是纯逻辑，全在这里钉。

test('glob_to_regex:`*` 不跨目录、`**` 跨、`**/` 含零层、`?` 单字符', () => {
  assert.ok(glob_to_regex('*.rs').test('a.rs'));
  assert.ok(!glob_to_regex('*.rs').test('src/a.rs'), '`*` 不跨 /');
  assert.ok(glob_to_regex('src/*.rs').test('src/a.rs'));
  assert.ok(!glob_to_regex('src/*.rs').test('src/x/a.rs'));
  assert.ok(glob_to_regex('src/**').test('src/x/y/a.rs'), '`**` 跨目录');
  assert.ok(glob_to_regex('src/**/a.rs').test('src/a.rs'), '`**/` 要能命中零层');
  assert.ok(glob_to_regex('src/**/a.rs').test('src/x/y/a.rs'));
  assert.ok(glob_to_regex('test_?.js').test('test_1.js'));
  assert.ok(!glob_to_regex('test_?.js').test('test_12.js'));
  assert.ok(glob_to_regex('a+b.rs').test('a+b.rs'), '正则元字符要当字面量');
  assert.ok(!glob_to_regex('a+b.rs').test('aab.rs'));
  assert.ok(glob_to_regex('*.RS').test('a.rs'), '大小写不敏感');
});

test('compile_filter:空表达式 → null;三种词形态 + `!` 排除', () => {
  assert.equal(compile_filter(''), null);
  assert.equal(compile_filter('   '), null);
  const f = compile_filter('*.rs !*.gen.rs #M src/**');
  assert.deepEqual(f.items.map((x) => x.kind), ['glob', 'glob', 'git', 'glob']);
  assert.deepEqual(f.items.map((x) => !!x.negate), [false, true, false, false]);
  assert.equal(f.items[0].path_mode, false, '不含 / 的 glob 比 basename');
  assert.equal(f.items[3].path_mode, true, '含 / 的 glob 比相对路径');
  assert.equal(f.items[2].code, 'M');
  // `!` 单独一个词 = 空词 ⇒ 没有任何有效词 ⇒ 当作"不过滤"
  assert.equal(compile_filter('!'), null);
});

test('dsl_hit:全部词命中才算、`!` 取反、子串走相对路径、`#` 看 git 表', () => {
  const node = (name, path) => ({ name, path, is_dir: false });
  const git = new Map([['/r/src/a.rs', 'M'], ['/r/b.rs', '?']]);

  const only_rs = compile_filter('*.rs');
  assert.equal(dsl_hit(only_rs, node('a.rs', '/r/src/a.rs'), 'src/a.rs', git), true);
  assert.equal(dsl_hit(only_rs, node('b.md', '/r/b.md'), 'b.md', git), false);

  const not_gen = compile_filter('*.rs !*.gen.rs');
  assert.equal(dsl_hit(not_gen, node('a.gen.rs', '/r/a.gen.rs'), 'a.gen.rs', git), false);
  assert.equal(dsl_hit(not_gen, node('a.rs', '/r/a.rs'), 'a.rs', git), true);

  const mod_only = compile_filter('#M');
  assert.equal(dsl_hit(mod_only, node('a.rs', '/r/src/a.rs'), 'src/a.rs', git), true);
  assert.equal(dsl_hit(mod_only, node('b.rs', '/r/b.rs'), 'b.rs', git), false, '? 不是 M');
  assert.equal(
    dsl_hit(mod_only, node('a.rs', '/r/src/a.rs'), 'src/a.rs', null),
    false,
    '没有 git 表时 # 谓词一律不命中（不能静默放行）',
  );

  const untracked = compile_filter('#?');
  assert.equal(dsl_hit(untracked, node('b.rs', '/r/b.rs'), 'b.rs', git), true);

  const nested = compile_filter('src/'); // 子串（无通配符）走相对路径
  assert.equal(dsl_hit(nested, node('a.rs', '/r/src/a.rs'), 'src/a.rs', null), true);
  assert.equal(dsl_hit(nested, node('a.rs', '/r/lib/a.rs'), 'lib/a.rs', null), false);

  const excl_git = compile_filter('!#M');
  assert.equal(dsl_hit(excl_git, node('a.rs', '/r/src/a.rs'), 'src/a.rs', git), false);
  assert.equal(dsl_hit(excl_git, node('b.rs', '/r/b.rs'), 'b.rs', git), true);
});

test('match_tree:通用过滤遍历（祖先保留 / depth / 隐藏文件）—— filter_rows 现在是它的特例', () => {
  const rows = match_tree(fixture(), false, (node, rel) =>
    node.name.indexOf('handler') >= 0 ? [] : null,
  );
  assert.deepEqual(rows.map((r) => [r.node.name, r.depth]), [
    ['src', 0], ['api', 1], ['handler.rs', 2],
  ]);
  assert.equal(rows[0].hit, null, '祖先行不高亮');
  assert.deepEqual(rows[2].hit, []);
  // 隐藏文件仍受 show_hidden 管（DSL 不该绕开它）
  assert.deepEqual(match_tree(fixture(), false, (n) => (n.name === '.git' ? [] : null)), []);
  assert.equal(match_tree(fixture(), true, (n) => (n.name === '.git' ? [] : null)).length, 1);
});

test('parse_git_status:XY→单字母、重命名占两段、路径原样保留(空格/中文)、0 起始行号无关', () => {
  // 真实 -z 形状：`XY path\0`；重命名是 `R  new\0old\0`
  const out = [' M src/a.rs', '?? b.md', 'A  c.rs', 'D  gone.rs', 'R  new name.rs', 'old', ''].join('\0');
  const map = parse_git_status(out, '/r');
  assert.deepEqual(
    [...map.entries()].sort(),
    [
      ['/r/b.md', '?'],
      ['/r/c.rs', 'A'],
      ['/r/gone.rs', 'D'],
      ['/r/new name.rs', 'R'],
      ['/r/src/a.rs', 'M'],
    ],
    '重命名的原路径不能被当成本次条目',
  );
  assert.equal(git_letter(' ', 'M'), 'M');
  assert.equal(git_letter('?', '?'), '?');
  assert.equal(git_letter('A', ' '), 'A');
  assert.equal(git_letter('R', ' '), 'R');
  assert.equal(git_letter('M', 'M'), 'M');
  assert.deepEqual(parse_git_status('', '/r'), new Map());
});

// ============================ 行尾标记（③ 多打开标记）============================
test('opened_marker:● 当前 / · 已打开非当前 / null 未打开', () => {
  const opened = new Set(['/r/a.rs', '/r/b.rs']);
  assert.deepEqual(opened_marker('/r/a.rs', '/r/a.rs', opened), { ch: '●', style: 'ui.text.focus' });
  assert.deepEqual(opened_marker('/r/b.rs', '/r/a.rs', opened), { ch: '·', style: 'ui.virtual' });
  assert.equal(opened_marker('/r/c.rs', '/r/a.rs', opened), null);
  // 没有 path / 还没播种（opened=null）都不能炸
  assert.equal(opened_marker(null, '/r/a.rs', opened), null);
  assert.deepEqual(opened_marker('/r/a.rs', '/r/a.rs', null), { ch: '●', style: 'ui.text.focus' });
  assert.equal(opened_marker('/r/b.rs', '/r/a.rs', null), null);
  // S.current 只在 buffer-open 更新 ⇒ 关掉当前 buffer 后它陈旧：
  // 已不在 opened 集合里就不该再画任何标记（否则给已关闭的文件留一个假 ●）
  assert.equal(opened_marker('/r/a.rs', '/r/a.rs', new Set(['/r/b.rs'])), null);
});

// ============================ 诊断标记 / #E #W 谓词（②）============================
//
// 核心给的 `severity` 是**字符串**（"error"/"warning"/"info"/"hint"）—— 这点很容易写错成数字，
// 所以单独钉住；谓词的语义也钉住（`#W` = warning **或更严重**）。

test('worst_severity:取最严重的字符串级别,未知/空数组 → null', () => {
  assert.equal(worst_severity([{ severity: 'hint' }, { severity: 'error' }]), 'error');
  assert.equal(worst_severity([{ severity: 'info' }, { severity: 'warning' }]), 'warning');
  assert.equal(worst_severity([{ severity: 'ERROR' }]), 'error', '大小写不敏感');
  assert.equal(worst_severity([{ severity: 1 }]), null, '数字级别不算（核心给的是字符串）');
  assert.equal(worst_severity([{ severity: null }, {}]), null);
  assert.equal(worst_severity([]), null);
  assert.equal(worst_severity(null), null);
});

test('diag_hit:#E 精确 / #W 含更严重 / #H 任意级别 / 空条目一律不命中', () => {
  const err = { severity: 'error', count: 1 };
  const warn = { severity: 'warning', count: 2 };
  const info = { severity: 'info', count: 1 };
  assert.equal(diag_hit(err, 'E'), true);
  assert.equal(diag_hit(warn, 'E'), false, '#E 只认 error');
  assert.equal(diag_hit(warn, 'W'), true);
  assert.equal(diag_hit(err, 'W'), true, '#W = warning 或更严重');
  assert.equal(diag_hit(info, 'W'), false);
  assert.equal(diag_hit(info, 'I'), true);
  assert.equal(diag_hit(info, 'H'), true);
  assert.equal(diag_hit(null, 'H'), false, '没有诊断信息 ≠ 命中');
  assert.equal(diag_hit(err, 'X'), false, '未知谓词字母不命中（不静默放行）');
});

test('diag_mark:最严重级别 → 单字母 + 主题 scope', () => {
  const saved = G.diag;
  try {
    G.diag = new Map([
      ['/r/e.rs', { severity: 'error', count: 3 }],
      ['/r/w.rs', { severity: 'warning', count: 1 }],
      ['/r/i.rs', { severity: 'info', count: 1 }],
      ['/r/h.rs', { severity: 'hint', count: 1 }],
    ]);
    assert.deepEqual(diag_mark('/r/e.rs'), { ch: 'E', style: 'error' });
    assert.deepEqual(diag_mark('/r/w.rs'), { ch: 'W', style: 'warning' });
    assert.deepEqual(diag_mark('/r/i.rs'), { ch: 'i', style: 'ui.virtual' });
    assert.deepEqual(diag_mark('/r/h.rs'), { ch: 'h', style: 'ui.virtual' });
    assert.equal(diag_mark('/r/none.rs'), null);
    G.diag = null;
    assert.equal(diag_mark('/r/e.rs'), null, '没播种也不能炸');
  } finally {
    G.diag = saved;
  }
});

test('编译期：#E/#W 是 diag 谓词、#M/#? 仍是 git 谓词,且 dsl_hit 能按诊断过滤', () => {
  const f = compile_filter('#E #W !#H');
  assert.deepEqual(f.items.map((x) => [x.kind, x.code, !!x.negate]), [
    ['diag', 'E', false],
    ['diag', 'W', false],
    ['diag', 'H', true],
  ]);
  const node = (name, path) => ({ name, path, is_dir: false });
  const diag = new Map([['/r/e.rs', { severity: 'warning', count: 1 }], ['/r/x.rs', { severity: 'error', count: 1 }]]);
  assert.equal(dsl_hit(compile_filter('#E'), node('x.rs', '/r/x.rs'), 'x.rs', null, diag), true);
  assert.equal(dsl_hit(compile_filter('#E'), node('e.rs', '/r/e.rs'), 'e.rs', null, diag), false);
  assert.equal(dsl_hit(compile_filter('#W'), node('e.rs', '/r/e.rs'), 'e.rs', null, diag), true);
  assert.equal(dsl_hit(compile_filter('#E'), node('x.rs', '/r/x.rs'), 'x.rs', null, null), false);
  // git 谓词没被误当成诊断谓词
  assert.equal(compile_filter('#M').items[0].kind, 'git');
});

// ============================ 双实例（第 4 步：注册表 / 目标解析 / 隔离）============================
//
// 这一段钉三件事：① `target_panel()` 的优先级阶梯；② `panel_for_path()` 按 root 归属；
// ③ 两个实例的状态**物理隔离**（各自的 tree/mode/query/索引互不可见）。

/** 临时把 G 的面板表换掉（用完还原） */
function with_panels(panels, active, fn) {
  const saved = { panels: G.panels, active: G.active };
  try {
    G.panels = new Map(panels.map((p, i) => [i + 1, p]));
    G.active = active;
    return fn();
  } finally {
    G.panels = saved.panels;
    G.active = saved.active;
  }
}

test('target_panel 阶梯：active 优先 → 只剩一个 → null', () => {
  const a = new_panel('/a');
  const b = new_panel('/b');
  const single = new_panel('/s');
  with_panels([a, b], 2, () => assert.equal(target_panel(), b, 'active 优先'));
  with_panels([a, b], null, () => assert.equal(target_panel(), null, '两个但没 active ⇒ 无法判定'));
  with_panels([single], null, () => assert.equal(target_panel(), single, '只剩一个就是它'));
  with_panels([], 99, () => assert.equal(target_panel(), null, 'active 指向已关闭的 id ⇒ null'));
});

test('panel_for_path：root 是祖先才算；不在任何 root 下 → null', () => {
  const a = new_panel('/a');
  const b = new_panel('/b');
  with_panels([a, b], 1, () => {
    assert.equal(panel_for_path('/a/src/x.rs'), a);
    assert.equal(panel_for_path('/b/y.rs'), b);
    assert.equal(panel_for_path('/a'), a, 'root 本身也算');
    assert.equal(panel_for_path('/c/z.rs'), null);
    assert.equal(panel_for_path(null), null);
  });
});

test('双实例隔离：rows/索引/模式各归各，drop 一个不动另一个', () => {
  const { rows_for_view, drop_flat } = require('../plugin.js');
  const a = new_panel('/r');
  const b = new_panel('/r');
  a.tree = fixture();
  b.tree = fixture();
  a.mode = 'find';
  a.query = 'readme';
  b.mode = 'tree';

  const rows_a = rows_for_view(a);
  const rows_b = rows_for_view(b);
  assert.deepEqual(rows_a.map((r) => r.node.name), ['README.md'], 'A 被过滤（fixture 里是大写）');
  assert.deepEqual(rows_b.map((r) => r.node.name), ['src', 'README.md'], 'B 不受 A 的 query 影响');

  // 索引/会话也是每实例一份
  const calls = { drop: 0 };
  global.helix.fuzzy = { session: () => 1, run: () => [], drop: () => { calls.drop++; } };
  try {
    a.flat = { root: '/r', items: [], loading: false, error: null, sid: 7, cache_key: null, cache_rows: [] };
    b.flat = { root: '/r', items: [], loading: false, error: null, sid: 8, cache_key: null, cache_rows: [] };
    drop_flat(a);
    assert.equal(calls.drop, 1, '只释放 A 的会话');
    assert.equal(a.flat, null);
    assert.ok(b.flat, 'B 的索引不能被 A 的关闭带走');
  } finally {
    delete global.helix.fuzzy;
  }
});

// ============================ 持久化 v2（第 5 步）============================
//
// v2 按 **root** 一条（与"哪个面板"解耦：下次开机按 root 匹配回来）。
// 这里钉：往返、v1 迁移、坏文件降级、按 root 去重、条数/展开数封顶 —— 都是纯逻辑。

test('state v2：往返 + 按 root 去重（后者胜）+ 条数封顶', () => {
  const raw = state_encode(
    [
      { root: '/a', filter: '*.rs', expanded: ['/a/src'] },
      { root: '/b', filter: '', expanded: [] },
      { root: '/a', filter: '*.md', expanded: ['/a/docs'] }, // 同 root 后者胜
    ],
    2,
  );
  const parsed = JSON.parse(raw);
  assert.equal(parsed.version, 2, '写的是 v2');
  assert.deepEqual(
    parsed.panels.map((p) => [p.root, p.filter]),
    [['/a', '*.md'], ['/b', '']],
    '去重 + 保持首次出现顺序',
  );
  assert.deepEqual(state_decode(raw).map((p) => p.root), ['/a', '/b'], '往返一致');

  // 条数封顶
  const many = state_encode(
    Array.from({ length: 5 }, (_, i) => ({ root: '/p' + i, filter: '', expanded: [] })),
    2,
  );
  assert.equal(JSON.parse(many).panels.length, 2, 'max 条封顶');

  // 展开目录封顶（200/条）
  const fat = state_encode([{ root: '/a', filter: '', expanded: Array.from({ length: 500 }, (_, i) => '/a/' + i) }], 2);
  assert.equal(JSON.parse(fat).panels[0].expanded.length, 200);
});

test('state v1 迁移：老文件（单面板）读成一条,不白丢', () => {
  const v1 = JSON.stringify({ version: 1, root: '/old', filter: '*.rs', expanded: ['/old/src'] });
  assert.deepEqual(state_decode(v1), [{ root: '/old', filter: '*.rs', expanded: ['/old/src'] }]);
  // 没有 version 字段但有 root：同样按 v1 处理
  assert.deepEqual(state_decode(JSON.stringify({ root: '/x', expanded: [] })), [
    { root: '/x', filter: '', expanded: [] },
  ]);
});

test('state_decode：坏文件/空文件/形状不对一律空表（读盘路径不能崩）', () => {
  assert.deepEqual(state_decode(''), []);
  assert.deepEqual(state_decode('{not json'), []);
  assert.deepEqual(state_decode('null'), []);
  assert.deepEqual(state_decode('[]'), []);
  assert.deepEqual(state_decode(JSON.stringify({ version: 2, panels: 'nope' })), []);
  assert.deepEqual(state_decode(JSON.stringify({ version: 2, panels: [{ root: '' }, { nope: 1 }] })), []);
});

test('save_state / load_state：写**全部**实例,按 root 能取回；关到空不抹记忆', () => {
  const saved = { panels: G.panels, active: G.active };
  const savedFile = global.__state_file;
  try {
    const a = new_panel('/a');
    const b = new_panel('/b');
    a.tree = fixture();
    b.tree = fixture();
    a.filter = '*.rs';
    G.panels = new Map([[1, a], [2, b]]);
    G.active = 2;

    save_state();
    const decoded = state_decode(global.__state_file);
    assert.deepEqual(decoded.map((e) => [e.root, e.filter]), [['/a', '*.rs'], ['/b', '']], '两个实例都写进去了');
    assert.deepEqual(state_for_root('/a'), decoded[0], '按 root 取回');
    assert.equal(state_for_root('/nope'), null);

    // 关到空（注册表为空）时**不要**用空表覆盖旧文件
    G.panels = new Map();
    save_state();
    assert.deepEqual(state_decode(global.__state_file).map((e) => e.root), ['/a', '/b'], '关到空不抹记忆');
  } finally {
    G.panels = saved.panels;
    G.active = saved.active;
    global.__state_file = savedFile;
  }
});

test('load_state：没有文件（首次运行）⇒ 空表,不炸', () => {
  const savedFile = global.__state_file;
  try {
    global.__state_file = undefined;
    assert.deepEqual(load_state(), []);
  } finally {
    global.__state_file = savedFile;
  }
});

// ============================ 关闭后的注册表（回归）============================
//
// 曾经的真 bug：`close_panel` 先把 `panel.id = null` 再 `G.panels.delete(panel.id)`
// ⇒ 删的是 `null` 键，真条目留在注册表里 ⇒ `toggle_panel()` 永远走"关"分支，
// 面板**再也打不开**，而且状态栏一句提示都没有。

test('close_panel：注册表与 active 都清干净（先置空 id 会泄漏）', () => {
  const a = new_panel('/a');
  a.id = 11;
  a.tree = fixture();
  const saved = { panels: G.panels, active: G.active };
  const savedClose = global.helix.close_panel;
  const closed = [];
  global.helix.close_panel = (id) => closed.push(id);
  try {
    G.panels = new Map([[11, a]]);
    G.active = 11;
    close_panel();
    assert.deepEqual(closed, [11], '必须真的调 helix.close_panel(实例 id)');
    assert.equal(G.panels.size, 0, '注册表要清空，否则 toggle 永远走"关"分支');
    assert.equal(G.active, null, 'active 也要清（否则目标解析指向死面板）');
    assert.equal(target_panel(), null, '关掉后不该再有目标实例');
    assert.equal(a.id, null, '实例自己的 id 也要置空');
  } finally {
    G.panels = saved.panels;
    G.active = saved.active;
    global.helix.close_panel = savedClose;
  }
});

test('close_panel：关掉两个中的一个，另一个仍可被解析', () => {
  const a = new_panel('/a');
  const b = new_panel('/b');
  a.id = 21;
  b.id = 22;
  a.tree = fixture();
  b.tree = fixture();
  const saved = { panels: G.panels, active: G.active };
  const savedClose = global.helix.close_panel;
  global.helix.close_panel = () => {};
  try {
    G.panels = new Map([[21, a], [22, b]]);
    G.active = 22;
    close_panel(b);
    assert.deepEqual([...G.panels.keys()], [21], '只该删掉 b');
    assert.equal(G.active, null, 'b 是 active ⇒ active 清零');
    assert.equal(target_panel(), a, '只剩 a ⇒ 目标解析落在 a');
  } finally {
    G.panels = saved.panels;
    G.active = saved.active;
    global.helix.close_panel = savedClose;
  }
});

// ============================ 「rg 没找到」vs「rg 不存在」（回归）============================
//
// `run_async` 的失败消息是 `exit <code>: <stderr>`。**只有 exit 1** 才是"没匹配"。
// 曾经写成 `/^exit 1/` —— 前缀匹配会连带命中 `exit 127`（没装 rg 的机器）⇒ 被当成"没有匹配"，
// 于是全库列表静默返回空表、降级到 read_tree 的分支根本不走
// （2026-11-04 CI 实测：GitHub runner 上没有 rg，三个用例一起红）。

test('is_no_match：只认 exit 1，不认 exit 127/2/10', () => {
  const err = (m) => ({ message: m });
  assert.equal(is_no_match(err('exit 1: ')), true, 'rg 没匹配');
  assert.equal(is_no_match(err('exit 1')), true);
  assert.equal(is_no_match({ message: 'exit 127: spawn rg ENOENT' }), false, '没装 rg 不是"没匹配"');
  assert.equal(is_no_match({ message: 'exit 2: regex parse error' }), false, '参数错也不是');
  assert.equal(is_no_match({ message: 'exit 10: x' }), false, '前缀相同但码不同');
  assert.equal(is_no_match(null), false);
  assert.equal(is_no_match(new Error('boom')), false);
});

test('list_files：rg 不存在（exit 127）⇒ 降级 read_tree；exit 1（真没匹配）⇒ 空表且不降级', async () => {
  const saved = {
    run_async: global.helix.run_async,
    read_tree: global.helix.read_tree,
    echo: global.helix.echo,
  };
  let readTreeCalls = 0;
  const stubReadTree = () =>
    Promise.resolve([
      { name: 'a.rs', is_dir: false, path: '/r/a.rs' },
      { name: 'b.rs', is_dir: false, path: '/r/src/b.rs' },
      { name: 'src', is_dir: true, path: '/r/src' },
    ]);
  try {
    global.helix.echo = () => {};

    // ① 没装 rg：降级到 read_tree（目录被过滤掉、显示名按根算相对路径）
    global.helix.run_async = () => Promise.reject(new Error('exit 127: spawn rg ENOENT'));
    global.helix.read_tree = () => {
      readTreeCalls++;
      return stubReadTree();
    };
    const items = await list_files('/r');
    assert.equal(readTreeCalls, 1, 'exit 127 必须触发降级');
    assert.deepEqual(items.map((i) => i.rel), ['a.rs', 'src/b.rs'], '只留文件、rel 相对根');

    // ② 真的没匹配（exit 1）：空表，**不**降级（否则每次空搜索都白跑一遍目录树）
    readTreeCalls = 0;
    global.helix.run_async = () => Promise.reject(new Error('exit 1: '));
    const none = await list_files('/r');
    assert.deepEqual(none, []);
    assert.equal(readTreeCalls, 0, 'exit 1 不该降级');
  } finally {
    Object.assign(global.helix, saved);
  }
});

// ─────────────────── 帮助弹窗的自适应尺寸（`?`） ───────────────────
// 由来（实测）：固定 20 行时 30 条键位会**静默截断**（`q 关闭面板` 那行看不到）。
// 现在尺寸按视口算：不超视口、放不下就滚动。
test('help_geometry:大终端一次显示完，不滚动', () => {
  const { help_geometry } = require('../plugin.js');
  const g = help_geometry(30, 40, 120, 40, 30);
  assert.equal(g.need_scroll, false, '40 行终端装得下 30 条');
  assert.equal(g.body_h, 30);
  assert.equal(g.height, 33, '内容 + 标题 + footer + 边框');
  assert.ok(g.width <= 116, `宽度不该超过视口: ${g.width}`);
});

test('help_geometry:小终端改成滚动，且弹窗不超出视口', () => {
  const { help_geometry } = require('../plugin.js');
  const g = help_geometry(30, 40, 80, 20, 30);
  assert.equal(g.need_scroll, true, '20 行终端装不下 30 条 ⇒ 必须滚动');
  assert.ok(g.height <= 20, `高度必须 ≤ 视口: ${g.height}`);
  assert.ok(g.body_h >= 3, `内容区至少 3 行: ${g.body_h}`);
  assert.ok(g.width <= 76, `宽度必须 ≤ 视口-4: ${g.width}`);
});

test('help_geometry:极窄视口也不返回 0/负数，内容区保底 3 行', () => {
  const { help_geometry } = require('../plugin.js');
  const g = help_geometry(30, 200, 10, 6, 30);
  assert.ok(g.width >= 20, `宽度下限 20: ${g.width}`);
  assert.ok(g.body_h >= 3, `内容区保底: ${g.body_h}`);
  assert.equal(g.need_scroll, true);
});

// ─────────────── `?` 帮助弹窗的**接线**（不只是 help_geometry 的数学） ───────────────
// 与其它弹层同一套做法：拿桩截到的 `global.__popup` 检查尺寸，并**真调 render()**
// 检查内容结构（放得下用 col、放不下套 scroll）。上面三条只测纯函数，覆盖不到接线。
const HELPER_LINES = Array.from({ length: 30 }, (_, i) => `k${i}  说明${i}`);

test('? 的派发：按键 → "help" 动作（声明式作用域表）', () => {
  assert.equal(tree_action({ name: '?', ctrl: false, alt: false }), 'help');
  assert.equal(tree_action({ name: 'q', ctrl: false, alt: false }), 'close');
  // 未声明的键不产生动作（⇒ handle_key_with 会 return "ignore" 穿透给编辑器）
  assert.equal(tree_action({ name: 'z', ctrl: false, alt: false }), null);
});

test('? 弹窗接线：大终端（120×40）按内容撑开，不套 scroll', () => {
  global.__viewport = [120, 40];
  global.__hints = () => HELPER_LINES.join('\n');
  const widest = HELPER_LINES.reduce((m, l) => Math.max(m, helix.text.width(l)), 24);
  const geo = help_geometry(HELPER_LINES.length, widest, 120, 40, helix.text.width('filetree 键位（[plugins.filetree.keys] 可改）'));
  show_help();
  assert.ok(global.__popup, '应打开弹窗');
  assert.equal(global.__popup.width, geo.width, '宽度走 help_geometry');
  assert.equal(global.__popup.height, geo.height, '高度走 help_geometry');
  const tree = global.__popup.render();
  const kinds = tree.children.map((c) => c.kind);
  assert.equal(kinds[0], 'text', '第一行是标题');
  assert.equal(kinds[kinds.length - 1], 'text', '最后一行是 footer');
  assert.ok(!kinds.includes('scroll'), '放得下不该套 scroll');
  assert.equal(tree.children.length, 1 + HELPER_LINES.length + 1, '标题 + 30 条 + footer');
});

test('? 弹窗接线：小终端（80×20）改滚动，且 footer 提示 j/k', () => {
  global.__viewport = [80, 20];
  global.__hints = () => HELPER_LINES.join('\n');
  const widest = HELPER_LINES.reduce((m, l) => Math.max(m, helix.text.width(l)), 24);
  const geo = help_geometry(HELPER_LINES.length, widest, 80, 20, helix.text.width('filetree 键位（[plugins.filetree.keys] 可改）'));
  show_help();
  assert.ok(global.__popup.height <= 20, `弹窗不得超高: ${global.__popup.height}`);
  const tree = global.__popup.render();
  const scroll = tree.children.find((c) => c.kind === 'scroll');
  assert.ok(scroll, '放不下时必须套 scroll（不再静默丢行）');
  assert.equal(scroll.opts.height, geo.body_h, '滚动窗口高度 = 内容区高度');
  assert.equal(scroll.children.length, HELPER_LINES.length, '滚动容器里放**全部**行');
  const footer = tree.children[tree.children.length - 1].children;
  assert.ok(String(footer).includes('j/k'), `footer 要提示可滚动: ${footer}`);
});

test('? 弹窗接线：j/k/g/G 真的改滚动偏移，且夹在范围内', () => {
  global.__viewport = [80, 20];
  global.__hints = () => HELPER_LINES.join('\n');
  show_help();
  const tail = () => {
    const tree = global.__popup.render();
    return tree.children.find((c) => c.kind === 'scroll').opts.offset;
  };
  const maxoff =
    HELPER_LINES.length -
    help_geometry(
      HELPER_LINES.length,
      HELPER_LINES.reduce((m, l) => Math.max(m, helix.text.width(l)), 24),
      80,
      20,
      helix.text.width('filetree 键位（[plugins.filetree.keys] 可改）'),
    ).body_h;
  assert.equal(tail(), 0, '初始偏移 0');
  for (let i = 0; i < 100; i++) global.__popup.onKey({ name: 'j' });
  assert.equal(tail(), maxoff, `j 到底后夹在 ${maxoff}`);
  global.__popup.onKey({ name: 'k' });
  assert.equal(tail(), maxoff - 1, 'k 回来一行');
  global.__popup.onKey({ name: 'g' });
  assert.equal(tail(), 0, 'g 到顶');
  global.__popup.onKey({ name: 'G' });
  assert.equal(tail(), maxoff, 'G 到底');
  assert.equal(global.__popup.onKey({ name: 'Esc' }), 'close', 'Esc 关闭');
});

test('? 弹窗接线：没有 helix.keymap.hints（旧二进制）也有可读内容，不崩', () => {
  global.__viewport = [120, 40];
  global.__hints = null; // hints 返回 null
  show_help();
  const tree = global.__popup.render();
  const body = String(tree.children[1].children);
  assert.ok(body.includes('helix.keymap.hints'), `要给出降级提示: ${body}`);
});

test('? 弹窗接线：无视口信息（0×0）也不炸，尺寸退回保守默认', () => {
  global.__viewport = [0, 0];
  global.__hints = () => HELPER_LINES.join('\n');
  show_help();
  assert.ok(global.__popup.width >= 20 && global.__popup.height >= 3, JSON.stringify(global.__popup));
  assert.ok(global.__popup.render().children.length > 0);
});

// 之后别的用例不该受这份全局状态影响
test('? 帮助用例的全局桩复位（顺序无关）', () => {
  global.__viewport = [120, 40];
  global.__hints = null;
  assert.equal(global.__viewport[0], 120);
});

// ─────────────── 输入/确认弹窗：委托核心 `helix.dialog.*` ───────────────
// 由来：这两处曾经自己拼字符（只能追加/退格），天花板写在文件头——"不支持粘贴/IME"。
// 现在渲染、输入（光标/方向键/粘贴/IME）、Esc/Enter 都在核心里，插件只给标题与回调。
test('prompt 委托给 SDK plugin.prompt（初值/回调原样传下去）', () => {
  let got = null;
  api.prompt('重命名 a.rs', 'a.rs', (v) => {
    got = v;
  });
  assert.equal(global.__dialog.kind, 'prompt');
  assert.equal(global.__dialog.title, '重命名 a.rs');
  assert.equal(global.__dialog.value, 'a.rs', '初值透传');
  global.__dialog.onSubmit('b.rs');
  assert.equal(got, 'b.rs', '核心提交时把值交回插件');
});

test('confirm 委托给 SDK plugin.confirm', () => {
  let ok = false;
  api.confirm('删除 /tmp/x ?', () => {
    ok = true;
  });
  assert.equal(global.__dialog.kind, 'confirm');
  assert.equal(global.__dialog.message, '删除 /tmp/x ?');
  global.__dialog.onConfirm();
  assert.equal(ok, true);
});


test('safe_child_name:只接受单段名字(拒绝 . / .. / 分隔符 / 盘符)', () => {
  const { safe_child_name } = require('../plugin.js');
  assert.equal(safe_child_name(' a.rs '), 'a.rs');
  for (const bad of ['', '.', '..', 'a/b', 'a\\b', 'C:foo', '/abs']) {
    assert.throws(() => safe_child_name(bad), /名字/);
  }
});
