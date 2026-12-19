// statusline node 级测试 —— 配置面(段名/位置/模式块)的纯 JS 行为。
// 运行:node --test plugins/statusline/tests/statusline.test.js
// 原理:插件不是 CommonJS 模块(顶层直接跑),所以在 require 之前注入最小 `global.helix` 桩,
//      从 `set_statusline(fn, opts)` 捕获 render 与 zones,再拿自造 ctx 直接调它。
'use strict';

const { test } = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');

const PLUGIN = path.join(__dirname, '..', 'plugin.js');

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
  };
}

// helix 最小桩。styles 为 null 时模拟"拿不到颜色"(无 theme 源)的情形。
// segments: 外部段的桩(段名 → 函数)。未注册的段名照**核心的真实语义**抛一个**字符串**
// (不是 Error 对象) —— 插件靠 catch 区分"拼错"与"本帧没内容"。
function load(cfg, styles, segments, opts) {
  const o = opts || {};
  const captured = { render: null, opts: null, theme: {}, schema: null, logs: [] };
  global.helix = {
    plugin() {},
    define_config(name, schema) {
      captured.schema = { name, schema };
    },
    get_config() {
      return cfg;
    },
    set_statusline(fn, opts) {
      captured.render = fn;
      captured.opts = opts;
    },
    on() {},
    log(msg) {
      captured.logs.push(msg);
    },
    input_badges() {
      return o.badges || '';
    },
    ...(o.layout === undefined
      ? {}
      : { layout: { get: () => o.layout } }),
    ...(o.dap === undefined ? {} : { dap: o.dap }),
    // 跨平台核心 API（`helix.proc_stats()`）。不提供 ⇒ 插件回退读 /proc（旧二进制路径）
    ...(o.procStats === undefined
      ? {}
      : {
          proc_stats() {
            return o.procStats();
          },
        }),
    permissions() {
      return o.permissions || { process: false };
    },
    // 设备相关的段(cpu/mem)会 `helix.read_file('/proc/...')`。桩里**默认抛错**
    //（= 没有 /proc 的平台），要看那两条段的用例自己传 `opts.readFile`。
    read_file(path) {
      if (o.readFile) return o.readFile(path);
      throw 'read_file: no such file ' + path;
    },
    icons: {
      ...(o.sysIcons === undefined ? {} : { sys: (k) => o.sysIcons[k] || '' }),
      mode: (m) => ({ normal: 'N', insert: 'I', select: 'S' })[m] || '?',
      file: () => 'F',
      dir: () => 'D',
      diagnostic: (k) => ({ error: 'E', warning: 'W' })[k] || '?',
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
    run_async: async () => '',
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
      config: () => global.helix.get_config(spec.name) || {},
      permissions: () => (global.helix.permissions ? global.helix.permissions() : null),
      procStats: () => (global.helix.proc_stats ? global.helix.proc_stats() : undefined),
      inputBadges: () => (global.helix.input_badges ? global.helix.input_badges() : ''),
      dapSessions: () =>
        global.helix.dap && global.helix.dap.sessions ? global.helix.dap.sessions() : [],
      layout: () => (global.helix.layout && global.helix.layout.get ? global.helix.layout.get() : null),
      log: (...args) => global.helix.log(...args),
      statuslineSegment: (name, c) => global.helix.statusline_segment(name, c),
      setStatusline: (fn, opts) => global.helix.set_statusline(fn, opts),
      icons: {
        file: (n) => global.helix.icons.file(n),
        dir: (e) => global.helix.icons.dir(e),
        diagnostic: (s) => global.helix.icons.diagnostic(s),
        sys: (k) => (global.helix.icons && global.helix.icons.sys ? global.helix.icons.sys(k) : ''),
      },
      fs: {
        readFile: (p) => global.helix.read_file(p),
      },
      process: {
        run: (c) => global.helix.run(c),
        runAsync: (c) => global.helix.run_async(c),
      },
      path: {
        parent: (p) => global.helix.path_parent(p),
      },
      buffers: () => (global.helix.buffer && global.helix.buffer.list ? global.helix.buffer.list() : []),
      currentBuffer: () =>
        global.helix.buffer && global.helix.buffer.current ? global.helix.buffer.current() : null,
    };
  };
  delete require.cache[require.resolve(PLUGIN)];
  require(PLUGIN);
  assert.ok(captured.render, '插件应注册状态栏 render');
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

// /proc 桩：按路径返回预置内容；未预置的路径抛错（= 真实 `read_file` 的语义）。
function procFiles(proc) {
  return (p) => {
    if (p === '/proc/self/schedstat') return `${proc.cpuNs} 5000 3\n`;
    if (p === '/proc/self/status') return `Name:\thelix\nVmRSS:\t${proc.rssKb} kB\n`;
    throw 'read_file: no such file ' + p;
  };
}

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
  // dapui 这类插件:注册 "dap",由 statusline 按段名取
  const segments = { dap: () => ({ text: 'DAP', style: 'error' }) };
  const cap = load({ left: ['file', 'dap'] }, null, segments);
  const parts = cap.render(ctx());
  const seg = parts.find((p) => p.text === 'DAP');
  assert.ok(seg, `外部段应出现: ${joined(parts)}`);
  assert.equal(seg.style, 'error', 'style 原样透传');
  assert.ok(!parts.some((p) => p.text === '!dap'), '已注册就不该出现 !dap');
});

test('外部段:未注册(拼错)⇒ !段名 红字;段自己返回 null ⇒ 静默跳过', () => {
  // 未注册:桩照核心语义抛字符串 ⇒ 渲染成红字 !名字(拼错可见)
  const typo = load({ left: ['file', 'nope'] }, null, {});
  const p1 = typo.render(ctx());
  const bad = p1.find((p) => p.text === '!nope');
  assert.ok(bad, `拼错应可见: ${joined(p1)}`);
  assert.equal(bad.style, 'error');

  // 已注册但本帧没内容:返回 null ⇒ 跳过(不显示 !,也不留空段)
  const silent = load({ center: ['dap'], left: ['file'] }, null, { dap: () => null });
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
  const cap = load({ left: ['layers', 'file'] }, null, null, {
    badges: 'DEBUG│PANE',
  });
  const on = ctx();
  on.window_mode = true; // = 正在 pane 模式里，徽标已经说过这件事了
  const parts = zone(cap.render(on), 'left');
  assert.deepEqual(texts(parts), ['DEBUG│PANE', 'F a.rs']);
  assert.equal(parts[0].style, 'ui.virtual');
  assert.ok(!joined(parts).includes('WIN'), `不该再有 WIN 色块: ${joined(parts)}`);
});

test('layers:没有挂着的层 ⇒ 整段隐藏(不留孤立图标/空格)', () => {
  const cap = load({ left: ['layers', 'file'] }, null, null, { badges: '' });
  const on = ctx();
  on.window_mode = true; // window_mode 单独为真也不该凭空长出一格
  assert.deepEqual(texts(zone(cap.render(on), 'left')), ['F a.rs']);
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['F a.rs']);
});

test('debug workspace: DBG(state) 替代重复 DEBUG,并保留其他层', () => {
  const cap = load({ left: ['layers'] }, null, null, {
    badges: 'DEBUG│PANE',
    layout: { workspace: 'debug' },
    dap: { sessions: () => [{ id: 1, state: 'stopped', active: true }] },
  });
  const parts = zone(cap.render(ctx()), 'left');
  assert.deepEqual(texts(parts), ['DBG(paused) │ PANE']);
  assert.equal(parts[0].style, 'error');
});

test('debug workspace: paused badge 带栈帧 函数:行', () => {
  const cap = load({ left: ['layers'] }, null, null, {
    badges: 'DEBUG│PANE',
    layout: { workspace: 'debug' },
    dap: {
      sessions: () => [
        { id: 1, state: 'stopped', active: true, frame: { name: 'main', line: 41 } },
      ],
    },
  });
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), [
    'DBG(paused) main:42 │ PANE',
  ]);
});

test('debug workspace: running / idle 与多会话编号', () => {
  let cap = load({ left: ['layers'] }, null, null, {
    badges: '',
    layout: { workspace: 'debug' },
    dap: { sessions: () => [{ id: 1, state: 'running', active: true }] },
  });
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['DBG(running)']);

  cap = load({ left: ['layers'] }, null, null, {
    badges: '',
    layout: { workspace: 'debug' },
    dap: { sessions: () => [] },
  });
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['DBG(idle)']);

  cap = load({ left: ['layers'] }, null, null, {
    badges: 'DEBUG│PANE│RESIZE',
    layout: { workspace: 'debug' },
    dap: {
      sessions: () => [
        { id: 1, state: 'running', active: false },
        { id: 2, state: 'stopped', active: true },
      ],
    },
  });
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), [
    'DBG #2(paused) │ PANE(RESIZE)',
  ]);
});

test('默认 left 顺序: NORMAL 在 DBG 前面', () => {
  const cap = load({}, null, null, {
    badges: 'DEBUG│PANE',
    layout: { workspace: 'debug' },
    dap: {
      sessions: () => [
        { id: 1, state: 'stopped', active: true, frame: { name: 'main', line: 41 } },
      ],
    },
  });
  const on = ctx();
  on.mode = 'normal';
  const line = joined(zone(cap.render(on), 'left'));
  assert.ok(line.indexOf('NORMAL') >= 0 && line.indexOf('NORMAL') < line.indexOf('DBG'), line);
});

test('user workspace 暂停仍显示 DEBUG（不被 workspace 徽标接管）', () => {
  const cap = load({ left: ['layers'] }, null, null, {
    badges: 'DEBUG│PANE',
    layout: { workspace: 'user' },
    dap: { sessions: () => [{ id: 1, state: 'stopped', active: true }] },
  });
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['DEBUG│PANE']);
});

test('window 是旧段名:老配置写了不渲染、不报红字，只提醒一次', () => {
  const cap = load({ left: ['window', 'layers', 'file'] }, null, null, {
    badges: 'PANE',
  });
  const parts = zone(cap.render(ctx()), 'left');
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
const fsOk = { process: true, fs_read: true };

test('cpu/mem:首帧无 CPU 基线 ⇒ 只显示 mem;第二帧起 cpu = 差分比', () => {
  const clock = fakeClock(1000);
  try {
    const proc = { cpuNs: 1e9, rssKb: 153600 }; // 150M
    const cap = load(ONLY_METRICS, null, null, { permissions: fsOk, readFile: procFiles(proc) });

    assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['mem 150M']);

    // 墙钟走 1000ms、CPU 只走 500ms ⇒ 50%
    proc.cpuNs += 0.5e9;
    clock.advance(1000);
    assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['cpu 50%', 'mem 150M']);

    // 跨过 1000MB 的档位走 GB 记法
    proc.cpuNs += 1e9;
    proc.rssKb = 2097152; // 2G
    clock.advance(1000);
    assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['cpu 100%', 'mem 2.0G']);
  } finally {
    clock.restore();
  }
});

test('cpu/mem:1s 内重复渲染复用同一次 /proc 读数(状态栏是每帧钩子)', () => {
  const clock = fakeClock(1000);
  try {
    let reads = 0;
    const proc = { cpuNs: 1e9, rssKb: 1024 };
    const reader = procFiles(proc);
    const cap = load({ left: ['cpu', 'mem'], center: [], right: [] }, null, null, {
      permissions: fsOk,
      readFile: (p) => {
        reads++;
        return reader(p);
      },
    });
    cap.render(ctx());
    cap.render(ctx());
    cap.render(ctx());
    assert.equal(reads, 2, `三次渲染只该读一次 schedstat + 一次 status: ${reads}`);
    clock.advance(1000);
    cap.render(ctx());
    assert.equal(reads, 4, '过了采样间隔才再读一次');
  } finally {
    clock.restore();
  }
});

test('cpu/mem:没有 /proc(非 Linux)⇒ 两段静默隐藏,不报错', () => {
  const cap = load(ONLY_METRICS, null, null, {
    permissions: fsOk,
    readFile: () => {
      throw 'ENOENT';
    },
  });
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), []);
});

test('cpu/mem:没批准 fs_read ⇒ 段隐藏,且不去读文件', () => {
  let reads = 0;
  const cap = load(ONLY_METRICS, null, null, {
    permissions: { process: true },
    readFile: () => {
      reads++;
      return '';
    },
  });
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), []);
  assert.equal(reads, 0, '没权限就不该先读一次再收拒绝');
});

test('自定义布局:cpu/mem 仍可加回右区最前,position/percent 收在最右', () => {
  const clock = fakeClock(1000);
  try {
    const proc = { cpuNs: 2e9, rssKb: 153600 };
    const cap = load(
      {
        left: ['mode', 'file'],
        center: [],
        right: ['cpu', 'mem', 'chars', 'filetype', 'position', 'percent'],
      },
      null,
      null,
      { permissions: fsOk, readFile: procFiles(proc) },
    );
    cap.render(ctx()); // 建立 CPU 基线
    proc.cpuNs += 0.25e9;
    clock.advance(1000);
    const parts = cap.render(ctx());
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
      const proc = { cpuNs: 1e9, rssKb: 153600 };
      const cap = load(ONLY_METRICS, null, null, {
        permissions: fsOk,
        readFile: procFiles(proc),
        ...opts,
      });
      cap.render(ctx());
      proc.cpuNs += 0.5e9;
      clock.advance(1000);
      return texts(zone(cap.render(ctx()), 'left'));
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

// ──────────────── 跨平台核心 API：helix.proc_stats() ────────────────
test('cpu/mem:优先用 helix.proc_stats()(跨平台),完全不读 /proc', () => {
  const clock = fakeClock(1000);
  try {
    let reads = 0;
    const proc = { cpuMs: 1000, rssKb: 204800 }; // 1s CPU / 200M
    const cap = load(ONLY_METRICS, null, null, {
      permissions: fsOk,
      procStats: () => ({ cpu_ms: proc.cpuMs, rss_kb: proc.rssKb }),
      readFile: () => {
        reads++;
        return '';
      },
    });
    cap.render(ctx()); // 建基线
    proc.cpuMs += 250; // 墙钟 1000ms 里用了 250ms ⇒ 25%
    clock.advance(1000);
    assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['cpu 25%', 'mem 200M']);
    assert.equal(reads, 0, '有 proc_stats 就不该去读 /proc(那是 Linux-only 的回退)');
  } finally {
    clock.restore();
  }
});

test('cpu/mem:proc_stats 返回 null(平台不支持)⇒ 两段隐藏,不报错', () => {
  const cap = load(ONLY_METRICS, null, null, {
    permissions: fsOk,
    procStats: () => null,
    readFile: () => {
      throw 'ENOENT';
    },
  });
  assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), []);
});

test('cpu/mem:rss_kb = 0 表示"这项不可用" ⇒ 只有 cpu 段', () => {
  const clock = fakeClock(1000);
  try {
    let cpu = 100;
    const cap = load(ONLY_METRICS, null, null, {
      permissions: fsOk,
      procStats: () => ({ cpu_ms: cpu, rss_kb: 0 }),
    });
    cap.render(ctx());
    cpu = 600;
    clock.advance(1000);
    assert.deepEqual(texts(zone(cap.render(ctx()), 'left')), ['cpu 50%']);
  } finally {
    clock.restore();
  }
});
