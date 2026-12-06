// picker-ui/plugin.js —— **纯 JS 自绘的 picker**(A′ 弹窗式)。
//
// ## 目的(架构方向 ✓)
// 把 picker 的**策略层**(界面/交互/源/过滤)**移到插件** ✓,而**机制层**
// (核心的 nucleo 匹配与预览)保持不动 ✓ —— 即"策略外移、机制留进程内" ✓。
//
// ## 依赖的能力(全部**已存在**,本插件零核心改动 ✓)
//   open_popup({render, onKey, width, height, position})  ✓(探针实测过 ✓)
//   read_tree(".") / run_async("rg …")                    ✓(现有 picker 源已在用 ✓)
//   open_file(path) / run_command(name)                   ✓
//   echo(...)                                             ✓
//
// ## 绘制方式(本插件的 render 就是 `helix.draw.*` 的完整样板)
//   外框 rect(圆角 + 标题)、查询行 text(多段样式)、分隔 hline、列表 fill(选中行底色)
//   + push_scroll(内容坐标系,滚动只改 dy)、滚动条 vline、底部状态 text
//   ⇒ `return helix.draw.done()`;宽度一律问 `helix.text.*`(不再手抄宽度表)。
//
// ## v1 的范围(刻意最小 ✓)
//   · 数据源:文件(read_tree ✓)
//   · 过滤:**纯 JS** 子序列匹配 + 打分(零新能力 ✓;列表规模数千时足够快 ✓)
//   · 渲染:**纯字符串行**(render 契约实测支持 RenderLine[] ✓ —— 不冒险用未验证的节点 API ✓)
//   · 交互:可打印字符=追加查询 ✓ / Backspace=退格 ✓ / ↑↓=移动 ✓ / Enter=打开 ✓ / Esc=关闭 ✓
//
// ## 已知边界(诚实 ✓)
//   · 大列表(10 万+)会慢 ✗ ⇒ 那时再上 `helix.fuzzy.filter`(包进程内 nucleo ✓)
//   · 无预览、无高亮、无多列 ✗(v1 不含)
//   · 弹窗打开时会**吞掉所有按键** ✓(A′ 的既有性质 ✓)⇒ 对 picker 而言这正是我们要的 ✓
helix.plugin("picker-ui", {
  deps: [],
  version: "0.1",
  schema_version: 1,
  // 兜底取候选:必要时起进程(rg/git);`read_tree(".")` 枚举目录 ⇒ 还需要 fs_read
  permissions: { process: true, fs_read: true },
  onUnload: () => {
    close_picker();
    drop_fuzzy();
  },
});

// ── 可配置 ────────────────────────────────────────────────────────────────
helix.define_config("picker-ui", {
  max_items: { type: "number", default: 200, doc: "最多显示/匹配的条目数" },
  core_match_min: {
    type: "number",
    default: 1000,
    doc: "条目数 ≥ 这个值时改用进程内匹配（helix.fuzzy.filter，nucleo）；0 = 始终用进程内",
  },
  width: { type: "string", default: "80%", doc: "弹窗宽度" },
  height: { type: "string", default: "70%", doc: "弹窗高度" },
});

function guard(fn, fallback) {
  try {
    return fn();
  } catch (e) {
    return fallback;
  }
}
function say(msg) {
  guard(() => helix.echo(msg));
}
// 显示宽度:CJK/全角占 2 列。**直接问核心**(helix.text.*) —— 与渲染器同一张宽度表,
// 不会出现"插件算 1 列、渲染器占 2 列"的错位(手抄宽度表正是以前那类错位的根源)。
function dw(s) {
  return helix.text.width(String(s));
}
function cut(s, width) {
  return helix.text.truncate(String(s), Math.max(0, width));
}

// ── 路径:存**绝对**、看**相对** ──────────────────────────────────────
// 为什么不能存相对:条目会活到进程结束(picker 可能被长期持有、被别的插件取用),
// 而 cwd 是**可变**的(`:cd` / `:lcd` 会真 chdir)⇒ 相对路径就是“把 cwd 钉进列表”,
// `:cd` 之后就指错文件。所以:load 时一次拼成绝对路径**存下来**,
// `view()` 只在显示/匹配时把当前 cwd 前缀削掉(纯外观,打开永远用存的那个绝对路径)。

/// 当前 cwd(去掉尾 `/`);拿不到就空串
function cwd_now() {
  return guard(() => String(helix.cwd() || "").replace(/\/$/, ""), "");
}

/// 相对/`./x`/绝对 → 绝对（POSIX `/` 与 Windows 盘符/UNC 都认）
function to_abs(p, prefix) {
  const s = String(p).replace(/^\.\//, "");
  const is_abs =
    s.startsWith("/") || /^[A-Za-z]:[\\/]/.test(s) || s.startsWith("\\\\");
  if (is_abs) return s;
  if (!prefix) return s;
  return helix.path_join ? helix.path_join(prefix, s) : prefix + "/" + s;
}

/// 展示用 cwd 前缀(每次 refilter 刷新;仅影响外观与匹配,不影响打开的目标)
let cwd_view = "";
function refresh_cwd_view() {
  cwd_view = cwd_now();
}

/// 绝对路径 → 展示/匹配用的相对形式(cwd 之外的条目仍显示绝对)
function view(p) {
  const s = String(p);
  if (cwd_view && s.startsWith(cwd_view + "/")) return s.slice(cwd_view.length + 1);
  return s.replace(/^\.\//, "");
}

// ── 纯 JS 模糊匹配(子序列 + 打分;零新能力 ✓)────────────────────────────
// 规则:全部查询字符按序出现即成;奖励连续、词首、以及"短目标"
// (与 nucleo 比差在细节与速度,但 v1 形态验证足够 ✓)
function fuzzy(query, target) {
  if (!query) return { score: 0, hits: [] };
  const q = query.toLowerCase();
  const t = String(target).toLowerCase();
  let qi = 0;
  let score = 0;
  let streak = 0;
  const hits = [];
  for (let ti = 0; ti < t.length && qi < q.length; ti++) {
    if (t[ti] !== q[qi]) {
      streak = 0;
      continue;
    }
    hits.push(ti);
    streak += 1;
    score += 1 + streak * 2; // 连续命中加成
    const prev = ti === 0 ? "/" : t[ti - 1];
    if ("/._- ".includes(prev)) score += 6; // 词首加成(路径/单词边界)
    qi += 1;
  }
  if (qi < q.length) return null; // 未全部按序命中
  score += Math.max(0, 40 - Math.floor(t.length / 4)); // 短目标优先
  return { score, hits };
}

// ── 状态 ──────────────────────────────────────────────────────────────────
/// **源注册表**(策略层的一等公民 ✓):每个源给出"取条目"与"打开条目" ✓
/// 加新源只需在此加一项 ⇒ 这正是"策略可插拔"的落点 ✓
const SOURCES = {
  files: {
    label: "文件",
    load: (done) => {
      // `load_files` 内部会异步填 `all` 并 `refilter`；这里先给一个快照。
      load_files();
      done(all);
    },
    open: (item) => guard(() => helix.open_file(item, {})),
  },
  buffers: {
    label: "缓冲",
    load: (done) => { buffer_items = []; done(buffers_list()); },
    open: (item) => buffer_open(item),
  },
};

let popup = null;     // 弹窗 id
let all = [];         // 全部条目(字符串)
let shown = [];       // 过滤后的条目
let sel = 0;          // 当前选中下标
let query = "";       // 当前查询
let n_open = 0, n_typed = 0, n_accepted = 0;
let cur_source = "files"; // 当前源 ✓
// JS 渲染器是否已成功注册(供 :pick-diag 断言 ✓ —— 不依赖易被覆盖的状态栏文案 ✗)
let core_draw = 0;
let def_draw = 0;   // ② 默认渲染器是否已注册 ✓
// ────────────────────────── 面板键位（作用域声明）──────────────────────────
// 为什么这么写（2026-11-04 A 阶段）：键位是**数据**，不是散在 onKey 里的 if 链。
//   · 声明表可以被 `[plugins.picker-ui.keys]` 覆盖（用户改键不用改插件源码）
//   · `helix.keymap.hints("picker-ui")` 与 `:keys` 末尾的"插件作用域"段同源
// 未在表里的键仍按"可打印字符 = 追加查询"处理（输入不是绑定）。
const SCOPE = "picker-ui";
const PANEL_KEYS = {
  "<esc>": { action: "close", desc: "关闭 picker" },
  "C-c": { action: "close", desc: "关闭 picker" },
  "Enter": { action: "accept", desc: "打开选中项" },
  "Backspace": { action: "backspace", desc: "退格（删查询字符）" },
  "Up": { action: "prev", desc: "上一个" },
  "C-p": { action: "prev", desc: "上一个" },
  "Down": { action: "next", desc: "下一个" },
  "C-n": { action: "next", desc: "下一个" },
};

if (helix.keymap && helix.keymap.scope) {
  helix.keymap.scope(SCOPE, { keys: PANEL_KEYS });
}

/// 查一个键 → 动作名（`null` = 没绑定，交给文本输入分支）
/// 旧编辑器没有 `helix.keymap` ⇒ 退回内置表（行为不变，只是不可覆盖/不可提示）
function panel_action(key) {
  if (helix.keymap && helix.keymap.resolve) {
    const hit = helix.keymap.resolve(SCOPE, key);
    if (!hit) return null;
    if (hit.command) {
      // 用户把它覆盖成了命令 ⇒ 直接执行（这是 `[plugins.picker-ui.keys]` 的语义）
      helix.run_command(hit.command);
      return "done";
    }
    return hit.action || null;
  }
  // 兜底：与 PANEL_KEYS 等价的旧式匹配（键名/修饰键 → 动作）
  const nm = key && key.name !== undefined ? String(key.name) : String(key);
  if (nm === "Esc" || (key && key.ctrl && nm === "c")) return "close";
  if (nm === "Enter") return "accept";
  if (nm === "Backspace") return "backspace";
  if (nm === "Up" || (key && key.ctrl && nm === "p")) return "prev";
  if (nm === "Down" || (key && key.ctrl && nm === "n")) return "next";
  return null;
}

let onkey_hits = 0; // S6 onKey 被调用的次数 ✓
let onkey_last = ""; // S6 最后一次认领时读到的选中行 ✓

/// 大列表判定(纯函数,便于 node 测)
function shouldUseCoreMatch(cfg, count, hasApi) {
  if (!hasApi) return false;
  const min = typeof cfg.core_match_min === "number" ? cfg.core_match_min : 1000;
  return count >= min;
}

/// 大列表判定:条目数达到阈值且核心有 fuzzy.session(旧编辑器/裁剪构建可能没有)⇒ 用进程内
function useCoreMatch(cfg) {
  const hasApi = !!(helix.fuzzy && typeof helix.fuzzy.session === "function");
  return shouldUseCoreMatch(cfg, all.length, hasApi);
}

// 进程内匹配的**会话句柄**:条目只搬一次(5000 个字符串逐项过边界的成本比打分本身还贵,
// 实测一次性 filter 是 11.0ms、会话式是 0.4ms —— 见 docs/architecture-plugin-engine-bench.md)
let fuzzySession = 0;
let fuzzyAllRef = null; // 会话对应的那个 all 数组（身份比较：all 只被整体替换，不原地改）

/// `all` 换了才重建会话(load/切源);query 变化只 `run`
function syncFuzzySession(cfg) {
  if (fuzzyAllRef === all) return;
  if (fuzzySession) {
    guard(() => helix.fuzzy.drop(fuzzySession));
    fuzzySession = 0;
  }
  fuzzyAllRef = all;
  if (!useCoreMatch(cfg)) return;
  const views = [];
  for (const it of all) views.push(view(it));
  fuzzySession = guard(() => helix.fuzzy.session(views), 0);
}

/// 关闭/卸载时释放进程内会话（它不在核心属主表里）。
function drop_fuzzy() {
  if (fuzzySession) {
    guard(() => helix.fuzzy.drop(fuzzySession));
    fuzzySession = 0;
  }
  fuzzyAllRef = null;
}

function refilter() {
  refresh_cwd_view();
  const cfg = guard(() => helix.get_config("picker-ui"), {}) || {};
  syncFuzzySession(cfg);
  const maxn = typeof cfg.max_items === "number" && cfg.max_items > 0 ? cfg.max_items : 200;
  if (!query) {
    shown = all.slice(0, maxn);
  } else if (fuzzySession) {
    // 大列表:交给**进程内**匹配(nucleo,与核心 picker 同一套)。
    // 为什么:同是 5000 行,手写 JS 打分 7.1ms/按键,会话式进程内 ~0.4ms/按键(横评)。
    // ⚠ 必须用**会话**:一次性 filter(query, items) 要把 5000 个字符串逐项搬过边界,
    // 反而比 JS 打分慢(11.0ms)—— 这是量过之后才发现的。
    const hits = helix.fuzzy.run(fuzzySession, query, { limit: maxn });
    shown = [];
    for (const h of hits) shown.push(all[h.index]);
  } else {
    const scored = [];
    for (const it of all) {
      // 匹配对象是**看得见的**那个串,不是存下来的绝对路径
      const m = fuzzy(query, view(it));
      if (m) scored.push({ it, s: m.score });
    }
    scored.sort((a, b) => b.s - a.s);
    shown = scored.slice(0, maxn).map((x) => x.it);
  }
  if (sel >= shown.length) sel = Math.max(0, shown.length - 1);
}

function accept() {
  if (!shown.length) {
    say("pick: 没有可打开的条目");
    return "close";
  }
  const target = shown[sel];
  n_accepted++;
  const src = SOURCES[cur_source] || SOURCES.files;
  guard(() => src.open(target));
  return "close";
}

/// 只保留文件（read_tree 会返回目录；目录进入文件 picker 会被 open_file 误开）。
function files_only(entries) {
  return (Array.isArray(entries) ? entries : []).filter(
    (e) => typeof e === "string" || !e || !e.is_dir
  );
}

/// 归一化:接受 `["a","b"]` 或 `[{path|name}, …]` ✓(形状不确定 ⇒ 两种都收 ✓)
/// **出口一律是绝对路径** —— 见上面“存绝对、看相对”的说明
function normalize(entries, prefix) {
  // 前缀由调用方在**发起加载时**钉住：`read_tree` 是异步的，等它回来再取 cwd，
  // 期间用户 `:cd` 就会把相对路径拼到新目录上。
  const base = prefix === undefined ? cwd_now() : prefix;
  const list = Array.isArray(entries) ? entries : [];
  return list
    .map((x) => (typeof x === "string" ? x : x && (x.path || x.name) ? x.path || x.name : null))
    .filter((x) => typeof x === "string" && x.length > 0)
    .map((x) => to_abs(x, base));
}

/// 取文件列表:**先照先例用 read_tree 的 Promise** ✓;失败/不可用则**同步兜底** `helix.run` ✓
function load_files() {
  // 发起那一刻的 cwd：异步结果回来时即使已经 `:cd`，也仍按原来的目录解析。
  const prefix = cwd_now();
  let p = null;
  try {
    p = helix.read_tree(".");
  } catch (e) {
    say("pick: read_tree 不可用 —— " + (e && e.message ? e.message : e));
  }
  if (p && typeof p.then === "function") {
    p.then((entries) => {
      all = normalize(files_only(entries), prefix);
      refilter();
    }).catch((e) => {
      say("pick: read_tree 失败,改用同步兜底 —— " + (e && e.message ? e.message : e));
      sync_fallback(prefix);
    });
    return;
  }
  sync_fallback(prefix);
}

/// 打开的缓冲区列表 —— 形状未验证 ✗ ⇒ 兼容三种形态并在诊断里报告 ✓
/// 缓冲区列表 —— **真名来自先例** ✓(plugins/examples/picker.js:37)
///   `helix.buffer.list()` ⇒ [{id,name,path}] ✓ · `helix.buffer.focus(id)` ✓
/// (此前我猜的是 `helix.buffers()` ✗ ⇒ 诊断里显示 `bufs=none` ✓ —— 又一次"名字在清单里但挂别处" ✓)
function buffers_list() {
  const raw = guard(() => (helix.buffer && helix.buffer.list ? helix.buffer.list() : null), null);
  if (!raw) {
    say("pick: helix.buffer.list 不可用(该版本?)");
    return [];
  }
  const arr = Array.isArray(raw) ? raw : [];
  buffer_items = arr
    .map((b) => (b && (b.name || b.path) ? { id: b.id, label: String(b.name || b.path) } : null))
    .filter((x) => x !== null);
  return buffer_items.map((x) => x.label);
}
/// 打开缓冲区:按 **id** 聚焦(匿名 buffer 无 path ⇒ 必须用 id ✓,照先例 ✓)
function buffer_open(label) {
  const hit = buffer_items.find((x) => x.label === label);
  if (!hit) return false;
  return guard(() => { helix.buffer.focus(Number(hit.id)); return true; }, false);
}
let buffer_items = [];

/// 同步兜底:rg --files(gitignore 友好 ✓)→ git ls-files → find ✓;全部失败则空表 ✓
/// 输出全是**相对路径** ⇒ 按 load 时的 cwd 拼成绝对(=同一个道理:存绝对)
function sync_fallback(prefix) {
  const base = prefix === undefined ? cwd_now() : prefix;
  // 全部走 **argv**（不经 shell）：参数不拆词、不转义。
  // 第三条刻意用 `sh -c` 包着：`find` 在 Windows 上是**另一个程序**（字符串搜索），
  // 直接按 argv 调用会静默给出错误结果；包了 sh 之后 Windows 上直接失败 ⇒ guard 跳过，
  // 而不是拿错误结果污染 file 列表。
  const sources = [
    ["rg", "--files"],
    ["git", "ls-files"],
    ["sh", "-c", "find . -type f -not -path './.git/*'"],
  ];
  for (const cmd of sources) {
    const out = guard(() => helix.run(cmd), null);
    if (typeof out === "string" && out.length > 0) {
      all = out
        .split("\n")
        .map((s) => s.trim())
        .filter((s) => s.length > 0)
        .map((s) => to_abs(s, base));
      refilter();
      say("pick: 数据源 = " + JSON.stringify(cmd) + "(" + all.length + " 条)");
      return;
    }
  }
  say("pick: 没有取到文件列表(read_tree/兜底命令都不可用)");
  refilter();
}

function render(_focus, ctx) {
  const w = ctx && typeof ctx.width === "number" ? ctx.width : 80;
  const h = ctx && typeof ctx.height === "number" ? ctx.height : 20;
  const list_top = 3;                             // 内容第 0 行落在框内第 3 行
  // 底部留两行:状态行(h-2)+ 下边框(h-1) —— 少留一行会让列表压住状态行(实测踩过)
  const list_h = Math.max(1, h - list_top - 2);
  // 滚动窗口:让选中项可见(内容坐标系下只需算 top,不必逐行算屏幕 y)
  let top = 0;
  if (sel >= list_h) top = sel - list_h + 1;

  // 外框 + 标题 + 顶部分隔线
  helix.draw.rect(0, 0, w, h, { border: "round", title: "picker · " + cur_source, style: "ui.popup" });
  helix.draw.text(2, 1, [
    { text: "> ", style: "ui.virtual" },
    { text: query, style: "ui.text" },
    { text: "_", style: "ui.text.focus" },
  ], { maxWidth: Math.max(1, w - 4) });
  helix.draw.hline(1, 2, Math.max(0, w - 2), { style: "ui.virtual" });

  // 空列表不要只留一大块空白：居中给一句状态（加载中 / 无匹配）。
  if (shown.length === 0) {
    const msg = all.length === 0 ? "loading " + cur_source + "…" : "no matches";
    const y = list_top + Math.floor(list_h / 2);
    helix.draw.text(2, y, "  " + msg, {
      style: "ui.virtual",
      maxWidth: Math.max(1, w - 4),
    });
  }

  // 列表:内容坐标 = 行号;滚动只改 offset。只画可见切片(否则上万条会造上万条 op)
  helix.draw.push_scroll(1, list_top, Math.max(1, w - 2), list_h, { dy: top });
    const from = Math.max(0, top);
    const to = Math.min(shown.length, top + list_h);
    for (let idx = from; idx < to; idx++) {
      const y = list_top + idx;                    // 内容坐标(与屏幕无关)
      const is_sel = idx === sel;
      if (is_sel) helix.draw.fill(1, y, Math.max(1, w - 2), 1, { style: "ui.selection" });
      helix.draw.text(2, y, [
        { text: is_sel ? "▸ " : "  ", style: "ui.text" },
        { text: cut(view(shown[idx]), Math.max(1, w - 6)), style: "ui.text" },
      ]);
    }
  helix.draw.pop();

  // 滚动条:列表装不下时画一条(块 = 当前位置)
  if (shown.length > list_h) {
    const pos = Math.min(list_h - 1, Math.round((top / Math.max(1, shown.length - list_h)) * (list_h - 1)));
    helix.draw.vline(w - 2, list_top, list_h, { ch: "│", style: "ui.virtual" });
    helix.draw.text(w - 2, list_top + pos, "█", { style: "ui.text" });
  }

  // 底部状态行
  const tag = "[" + shown.length + "/" + all.length + "]";
  helix.draw.text(2, h - 2, tag + "  ↑↓ 移动 · Enter 打开 · Esc 关闭", {
    style: "ui.text",
    maxWidth: Math.max(1, w - 4),
  });
  // ★ 绘制必须 `return helix.draw.done()`:它把本帧的 op 交给宿主
  return helix.draw.done();
}

function open_picker(source_name) {
  if (popup !== null) return;
  const src = SOURCES[source_name] ? source_name : "files";
  cur_source = src;
  n_open++;
  query = "";
  sel = 0;
  // ★ 修正(由先例得出):`helix.read_tree(".")` 返回的是 **Promise** ✗ 不是数组 ✓
  //   (plugins/examples/picker.js:12 `helix.read_tree(".").then(entries => …)` ✓)
  //   而我先前当数组用 ⇒ `all.map` 不是函数 ⇒ 命令直接失败 ✓
  // ⇒ 改成:先给空列表 ⇒ 数据到了再重过滤(render 每帧都调 ⇒ 自然刷新 ✓)
  all = [];
  shown = [];
  guard(() => SOURCES[cur_source].load((items) => { all = items; refilter(); }));
  const cfg = guard(() => helix.get_config("picker-ui"), {}) || {};
  const id = guard(
    () =>
      helix.open_popup({
        width: cfg.width || "80%",
        height: cfg.height || "70%",
        position: "center",
        scope: SCOPE,
        render,
        onKey: (key) => {
          // 先查**声明表**（可被 `[plugins.picker-ui.keys]` 覆盖），再落到文本输入
          const action = panel_action(key);
          switch (action) {
            case "done": // 用户覆盖成了命令，已执行
              return "handled";
            case "close":
              return "close";
            case "accept":
              return accept();
            case "backspace":
              query = query.slice(0, -1);
              refilter();
              return "handled";
            case "prev":
              sel = Math.max(0, sel - 1);
              return "handled";
            case "next":
              sel = Math.min(Math.max(0, shown.length - 1), sel + 1);
              return "handled";
          }
          // 没绑定的可打印单字符 ⇒ 追加查询 ✓(多字符/特殊名一律忽略,避免误吞 ✓)
          const nm = key && key.name !== undefined ? String(key.name) : String(key);
          if (key && (key.ctrl || key.alt)) return "handled";
          if (nm.length === 1 && nm >= " " && nm !== "\u007f") {
            n_typed++;
            query += nm;
            sel = 0;
            refilter();
            return "handled";
          }
          return "handled";
        },
        onClose: () => {
          popup = null;
          drop_fuzzy();
        },
      }),
    null
  );
  if (id === null || id === undefined) {
    say("pick: open_popup 失败(该版本可能不支持)");
    return;
  }
  popup = id;
}

function close_picker() {
  const id = popup;
  popup = null;
  if (id === null) return;
  // 本插件只开 popup；close_panel 对弹窗只清 JS 注册表，会留下"还在画"的僵尸层。
  const fn = typeof helix.close_popup === "function" ? "close_popup" : "close_panel";
  try {
    helix[fn](id);
  } catch (e) {
    say("pick: " + fn + " 失败 —— " + (e && e.message ? e.message : e));
  }
  drop_fuzzy();
}

// ── 命令(不依赖 startup ⇒ 随时可用 ✓)────────────────────────────────────
helix.register_command("pick", () => {
  const a = helix.command_args();
  open_picker((a[0] || "").trim());
});
helix.register_command("pick-files", () => open_picker("files"));
helix.register_command("pick-buffers", () => open_picker("buffers"));
helix.register_command("pick-close", () => close_picker());
/// 自诊断:把 v1 依赖的事实打出来 ✓
/// 按**显示宽度**截断(核心 picker 的行渲染器仍返回字符串 ⇒ 这里只需截断)
function clip(s, width) {
  return helix.text.truncate(String(s), Math.max(1, width));
}

/// **给核心 picker 定义一个源并打开它** —— 用来验证"核心状态是否喂到 JS" ✓
/// 结构**照抄** plugins/examples/picker.js ✓(columns/items/preview/action ✓)
helix.register_command("pick-core", () => {
  guard(() =>
    helix.picker.define("picker-ui-core-demo", {
      columns: ["name", "path"],
      items: () =>
        helix.read_tree(".").then((entries) =>
          (entries || [])
            .filter((e) => e && !e.is_dir)
            // cells 显示相对;payload 用**绝对** —— 核心的 preview/action 拿到的是 payload
            .map((e) => ({
              cells: [e.name, String(e.path || "").replace(/^\.\//, "")],
              payload: [to_abs(e.path || "", cwd_now())],
            }))
        ),
      preview: (row) => ({ path: row[0], line: 0 }),
      action: (row) => helix.open_file(row[0]),
      // S6 演示:插件决定「**核心不认识的**键」做什么 ✓
      //   核心的 Esc / Enter / Tab / 翻页**走不到**这里(它们在核心前面的 match 臂里 ✓)
      //   ⇒ 所以这不会、也不可能破坏"Esc 能关 / Enter 能接受" ✓
      onKey: (e) => {
        if (!e.ctrl || e.key !== "y") return undefined;   // 只认领 C-y,其余一律交回 ✓
        onkey_hits = onkey_hits + 1;
        let sel = "";
        try {
          // 事实都来自核心推的状态馈送 ✓(事件驱动 ⇒ 不在每帧路径上 ✓)
          const ls = (helix.picker_state() || "").split("\n");
          const m = /cursor=(\d+)/.exec(ls[0] || "");
          const cur = m ? Number(m[1]) : -1;
          if (cur >= 0 && ls[cur + 1]) sel = ls[cur + 1].split("\t").join("  ");
        } catch (err) { sel = "(读状态失败)"; }
        onkey_last = sel;
        say("onKey: C-y 已处理 ⇒ " + (sel || "(无选中)"));
        return "handled";
      },
    })
  );
  const ok = guard(() => { helix.picker.run("picker-ui-core-demo"); return true; }, false);
  if (!ok) say("pick-core: helix.picker.run 失败");
  else say("pick-core: 已打开**核心** picker ⇒ 按 Esc 关闭后跑 :pick-diag 看 core= ✓");
});

/// **第一个真正使用"渲染委托"的插件渲染器** ✓
/// 用法(顺序重要 ✓):
///   1) `:pick-core`(打开**核心** picker ⇒ 它会渲染一次,从而把状态+js_id 推给 JS ✓)
///   2) `:pick-core-draw`(本命令:读状态里的 js_id ⇒ 注册渲染函数 ✓)
///      ⇒ 此后核心 picker 的**列表内容由 JS 决定** ✓(核心仍负责匹配/窗口/预览 ✓)
/// 说明:核心的 render 回调只收到 `(focus,{width,height})` ✗ ⇒ 数据一律经 `helix.picker_state()` 取 ✓
/// ② 通用**默认**渲染器(核心哨兵 id = 0 ✓)
///   真实组件 id 从 1 起(核心原子计数器 ✓)⇒ 0 空闲 ⇒ 注册 0 即为"默认" ✓
///   ⇒ 此后**所有** picker 的列表都由 JS 画 ✓(不必逐个实例注册 ✓)
function pickRender(_focus, ctx) {
      const s = guard(() => helix.picker_state(), "") || "";
      const lines = s.split("\n");
      const head = lines.shift() || "";
      const rows = lines;
      const w = (ctx && ctx.width) ? ctx.width : 60;
      // 从摘要里读**选中下标 + 查询**(核心已给 ✓ ⇒ JS 不必自己算 ✓)
      const cur = Number((/cursor=(\d+)/.exec(head) || [])[1] ?? -1);
      const q = (/query="([^"]*)"/.exec(head) || [])[1] || "";
      const out = [];
      // ① 提示行:JS 自己排版(可加自己的记号 ✓)
      out.push({ type: "text", text: clip("JS-DRAWN  q=" + q, w) });
      // ② 可见行:**CJK 感知对齐 + 逐列截断** ✓(复用本插件的 dw() ✓)
      //    单元格由核心以 \t 分好 ✓;这里只做"列对齐 + 标记选中" ✓
      for (let i = 0; i < rows.length; i++) {
        const cells = rows[i].split("\t");
        const mark = i === cur ? "▸ " : "  ";
        const body = clip(cells.join("   "), Math.max(1, w - 2));
        const padN = Math.max(0, w - dw(mark + body) - 1);
        const line = { type: "text", text: mark + body + " ".repeat(padN) };
        // ③ 选中行用**主题里的焦点样式** ✓(经 get_style 读 ⇒ 跟随主题 ✓,而非硬编码颜色 ✗)
        if (i === cur) {
          const st = guard(() => helix.get_style("ui.text.focus"), null);
          if (st) line.style = st;      // comp_layout 的节点支持 style ✓(见 docs/api/ui.md 的 el() ✓)
          else line.text = "» " + body; // 读不到样式 ⇒ 退化为可见标记 ✓(不静默 ✗)
        }
        out.push(line);
      }
      if (rows.length === 0) out.push({ type: "text", text: clip("  (无可见项)", w) });
      return out;
    }

helix.register_command("pick-core-draw", () => {
  const st = guard(() => helix.picker_state(), "");
  const idm = /js_id=(\d+)/.exec(st || "");
  if (!idm) {
    say("pick-core-draw: 状态里没有 js_id ⇒ 请先 :pick-core 让核心 picker 渲染一次");
    return;
  }
  const id = Number(idm[1]);
  const ok = guard(() => {
    helix.set_component_render(id, pickRender);
    return true;
  }, false);
  if (ok) core_draw = 1;   // ← 供 :pick-diag 断言 ✓
  say(ok ? ("pick-core-draw: 已注册 JS 渲染器(id=" + id + ")⇒ 列表现在由 JS 画 ✓")
         : "pick-core-draw: set_component_render 失败(该版本?)");
});

/// ② 注册**默认**渲染器 ⇒ **所有** picker(含 :diagnostics / 文件选择 / 符号 等)都归 JS 画 ✓
///   ⚠️ **已实测(2026-10-11, helix-js 基准 bench_picker_frame)**:每帧 **≈3.3 ms**
///      (30 行 × 3 列 + 每行样式读取)= 60fps 预算的 **19.7%** —— **每个可见 picker 每帧都付** ✗
///   ⇒ 所以它**不是**默认策略:只在明确要让 JS 接管某个 picker 时才用 ✓
///   ⇒ 若某类 picker 卡顿 ⇒ **不要**用本命令,改用 :pick-core-draw 按实例注册 ✓
helix.register_command("pick-default-draw", () => {
  const ok = guard(() => { helix.set_component_render(0, pickRender); return true; }, false);
  if (ok) def_draw = 1;
  say(ok ? "pick-default-draw: 已注册**默认**渲染器(id=0)⇒ 所有 picker 现在由 JS 画 ✓"
         : "pick-default-draw: set_component_render(0,…) 失败(核心版本过旧?)");
});

helix.register_command("pick-diag", () => {
  say(
    "pick-diag: open=" + (popup === null ? "closed" : popup) +
      " opens=" + n_open + " typed=" + n_typed + " accepted=" + n_accepted +
      " all=" + all.length + " shown=" + shown.length + " q=" + JSON.stringify(query) +
      " src=" + cur_source + " coreDraw=" + core_draw + " defDraw=" + def_draw +
      " onKeyHits=" + onkey_hits + " onKeyLast=" + JSON.stringify(onkey_last) +
      // ★ 修正:此前这里查的是 `helix.buffers` ✗ —— 但**真名是 `helix.buffer.list()`** ✓
      //   ⇒ 仪表在说谎(源已修、字段没修)⇒ 按"核查你自己的工具"这条纪律修 ✓
      " bufs=" + JSON.stringify(guard(() => (helix.buffer && helix.buffer.list ? helix.buffer.list().length : -1), -2)) +
      " bufsApi=" + (guard(() => typeof (helix.buffer && helix.buffer.list), "none")) +
      // ★ 核心 picker 的**状态馈送**(每帧由 render_picker 推送 ✓):
      //   打开核心 picker(如 helix.picker.run("files"))后即可读到它;
      //   关闭后仍保留**最后一次**快照(本实现只写不清 ✓)—— 故可关屏后再查 ✓
      " core=" + JSON.stringify(guard(() => helix.picker_state(), "n/a"))
  );
});

// ============================ node 自检导出 ============================
// 只导出**纯逻辑**(路径存绝对/看相对、归一化)。engine 加载时 `module` 未定义 ⇒ 自动跳过。
// 运行:node --test plugins/picker-ui/tests/picker-ui.test.js
if (typeof module !== "undefined" && module.exports) {
  module.exports = { to_abs, view, normalize, files_only, refresh_cwd_view, dw, cut, shouldUseCoreMatch };
}
