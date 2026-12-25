// statusline node 级测试 —— 配置面(段名/位置/模式块)的纯 JS 行为。
// 运行:node --test plugins/statusline/tests/statusline.test.js
// 原理:插件不是 CommonJS 模块(顶层直接跑),所以在 require 之前注入最小 `global.helix` 桩,
//      从 `definePlugin({ templates: { statusline } })` 拿到模板,再拿自造 ctx 直接调它。
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const { createDefinePlugin } = require('../../tools/test_host.js');

const PLUGIN = path.join(__dirname, '..', 'plugin.js');
const MANIFEST = require('../plugin.json');
const DEFAULTS = Object.fromEntries(
  Object.entries(MANIFEST.contributes.settings).map(([k, v]) => [k, v.default]),
);

// 一份"每个字段都非默认"的 ctx:断言里出现某个值,必定来自它(不是恰好等于默认值)
function ctx() {
  return {
    path: '/tmp/a.rs',
    mode: 'insert',
    cursor: { row: 3, col: 7 }, // ⇒ 4:8 / 4%
    total_lines: 100,
    diagnostics_error: 2,
    diagnostics_warning: 1,
    window_mode: false,
    active_leaf_type: 'editor',
    active_leaf_path: null,
    modified: false,
    selections: 1,
    selections_primary: 0,
    read_only: false,
    encoding: 'utf-8',
    line_ending: 'LF',
    register: null,
    primary_selection_length: 1,
    indent_style: '4 spaces',
    file_type: 'rust',
    cwd: 'proj',
    code_action_hint: false,
    workspace_diagnostics_error: 0,
    workspace_diagnostics_warning: 0,
    workspace_diagnostics_info: 0,
    workspace_diagnostics_hint: 0,
    spinner: null,
    debug: null,
    git_branch: null,
    input_badges: '',
    proc_stats: null,
    config_revision: 1,
    theme_revision: 1,
  };
}

// helix 最小桩。styles 为 null 时模拟"拿不到颜色"(无 theme 源)的情形。
// segments: 外部段的桩(段名 → 函数)。未注册的段名照**核心的真实语义**抛一个**字符串**
// (不是 Error 对象) —— 插件靠 catch 区分"拼错"与"本帧没内容"。
function load(cfg, styles, segments, opts) {
  const o = opts || {};
  const cfgData = Object.assign({}, DEFAULTS, cfg || {});
  const captured = {
    render: null,
    opts: null,
    theme: {},
    schema: null,
    logs: [],
    cfg: cfgData,
    counts: {
      config: 0,
      iconsFile: 0,
      iconsDiag: 0,
      iconsSys: 0,
      inputBadges: 0,
      procStats: 0,
      readFile: 0,
      runAsync: 0,
      permissions: 0,
    },
  };
  global.helix = {
    plugin() {},
    define_config(name, schema) {
      captured.schema = { name, schema };
    },
    get_config() {
      captured.counts.config++;
      return Object.assign({}, cfgData);
    },
    revision: () => o.revision || { config: 1, theme: 1, frecency: 1, panes: 1 },
    on() {},
    log(msg) {
      captured.logs.push(msg);
    },
    input_badges() {
      captured.counts.inputBadges++;
      return o.badges || '';
    },
    ...(o.layout === undefined
      ? {}
      : { layout: { get: () => o.layout } }),
    ...(o.dap === undefined ? {} : { dap: o.dap }),
    proc_stats() {
      captured.counts.procStats++;
      return o.procStats ? o.procStats() : undefined;
    },
    permissions() {
      captured.counts.permissions++;
      return o.permissions || { process: false };
    },
    read_file(path) {
      captured.counts.readFile++;
      if (o.readFile) return o.readFile(path);
      throw 'read_file: no such file ' + path;
    },
    icons: {
      sys: (k) => {
        captured.counts.iconsSys++;
        return o.sysIcons ? o.sysIcons[k] || '' : '';
      },
      mode: (m) => ({ normal: 'N', insert: 'I', select: 'S' })[m] || '?',
      file: () => {
        captured.counts.iconsFile++;
        return o.fileIcon === undefined ? 'F' : o.fileIcon;
      },
      dir: () => 'D',
      diagnostic: (k) => {
        captured.counts.iconsDiag++;
        return o.diagIcons ? o.diagIcons[k] || '' : ({ error: 'E', warning: 'W' })[k] || '?';
      },
    },
    // ⚠ 桩要跟引擎**同语义**：插件 `set_theme` 写进去的 scope，`get_style` 要能读回来
    //（真实引擎里 theme 快照就包含插件覆盖）。否则 capScope 的"主题里已有正确值"判断永远为假
    // ⇒ 端帽拿不到派生 scope（曾经就是这么假绿的）。
    get_style(scope) {
      if (Object.prototype.hasOwnProperty.call(captured.theme, scope)) {
        return captured.theme[scope];
      }
      return styles ? styles[scope] || null : null;
    },
    statusline_segment(name, ctx) {
      if (!segments || !Object.prototype.hasOwnProperty.call(segments, name)) {
        throw "helix.statusline_segment: no segment registered as " + name;
      }
      return segments[name](ctx);
    },
    set_theme(obj) {
      Object.assign(captured.theme, obj);
    },
    run: () => {
      captured.counts.runAsync++;
      return '';
    },
    run_async: async () => {
      captured.counts.runAsync++;
      return '';
    },
  };
  global.definePlugin = createDefinePlugin({
    plugin: (spec, base, h) => ({
      ...base,
      permissions: () => (h.permissions ? h.permissions() : null),
      procStats: () => (h.proc_stats ? h.proc_stats() : undefined),
      inputBadges: () => (h.input_badges ? h.input_badges() : ''),
      dapSessions: () => (h.dap && h.dap.sessions ? h.dap.sessions() : []),
      layout: () => (h.layout && h.layout.get ? h.layout.get() : null),
      log: (...args) => h.log(...args),
      statuslineSegment: (name, c) => h.statusline_segment(name, c),
      onTemplate: (kind, view, options) => { if (kind === "statusline") { captured.render = view; captured.opts = options; } },
      icons: {
        file: (n) => h.icons.file(n),
        dir: (e) => h.icons.dir(e),
        diagnostic: (s) => h.icons.diagnostic(s),
        sys: (k) => (h.icons && h.icons.sys ? h.icons.sys(k) : ''),
      },
      fs: { readFile: (p) => h.read_file(p) },
      process: {
        run: (c) => h.run(c),
        runAsync: (c) => h.run_async(c),
      },
      path: { parent: (p) => h.path_parent(p) },
      buffers: () => (h.buffer && h.buffer.list ? h.buffer.list() : []),
      currentBuffer: () => (h.buffer && h.buffer.current ? h.buffer.current() : null),
    }),
  });
  delete require.cache[require.resolve(PLUGIN)];
  require(PLUGIN);
  if ((cfgData.renderer || 'plugin') === 'plugin') {
    assert.ok(captured.render, '插件应注册状态栏 render');
  } else {
    assert.equal(captured.render, null, 'renderer=core 不应注册状态栏钩子');
    assert.equal(captured.opts, null, 'renderer=core 不应设置 zones/replace');
  }
  return captured;
}

const texts = (parts) => parts.map((p) => p.text);
const joined = (parts) => texts(parts).join('|');
const zone = (parts, z) => parts.filter((p) => (p.zone || 'left') === z);

// 假时钟：插件只把 `Date.now()` 当作【节流】与【差分基准】，换掉它就够了（不需要假 timer）。
function fakeClock(start) {
  const real = Date.now;
  let t = start || 1000;
  Date.now = () => t;
  return {
    advance(ms) {
      t += ms;
    },
    restore() {
      Date.now = real;
    },
  };
}

test('默认 renderer=plugin；renderer=core 回退核心默认状态栏（不注册钩子）', () => {
  assert.equal(DEFAULTS.renderer, 'plugin');
  const core = load({ renderer: 'core' }, null);
  assert.equal(core.render, null);
  const plugin = load({}, null);
  assert.equal(typeof plugin.render, 'function');
});

test('默认布局:LazyVim 平直三段（mode 文本 + 无圆角）', () => {
  const cap = load({}, null);
  const parts = cap.render(ctx());
  const line = joined(parts);
  assert.ok(!line.includes('╭') && !line.includes('╮'), `不再有圆角: ${line}`);
  assert.deepEqual(texts(zone(parts, 'left')), [' INSERT ', 'F a.rs']);
  assert.deepEqual(zone(parts, 'center'), []);
  assert.deepEqual(texts(zone(parts, 'right')), ['E 2', 'W 1', 'rust', '4:8', '4%']);
  assert.equal(parts[0].style, 'ui.statusline.insert', 'mode 段走模式配色');
});

test('file 段识别 Windows 反斜杠路径并复用图标缓存', () => {
  const cap = load({ left: ['file'] }, null);
  const c = ctx();
  c.path = 'C:\\Users\\me\\proj\\a.rs';
  assert.deepEqual(texts(zone(cap.render(c), 'left')), ['F a.rs']);
  assert.equal(cap.counts.iconsFile, 1);
  cap.render(c);
  assert.equal(cap.counts.iconsFile, 1, '同一路径重复渲染应命中缓存');
});

test('段列表决定内容与所在区;不适用的段自动隐藏', () => {
  const cap = load(
    { left: ['file'], center: [], right: ['modified', 'position'] },
    null,
  );
  const parts = cap.render(ctx());
  assert.deepEqual(texts(zone(parts, 'left')), ['F a.rs']);
  assert.deepEqual(zone(parts, 'center'), []);
  // modified=false ⇒ 空段被丢(不留双空格),只剩 position
  assert.deepEqual(texts(zone(parts, 'right')), ['4:8']);
});

test('拼错的段名变成红字 !名字(不静默)', () => {
  const cap = load({ left: ['file', 'nope'] }, null);
  const parts = cap.render(ctx());
  const bad = parts.find((p) => p.text === '!nope');
  assert.ok(bad, joined(parts));
  assert.equal(bad.style, 'error');
});

test('zones 从 config 读(注册态):合法值生效、非法回默认', () => {
  assert.deepEqual(load({}, null).opts.zones, [1, 3, 2]);
  assert.deepEqual(load({ zones: [1, 1, 1] }, null).opts.zones, [1, 1, 1]);
  assert.deepEqual(load({ zones: [0, 1, 1] }, null).opts.zones, [1, 3, 2], '0 非法 ⇒ 回默认');
  assert.deepEqual(load({ zones: 'nope' }, null).opts.zones, [1, 3, 2], '类型错 ⇒ 回默认');
  assert.equal(load({}, null).opts.replace, true);
});

test('外部段:别的插件注册的段能被渲染,且受空段规则约束', () => {
  // 外部插件注册 "ext",由 statusline 按段名取
  const segments = { ext: () => ({ text: 'EXT', style: 'error' }) };
  const cap = load({ left: ['file', 'ext'] }, null, segments);
  const parts = cap.render(ctx());
  const seg = parts.find((p) => p.text === 'EXT');
  assert.ok(seg, `外部段应出现: ${joined(parts)}`);
  assert.equal(seg.style, 'error', 'style 原样透传');
  assert.ok(!parts.some((p) => p.text === '!ext'), '已注册就不该出现 !ext');
});

test('外部段:未注册(拼错)⇒ !段名 红字;段自己返回 null ⇒ 静默跳过', () => {
  // 未注册:桩照核心语义抛字符串 ⇒ 渲染成红字 !名字(拼错可见)
  const typo = load({ left: ['file', 'nope'] }, null, {});
  const p1 = typo.render(ctx());
  const bad = p1.find((p) => p.text === '!nope');
  assert.ok(bad, `拼错应可见: ${joined(p1)}`);
  assert.equal(bad.style, 'error');

  // 已注册但本帧没内容:返回 null ⇒ 跳过(不显示 !,也不留空段)
  const silent = load({ center: ['ext'], left: ['file'] }, null, { ext: () => null });
  const p2 = silent.render(ctx());
  assert.deepEqual(zone(p2, 'center'), [], '空的外部段应被丢弃');
});

test('外部段:段函数抛错不得拖掉整条状态栏', () => {
  // 核心侧段函数抛错会返回 null;但即使渲染方拿到的是异常,也只坏这一格
  const segments = { boom: () => { throw 'kaboom'; } };
  const cap = load({ left: ['file', 'boom'] }, null, segments);
  const parts = cap.render(ctx());
  const line = joined(parts);
  assert.ok(line.includes('a.rs'), `其它段必须还在: ${line}`);
  assert.ok(line.includes('!boom'), `坏掉的那格标出来: ${line}`);
});

// ──────────────────── window 并进 layers（不再各占一格） ────────────────────
// 旧 `window` 段只在 `window_mode` 下显示一个**叶子类型图标**（跟 `file` 段重复），
// 而它读的 `ctx.window_mode` 就是 `pane_mode != Normal` 的镜像 —— pane 模式早就有
// `PANE`/`LOCKED`/… 徽标 ⇒ 两格报的是同一件事。所以 `window` 整段消失，`layers` 只留徽标串。
test('layers 只输出徽标串(不再有 WIN 色块/虫子图标)', () => {
  const cap = load({ left: ['layers', 'file'] });
  const on = ctx();
  on.input_badges = 'DEBUG│PANE';
  on.window_mode = true; // = 正在 pane 模式里，徽标已经说过这件事了
  const parts = zone(cap.render(on), 'left');
  assert.deepEqual(texts(parts), ['DEBUG│PANE', 'F a.rs']);
  assert.equal(parts[0].style, 'ui.virtual');
  assert.ok(!joined(parts).includes('WIN'), `不该再有 WIN 色块: ${joined(parts)}`);
  assert.equal(cap.counts.inputBadges, 0, '徽标来自 ctx 快照，不再每帧跨边界取');
});

test('layers:没有挂着的层 ⇒ 整段隐藏(不留孤立图标/空格)', () => {
  const cap = load({ left: ['layers', 'file'] });
  const on = ctx();
  on.window_mode = true; // window_mode 单独为真也不该凭空长出一格
  assert.deepEqual(texts(zone(cap.render(on), 'left')), ['F a.rs']);
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['F a.rs']);
});

test('dap 段显示核心提供的调试状态(有才显示)', () => {
  let cap = load({ left: ['dap', 'file'] }, null, null, {});
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['F a.rs']);

  cap = load({ left: ['dap'] }, null, null, {});
  const c = ctx();
  c.debug = 'DBG ⏸ add · main.c:4 · t1';
  const parts = zone(cap.render(c), 'left');
  assert.deepEqual(texts(parts), ['DBG ⏸ add · main.c:4 · t1']);
  assert.equal(parts[0].style, 'error');

  c.debug = 'DBG ▶ fake';
  assert.equal(cap.render(c)[0].style, 'ui.virtual');
});

test('默认 left 顺序: NORMAL 在 DBG 前面', () => {
  const cap = load({}, null, null, {});
  const on = ctx();
  on.mode = 'normal';
  on.debug = 'DBG ⏸ main · main.c:4';
  const line = joined(zone(cap.render(on), 'left'));
  assert.ok(line.indexOf('NORMAL') >= 0 && line.indexOf('NORMAL') < line.indexOf('DBG'), line);
});

test('window 是旧段名:老配置写了不渲染、不报红字，只提醒一次', () => {
  const cap = load({ left: ['window', 'layers', 'file'] });
  const c = ctx();
  c.input_badges = 'PANE';
  const parts = zone(cap.render(c), 'left');
  assert.deepEqual(texts(parts), ['PANE', 'F a.rs']);
  assert.ok(!joined(parts).includes('!window'), `合并不是拼错，不该报红字: ${joined(parts)}`);
  // 每帧渲染，但提醒只该打一次（否则日志刷屏）
  cap.render(ctx());
  cap.render(ctx());
  assert.equal(cap.logs.length, 1, `该只提醒一次: ${JSON.stringify(cap.logs)}`);
  assert.ok(cap.logs[0].includes('window') && cap.logs[0].includes('layers'), cap.logs[0]);
});

// ────────────────────── cpu / mem（本进程自身开销） ──────────────────────
// 只看这两条时把其它段都关掉（左右区各自成串，断言就不依赖默认布局）
const ONLY_METRICS = { left: ['cpu', 'mem'], center: [], right: [] };

test('cpu/mem:首帧无 CPU 基线 ⇒ 只显示 mem;第二帧起 cpu = 差分比', () => {
  const clock = fakeClock(1000);
  try {
    const cap = load(ONLY_METRICS);
    const c = ctx();
    c.proc_stats = { cpu_ms: 1000, rss_kb: 153600 }; // 150M

    assert.deepEqual(texts(zone(cap.render(c), 'left')), ['mem 150M']);

    // 墙钟走 1000ms、CPU 只走 500ms ⇒ 50%
    c.proc_stats = { cpu_ms: 1500, rss_kb: 153600 };
    clock.advance(1000);
    assert.deepEqual(texts(zone(cap.render(c), 'left')), ['cpu 50%', 'mem 150M']);

    // 跨过 1000MB 的档位走 GB 记法
    c.proc_stats = { cpu_ms: 2500, rss_kb: 2097152 }; // 2G
    clock.advance(1000);
    assert.deepEqual(texts(zone(cap.render(c), 'left')), ['cpu 100%', 'mem 2.0G']);
  } finally {
    clock.restore();
  }
});

test('cpu/mem:1s 内重复渲染复用同一次快照(状态栏是每帧钩子)', () => {
  const clock = fakeClock(1000);
  try {
    const cap = load(ONLY_METRICS);
    const c = ctx();
    c.proc_stats = { cpu_ms: 1000, rss_kb: 153600 };
    assert.deepEqual(texts(zone(cap.render(c), 'left')), ['mem 150M']);
    // 1s 内快照变量也不重新采样/计算
    c.proc_stats = { cpu_ms: 1500, rss_kb: 5120 };
    assert.deepEqual(texts(zone(cap.render(c), 'left')), ['mem 150M']);
    clock.advance(999);
    assert.deepEqual(texts(zone(cap.render(c), 'left')), ['mem 150M']);
    clock.advance(1);
    assert.deepEqual(texts(zone(cap.render(c), 'left')), ['cpu 50%', 'mem 5M']);
  } finally {
    clock.restore();
  }
});

test('cpu/mem:没有 proc_stats 快照 ⇒ 两段静默隐藏,不报错', () => {
  const cap = load(ONLY_METRICS);
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), []);
});

test('cpu/mem:段数据全部来自 ctx，不跨边界调 proc_stats/fs/process', () => {
  const clock = fakeClock(1000);
  try {
    const cap = load(ONLY_METRICS, null, null, {
      permissions: { process: true, fs_read: true },
    });
    const c = ctx();
    c.proc_stats = { cpu_ms: 1000, rss_kb: 153600 };
    cap.render(c);
    clock.advance(1000);
    c.proc_stats = { cpu_ms: 1500, rss_kb: 153600 };
    cap.render(c);
    assert.equal(cap.counts.procStats, 0);
    assert.equal(cap.counts.readFile, 0);
    assert.equal(cap.counts.runAsync, 0);
    assert.equal(cap.counts.permissions, 0);
  } finally {
    clock.restore();
  }
});

test('自定义布局:cpu/mem 仍可加回右区最前,position/percent 收在最右', () => {
  const clock = fakeClock(1000);
  try {
    const cap = load({
      left: ['mode', 'file'],
      center: [],
      right: ['cpu', 'mem', 'chars', 'filetype', 'position', 'percent'],
    });
    const c = ctx();
    c.proc_stats = { cpu_ms: 2000, rss_kb: 153600 };
    cap.render(c); // 建立 CPU 基线
    c.proc_stats = { cpu_ms: 2250, rss_kb: 153600 };
    clock.advance(1000);
    const parts = cap.render(c);
    assert.deepEqual(texts(zone(parts, 'left')), [' INSERT ', 'F a.rs']);
    assert.deepEqual(texts(zone(parts, 'right')), [
      'cpu 25%', 'mem 150M',
      '1 char', 'rust',
      '4:8', '4%',
    ]);
  } finally {
    clock.restore();
  }
});

// ────────────────────── cpu/mem 的图标（核心图标表 helix.icons.sys） ──────────────────────
test('cpu/mem:有图标就只显示图标+值,没有图标才带名字', () => {
  const clock = fakeClock(1000);
  try {
    const mk = (opts) => {
      const cap = load(ONLY_METRICS, null, null, opts);
      const c = ctx();
      c.proc_stats = { cpu_ms: 1000, rss_kb: 153600 };
      cap.render(c);
      c.proc_stats = { cpu_ms: 1500, rss_kb: 153600 };
      clock.advance(1000);
      return texts(zone(cap.render(c), 'left'));
    };
    // 图标表关掉（nerd font = false）⇒ 纯文字，不留空格占位
    assert.deepEqual(mk({}), ['cpu 50%', 'mem 150M']);
    assert.deepEqual(mk({ sysIcons: {} }), ['cpu 50%', 'mem 150M']);
    // 有图标 ⇒ **只要图标**（名字不再重复），值与单位不变
    assert.deepEqual(mk({ sysIcons: { cpu: 'C', mem: 'M' } }), ['C 50%', 'M 150M']);
  } finally {
    clock.restore();
  }
});

test('cpu/mem:rss_kb = 0 表示"这项不可用" ⇒ 只有 cpu 段', () => {
  const clock = fakeClock(1000);
  try {
    const cap = load(ONLY_METRICS);
    const c = ctx();
    c.proc_stats = { cpu_ms: 100, rss_kb: 0 };
    cap.render(c);
    c.proc_stats = { cpu_ms: 600, rss_kb: 0 };
    clock.advance(1000);
    assert.deepEqual(texts(zone(cap.render(c), 'left')), ['cpu 50%']);
  } finally {
    clock.restore();
  }
});

// ────────────────────── git / 版本化缓存（Row 7） ──────────────────────
test('git 段直接读 ctx.git_branch(不起进程/不需要能力)', () => {
  const cap = load({ left: ['git'], center: [], right: [] });
  const c = ctx();
  c.git_branch = 'main';
  const parts = cap.render(c);
  assert.deepEqual(texts(parts), ['\uf1d3 main']);
  assert.equal(parts[0].style, 'ui.virtual');
  c.git_branch = null;
  assert.deepEqual(texts(cap.render(c)), []);
  assert.equal(cap.counts.runAsync, 0, '不再由插件起 git 进程');
  assert.equal(cap.counts.permissions, 0);
});

test('配置按 config_revision 失效：同版本不重复跨边界取配置', () => {
  const cap = load({ left: ['mode'], center: [], right: [] });
  const c = ctx();
  cap.render(c);
  const calls = cap.counts.config;
  assert.ok(calls >= 1, '首帧读取过配置');
  cap.render(ctx());
  cap.render(ctx());
  assert.equal(cap.counts.config, calls, '同版本重复渲染不再调用 get_config');
  cap.cfg.left = ['file'];
  const reloaded = ctx();
  reloaded.config_revision = 2;
  const parts = cap.render(reloaded);
  assert.equal(cap.counts.config, calls + 1, '版本变化才重取配置');
  assert.deepEqual(texts(parts), ['F a.rs']);
});

test('图标按 theme_revision 失效：同版本复用缓存，主题变化才重取', () => {
  const cap = load({ left: ['file'], center: [], right: [] });
  cap.render(ctx());
  const calls = cap.counts.iconsFile;
  assert.ok(calls >= 1, '首帧取过文件图标');
  cap.render(ctx());
  cap.render(ctx());
  assert.equal(cap.counts.iconsFile, calls, '同主题版本不重复取图标');
  const bumped = ctx();
  bumped.theme_revision = 2;
  cap.render(bumped);
  assert.equal(cap.counts.iconsFile, calls + 1, '主题版本变化重取图标');
});

test('热路径：默认布局同版本重复渲染无额外跨边界调用', () => {
  const cap = load({});
  const c = ctx();
  cap.render(c);
  const snap = Object.assign({}, cap.counts);
  cap.render(c);
  cap.render(ctx());
  for (const key of [
    'config',
    'iconsFile',
    'iconsDiag',
    'iconsSys',
    'inputBadges',
    'procStats',
    'readFile',
    'runAsync',
    'permissions',
  ]) {
    assert.equal(cap.counts[key], snap[key], `重复渲染不应再调用 ${key}`);
  }
});
