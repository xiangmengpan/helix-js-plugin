// dapui/plugin.js — 调试 UI（变量树 / REPL / Output / 断点 / 状态栏段）
//
// 依赖：核心的 `helix.dap.*` + 状态栏插件的外部段通道（`register_statusline_segment`）。
//
// 布局（v1.1，规格见 docs/superpowers/specs/2026-10-25-dapui-layout.md）：
//   · 右侧面板 = **变量树**（栈帧 → 作用域 → 变量，懒加载）
//   · 底侧面板 = **REPL / Output 双 tab**（tab 条是手绘的：面板 API 没有 tab 原语）
//   · 断点不占面板：`:dapui-breakpoints` 开 Picker
//   · 编辑器内：当前执行行高亮 + 行尾内联值（默认关）
//
// 面板按键：面板打开后就是布局的活动叶子 ⇒ `onKey` 直接收键（`tests/test/window_rail.rs`
// 有断言）。所以两个面板各有一套键位，`Esc` 关闭（REPL 里可打印字符都算输入，不能用 q 关）。

helix.plugin("dapui", {
  deps: [],
  version: "0.2",
  schema_version: 1,
  // fs_read/fs_write: 只用于 `~/.cache/helix/dapui-repl-history`（REPL 历史持久化）
  // adapter 子进程由核心 `helix.dap.launch` 起，插件自己不 spawn ⇒ 不需要 process。
  permissions: { fs_read: true, fs_write: true },
  onUnload: () => {
    // 核心只按属主回收命令/事件/面板/键位；只读、虚拟文本必须自己回滚。
    // 布局由核心的调试工作区负责（会话级进出），插件不再碰布局。
    clear_readonly();
    clear_decorations();
    T.ctx = null;
    T.fnBreakpoints = [];
    T.epoch++;
    reset_tree();
    T.panel_id = null;
    B.panel_id = null;
    AUTO.tree = false;
    AUTO.bottom = false;
  },
});

helix.define_config("dapui", {
  panel_size: { type: "number", default: 40, doc: "右侧变量树面板宽度(列)" },
  labels: {
    type: "enum",
    default: "en",
    options: ["en", "zh-CN"],
    doc: "树里的分组名语言（Watches/Locals/Globals… vs 监视/局部/全局…）",
  },
  status_style: {
    type: "enum",
    default: "full",
    options: ["full", "compact"],
    doc: "状态栏调试段：full=文件:行 函数 · 线程 · 停止原因 / compact=只显示会话+线程",
  },
  persist_watches: {
    type: "boolean",
    default: false,
    doc: "把监视表达式按**工作区**存盘（默认关：只在本次运行内有效，重启 hx 就清空）",
  },
  persist_breakpoints: {
    type: "boolean",
    default: true,
    doc: "把断点（含条件/命中/日志/启用状态）存到工作区 .helix/breakpoints.json",
  },
  just_my_code: {
    type: "boolean",
    default: false,
    doc: "单步时跳过**不在工作区**的源码（std/core/系统库）：落点在工作区外就自动 stepOut，最多 12 跳",
  },
  frame_name: {
    type: "enum",
    default: "short",
    options: ["short", "keeper", "full"],
    doc: "栈帧名：short=main/len（默认）/ keeper=保留类型限定 Point::len / full=完整路径 rsdbg::add",
  },
  align_columns: {
    type: "boolean",
    default: false,
    doc: "变量名补空格对齐（`a    = 2`）；默认不补，写成一格：`a = 2`",
  },
  columns_header: {
    type: "boolean",
    default: false,
    doc: "变量列表上方画一行列头（名字 / 值 / 类型）；多占 1 行，默认关",
  },
  locals_summary: {
    type: "boolean",
    default: false,
    doc: "树顶那行 `a=2 b=3` 摘要（默认关：展开 Locals 就有同样的信息，省一行）",
  },
  bottom_size: { type: "number", default: 12, doc: "底部 REPL/Output 面板高度(行)" },
  layout: {
    type: "enum",
    default: "full",
    options: ["full", "compact", "console"],
    doc: "调试工作区布局：full=右栏+底部 Console / compact=只有右栏 / console=只有底部",
  },
  open_on: {
    type: "enum",
    default: "first_stop",
    options: ["first_stop", "start", "off"],
    doc: "何时展开 dapui 布局：首次命中停止 / 会话创建时 / off=不自动展开",
  },
  bottom_page: {
    type: "enum",
    default: "output",
    options: ["output", "repl", "breakpoints"],
    doc: "底部 Console 默认页（Output / REPL / Breakpoints）",
  },
  persist_layout: {
    type: "boolean",
    default: true,
    doc: "把 :dapui-layout 选择的布局 preset 存到工作区 .helix/dapui-layout.json",
  },
  focus_on_auto_open: {
    type: "boolean",
    default: false,
    doc: "自动打开面板时把键盘焦点也给它(默认 false:面板出现但焦点留在编辑器)",
  },
  max_frames: { type: "number", default: 20, doc: "变量树里最多列多少个栈帧(0=不限)" },
  readonly_on_stop: {
    type: "enum",
    default: "off",
    options: ["off", "doc", "all"],
    doc: "命中停止时把 buffer 设为强制只读(doc=当前文件 / all=所有打开的文件),继续/结束时自动解除",
  },
  show_all_sessions: {
    type: "boolean",
    default: true,
    doc: "多会话时把每个会话都画在树里（当前会话展开，其余折叠；选中另一个会话按 Enter 切换）",
  },
  breakpoint_marks: {
    type: "boolean",
    // 默认**关**：核心的 gutter 已经画 `●/◯`（`helix-view/src/gutter.rs`），
    // 这里再插一段虚拟文本就等于"行号前后各一个标记"。
    default: false,
    doc: "在断点行首画 ●/◯ 标记（虚拟文本只能插在列 0 ⇒ 该行整体右移 1 格）",
  },
  inline_values: { type: "boolean", default: false, doc: "(实验)把 Locals 写到行尾虚拟文本，默认关" },
  inline_count: { type: "number", default: 8, doc: "行尾内联值最多显示几个 Locals" },
  output_lines: { type: "number", default: 500, doc: "Output 缓冲区保留的最大行数" },
  output_timestamps: {
    type: "boolean",
    default: false,
    doc: "Output 每行前显示 HH:MM:SS 时间戳（默认关）",
  },
  var_page: { type: "number", default: 200, doc: "变量分页每页条数（supportsVariablePaging）" },
  var_max_pages: { type: "number", default: 20, doc: "变量分页最多翻多少页（0/负值按 1 处理）" },
  highlight_current_line: {
    type: "boolean",
    default: true,
    doc: "命中时高亮当前执行行(用当前行 scope)",
  },
  current_line_scope: {
    type: "string",
    default: "dap.current-line",
    doc: "当前执行行用的主题 scope;主题没定义时按 cursorline/selection 的底色派生一个",
  },
  max_depth: { type: "number", default: 2, doc: "停止时自动展开的层数(0 = 全折叠)" },
  max_nodes: { type: "number", default: 2000, doc: "变量树节点上限(超出截断,不再发请求)" },
  sort_variables: {
    type: "enum",
    default: "none",
    options: ["none", "name", "value", "type"],
    doc: "变量排序：none=adapter 顺序（默认）/ name / value / type",
  },
});

function cfg() {
  return helix.get_config("dapui") || {};
}

/** 布尔配置：`cfg()` 只返回用户显式写过的键，所以缺省值要调用方给。 */
function bool_opt(key, fallback) {
  const v = cfg()[key];
  return v === undefined || v === null ? fallback : !!v;
}

function num(key, fallback) {
  const n = Math.floor(Number(cfg()[key]));
  return Number.isFinite(n) && n > 0 ? n : fallback;
}

function output_cap() {
  return num("output_lines", 500);
}
function var_page() {
  return num("var_page", 200);
}
function var_max_pages() {
  return Math.max(1, num("var_max_pages", 20));
}

/** 主题定义了语义 scope 就用它，否则回退（`dap.*` 不是所有主题都有）。 */
function theme_style(primary, fallback) {
  try {
    return helix.get_style(primary) ? primary : fallback;
  } catch (e) {
    return fallback;
  }
}

// ============================ 布局 preset ============================

/** `:dapui-layout` 的本次运行覆盖（配置仍作为默认）。 */
const LAYOUT = {
  override: null,
  loaded: false,
  panel_size: null,
  bottom_size: null,
  bottom_page: null,
};

function layout_name() {
  const want = LAYOUT.override || String(cfg().layout || "full");
  return ["full", "compact", "console"].includes(want) ? want : "full";
}

function layout_store_path() {
  try {
    const cwd = String(helix.cwd() || "").replace(/[\\/]+$/, "");
    return cwd ? cwd + "/.helix/dapui-layout.json" : null;
  } catch (e) {
    return null;
  }
}

function layout_save() {
  if (!bool_opt("persist_layout", true)) return;
  const path = layout_store_path();
  if (!path || typeof helix.write_file !== "function") return;
  const page =
    B.panel_id !== null && ["output", "repl", "breakpoints"].includes(B.tab)
      ? B.tab
      : bottom_page_cfg();
  const payload = {
    layout: layout_name(),
    panel_size: LAYOUT.panel_size || num("panel_size", 40),
    bottom_size: LAYOUT.bottom_size || num("bottom_size", 12),
    bottom_page: page,
  };
  try {
    helix.write_file(path, JSON.stringify(payload, null, 2) + "\n");
  } catch (e) {
    /* ignore */
  }
}

function layout_load() {
  if (LAYOUT.loaded) return;
  LAYOUT.loaded = true;
  if (!bool_opt("persist_layout", true)) return;
  const path = layout_store_path();
  if (!path || typeof helix.read_file !== "function") return;
  try {
    const data = JSON.parse(helix.read_file(path));
    if (!data) return;
    if (["full", "compact", "console"].includes(data.layout)) {
      LAYOUT.override = data.layout;
    }
    const panel = Math.floor(Number(data.panel_size));
    if (Number.isFinite(panel) && panel > 0) LAYOUT.panel_size = panel;
    const bottom = Math.floor(Number(data.bottom_size));
    if (Number.isFinite(bottom) && bottom > 0) LAYOUT.bottom_size = bottom;
    if (["output", "repl", "breakpoints"].includes(data.bottom_page)) {
      LAYOUT.bottom_page = data.bottom_page;
    }
  } catch (e) {
    /* 文件不存在/坏数据：用配置默认 */
  }
}

function bottom_page_cfg() {
  return LAYOUT.bottom_page || cfg().bottom_page || "output";
}

function has_session() {
  try {
    return (helix.dap.sessions() || []).length > 0;
  } catch (e) {
    return false;
  }
}

/** 当前 active 的是不是 debug 工作区（核心 layout 快照带 workspace）。 */
function in_debug_workspace() {
  try {
    if (!helix.layout || !helix.layout.get) return true; // 老核心/测试夹具
    const dump = helix.layout.get();
    // 老快照没有 workspace 字段 ⇒ 保持旧行为（不再额外判断）。
    if (!dump || dump.workspace === undefined) return true;
    return dump.workspace === "debug";
  } catch (e) {
    return true;
  }
}

/** 按 layout preset 补齐/收起面板；返回是否至少有一块面板在场。 */
function apply_layout(auto) {
  // `open_on = "off"` 只影响自动展开；显式命令/按键仍可打开。
  if (auto && cfg().open_on === "off") return false;

  const layout = layout_name();
  if (layout === "console") {
    if (T.panel_id !== null) close_tree();
    if (B.panel_id === null) open_bottom(bottom_page_cfg(), auto);
    return B.panel_id !== null;
  }
  if (layout === "compact") {
    if (B.panel_id !== null) close_bottom();
    if (T.panel_id === null) open_tree(auto);
    return T.panel_id !== null;
  }
  // full
  if (T.panel_id === null) open_tree(auto);
  if (B.panel_id === null) open_bottom(bottom_page_cfg(), auto);
  return T.panel_id !== null || B.panel_id !== null;
}

/** 顶层面板 section 之间跳转（Tab / S-Tab）。 */
function jump_section(dir) {
  const sections = [];
  T.nodes.forEach((n, i) => {
    if (n.section) sections.push(i);
  });
  if (sections.length === 0) return "ignore";
  let target;
  if (dir > 0) target = sections.find((i) => i > T.cursor);
  else target = [...sections].reverse().find((i) => i < T.cursor);
  if (target === undefined) target = dir > 0 ? sections[0] : sections[sections.length - 1];
  T.cursor = target;
  return "handled";
}

/** 在树里按 id 找节点（跨 session 包装）。 */
function find_by_id(list, id) {
  for (const node of list || []) {
    if (node.id === id) return node;
    const hit = find_by_id(node.children, id);
    if (hit) return hit;
  }
  return null;
}

function variables_group_node() {
  return find_by_id(T.roots, "variables");
}

/** 把一棵子树整体下移 d 层（多会话包装时用）。 */
function bump_depth(node, d) {
  node.depth = (node.depth || 0) + d;
  for (const child of node.children || []) bump_depth(child, d);
  return node;
}

// ============================ 状态 ============================

/** 右侧面板：变量树 */
const T = {
  panel_id: null,
  /** 根层节点（树本体；`nodes` 是它按"可见"展平后的结果） */
  roots: [],
  nodes: [],
  cache: {},
  cursor: 0,
  /** 本次停止的上下文:`{ id, thread, frame, source, line }` */
  ctx: null,
  /** 最近一次停止的原因（`step` / `breakpoint` / `exception` …），just-my-code 用 */
  lastStopReason: "",
  /** 最近一次停止的附加说明（DAP `stopped.text`，异常/断点命中时可能有） */
  lastStopText: "",
  lastStopDescription: "",
  /** DAP `exceptionInfo` 的最近结果（异常停止时） */
  exceptionInfo: null,
  /** 监视表达式(跨停止保留,只在本进程内) */
  watches: [],
  /** 函数断点表达式（DAP setFunctionBreakpoints） */
  fnBreakpoints: [],
  /** 变量树过滤串（`/` 设置；空 = 不过滤） */
  filter: "",
  /** 变量树多选：`{ anchor, selected:Set<id> }`；null = 普通模式 */
  multi: null,
  /** 上次 `dap-exited` 的退出码（`terminated` 时决定要不要留着 Output） */
  exit: null,
  /** 异步请求代次：`continued/terminated/新 stop` 递增，迟到的栈帧响应直接丢弃 */
  epoch: 0,
  /** `flatten()` 全量重建次数（测试用；展开/折叠走增量，不应递增） */
  rebuilds: 0,
};

/** 函数断点按 adapter 隔离（同名 adapter 的多会话共享同一张表）。 */
const FN_BPS_BY_ADAPTER = new Map();
/** 异常过滤器选择按会话隔离（adapter 自己记住实际状态，这里只恢复 UI）。 */
const EX_FILTERS_BY_SESSION = new Map();
/** 异常过滤器条件：session id -> Map(filterId -> condition)。 */
const EX_CONDITIONS_BY_SESSION = new Map();
/** 持久化用：adapter 名 -> 最近一次异常过滤器/条件（跨重启恢复 UI）。 */
const EX_FILTERS_BY_ADAPTER = new Map();
const EX_CONDITIONS_BY_ADAPTER = new Map();

/** 会话显示名/固定只存在本进程（不写磁盘；重启后回到 adapter 名）。 */
const SESSION_LABELS = new Map();
const SESSION_PINS = new Set();

/** 模块/已加载源码的按会话缓存：DAP event 增量维护，Picker 打开时先用缓存。 */
const MODULES_BY_SESSION = new Map();
const SOURCES_BY_SESSION = new Map();

function modules_of(sid) {
  let m = MODULES_BY_SESSION.get(sid);
  if (!m) {
    m = new Map();
    MODULES_BY_SESSION.set(sid, m);
  }
  return m;
}

function sources_of(sid) {
  let m = SOURCES_BY_SESSION.get(sid);
  if (!m) {
    m = new Map();
    SOURCES_BY_SESSION.set(sid, m);
  }
  return m;
}

function source_cache_key(s) {
  if (!s) return "";
  if (s.path) return "p:" + s.path;
  if (s.sourceReference !== null && s.sourceReference !== undefined) {
    return "r:" + s.sourceReference;
  }
  return "n:" + String(s.name || "?");
}

function clear_session_caches(sid) {
  MODULES_BY_SESSION.delete(sid);
  SOURCES_BY_SESSION.delete(sid);
}

function ex_conditions(sid) {
  let map = EX_CONDITIONS_BY_SESSION.get(sid);
  if (!map) {
    map = new Map();
    EX_CONDITIONS_BY_SESSION.set(sid, map);
  }
  return map;
}

function seed_exception_state(sid, adapter) {
  if (!adapter) return;
  const filters = EX_FILTERS_BY_ADAPTER.get(adapter);
  if (filters) EX_FILTERS_BY_SESSION.set(sid, filters.slice());
  const conds = EX_CONDITIONS_BY_ADAPTER.get(adapter);
  if (conds) EX_CONDITIONS_BY_SESSION.set(sid, new Map(conds));
}

function remember_exception_state(session) {
  const adapter = session && session.name ? String(session.name) : "";
  if (!adapter) return;
  EX_FILTERS_BY_ADAPTER.set(
    adapter,
    (EX_FILTERS_BY_SESSION.get(session.id) || []).slice(),
  );
  const conds = EX_CONDITIONS_BY_SESSION.get(session.id);
  if (conds && conds.size > 0) EX_CONDITIONS_BY_ADAPTER.set(adapter, new Map(conds));
  else EX_CONDITIONS_BY_ADAPTER.delete(adapter);
  breakpoints_save();
}

/** 发送异常过滤器；有条件时走 raw `filterOptions`，否则保持原来的 typed API。 */
function send_exception_filters(session, filters) {
  const conds = EX_CONDITIONS_BY_SESSION.get(session.id) || new Map();
  const filterOptions = filters
    .filter((f) => conds.get(f))
    .map((f) => ({ filterId: f, condition: conds.get(f) }));
  if (filterOptions.length > 0) {
    return helix.dap.request("setExceptionBreakpoints", { filters, filterOptions });
  }
  return helix.dap.set_exception_breakpoints(filters);
}

/** 当前已勾选的过滤器（用于条件命令重发）。 */
function current_exception_filters(session) {
  return (
    EX_FILTERS_BY_SESSION.get(session.id) ||
    ((session && session.filters) || []).filter((f) => f.default).map((f) => f.filter)
  );
}
/** 旧版全局文件没有 `adapter` 字段：归第一个建立的会话。 */
const FN_BPS_LEGACY = T.fnBreakpoints;

/** 监视表达式按 adapter 隔离；持久化文件仍沿用工作区级格式。 */
const WATCHES_BY_SESSION = new Map();
const WATCH_LEGACY = T.watches;

function sync_watches() {
  const session = active_session();
  if (!session) {
    T.watches = WATCH_LEGACY;
    return;
  }
  const key = fn_session_key(session);
  if (!WATCHES_BY_SESSION.has(key)) {
    const seed = WATCH_LEGACY.slice();
    WATCHES_BY_SESSION.set(key, seed);
    WATCH_LEGACY.length = 0;
  }
  T.watches = WATCHES_BY_SESSION.get(key);
}

/** 当前会话的函数断点列表（`T.fnBreakpoints` 只是视图）。 */
function fn_session_key(session) {
  return session && session.name ? String(session.name) : "default";
}

function sync_fn_breakpoints() {
  const session = active_session();
  if (!session) {
    T.fnBreakpoints = FN_BPS_LEGACY;
    return;
  }
  const key = fn_session_key(session);
  if (!FN_BPS_BY_ADAPTER.has(key)) {
    const seed = FN_BPS_LEGACY.slice();
    FN_BPS_BY_ADAPTER.set(key, seed);
    // 旧文件无 adapter：只归第一个会话，避免每次换 adapter 都重复推。
    FN_BPS_LEGACY.length = 0;
  }
  T.fnBreakpoints = FN_BPS_BY_ADAPTER.get(key);
}

/** 面板是否由我们自动打开（终止/退出时负责关掉，别留一个空树）。 */
const AUTO = { tree: false, bottom: false };

/** 只读联动状态：`readonly_on_stop` 打开时由我们置位，继续/结束时**只撤销我们自己置的**（幂等）。 */
const RO = { applied: false };

/** 数据断点：按会话 id 存（`setDataBreakpoints` 每次替换整张表）。 */
const DATA_BPS = new Map();
/** 数据断点的持久化描述：adapter + 变量路径 + accessType。 */
const DATA_BP_SPECS = [];
/** 指令断点的持久化描述：adapter + 指令地址（address 为 adapter 给的字符串）。 */
const INSTR_BP_SPECS = [];

function data_specs_for(session) {
  if (!session) return [];
  return DATA_BP_SPECS.filter((s) => !s.adapter || s.adapter === session.name);
}

/** 规格里的变量路径。旧文件只有 `scope + name` ⇒ 回退成两段路径。 */
function data_spec_path(spec) {
  if (spec && Array.isArray(spec.path) && spec.path.length > 0) {
    return spec.path.map(String);
  }
  const path = [];
  if (spec && spec.scope) path.push(String(spec.scope));
  if (spec && spec.name) path.push(String(spec.name));
  return path;
}

function same_path(a, b) {
  return (
    Array.isArray(a) &&
    Array.isArray(b) &&
    a.length === b.length &&
    a.every((seg, i) => seg === b[i])
  );
}

/** 在某个 variablesReference 下按名字找直接子项（支持分页；找不到 ⇒ null）。 */
function find_variable_ref(ref, name) {
  let start = 0;
  let prevFirst = null;
  const scan = () =>
    helix.dap.variables(ref, undefined, start, var_page()).then((vars) => {
      const list = vars || [];
      const hit = list.find((v) => String(v.name) === name);
      if (hit) return hit;
      if (list.length !== var_page()) return null;
      // adapter 不认分页时会原地返回同一页 ⇒ 别一路翻到上限
      const first = list[0] ? String(list[0].name) : "";
      if (first === prevFirst) return null;
      prevFirst = first;
      start += var_page();
      if (start >= var_page() * var_max_pages()) return null;
      return scan();
    });
  return scan();
}

function data_bp_skip(sid, path, reason) {
  output_push(`[data-breakpoint] 跳过 ${path.join(".")}（${reason}）`, "error", sid);
}

/** 新停止后按变量路径重新解析 dataId（dataId 不跨会话/重启稳定）。 */
function restore_data_breakpoints(session) {
  if (!session || !T.ctx || !T.ctx.frame) return;
  const specs = data_specs_for(session);
  if (specs.length === 0) return;
  const sid = session.id;
  const frame = T.ctx.frame;
  helix.dap
    .scopes(frame)
    .then(async (scopes) => {
      const list = [];
      for (const s of specs) {
        const path = data_spec_path(s);
        if (path.length < 2) {
          data_bp_skip(sid, path, "缺少变量路径");
          continue;
        }
        const scope = (scopes || []).find(
          (sc) => String(sc.raw_name || sc.name || "") === path[0],
        );
        if (!scope) {
          data_bp_skip(sid, path, "作用域不存在");
          continue;
        }
        let ref = scope.variablesReference;
        let missing = null;
        for (let i = 1; i < path.length - 1; i += 1) {
          const child = await find_variable_ref(ref, path[i]).catch(() => null);
          if (!child) {
            missing = path.slice(0, i + 1).join(".");
            break;
          }
          ref = child.variablesReference;
        }
        if (missing) {
          data_bp_skip(sid, path, `变量不存在（${missing}）`);
          continue;
        }
        const name = path[path.length - 1];
        let info = null;
        try {
          info = await dap_data_breakpoint_info(ref, name, frame);
        } catch (e) {
          data_bp_skip(sid, path, err_msg(e));
          continue;
        }
        if (!info || !info.dataId) {
          data_bp_skip(sid, path, "adapter 无法解析这个变量");
          continue;
        }
        list.push({
          dataId: info.dataId,
          accessType: s.accessType,
          name,
          path,
          description: info.description || "",
        });
      }
      if (list.length === 0) return;
      DATA_BPS.set(sid, list);
      await dap_set_data_breakpoints(
        list.map((b) => ({ dataId: b.dataId, accessType: b.accessType })),
      );
    })
    .catch(() => {
      /* best effort：不打断停止流程 */
    });
}

function data_bps_for(sid) {
  if (sid === undefined || sid === null) return [];
  let list = DATA_BPS.get(sid);
  if (!list) {
    list = [];
    DATA_BPS.set(sid, list);
  }
  return list;
}

/** 底部面板：REPL / Output / Breakpoints */
const B = {
  panel_id: null,
  /** "repl" | "output" | "breakpoints" */
  tab: "repl",
  input: "",
  history: [],
  /** REPL 续行中（括号没配平） */
  more: false,
  /** REPL 补全候选（`{ items, idx }`；空 = 没有候选） */
  comp: { items: [], idx: -1 },
  /** 历史是否已尝试加载 */
  hist_loaded: false,
  pos: -1,
  /** REPL 转录（回显 / 结果 / 报错） */
  transcript: [],
  /** DAP output 环形缓冲（每条带会话 id；渲染时只取当前会话 + 全局构建输出） */
  output: [],
  /** 是否跟随尾部 */
  follow: true,
  /** Output 页滚动偏移（0 = 跟随尾部）；显式初始化，避免空页按 k 得到 NaN */
  scroll: 0,
  /** Output 过滤串（空 = 不过滤） */
  out_filter: "",
  /** Output 会话过滤（null = 全部；否则只看该 sid + 全局构建输出） */
  out_session: null,
  /** 断点 tab 的光标（在可见断点列表里的下标） */
  bp_cursor: 0,
  /** 批量操作：被标记的断点 key（`bp_key`） */
  bp_marks: new Set(),
  /** 只看某个文件的断点（null = 全部） */
  bp_filter: null,
};

/**
 * 焦点回编辑器（面板保留 —— 调试时最常见：看一眼代码再回来）。
 *
 * 两个坑：
 * ① **不能硬编码 pane id 0**（虽然本机编辑器恰好是 0，但那是布局给的，不是契约）⇒ 从
 *    `pane.list()` 里按 kind 找；
 * ② **`C-\` 在传统终端编码里就是 `0x1C`，与 `C-4` 同码** —— 实测本机的 termina 把它解析成
 *    `name:"4", ctrl:true`。所以两个名字都认（否则"回编辑器"这个键在某些终端上永远无效）。
 */
function focus_editor() {
  let id = 0;
  try {
    const list = helix.pane.list() || [];
    const ed = list.find((p) => p.kind === "EditorView");
    if (ed) id = ed.id;
  } catch (e) {
    /* 拿不到 pane 列表：退回 0（老行为） */
  }
  helix.pane.focus(id);
  note_focus(null);
  return "handled";
}

/** `C-\` / `C-4`（同码）都算"回编辑器"。 */
function is_focus_editor_key(key) {
  return !!key.ctrl && (key.name === "\\" || key.name === "4");
}

/// 弹窗尺寸：**按视口夹紧**（自适应终端）。
///
/// 早先三个弹窗都写死宽高（`64×6` / `60×18` / `60×16`）：小终端上底部会被切掉，
/// 大终端上又浪费。这里统一成"想要多少 → 夹到视口以内"（边框各留 1 格 + 上下留 2 行余量）。
/// 拿不到视口（旧二进制 / 测试夹具）⇒ 80×24 兜底，与旧行为一致。
function popup_box(want_w, want_h) {
  let vw = 80;
  let vh = 24;
  try {
    const vp = helix.viewport ? helix.viewport() : null;
    if (vp && vp[0] > 0 && vp[1] > 0) {
      vw = vp[0];
      vh = vp[1];
    }
  } catch (e) {
    // 没有视口信息 ⇒ 用兜底值
  }
  return {
    width: Math.min(Math.max(20, want_w), Math.max(20, vw - 4)),
    height: Math.min(Math.max(3, want_h), Math.max(3, vh - 4)),
  };
}

function say(msg) {
  helix.echo("dapui: " + msg);
}

function err_msg(e) {
  // 核心抛给 JS 的 API 错误是**字符串**（不是 Error 对象）⇒ 两种都要认
  return String(e && e.message ? e.message : e);
}

// ============================ 弹层：输文本 / 选一项 ============================
// 为什么不用 Picker 的 onKey:
//   核心合同——**纯字符键永不交给 picker 的插件钩子**（拾字安全阀，picker.rs:1305）。
//   所以“在 picker 里按 d 删断点”这类需求根本无法实现;而面板/弹层的 onKey 收全部键。
/** 上一次把焦点送进的是哪个面板（`:dapui-focus` 无参数时在两个之间轮换）。 */
let last_panel = "tree";

/// just-my-code：连续 auto-stepOut 的跳数（落到自己代码 / 非单步原因时归零）
const SKIP = { hops: 0, total: 0 };

/// 当前焦点在哪个 dapui 面板里（`"tree"` / `"bottom"` / `null`）。
/// 为什么要自己记:render 的 `focus` 参数是**JS 节点**的焦点（我们的面板是 draw API，
/// 没有节点焦点）⇒ 它永远是 null，不能拿来判断"面板有没有键盘焦点"。
const FOCUS = { where: null };

function note_focus(where) {
  FOCUS.where = where;
  if (where === "tree" || where === "bottom") last_panel = where;
}

/** 把焦点还给 dapui 面板（弹层关闭后焦点会回编辑器）。 */
function refocus_panel() {
  // 两个面板都开着时按“最后聚焦的那个”回去（否则底部弹窗提交后会莫名跳到树）。
  if (last_panel === "bottom" && B.panel_id !== null) {
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
    return;
  }
  if (T.panel_id !== null) {
    last_panel = "tree";
    helix.pane.focus_panel(T.panel_id);
    note_focus("tree");
    return;
  }
  if (B.panel_id !== null) {
    last_panel = "bottom";
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
  }
}

function ask_text(title, initial, on_submit) {
  // 交给核心（`helix.dialog.prompt`）：与 filetree 的输入弹窗**同一套**渲染与输入
  // （圆角框 + 引擎权威的 input：光标/方向键/粘贴/IME）。
  if (!helix.dialog || !helix.dialog.prompt) {
    say("这个版本没有 helix.dialog.prompt（输入弹层不可用）");
    return;
  }
  helix.dialog.prompt({
    title,
    value: initial === null || initial === undefined ? "" : String(initial),
    on_submit: (v) => {
      on_submit(v);
      refocus_panel();
    },
    on_cancel: () => refocus_panel(),
  });
}

/**
 * 多选列表：`items: [{label, value}]，initial 是已选 value 集合。
 * 交给核心（`helix.dialog.select({multi:true})`）：列表渲染、窗口化、j/k/Space/Enter 全在核心。
 */
function ask_multi(title, items, enabled, on_done) {
  if (!helix.dialog || !helix.dialog.select) {
    say("这个版本没有 helix.dialog.select（多选弹层不可用）");
    return;
  }
  helix.dialog.select({
    title,
    multi: true,
    items: items.map((it) => ({ label: it.label || it.value, value: it.value })),
    initial: [...(enabled || [])],
    on_pick: (picked) => on_done(picked || []),
  });
}

/**
 * 单选列表：`items: [{label, value}]`；Enter 选中、Esc 取消。
 * 与 `ask_multi` 同一套核心弹层 —— 列表渲染/窗口化/键位不再各写一份。
 */
function ask_choice(title, items, on_pick) {
  if (!helix.dialog || !helix.dialog.select) {
    say("这个版本没有 helix.dialog.select（选择弹层不可用）");
    return;
  }
  helix.dialog.select({
    title,
    multi: false,
    items: items.map((it) => ({ label: it.label, value: it.value })),
    on_pick: (picked) => {
      const v = picked && picked.length ? picked[0] : null;
      if (v !== null) on_pick(v);
      refocus_panel();
    },
  });
}

function active_session() {
  const list = helix.dap.sessions() || [];
  return list.find((s) => s.active) || list[0] || null;
}

function short_path(p) {
  if (!p) return "?";
  const parts = String(p).split("/");
  return parts[parts.length - 1] || p;
}

/// nerd-font 图标（与主题/其它段一致的字体族；别用 `⏸ ▶ ⏳ ■` 这种会跟图标字体不搭）。
function state_icon(state) {
  switch (state) {
    case "stopped":
      return "\uf04c"; // pause
    case "running":
      return "\uf04b"; // play
    case "starting":
      return "\uf017"; // clock
    default:
      return "\uf04d"; // stop
  }
}

function session_badge() {
  const s = active_session();
  if (!s) return "no session";
  let text = `#${s.id} ${state_icon(s.state)}`;
  if (s.state === "stopped" && s.thread !== null && s.thread !== undefined) {
    text += ` t${s.thread}`;
  }
  return text;
}

// ============================ 变量树 ============================

/** 分组/标记文案（`[plugins.dapui] labels = "en" | "zh-CN"`）。 */
const LABELS = {
  en: {
    watches: "Watches",
    callStack: "Call Stack",
    variables: "Variables",
    running: "running…",
    systemFrames: (n) => `… +${n} system frames`,
    noSource: "(no source)",
    expensive: "expensive",
    noSession: "no session",
    sessions: (n) => ` (${n} sessions)`,
    switchHint: "Enter: switch to this session / expand for frames",
    colName: "name",
    colValue: "value",
    colType: "type",
    empty: "(empty)",
    noMatch: "no match",
  },
  "zh-CN": {
    watches: "监视",
    callStack: "调用栈",
    variables: "变量",
    running: "运行中…",
    systemFrames: (n) => `… 还有 ${n} 个系统帧`,
    noSource: "(无源码)",
    expensive: "expensive",
    noSession: "没有会话",
    sessions: (n) => ` (${n} 个会话)`,
    switchHint: "按 Enter 切到该会话 / 展开看栈帧",
    colName: "名字",
    colValue: "值",
    colType: "类型",
    empty: "(空)",
    noMatch: "没有匹配",
  },
};

/** adapter 给的作用域名 → 当前语言的分组名（认不出的原样保留，比如 V8 的 "Closure"）。 */
const SCOPE_NAMES = {
  locals: { en: "Locals", "zh-CN": "局部" },
  globals: { en: "Globals", "zh-CN": "全局" },
  registers: { en: "Registers", "zh-CN": "寄存器" },
  arguments: { en: "Arguments", "zh-CN": "参数" },
  meta: { en: "Meta", "zh-CN": "元信息" },
  watches: { en: "Watches", "zh-CN": "监视" },
};

function L() {
  const want = String(cfg().labels || "en");
  return LABELS[want] || LABELS.en;
}

function scope_label(name) {
  const key = String(name || "").toLowerCase();
  const row = SCOPE_NAMES[key];
  if (!row) return String(name || "");
  return row[String(cfg().labels || "en")] || row.en;
}

function reset_tree() {
  T.roots = [];
  T.nodes = [];
  T.cache = {};
  T.cursor = 0;
  T.multi = null;
}

/**
 * 拉树。`opts.keep = {thread?, frame?}`：面板里手动切过线程/帧时要尊重它，
 * 否则会被会话快照里的“引擎当前线程/帧”盖回去（`dap-stopped` 不带 keep ⇒ 回到引擎那个）。
 */
function load_roots(opts) {
  watches_load(); // 首次建树时把持久化的监视表达式读进来
  const session = active_session();
  const keep = (opts && opts.keep) || {};
  const epoch = ++T.epoch;
  reset_tree();
  // 切会话/切帧时先清新文件之前的旧文件装饰（clear_decorations 只认当前 T.ctx.source）。
  if (T.ctx && T.ctx.source) {
    try { helix.set_virtual_text(T.ctx.source); } catch (e) { /* ignore */ }
  }
  if (!session || session.thread === null || session.thread === undefined) {
    T.ctx = null;
    return;
  }
  if (session.state !== "stopped") {
    T.ctx = null;
    T.roots = [{ id: "running", depth: 0, kind: "note", label: L().running, value: "" }];
    flatten();
    return;
  }
  const thread = keep.thread !== undefined && keep.thread !== null ? keep.thread : session.thread;
  const frame = keep.frame !== undefined && keep.frame !== null ? keep.frame : session.frame ? session.frame.id : null;
  T.ctx = { id: session.id, thread, frame };
  T.roots = [{ id: "loading", depth: 0, label: "…", value: "loading" }];
  flatten();

  helix.dap
    .stack_frames(thread)
    .then((frames) => {
      // 期间 continued/terminated/新 stop 都会递增 epoch ⇒ 旧响应直接丢弃。
      if (epoch !== T.epoch || !T.ctx) return;
      const list = frames || [];
      // just-my-code：**单步**落到工作区外的源码（std/core/系统库）就自动 stepOut。
      // 只对 `reason === "step"` 生效 —— 断点/异常停在库里时必须原地停住给你看。
      if (list.length > 0 && bool_opt("just_my_code", false) && T.lastStopReason === "step") {
        const top = list[0];
        if (top && top.source && !in_workspace(top.source) && SKIP.hops < 12) {
          SKIP.hops += 1;
          SKIP.total += 1;
          helix.dap
            .request("stepOut", { threadId: thread })
            .catch(() => {
              /* adapter 不支持就放弃，别卡住 */
              SKIP.hops = 12;
            });
          return; // 这次中间帧不画（下一拍会再来一次 dap-stopped）
        }
        if (top && (!top.source || in_workspace(top.source))) {
          if (SKIP.total > 0) {
            say(`已跳过 ${SKIP.total} 层库代码（just_my_code）`);
          }
          SKIP.hops = 0;
          SKIP.total = 0;
        }
      }
      if (list.length === 0) {
        T.roots = [{ id: "noframes", depth: 0, label: "(没有栈帧)", value: "" }];
        flatten();
        return;
      }
      const currentId = T.ctx && T.ctx.frame;
      const ordered = list
        .slice()
        .sort((a, b) => (a.id === currentId ? -1 : b.id === currentId ? 1 : 0));
      T.ctx.frame = ordered[0].id;
      // 内联值要"当前帧的文件 + 行"：会话快照的 frame 没有 source 字段，从栈帧里记下来
      T.ctx.source = ordered[0].source || null;
      T.ctx.line = ordered[0].line || 0;
      // 装饰（当前行高亮/内联值）依赖上面这两个字段 —— 它们是**异步**才有的，
      // 所以在栈帧回来之后才重写（handler 里同步调会拿到 undefined ⇒ 什么都不画）。
      refresh_decorations();

      // 栈帧分组：**有源码的**（你自己的代码）平铺；**没有源码的**（libc/加载器里的
      // `__libc_start_main@@GLIBC_2.34`、`_start` …）折叠成一行 —— 否则树里一半是噪音。
      // 当前帧永远在第一个（即使它没有源码），因为 scopes 用的是它。
      const maxFrames = Math.max(0, Math.floor(Number(cfg().max_frames) || 0));
      const current = ordered[0];
      // 系统帧：没源码 / 仍是 mangled / **源码不在当前工作区**（std/core 的库源码）。
      // 最后那条是关键：核心已经 demangle 过，`call_once`/`lang_start` 看着像人话，
      // 但它们是 std 的实现，不该和你的 `main` 挤在顶层。
      const isSystem = (f) => !f.source || looks_mangled(f.name) || !in_workspace(f.source);
      const withoutSource = ordered.filter((f) => isSystem(f) && f.id !== current.id);
      const withSource = ordered.filter((f) => !isSystem(f) && f.id !== current.id);
      // 缩短后的名字：同屏重名时补 `(模块)` 消歧（只给重名的那几个加）
      const mode = String(cfg().frame_name || "short");
      // 只统计**会显示在顶层**的帧（`current` + 有源码的）——
      // 折叠进系统组的那些同名帧（lldb 会给 `main` 额外一帧无源码的）不该触发消歧
      const shown = [current, ...withSource].map((f) => frame_display(f.name, mode));
      const counts = {};
      for (const n of shown) counts[n] = (counts[n] || 0) + 1;
      const labelOf = (f) => {
        let n = frame_display(f.name, mode);
        // 重名才补 `(模块)`；同一个函数出现在多帧（递归/回调）不算重名
        if (mode !== "full" && counts[n] > 1) {
          const segs = strip_generics(String(f.name || "")).split("::").filter(Boolean);
          const plain = segs.length > 1 ? segs[segs.length - 2] : "";
          // 只有**真的是另一个函数**才算重名：同一个函数的多帧
          // （`rsdbg::main` 与 `rsdbg::main::{closure#0}`）不算。
          const mine = strip_generics(String(f.name || ""));
          const other = [current, ...withSource].some((g) => {
            if (g === f || frame_display(g.name, mode) !== n) return false;
            const them = strip_generics(String(g.name || ""));
            return !them.startsWith(mine) && !mine.startsWith(them);
          });
          if (other && plain && plain !== n) n = `${n} (${plain})`;
        }
        return n.endsWith(")") ? n : `${n}()`;
      };
      const frameNode = (f) => ({
        id: "f" + f.id,
        depth: 1,
        kind: "frame",
        // 名字后面加 `()`：一眼区分"函数"和"变量"
        label: labelOf(f),
        value: "",
        hint: f.source
          ? `${short_path(f.source)}:${f.line + 1}`
          : L().noSource,
        frame: f.id,
        source: f.source || null,
        line: f.line || 0,
        expandable: true,
        expanded: false,
      });
      const limit = maxFrames > 0 ? maxFrames : withSource.length;
      const frameRoots = [frameNode(current)]
        .concat(withSource.slice(0, limit).map(frameNode));
      if (withoutSource.length > 0) {
        frameRoots.push({
          id: "sysframes",
          depth: 1,
          kind: "note",
          label: L().systemFrames(withoutSource.length),
          value: "",
          expandable: true,
          expanded: false,
          children: withoutSource.map((f) => ({ ...frameNode(f), depth: 2 })),
        });
      }

      // 单个面板里的 section：Call Stack / Variables（Watch 单独在最上面）。
      const callstack = {
        id: "callstack",
        depth: 0,
        kind: "group",
        section: true,
        label: L().callStack,
        value: "",
        expandable: true,
        expanded: true,
        children: frameRoots,
      };
      const variables = {
        id: "variables",
        depth: 0,
        kind: "group",
        section: true,
        label: L().variables,
        value: "",
        expandable: true,
        expanded: true,
        children: [],
      };
      let roots = [callstack, variables];

      // ── 多会话：每个会话一个节点（当前展开，其余折叠）──
      const allSessions = helix.dap.sessions() || [];
      if (cfg().show_all_sessions !== false && allSessions.length > 1) {
        const head = (sess) => {
          const custom = SESSION_LABELS.get(sess.id);
          return (
            `#${sess.id} ${state_icon(sess.state)}` +
            `${sess.thread !== null && sess.thread !== undefined ? " t" + sess.thread : ""}` +
            `${sess.active ? " (当前)" : ""}` +
            `${custom ? " · " + custom : ""}` +
            `${SESSION_PINS.has(sess.id) ? " ★" : ""}`
          );
        };
        const others = allSessions
          .filter((sess) => sess.id !== session.id)
          .sort(
            (a, b) =>
              Number(SESSION_PINS.has(b.id)) - Number(SESSION_PINS.has(a.id)) ||
              Number(a.id) - Number(b.id),
          )
          .map((sess) => ({
            id: "s" + sess.id,
            depth: 0,
            label: head(sess),
            value: sess.name || "",
            session: sess.id,
            thread: sess.thread,
            expandable: sess.thread !== null && sess.thread !== undefined,
            expanded: false,
            children: [
              {
                id: "s" + sess.id + "/ph",
                depth: 1,
                kind: "note",
                label: L().switchHint,
                value: "",
              },
            ],
          }));
        roots = [
          {
            id: "s" + session.id,
            depth: 0,
            label: head(session),
            value: "",
            session: session.id,
            expandable: true,
            expanded: true,
            children: [bump_depth(callstack, 1), bump_depth(variables, 1)],
          },
          ...others,
        ];
      }

      // 监视组永远在树顶（有监视时才出现）
      if (T.watches.length > 0) {
        const watchGroup = {
          id: "watches",
          depth: 0,
          kind: "group",
          section: true,
          label: `${L().watches} (${T.watches.length})`,
          value: "",
          expandable: true,
          expanded: true,
          children: [],
        };
        roots.unshift(watchGroup);
        T.roots = roots;
        refresh_watches(watchGroup);
      } else {
        T.roots = roots;
      }
      flatten();
      // 光标停在当前帧（section 头不抢默认光标）
      const frameIdx = T.nodes.findIndex((n) => n.frame === T.ctx.frame);
      if (frameIdx >= 0) T.cursor = frameIdx;
      helix.dap
        .scopes(T.ctx.frame)
        .then((scopes) => {
          if (epoch !== T.epoch || !T.ctx) return;
          variables.children = map_scopes(scopes, variables);
          if (variables.children.length === 0) {
            variables.children = [
              { id: "variables/empty", depth: 1, kind: "note", label: L().empty, value: "" },
            ];
          }
          variables.loaded = true;
          variables.expanded = true;
          flatten();
          const depth = Math.max(0, Math.floor(Number(cfg().max_depth) || 0));
          if (depth >= 2) {
            const first = variables.children[0];
            if (first) expand_node(first, depth - 1);
          }
          // 自动展开了 Locals ⇒ 变量进了缓存 ⇒ 立刻把内联值画上（别等下一次刷新）
          apply_inline_values();
        })
        .catch((e) => {
          if (epoch !== T.epoch || !T.ctx) return;
          variables.children = [
            { id: "variables/err", depth: 1, label: "!! " + err_msg(e), value: "", error: true },
          ];
          variables.expanded = true;
          flatten();
        });
    })
    .catch((e) => {
      T.roots = [{ id: "ferr", depth: 0, label: "!! " + err_msg(e), value: "", error: true }];
      flatten();
    });
}

/** scopes → 树子节点（帧节点的孩子；`load_roots` 与 `expand_node` 共用）。 */
function map_scopes(scopes, parent) {
  return (scopes || [])
    // 明确报"0 个"的作用域不占地方（Registers/Globals 常常是空的）
    .filter((sc) => {
      const named = sc.namedVariables;
      const indexed = sc.indexedVariables;
      return !(named === 0 && (indexed === undefined || indexed === null || indexed === 0));
    })
    .map((sc) => ({
      id: parent.id + "/s" + sc.variablesReference,
      depth: parent.depth + 1,
      kind: "scope",
      // 原始名留着：`locals_summary`/内联值要按 `Locals` 找这个作用域（标签可能被翻译）
      raw_name: sc.name,
      // 数据断点持久化路径的第一段
      path: [String(sc.name || "")],
      label: scope_label(sc.name),
      value: "",
      hint: sc.expensive ? L().expensive : "",
      ref: sc.variablesReference,
      expandable: true,
      expanded: false,
    }));
}

/** 变量 → 树子节点。 */
/** 「… 更多」节点：展开它 = 拉下一页并追加到父节点。 */
function more_node(parent, ref, start) {
  return {
    id: parent.id + "/more@" + start,
    depth: parent.depth + 1,
    label: `… 更多（start=${start}，按 l 加载）`,
    value: "",
    more: { ref, start },
    parent_node: parent,
    expandable: true, // 按 l/Enter 触发"拉下一页"（expand_node 里的 more 分支）
  };
}

/// 运行时覆盖（`:dapui-sort-variables`）；null = 用配置。
let SORT_OVERRIDE = null;

function sort_mode() {
  return SORT_OVERRIDE || String(cfg().sort_variables || "none");
}

/** 变量节点排序；「更多」/错误/提示节点永远留在末尾。 */
function sort_var_nodes(nodes) {
  const mode = sort_mode();
  if (mode === "none" || !Array.isArray(nodes) || nodes.length < 2) return nodes;
  const head = [];
  const tail = [];
  for (const n of nodes) {
    if (n.more || (n.id && n.id.endsWith("/more-end")) || n.error || n.kind === "note") {
      tail.push(n);
    } else {
      head.push(n);
    }
  }
  const key = (n) => {
    if (mode === "value") return String(n.raw ?? n.value ?? "");
    if (mode === "type") return String(n.type || "");
    return String(n.label || "");
  };
  head.sort((a, b) => {
    const ra = key(a);
    const rb = key(b);
    // value 排序优先按数值（`10` 在 `2` 后面），不是字符串序
    if (mode === "value") {
      const na = Number(ra);
      const nb = Number(rb);
      if (ra !== "" && rb !== "" && Number.isFinite(na) && Number.isFinite(nb)) {
        return na - nb;
      }
    }
    const ka = ra.toLowerCase();
    const kb = rb.toLowerCase();
    return ka < kb ? -1 : ka > kb ? 1 : 0;
  });
  return head.concat(tail);
}

/** 已展开的树按当前排序重排（命令切换排序时立即生效）。 */
function resort_tree(list) {
  for (const n of list || []) {
    const kids = n.children;
    if (kids && n.id !== "watches" && kids.some((c) => c.kind === "var" || c.more)) {
      n.children = sort_var_nodes(kids);
      if (n.id) T.cache[n.id] = n.children;
    }
    if (n.children) resort_tree(n.children);
  }
}

function map_variables(vars, parent) {
  const list = (vars || []).map((v) => ({
    id: parent.id + "/" + v.name,
    depth: parent.depth + 1,
    kind: "var",
    label: v.name,
    // 值、类型、子项数**分开存**：渲染时才按列拼（早先拼进一个字符串 ⇒ 没法对齐）
    value: v.value === null || v.value === undefined ? "" : String(v.value),
    // 原始值（`e` 设值时的初值：不带 ` :类型` 后缀）
    raw: v.value,
    type: v.type || "",
    hint: count_hint(v),
    ref: v.variablesReference,
    // 父容器的 variablesReference：`setVariable` 要用它定位
    parent_ref: parent.ref,
    // 所属作用域（数据断点持久化后按作用域重新解析）
    scope_name: parent.scope_name || parent.raw_name || parent.label || "",
    // 数据断点路径：作用域 → 逐层变量名（嵌套变量也能在重启后恢复）
    path: (Array.isArray(parent.path) && parent.path.length > 0
      ? parent.path
      : [parent.scope_name || parent.raw_name || parent.label || ""]
    ).concat(String(v.name)),
    expandable: (v.variablesReference || 0) > 0,
    expanded: false,
  }));
  return sort_var_nodes(list);
}

/** `(3)` = 有 3 个具名子项；`[64]` = 有 64 个索引子项。 */
function count_hint(v) {
  if (v.namedVariables) return `(${v.namedVariables})`;
  if (v.indexedVariables) return `[${v.indexedVariables}]`;
  return "";
}

/** 把树按"可见"展平成 `T.nodes`（折叠的子节点不进列表）。 */
function flatten() {
  T.rebuilds += 1;
  const out = [];
  const budget = num("max_nodes", 2000);
  let truncated = false;
  const f = String(T.filter || "").trim().toLowerCase();
  // 过滤时同一节点会被父链反复问 ⇒ 记忆化，避免深树退化成 O(n²)
  const matched = new Map();
  /** 过滤：自身命中，或某个后代命中（否则整枝都不显示） */
  const keep = (node) => {
    if (!f) return true;
    if (matched.has(node)) return matched.get(node);
    const hay = `${node.label || ""} ${node.value || ""}`.toLowerCase();
    const hit = hay.includes(f) || (node.children || []).some(keep);
    matched.set(node, hit);
    return hit;
  };
  const walk = (list) => {
    for (const node of list || []) {
      if (out.length >= budget) {
        truncated = true;
        return;
      }
      if (!keep(node)) continue;
      out.push(node);
      // 过滤时自动展开命中的分支（否则命中项藏在折叠的祖先里看不到）
      if ((f ? true : node.expanded) && node.children) walk(node.children);
    }
  };
  walk(T.roots);
  if (truncated) {
    out.push({
      id: "trunc",
      depth: 0,
      label: `… (truncated, max_nodes=${budget})`,
      value: "",
    });
  }
  if (out.length === 0 && f) {
    out.push({
      id: "__no_match",
      depth: 0,
      kind: "note",
      label: `${L().noMatch}: ${T.filter}`,
      value: "",
    });
  }
  T.nodes = out;
  if (T.cursor >= T.nodes.length) T.cursor = Math.max(0, T.nodes.length - 1);
}

/**
 * 增量刷新某个节点以下的可见列表（展开/折叠/懒加载的常见路径）。
 *
 * 旧实现每次都从 `T.roots` 整树重走一遍；大变量树里每展开一层都要 O(全树)，
 * 而且光标会按数字下标漂移。这里只替换该节点后面那段属于它的可见子树，
 * 其余节点对象和顺序原样保留；过滤/排序/预算溢出这些全局变化仍回退 `flatten()`。
 */
function refresh_visible(node) {
  if (!node || String(T.filter || "").trim()) {
    flatten();
    return;
  }
  const idx = T.nodes.indexOf(node);
  if (idx < 0) {
    flatten();
    return;
  }
  const selected = T.nodes[T.cursor] || null;
  // 当前已可见的后代：深度大于本节点的连续一段
  let end = idx + 1;
  while (end < T.nodes.length && (T.nodes[end].depth || 0) > (node.depth || 0)) end++;
  const list = [];
  const budget = num("max_nodes", 2000);
  const fixed = T.nodes.length - (end - idx - 1);
  if (fixed >= budget) {
    flatten();
    return;
  }
  const limit = budget - fixed;
  let overflow = false;
  const walk = (arr) => {
    for (const n of arr || []) {
      if (list.length >= limit) {
        overflow = true;
        return;
      }
      list.push(n);
      if (n.expanded && n.children && n.children.length > 0) {
        walk(n.children);
        if (overflow) return;
      }
    }
  };
  if (node.expanded) walk(node.children);
  if (overflow) {
    // 截断提示/预算边界交给全量逻辑处理
    flatten();
    return;
  }
  // 用切片拼回（不走 `splice(...spread)`：max_nodes 调大时展开参数会爆栈）
  T.nodes = T.nodes.slice(0, idx + 1).concat(list, T.nodes.slice(end));
  if (selected) {
    const at = T.nodes.indexOf(selected);
    if (at >= 0) T.cursor = at;
    else T.cursor = Math.max(0, Math.min(idx, T.nodes.length - 1));
  }
  if (T.cursor >= T.nodes.length) T.cursor = Math.max(0, T.nodes.length - 1);
}

function expand_node(node, auto_depth) {
  if (!node || !node.expandable) return;
  if (node.loaded) {
    if (!node.expanded) {
      node.expanded = true;
      refresh_visible(node);
    }
    return;
  }
  const cached = T.cache[node.id];
  if (cached) {
    node.children = cached;
    node.loaded = true;
    node.expanded = true;
    refresh_visible(node);
    return;
  }
  // 帧节点（`frame` 有值、`ref` 没有）展开的是**作用域**，不是 variables ——
  // 以前这里直接 `variables(node.ref)` 会抛 `'reference' is required`（面板上表现为 onKey 出错）。
  let request;
  // 「更多…」节点：拉**下一页**变量并追加（`start` = 已有条数）
  if (node.more) {
    const { ref, start } = node.more;
    helix.dap
      .variables(ref, undefined, start, var_page())
      .then((vars) => {
        const parent = node.parent_node;
        if (!parent) return;
        // **去重**：adapter 若忽略 `start`（老版本/不支持的实现）会返回同一页 ⇒
        // 不能把它当"还有更多"一路追加（否则树里堆重复项）。
        const seen = new Set((parent.children || []).map((c) => c.name || c.label));
        const list = map_variables(vars || [], node).filter((c) => {
          const key = c.name || c.label;
          if (seen.has(key)) return false;
          seen.add(key);
          return true;
        });
        const pages = (parent.pages || 1) + 1;
        parent.pages = pages;
        parent.children = sort_var_nodes(
          (parent.children || []).filter((c) => c.id !== node.id).concat(list),
        );
        const full = (vars || []).length === var_page();
        if (list.length === 0) {
          // 一页里全是重复 ⇒ 这个 adapter 不认分页，别再加"更多"
          parent.children.push({
            id: parent.id + "/more-end",
            depth: parent.depth + 1,
            label: "… （adapter 不支持分页，已到能取的最后）",
            value: "",
          });
        } else if (full && pages < var_max_pages()) {
          parent.children.push(more_node(parent, ref, start + var_page()));
        }
        parent.loaded = true;
        T.cache[parent.id] = parent.children;
        refresh_visible(parent);
        apply_inline_values();
      })
      .catch((e) => {
        node.label = "!! " + err_msg(e);
        node.error = true;
      });
    return;
  }
  // 会话节点（非当前会话）：拉它的栈帧列表（不带 scopes —— 切过去才需要变量）
  if (node.session && node.session !== (T.ctx && T.ctx.id)) {
    const tid = node.thread;
    if (tid === null || tid === undefined) {
      node.expandable = false;
      return;
    }
    helix.dap
      .stack_frames(tid, node.session)
      .then((frames) => {
        node.children = (frames || []).map((f) => ({
          id: `s${node.session}/f${f.id}`,
          depth: node.depth + 1,
          label: `${f.name}  ${short_path(f.source)}:${f.line + 1}`,
          value: "",
          session: node.session,
          expandable: false,
        }));
        node.loaded = true;
        node.expanded = true;
        refresh_visible(node);
      })
      .catch((e) => {
        node.children = [
          { id: node.id + "/err", depth: node.depth + 1, label: "!! " + err_msg(e), value: "", error: true },
        ];
        node.loaded = true;
        node.expanded = true;
        refresh_visible(node);
      });
    return;
  }
  if (node.ref !== undefined && node.ref !== null) {
    request = helix.dap.variables(node.ref, undefined, 0, var_page()).then((vars) => {
      const list = map_variables(vars || [], node);
      node.pages = 1;
      // 展开后**真的是空的** ⇒ 标一下（Globals/Registers 经常空；别让人以为还在加载）
      node.hint = (vars || []).length === 0 ? L().empty : "";
      // 分页：拿满一页 ⇒ 可能还有（adapter 只在支持分页时按 start/count 回）
      if ((vars || []).length === var_page() && node.pages < var_max_pages()) {
        list.push(more_node(node, node.ref, var_page()));
      }
      return list;
    });
  } else if (node.frame !== undefined && node.frame !== null) {
    request = helix.dap.scopes(node.frame).then((scopes) => map_scopes(scopes, node));
  } else {
    node.expandable = false;
    node.loading = false;
    return;
  }
  node.loading = true;
  request
    .then((children) => {
      node.children = children;
      T.cache[node.id] = node.children;
      node.loaded = true;
      node.expanded = true;
      node.loading = false;
      refresh_visible(node);
      if (node.expand_branch_after_load) {
        delete node.expand_branch_after_load;
        expand_loaded_tree(node);
        refresh_visible(node);
      }
      // 变量进缓存 ⇒ 行尾内联值可能变了（`a=2 b=3`），立刻重画
      apply_inline_values();
      if (auto_depth > 0) {
        // 自动展开只跟"真变量/作用域"，**不要**顺手把「… 更多」也点了（会把整棵树拉满）
        const first = node.children.find((c) => c.expandable && !c.more);
        if (first) expand_node(first, auto_depth - 1);
      }
    })
    .catch((e) => {
      node.loading = false;
      node.children = [
        { id: node.id + "/err", depth: node.depth + 1, label: "!! " + err_msg(e), value: "", error: true },
      ];
      node.loaded = true;
      node.expanded = true;
      refresh_visible(node);
    });
}

/** 全部折叠到根（大变量树里快速回到顶层）。 */
function collapse_all() {
  for (const root of T.roots || []) root.expanded = false;
  T.cursor = 0;
  flatten();
  say("已折叠变量树");
}

function collapse_node(node) {
  if (!node) return;
  if (node.expanded) {
    node.expanded = false;
    refresh_visible(node);
    return;
  }
  for (let i = T.cursor - 1; i >= 0; i--) {
    if (T.nodes[i].depth < node.depth) {
      T.cursor = i;
      return;
    }
  }
}

// ============================ 右侧面板：渲染 + 键位 ============================

function panel_box(focus, ctx, fallback_w, fallback_h) {
  const w = Math.max(12, (ctx && ctx.width) || fallback_w);
  const h = Math.max(3, (ctx && ctx.height) || fallback_h);
  return { w, h };
}

function render_tree(focus, ctx) {
  const { w, h } = panel_box(focus, ctx, num("panel_size", 40), 20);
  // 面板没焦点时不要把选中行画成亮底（否则整栏像一条彩色带，跟别处分不清）；
  // 焦点在面板里才用 `ui.selection`，同时**永远**加 `›` 记号 —— 单色终端也看得出选中。
  const focused = FOCUS.where === "tree";
  const session = active_session();
  const sessCount = (helix.dap.sessions() || []).length;
  const head = session_badge() + (sessCount > 1 ? L().sessions(sessCount) : "");
  const program = (session && session.program) || "";
  // 顶部摘要默认不显示（展开 Locals 就有同样信息）；要的话配 locals_summary = true
  const locals = bool_opt("locals_summary", false) ? locals_summary(6) : "";
  helix.draw.text(
    0,
    0,
    [
      // 徽标也用 `ui.text`：`ui.text.focus` 在很多主题里带 bg（整行一条色带）
      {
        text: ` ${session ? head : L().noSession}`,
        style: session
          ? session.state === "stopped"
            ? theme_style("dap.stopped", "ui.text")
            : theme_style("dap.running", "ui.text")
          : "ui.virtual",
      },
      // 被调试程序名（多会话时最有用）：暗色，跟在会话徽标后面
      ...(program ? [{ text: " · " + program, style: "ui.virtual" }] : []),
      ...(locals ? [{ text: "  │ " + locals, style: "ui.virtual" }] : []),
    ],
    { style: null },
  );
  // 可选列头（默认关：多占一行，小屏不值）。用与正文**同一套列宽**才对得上。
  const showHead = bool_opt("columns_header", false);
  if (showHead) {
    const hc = compute_columns(T.nodes, w);
    const t = L();
    helix.draw.text(
      0,
      1,
      [
        // 与变量行**逐列对齐**：缩进 + 名字列 + ` = ` + 值 + 两格 + 类型
        { text: " ".repeat(Math.max(2, hc.indent)), style: "ui.virtual" },
        { text: helix.text.pad(t.colName, hc.name), style: "ui.virtual" },
        { text: " = " + t.colValue, style: "ui.virtual" },
        ...(hc.type ? [{ text: "  " + t.colType, style: "ui.virtual" }] : []),
      ],
      { style: null },
    );
  }
  // 有焦点才画一行键位提示（没焦点时省下这一行给内容）
  const showFoot = focused && h > 6;
  const tree_h = Math.max(1, h - 1 - (showHead ? 1 : 0) - (showFoot ? 1 : 0));
  const tree_y0 = showHead ? 2 : 1;
  const total = T.nodes.length;
  let top = 0;
  if (total > tree_h) {
    top = Math.min(Math.max(0, T.cursor - Math.floor(tree_h / 2)), Math.max(0, total - tree_h));
  }
  const sel = T.nodes[T.cursor];
  const visible = T.nodes.slice(top, top + tree_h);
  const cols = compute_columns(visible, w);
  for (let i = 0; i < visible.length; i++) {
    const node = visible[i];
    const spans = tree_spans(node, cols, node === sel, focused);
    helix.draw.text(0, tree_y0 + i, spans, { style: null });
  }
  if (showFoot) {
    const n = T.multi ? selected_nodes().length : 0;
    const help = T.multi
      ? ` ${n} 已选 · j/k 扩选 · a 动作 · V 退出多选`
      : " j/k 移动 · Tab 切节 · l/Enter 展开 · / 过滤 · a 动作 · ? 帮助 · q 关";
    helix.draw.text(0, h - 1, helix.text.truncate(help, w), { style: "ui.help" });
  }
  return helix.draw.done();
}

/** 名字列宽：按可见节点的名字自适应（上限 45%），至少 8 列。 */
function compute_columns(nodes, w) {
  // 缩进预算按**可见节点的最大深度**算（各行列必须共用同一套列宽）
  // 1(记号列) + 缩进 + 2(折叠符)
  const indentOf = (n) => 1 + Math.min(n.depth || 0, 4) + 2;
  let indent = 2;
  for (const n of nodes) indent = Math.max(indent, indentOf(n));
  let nameMax = 0;
  let typeMax = 0;
  for (const n of nodes) {
    // 只有变量进名字列；帧/分组用的是"名字 + 右对齐位置"，不进这一列
    if (n.kind === "var" && !n.is_watch) {
      nameMax = Math.max(nameMax, helix.text.width(String(n.label || "")));
    }
    if (n.type) typeMax = Math.max(typeMax, helix.text.width(String(n.type)));
    if (n.hint) typeMax = Math.max(typeMax, helix.text.width(String(n.hint)));
  }
  // 名字列上限 20：标识符再长也长不过这（监视表达式另算，见 `is_watch`）
  const maxName = Math.max(6, Math.min(14, Math.floor(w * 0.4)));
  const name = Math.max(4, Math.min(nameMax, maxName));
  // 值优先：值至少 12 列；类型列拿剩下的（放不下就整段省略，别把值挤成 `0…`）
  const base = Math.max(8, w - (indent + name + 3));
  const type = Math.max(0, Math.min(typeMax, base - 12 - 2));
  const value = Math.max(6, base - (type ? type + 2 : 0));
  // 帧/说明的右列（文件:行）：最多 40%
  const right = Math.max(0, Math.min(typeMax, Math.floor(w * 0.4)));
  return { name, type, right, value, w, indent };
}

/** 一行 = 若干段样式（缩进/名字/`= 值`/右列），这样才能按列对齐。 */
function tree_spans(node, cols, selected, focused) {
  // 注意：**不用 `ui.text.focus`** —— 很多主题给这个 scope 配了 `bg`
  // （实测用户主题是 323843，于是"帧/作用域"每行背后都有一条色带，跟选中行撞色）。
  // 层级只靠 `▾/▸` 记号 + 暗色右列表达。
  const style = selected
    ? focused
      ? "ui.selection"
      : "ui.text"
    : node.error
      ? "error"
      : node.kind === "note"
        ? "ui.virtual"
        : "ui.text";
  const indent = " ".repeat(Math.min(node.depth || 0, 4));
  const deep = (node.depth || 0) > 3 ? "┆" : "";
  const mark = node.expandable ? (node.expanded ? "▾ " : "▸ ") : "  ";
  // 选中记号 `›` / 多选 `•` 占折叠符左边的一列（所有行都留出来，避免整体右移）
  const multi_sel = T.multi && T.multi.selected.has(node.id);
  const caret = selected ? "›" : multi_sel ? "•" : " ";
  // 记号在最左（固定列），后面才是缩进 —— 选中行一眼能看到，且不挤名字
  const spans = [{ text: `${caret}${indent}${deep}${mark}`, style: "ui.virtual" }];

  const label = String(node.label || "");
  const isVar = node.kind === "var";
  if (node.is_watch) {
    // 监视：`表达式 = 值`，表达式按剩余宽度截断（不进名字列，免得整栏被一条长表达式撑开）
    const used = spans.reduce((n, sp) => n + helix.text.width(sp.text), 0);
    const exprRoom = Math.max(10, Math.min(helix.text.width(label), Math.floor(cols.w * 0.45)));
    spans.push({ text: helix.text.truncate(label, exprRoom), style });
    spans.push({ text: " = ", style: "ui.virtual" });
    spans.push({ text: fit_value(String(node.value || "?"), Math.max(6, cols.value)), style });
    if (node.hint) spans.push({ text: "  " + helix.text.truncate(node.hint, cols.right || 24), style: "ui.virtual" });
    if (node.loading) spans.push({ text: " …", style: "ui.virtual" });
    return spans;
  }
  if (node.value) {
    // 变量：默认**名字后一空格**（`a = 2`）；要按列对齐再开 `align_columns`
    const nameW = bool_opt("align_columns", false) ? cols.name : 0;
    spans.push({
      text: nameW ? helix.text.pad(helix.text.truncate(label, nameW), nameW) : helix.text.truncate(label, Math.max(4, cols.name + 8)),
      style,
    });
    spans.push({ text: " = ", style: "ui.virtual" });
    spans.push({ text: fit_value(trim_value(node.value, node.type), cols.value), style });
  } else {
    // 帧/分组/说明：名字后面留两格，右列再补
    spans.push({ text: label + (node.hint ? "  " : ""), style });
  }
  if (isVar) {
    // 变量：类型**紧跟值**（留两格）—— 右对齐会在宽栏里拉出很长的空白。
    // 类型按剩余宽度截断（否则会被面板右边裁掉，看起来像"类型只有一半"）
    if (node.type) {
      const ty = String(node.type);
      // 放得下就整段显示；放不下就**整段省略**（截一半的类型比没有更误导）
      if (cols.type && helix.text.width(ty) <= cols.type) {
        spans.push({ text: "  " + ty, style: "ui.virtual" });
      }
    }
  } else {
    // 帧/说明：位置/提示**右对齐**到面板右边（看起来像一列）
    const rightText = helix.text.truncate(String(node.hint || ""), Math.max(4, cols.right || 12));
    if (rightText) {
      const used = spans.reduce((n, sp) => n + helix.text.width(sp.text), 0);
      const gap = Math.max(1, cols.w - used - helix.text.width(rightText));
      spans.push({ text: " ".repeat(gap), style: "ui.virtual" });
      spans.push({ text: rightText, style: "ui.virtual" });
    }
  }
  if (node.loading) spans.push({ text: " …", style: "ui.virtual" });
  return spans;
}

/** 值里重复了类型名就去掉（lldb 对 struct/Vec 常给 `Type @ 0xaddr` 或干脆只有类型名）。
 *
 * 例：`rsdbg::Point @ 0x7fff…` + 类型 `rsdbg::Point` ⇒ `…`（展开就能看到字段）
 *     `alloc::vec::Vec<int, Global>` + 同类型 ⇒ `…`
 *     其余原样返回（不要瞎改用户数据）。
 */
function trim_value(value, type) {
  const v = String(value === null || value === undefined ? "" : value);
  const t = String(type || "").trim();
  if (!v || !t) return v;
  const norm = (s) => s.replace(/\s+/g, " ").trim();
  const nv = norm(v);
  const nt = norm(t);
  if (nv === nt) return "…";
  if (!nv.startsWith(nt)) return v;
  let rest = nv.slice(nt.length).trim();
  // `Type @ 0x1234` 里的纯地址没有信息量（要地址就展开看）
  rest = rest.replace(/^@\s*0x[0-9a-fA-F]+$/, "").trim();
  return rest || "…";
}

/** 值放不下时截断，并标出"还有多少字符"（`"hello …(+42)`）。 */
function fit_value(text, width) {
  const w = Math.max(4, width);
  const total = helix.text.width(text);
  if (total <= w) return text;
  // 留出 `…(+N)` 的位置
  const suffix = `…(+${total - w + 3})`;
  const room = Math.max(1, w - helix.text.width(suffix));
  return helix.text.truncate(text, room) + suffix;
}

/** 选中文本（单行选择时直接拿来做监视表达式的初值）。 */
function selection_text(doc) {
  if (!doc || !doc.selection || !doc.text) return "";
  const a = doc.selection.anchor;
  const h = doc.selection.head;
  if (!a || !h || a.row !== h.row) return "";
  const [from, to] = [Math.min(a.col, h.col), Math.max(a.col, h.col)];
  const line = String(doc.text).split("\n")[a.row] || "";
  return line.slice(from, to).trim();
}

function add_watch(doc) {
  ask_text("监视表达式（每命中一次重算）", selection_text(doc), (expr) => {
    const name = String(expr || "").trim();
    if (!name) return;
    if (!T.watches.includes(name)) T.watches.push(name);
    watches_save();
    load_roots();
  });
}

// 新版 typed API 优先；旧二进制回退到 request（同一响应形状）。
function dap_modules(start, count) {
  if (helix.dap.modules) return helix.dap.modules(start, count);
  return helix.dap
    .request("modules", { startModule: start, moduleCount: count })
    .then((r) => (r && r.modules) || []);
}

function dap_loaded_sources() {
  if (helix.dap.loaded_sources) return helix.dap.loaded_sources();
  return helix.dap.request("loadedSources", {}).then((r) => (r && r.sources) || []);
}

function dap_set_variable(reference, name, value) {
  if (helix.dap.set_variable) return helix.dap.set_variable(reference, name, value);
  return helix.dap.request("setVariable", {
    variablesReference: reference,
    name,
    value,
  });
}

function dap_completions(text, column, frame) {
  if (helix.dap.completions) return helix.dap.completions(text, column, frame);
  const params = { text, column };
  if (frame !== null && frame !== undefined) params.frameId = frame;
  return helix.dap.request("completions", params).then((r) => (r && r.targets) || []);
}

function dap_exception_info(thread) {
  if (helix.dap.exception_info) return helix.dap.exception_info(thread);
  return helix.dap.request("exceptionInfo", { threadId: thread });
}

function dap_disassemble(reference, count, offset, instructionOffset) {
  if (helix.dap.disassemble) {
    return helix.dap.disassemble(reference, count, offset, instructionOffset);
  }
  return helix.dap
    .request("disassemble", {
      memoryReference: reference,
      offset: offset || 0,
      instructionOffset: instructionOffset || 0,
      instructionCount: count,
      resolveSymbols: true,
    })
    .then((r) => (r && r.instructions) || []);
}

function dap_read_memory(reference, count, offset) {
  if (helix.dap.read_memory) return helix.dap.read_memory(reference, count, offset);
  return helix.dap.request("readMemory", {
    memoryReference: reference,
    offset: offset || 0,
    count,
  });
}

function dap_write_memory(reference, data, offset) {
  if (helix.dap.write_memory) return helix.dap.write_memory(reference, data, offset);
  return helix.dap.request("writeMemory", {
    memoryReference: reference,
    offset: offset || 0,
    data,
  });
}

function dap_data_breakpoint_info(reference, name, frame) {
  if (helix.dap.data_breakpoint_info) {
    return helix.dap.data_breakpoint_info(reference, name, frame);
  }
  return helix.dap.request("dataBreakpointInfo", {
    variablesReference: reference,
    name,
    frameId: frame,
  });
}

function dap_set_data_breakpoints(list) {
  if (helix.dap.set_data_breakpoints) return helix.dap.set_data_breakpoints(list);
  return helix.dap.request("setDataBreakpoints", { breakpoints: list });
}

function dap_set_function_breakpoints(list) {
  if (helix.dap.set_function_breakpoints) return helix.dap.set_function_breakpoints(list);
  return helix.dap.request("setFunctionBreakpoints", { breakpoints: list });
}

function dap_set_instruction_breakpoints(list) {
  if (helix.dap.set_instruction_breakpoints) {
    return helix.dap.set_instruction_breakpoints(list);
  }
  return helix.dap.request("setInstructionBreakpoints", { breakpoints: list });
}

/** DAP `details` 可能是对象（ExceptionDetails）或字符串。 */
function exception_details_text(info) {
  const d = info && info.details;
  if (!d) return "";
  if (typeof d === "string") return d;
  if (typeof d.message === "string") return d.message;
  try {
    return JSON.stringify(d);
  } catch (e) {
    return String(d);
  }
}

/** 改变量值（`setVariable`；lldb-dap `supportsSetVariable ✓`）。 */
function set_variable(node, value) {
  dap_set_variable(node.parent_ref, node.label, value)
    .then((r) => {
      say(`${node.label} = ${(r && r.value) || value}`);
      node.value = (r && r.value) || value;
    })
    .catch((e) => say("改变量失败: " + err_msg(e)));
}

/** 给监视表达式赋值（`setExpression`；没有 variablesReference 的 lvalue）。 */
function set_expression(node, value) {
  const frame = T.ctx ? T.ctx.frame : undefined;
  helix.dap
    .set_expression(node.label, value, frame)
    .then((r) => {
      say(`${node.label} = ${(r && r.value) || value}`);
      node.value = (r && r.value) || value;
    })
    .catch((e) => say("设置表达式失败: " + err_msg(e)));
}

/** 监视值：每次停止/切帧都重算（`eval(expr, frame)`），失败显示成红色节点。 */
function refresh_watches(parent) {
  if (T.watches.length === 0) return;
  const nodes = T.watches.map((expr, i) => ({
    id: "w" + i,
    depth: 1,
    kind: "var",
    is_watch: true, // 表达式不是标识符：不参与名字列宽、也不按列 padding（否则一行能撑爆整栏）
    label: expr,
    value: "…",
    type: "",
    error: false,
  }));
  parent.children = nodes;
  parent.expanded = true;
  // 可见列表由调用方（load_roots）在根节点装好后统一 flatten；
  // 这里只填数据，异步 eval 回包也只改字段、不再触发整树重建。
  if (!T.ctx) {
    for (const n of nodes) n.value = "(没有停止的会话)";
    return;
  }
  T.watches.forEach((expr, i) => {
    helix.dap
      .eval(expr, T.ctx ? T.ctx.frame : undefined)
      .then((r) => {
        nodes[i].value =
          r && r.result !== undefined && r.result !== null ? String(r.result) : "";
        nodes[i].type = (r && r.type) || "";
        nodes[i].hint = "";
      })
      .catch((e) => {
        // 值位置只放一个 `?`：完整错误太长，塞在值列会把整行挤爆。
        // 原因放右列（暗色）—— 一眼能看出"没这个变量"还是"表达式写错"。
        nodes[i].value = "?";
        nodes[i].hint = short_err(e);
        nodes[i].error = true;
      });
  });
}

// ─────────────────── 面板键位（作用域声明）───────────────────
// 面板**只负责“移动/展开/搜索/帮助”**：业务操作统一走 `a` 菜单或 `:dapui-*` 命令，
// 这样不会和全局调试键（c/n/s/o/b/e/E…）抢字母。面板不是第二套键位表。
const SCOPE = "dapui";
const BOTTOM_SCOPE = "dapui.bottom";

const TREE_KEYS = {
  q: { action: "close", desc: "关闭面板", desc_en: "close panel" },
  Up: { action: "up", desc: "上移", desc_en: "up" },
  k: { action: "up", desc: "上移", desc_en: "up" },
  Down: { action: "down", desc: "下移", desc_en: "down" },
  j: { action: "down", desc: "下移", desc_en: "down" },
  Enter: { action: "expand", desc: "展开 / 切会话", desc_en: "expand / switch session" },
  Right: { action: "expand", desc: "展开 / 切会话", desc_en: "expand / switch session" },
  l: { action: "expand", desc: "展开 / 切会话", desc_en: "expand / switch session" },
  Left: { action: "collapse", desc: "折叠", desc_en: "collapse" },
  h: { action: "collapse", desc: "折叠", desc_en: "collapse" },
  g: { action: "top", desc: "到顶", desc_en: "top" },
  G: { action: "bottom", desc: "到底", desc_en: "bottom" },
  Tab: { action: "next-section", desc: "下一节", desc_en: "next section" },
  "S-Tab": { action: "prev-section", desc: "上一节", desc_en: "previous section" },
  "/": { action: "search", desc: "搜索变量（名字或值）", desc_en: "search variables (name or value)" },
  "]": { action: "next-match", desc: "下一个匹配", desc_en: "next match" },
  "[": { action: "prev-match", desc: "上一个匹配", desc_en: "previous match" },
  a: { action: "menu", desc: "动作菜单", desc_en: "actions menu" },
  V: { action: "select", desc: "多选模式（j/k 扩选）", desc_en: "multi-select (extend with j/k)" },
  "?": { action: "help", desc: "面板键位帮助", desc_en: "panel key help" },
};

const BOTTOM_KEYS = {
  q: { action: "close", desc: "关闭底部面板", desc_en: "close bottom panel" },
  Tab: { action: "next-page", desc: "下一页", desc_en: "next page" },
  "S-Tab": { action: "prev-page", desc: "上一页", desc_en: "previous page" },
  Up: { action: "up", desc: "上移 / 向上滚动", desc_en: "up / scroll up" },
  k: { action: "up", desc: "上移 / 向上滚动", desc_en: "up / scroll up" },
  Down: { action: "down", desc: "下移 / 向下滚动", desc_en: "down / scroll down" },
  j: { action: "down", desc: "下移 / 向下滚动", desc_en: "down / scroll down" },
  g: { action: "top", desc: "到顶", desc_en: "top" },
  G: { action: "bottom", desc: "到底", desc_en: "bottom" },
  Enter: { action: "activate", desc: "激活（断点页 = 跳源码）", desc_en: "activate (breakpoints = open source)" },
  m: { action: "mark", desc: "标记断点（批量操作）", desc_en: "mark breakpoint for batch actions" },
  "/": { action: "filter", desc: "过滤当前页", desc_en: "filter current page" },
  a: { action: "menu", desc: "动作菜单", desc_en: "actions menu" },
  "?": { action: "help", desc: "面板键位帮助", desc_en: "panel key help" },
};

if (helix.keymap && helix.keymap.scope) {
  for (const [name, keys] of [
    [SCOPE, TREE_KEYS],
    [BOTTOM_SCOPE, BOTTOM_KEYS],
  ]) {
    helix.keymap.scope(name, {
      keys,
      // 面板是叶子式非模态层：插件没消费 Esc 时让核心把焦点挪回编辑器（面板保留）。
      esc: "blur",
    });
  }
}

/// 查键 → 动作名（`null` = 没绑定 ⇒ 穿透给编辑器，全局调试键靠这条冒泡）。
function scope_action(name, key) {
  if (helix.keymap && helix.keymap.resolve) {
    const hit = helix.keymap.resolve(name, key);
    if (!hit) return null;
    if (hit.command) {
      helix.run_command(hit.command);
      return "done";
    }
    return hit.action || null;
  }
  // 旧编辑器兜底：与作用域表等价
  const nm = key && key.name !== undefined ? String(key.name) : String(key);
  const tree = {
    q: "close",
    Up: "up", k: "up", Down: "down", j: "down",
    Enter: "expand", Right: "expand", l: "expand", Left: "collapse", h: "collapse",
    g: "top", G: "bottom", Tab: "next-section", "S-Tab": "prev-section",
    "/": "search", "]": "next-match", "[": "prev-match", a: "menu", V: "select", "?": "help",
  };
  const bottom = {
    q: "close", Tab: "next-page", "S-Tab": "prev-page",
    Up: "up", k: "up", Down: "down", j: "down", g: "top", G: "bottom",
    Enter: "activate", m: "mark", "/": "filter", a: "menu", "?": "help",
  };
  return (name === BOTTOM_SCOPE ? bottom : tree)[nm] || null;
}

function tree_scope_action(key) {
  return scope_action(SCOPE, key);
}

function bottom_scope_action(key) {
  return scope_action(BOTTOM_SCOPE, key);
}

/** 监视组里的节点（失败状态只存在于节点上，不在 `T.watches` 表达式里）。 */
function watch_group_nodes() {
  const group = (T.roots || []).find((r) => r.id === "watches");
  return (group && group.children) || [];
}

/** 递归展开**已经加载/缓存**的后代；没有缓存的节点不在这里发请求（避免一次展开风暴）。 */
function expand_loaded_tree(node) {
  if (!node || !node.expandable) return;
  if (!node.loaded && !T.cache[node.id]) return;
  node.expanded = true;
  const kids = node.children || T.cache[node.id] || [];
  for (const c of kids) {
    if (c && c.expandable && !c.more) expand_loaded_tree(c);
  }
}

/** 变量子树文本（复制用）：缩进表示层级，值/类型都带上。 */
function subtree_text(node, indent, out) {
  const pad = indent || "";
  const lines = out || [];
  if (!node) return lines;
  const value = node.value === null || node.value === undefined ? "" : String(node.value);
  const type = node.type ? ` : ${node.type}` : "";
  lines.push(`${pad}${node.label || "?"}${value ? " = " + value : ""}${type}`);
  for (const c of node.children || []) {
    if (!c || c.more || c.error || c.kind === "note") continue;
    subtree_text(c, pad + "  ", lines);
  }
  return lines;
}

/** 当前选中的会话节点；没有就退回活动会话。 */
function session_target_id() {
  const node = T.nodes[T.cursor];
  if (node && node.session !== undefined && node.session !== null) return node.session;
  const active = active_session();
  return active ? active.id : null;
}

function session_reload() {
  load_roots({
    keep: T.ctx ? { thread: T.ctx.thread, frame: T.ctx.frame } : {},
  });
}

function session_rename() {
  const sid = session_target_id();
  if (sid === null) return say("没有调试会话");
  const session = (helix.dap.sessions() || []).find((s) => s.id === sid) || {};
  const initial = SESSION_LABELS.get(sid) || session.name || "";
  ask_text(`重命名会话 #${sid}`, initial, (v) => {
    const name = String(v || "").trim();
    if (name) SESSION_LABELS.set(sid, name);
    else SESSION_LABELS.delete(sid);
    session_reload();
    say(name ? `会话 #${sid} → ${name}` : `已恢复会话 #${sid} 的默认名`);
  });
}

function session_toggle_pin() {
  const sid = session_target_id();
  if (sid === null) return say("没有调试会话");
  if (SESSION_PINS.has(sid)) SESSION_PINS.delete(sid);
  else SESSION_PINS.add(sid);
  session_reload();
  say(`会话 #${sid} ${SESSION_PINS.has(sid) ? "已固定" : "已取消固定"}`);
}

function session_close() {
  const sid = session_target_id();
  if (sid === null) return say("没有调试会话");
  const close = () => {
    helix.dap
      .terminate(sid)
      .then(() => {
        SESSION_PINS.delete(sid);
        session_reload();
        say(`已关闭会话 #${sid}`);
      })
      .catch((e) => say("关闭会话失败: " + err_msg(e)));
  };
  if (helix.dialog && helix.dialog.confirm) {
    helix.dialog.confirm({ title: `关闭调试会话 #${sid}？`, on_ok: close });
  } else {
    close();
  }
}

/** 当前多选范围内的可见节点。 */
function selected_nodes() {
  if (!T.multi) return [];
  return (T.nodes || []).filter((n) => T.multi.selected.has(n.id));
}

/** 把 anchor ↔ cursor 之间的可见节点同步为选中集合。 */
function sync_selection() {
  if (!T.multi) return;
  const a = T.nodes.indexOf(T.multi.anchor);
  const b = T.cursor;
  if (a < 0 || b < 0) {
    T.multi = null;
    return;
  }
  const lo = Math.min(a, b);
  const hi = Math.max(a, b);
  T.multi.selected = new Set(T.nodes.slice(lo, hi + 1).map((n) => n.id));
}

/** 树里所有“业务动作”的唯一实现；`a` 菜单和 `:dapui-*` 命令都走这里。 */
function tree_action(action, doc) {
  switch (action) {
    case "select": {
      if (T.multi) {
        T.multi = null;
        say("已退出多选");
        return "handled";
      }
      const node = T.nodes[T.cursor];
      if (!node) return say("没有可选择的节点");
      T.multi = { anchor: node, selected: new Set([node.id]) };
      say("多选：j/k 扩选，a 菜单批量操作，V 退出");
      return "handled";
    }
    case "select-clear":
      T.multi = null;
      say("已清除多选");
      return "handled";
    case "select-copy": {
      const nodes = selected_nodes();
      if (nodes.length === 0) return say("没有选中的节点");
      const parts = [];
      let covered = -1;
      for (const n of nodes) {
        // 祖先也被选中时，子树已经包含它，别重复贴
        if (covered >= 0 && (n.depth || 0) > covered) continue;
        parts.push(subtree_text(n).join("\n"));
        covered = n.depth || 0;
      }
      const text = parts.join("\n\n");
      helix.set_register(text);
      say(`已复制 ${parts.length} 棵子树`);
      return "handled";
    }
    case "select-watch": {
      const nodes = selected_nodes().filter((n) => n.kind === "var" || n.is_watch);
      if (nodes.length === 0) return say("选中的节点里没有变量/监视表达式");
      let added = 0;
      for (const n of nodes) {
        if (!T.watches.includes(n.label)) {
          T.watches.push(n.label);
          added += 1;
        }
      }
      if (added === 0) return say("选中的表达式都已在监视里");
      watches_save();
      load_roots();
      say(`已加 ${added} 个监视`);
      return "handled";
    }
    case "select-delete-watches": {
      const drop = new Set(
        selected_nodes().filter((n) => n.is_watch).map((n) => n.label),
      );
      if (drop.size === 0) return say("选中项里没有监视表达式");
      T.watches = T.watches.filter((w) => !drop.has(w));
      watches_save();
      load_roots();
      say(`已删除 ${drop.size} 个监视`);
      return "handled";
    }
    case "watch":
      add_watch(doc);
      return "handled";
    case "copy-subtree": {
      const node = T.nodes[T.cursor];
      if (!node) return say("请选中一个节点");
      const text = subtree_text(node).join("\n");
      if (!text) return say("没有可复制的内容");
      helix.set_register(text);
      say(`已复制 ${node.label} 子树（${text.split("\n").length} 行）`);
      return "handled";
    }
    case "expand-branch": {
      const node = T.nodes[T.cursor];
      if (!node || !node.expandable) return say("这个节点不可展开");
      if (!node.loaded && !T.cache[node.id]) {
        node.expand_branch_after_load = true;
        expand_node(node, 0);
        return "handled";
      }
      expand_loaded_tree(node);
      refresh_visible(node);
      return "handled";
    }
    case "clear-failed-watches": {
      const failed = watch_group_nodes()
        .filter((n) => n.is_watch && n.error)
        .map((n) => n.label);
      if (failed.length === 0) return say("没有失败的监视表达式");
      const drop = new Set(failed);
      T.watches = T.watches.filter((w) => !drop.has(w));
      watches_save();
      load_roots();
      say(`已删除 ${failed.length} 个失败的监视`);
      return "handled";
    }
    case "data-breakpoint":
      toggle_data_breakpoint(T.nodes[T.cursor]);
      return "handled";
    case "modules":
      open_modules_picker();
      return "handled";
    case "disassemble":
      cmd_disassemble();
      return "handled";
    case "source":
      helix.run_command("debug-source");
      return "handled";
    case "collapse-all":
      collapse_all();
      return "handled";
    case "loaded-sources":
      open_loaded_sources_picker();
      return "handled";
    case "clear-watches":
      T.watches = [];
      watches_save();
      load_roots();
      say("已清空监视");
      return "handled";
    case "search": {
      ask_text("搜索变量（名字或值；空 = 清除）", T.filter || "", (v) => {
        T.filter = String(v || "").trim();
        flatten();
        if (!T.filter) {
          say("搜索已清除");
          return;
        }
        const idx = T.nodes.findIndex((n) => own_match(n));
        if (idx >= 0) T.cursor = idx;
        const hits = T.nodes.filter((n) => own_match(n)).length;
        say(
          hits > 0
            ? `搜索: ${T.filter}（${hits} 处；]/[ 跳下一个/上一个）`
            : `搜索: ${T.filter}（没有匹配）`,
        );
      });
      return "handled";
    }
    case "next-match":
      if (!T.filter) return "ignore";
      return jump_match(1);
    case "prev-match":
      if (!T.filter) return "ignore";
      return jump_match(-1);
    case "yank": {
      const node = T.nodes[T.cursor];
      if (node && node.frame && T.ctx && T.ctx.source) {
        helix.set_register(`${T.ctx.source}:${(T.ctx.line || 0) + 1}`);
        say(`已复制 ${short_path(T.ctx.source)}:${(T.ctx.line || 0) + 1}`);
        return "handled";
      }
      if (!node || (!node.frame && !node.parent_ref)) return "ignore";
      const text = String(node.raw ?? node.value ?? "");
      if (!text) return "ignore";
      helix.set_register(text);
      say(`已复制 ${node.label} = ${text}`);
      return "handled";
    }
    case "preview-frame":
      return preview_frame(T.nodes[T.cursor]);
    case "edit-watch": {
      const node = T.nodes[T.cursor];
      const idx = node && /^w\d+$/.test(node.id) ? Number(node.id.slice(1)) : -1;
      if (idx < 0) return say("请选中一条监视表达式");
      ask_text(`编辑监视 #${idx + 1}`, T.watches[idx], (v) => {
        const next = String(v || "").trim();
        if (!next) return say("监视表达式不能为空");
        if (T.watches.includes(next) && T.watches[idx] !== next) return say("监视表达式已存在");
        T.watches[idx] = next;
        watches_save();
        load_roots({ keep: { thread: T.ctx && T.ctx.thread, frame: T.ctx && T.ctx.frame } });
      });
      return "handled";
    }
    case "delete-watch": {
      const node = T.nodes[T.cursor];
      const idx = node && /^w\d+$/.test(node.id) ? Number(node.id.slice(1)) : -1;
      if (idx >= 0 && idx < T.watches.length) {
        const removed = T.watches.splice(idx, 1)[0];
        watches_save();
        load_roots();
        say(`已删监视 ${removed}`);
        return "handled";
      }
      return "ignore";
    }
    case "edit-value": {
      const node = T.nodes[T.cursor];
      if (node && node.is_watch) {
        ask_text(`设值 ${node.label} =`, String(node.raw ?? node.value ?? ""), (v) =>
          set_expression(node, String(v)),
        );
        return "handled";
      }
      if (node && node.parent_ref) {
        ask_text(`设值 ${node.label} =`, String(node.raw ?? node.value ?? ""), (v) =>
          set_variable(node, String(v)),
        );
        return "handled";
      }
      return "ignore";
    }
    default:
      return "ignore";
  }
}

/** 栈帧源码预览：只读浮层，不离开当前调试位置。 */
function preview_frame(node) {
  if (!node || node.kind !== "frame" || !node.source) return say("这个栈帧没有源码位置");
  let text = "";
  try {
    if (typeof helix.read_file !== "function") return say("当前版本没有 read_file");
    text = helix.read_file(node.source);
  } catch (e) {
    return say("读不到源码: " + err_msg(e));
  }
  const all = String(text).split("\n");
  const at = Math.max(0, Number(node.line) || 0);
  const from = Math.max(0, at - 4);
  const to = Math.min(all.length, at + 7);
  const lines = all.slice(from, to).map((line, i) => {
    const n = from + i;
    return `${n === at ? ">" : " "} ${String(n + 1).padStart(4)}  ${line}`;
  });
  let id = 0;
  id = helix.open_popup({
    render: () =>
      helix.el("col", [
        helix.el("text", `${short_path(node.source)}:${at + 1}`, { style: "ui.text" }),
        ...lines.map((line) => helix.el("text", line)),
        helix.el("text", "Esc 关闭", { style: "ui.help" }),
      ], { border: "round", title: " frame " }),
    onKey: (k) => (k.name === "Esc" || k.name === "q" ? "close" : "handled"),
  });
  return "handled";
}

/** F5/F9/F10/F11 在面板焦点下也直接执行，不必先 Esc 回编辑器。 */
function panel_debug_fkey(key) {
  if (!helix.run_command) return null;
  let cmd = null;
  if (key.name === "F5") cmd = "dap_start_or_continue";
  else if (key.name === "F9") cmd = "dap_toggle_breakpoint";
  else if (key.name === "F10") cmd = key.shift ? "dap_step_back" : "dap_next";
  else if (key.name === "F11") cmd = key.shift ? "dap_step_out" : "dap_step_in";
  else if (key.name === "r" && key.alt) cmd = "dap_restart_frame";
  if (!cmd) return null;
  helix.run_command(cmd);
  return "handled";
}

/** F6：编辑器 → 树 → 底 → 编辑器。没有面板时按会话状态决定是否补开。 */
function focus_cycle() {
  if (FOCUS.where === "tree") {
    if (B.panel_id !== null) {
      helix.pane.focus_panel(B.panel_id);
      note_focus("bottom");
      return "handled";
    }
    return focus_editor();
  }
  if (FOCUS.where === "bottom") {
    return focus_editor();
  }
  if (T.panel_id !== null) {
    helix.pane.focus_panel(T.panel_id);
    note_focus("tree");
    return "handled";
  }
  if (B.panel_id !== null) {
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
    return "handled";
  }
  if (!has_session()) {
    say("没有调试会话；F5 启动");
    return "handled";
  }
  open_tree();
  note_focus("tree");
  return "handled";
}

/** 数据断点：`B` 选中变量 → `dataBreakpointInfo` → 加入/移除（再按一次）。 */
function toggle_data_breakpoint(node) {
  const session = active_session();
  if (!session) return say("没有调试会话");
  if (!node || node.kind !== "var") return say("请选中一个变量");
  if (!(session.caps && session.caps.dataBreakpoints)) {
    return say("这个 adapter 不支持数据断点");
  }
  const path =
    Array.isArray(node.path) && node.path.length > 1 ? node.path.map(String) : null;
  if (!path) return say("请选中变量树里的变量（监视变量不支持数据断点）");
  const sid = session.id;
  const frame = T.ctx && T.ctx.frame !== undefined && T.ctx.frame !== null ? T.ctx.frame : undefined;
  dap_data_breakpoint_info(node.parent_ref || 0, node.label, frame)
    .then((info) => {
      if (!active_session() || active_session().id !== sid) return say("会话已切换，忽略");
      if (!info || !info.dataId) {
        return say((info && info.description) || "adapter 不能为这个变量设置数据断点");
      }
      const list = data_bps_for(sid).slice();
      const idx = list.findIndex((b) => b.dataId === info.dataId);
      if (idx >= 0) {
        const removed = list.splice(idx, 1)[0];
        const at = DATA_BP_SPECS.findIndex(
          (s) => s.adapter === session.name && same_path(data_spec_path(s), path),
        );
        if (at >= 0) DATA_BP_SPECS.splice(at, 1);
        breakpoints_save();
        data_bp_apply(sid, list, `已删除数据断点 ${removed.name || node.label}`);
        return;
      }
      const types = (info.accessTypes || []).filter((t) =>
        ["read", "write", "readWrite"].includes(t),
      );
      const add = (accessType) => {
        if (!active_session() || active_session().id !== sid) return say("会话已切换，忽略");
        const name = path[path.length - 1];
        list.push({
          dataId: info.dataId,
          accessType,
          name,
          path,
          description: info.description || "",
        });
        if (
          !DATA_BP_SPECS.some(
            (s) => s.adapter === session.name && same_path(data_spec_path(s), path),
          )
        ) {
          DATA_BP_SPECS.push({ adapter: session.name, path, name, accessType });
        }
        breakpoints_save();
        data_bp_apply(sid, list, `数据断点: ${node.label} (${accessType})`);
      };
      if (types.length > 1) {
        ask_choice(
          `访问类型: ${node.label}`,
          types.map((t) => ({ label: t, value: t })),
          add,
        );
      } else {
        add(types[0] || "write");
      }
    })
    .catch((e) => say("数据断点失败: " + err_msg(e)));
}

function data_bp_apply(sid, list, msg) {
  dap_set_data_breakpoints(
      list.map((b) => ({ dataId: b.dataId, accessType: b.accessType })),
    )
    .then(() => {
      DATA_BPS.set(sid, list);
      say(msg);
    })
    .catch((e) => say("设数据断点失败: " + err_msg(e)));
}

// ============================ 指令断点 / 反汇编 / 内存 ============================

function instr_specs_for(session) {
  if (!session) return [];
  return INSTR_BP_SPECS.filter((s) => !s.adapter || s.adapter === session.name);
}

function same_instr(a, b) {
  return String(a || "").toLowerCase() === String(b || "").toLowerCase();
}

function find_instr_spec(session, address) {
  return INSTR_BP_SPECS.find(
    (s) => (!s.adapter || s.adapter === session.name) && same_instr(s.address, address),
  );
}

/** 把当前 adapter 的指令断点整表推给会话（`setInstructionBreakpoints` 是整表替换）。 */
function send_instruction_breakpoints(session, msg) {
  if (!session) return;
  if (!(session.caps && session.caps.instructionBreakpoints)) return;
  const specs = instr_specs_for(session);
  dap_set_instruction_breakpoints(
      specs.map((s) => ({ instructionReference: String(s.address) })),
    )
    .then(() => {
      if (msg) say(msg);
    })
    .catch((e) => say("设指令断点失败: " + err_msg(e)));
}

function toggle_instruction_breakpoint(session, address) {
  if (!session || !address) return;
  if (!(session.caps && session.caps.instructionBreakpoints)) {
    return say("这个 adapter 不支持指令断点");
  }
  const at = INSTR_BP_SPECS.findIndex(
    (s) => (!s.adapter || s.adapter === session.name) && same_instr(s.address, address),
  );
  if (at >= 0) {
    INSTR_BP_SPECS.splice(at, 1);
    breakpoints_save();
    send_instruction_breakpoints(session, `已删指令断点 ${address}`);
  } else {
    INSTR_BP_SPECS.push({ adapter: session.name, address: String(address) });
    breakpoints_save();
    send_instruction_breakpoints(session, `指令断点: ${address}`);
  }
}

/** 新停止后把指令断点重新推给 adapter（地址列表不随 dataId 变化，但会话可能新建）。 */
function restore_instruction_breakpoints(session) {
  if (!session || instr_specs_for(session).length === 0) return;
  send_instruction_breakpoints(session);
}

/** 当前栈帧的 `instructionPointerReference`（没有 ⇒ null）。 */
function frame_instruction_pointer(session) {
  const thread = session && session.thread;
  if (thread === null || thread === undefined) return Promise.resolve(null);
  return helix.dap.stack_frames(thread).then((frames) => {
    const frame = (frames || []).find((f) => f.id === (T.ctx && T.ctx.frame));
    return (frame && frame.instructionPointerReference) || null;
  });
}

const DISASM_COUNT = 120;
const DISASM_VIEW = 16;

/** 反汇编弹层：Enter 切换该地址的指令断点，`o` 打开源码位置。 */
function open_disassembly(session, address) {
  address = String(address || "").trim();
  if (!session) return say("没有调试会话");
  if (!(session.caps && session.caps.disassemble)) {
    return say("这个 adapter 不支持反汇编");
  }
  if (!address) return say("没有反汇编地址");
  let instructions = [];
  let cursor = 0;
  let center = address;
  let loading = true;
  let error = "";
  let popup_id = 0;
  const close = () => {
    try {
      helix.close_popup(popup_id);
    } catch (e) {
      /* ignore */
    }
  };
  const fetch = (target) => {
    center = String(target || center || address || "").trim();
    loading = true;
    error = "";
    dap_disassemble(center, DISASM_COUNT, 0, -8).then((list) => {
      instructions = list || [];
        loading = false;
        if (instructions.length === 0) error = "(没有反汇编结果)";
        const at = instructions.findIndex((it) => same_instr(it.address, center));
        cursor = at >= 0 ? at : 0;
      })
      .catch((e) => {
        loading = false;
        error = err_msg(e);
      });
  };
  const page = (dir) => {
    if (instructions.length === 0) return fetch(address);
    const step = Math.max(1, Math.floor(DISASM_COUNT / 2));
    const at = Math.max(0, Math.min(instructions.length - 1, cursor + dir * step));
    const target = instructions[at] && instructions[at].address;
    if (target) fetch(target);
  };
  const follow_ip = () => {
    frame_instruction_pointer(session)
      .then((ip) => {
        if (ip) fetch(ip);
        else say("当前帧没有 instructionPointerReference");
      })
      .catch((e) => say("取指令地址失败: " + err_msg(e)));
  };
  fetch(address);
  popup_id = helix.open_popup({
    render: () => {
      const lines = [];
      if (loading) {
        lines.push(helix.el("text", "loading…", { style: "ui.virtual" }));
      } else if (error) {
        lines.push(helix.el("text", error, { style: "ui.virtual" }));
      } else {
        const half = Math.floor(DISASM_VIEW / 2);
        const from = Math.max(
          0,
          Math.min(cursor - half, Math.max(0, instructions.length - DISASM_VIEW)),
        );
        const to = Math.min(instructions.length, from + DISASM_VIEW);
        for (let i = from; i < to; i += 1) {
          const it = instructions[i];
          const selected = i === cursor;
          const mark = find_instr_spec(session, it.address) ? "●" : " ";
          const symbol = it.symbol ? `  ${it.symbol}` : "";
          lines.push(
            helix.el(
              "text",
              `${selected ? "▸" : " "}${mark} ${it.address || ""}  ${it.instruction || ""}${symbol}`,
              { style: selected ? "ui.selection" : "ui.text" },
            ),
          );
        }
        lines.push(
          helix.el(
            "text",
            `${instructions.length ? `${cursor + 1}/${instructions.length} · ` : ""}` +
              "Enter 指令断点 · o 源码 · n/p 翻页 · i 跟随 IP · r 刷新 · Esc 关闭",
            { style: "ui.help" },
          ),
        );
      }
      return helix.el("col", lines, {
        border: "round",
        title: ` disassembly ${center} `,
      });
    },
    onKey: (k) => {
      const name = k && k.name;
      if (name === "q" || name === "Esc") return "close";
      if (name === "j" || name === "Down") {
        if (cursor < instructions.length - 1) cursor += 1;
        return "handled";
      }
      if (name === "k" || name === "Up") {
        cursor = Math.max(0, cursor - 1);
        return "handled";
      }
      if (name === "g") {
        cursor = 0;
        return "handled";
      }
      if (name === "G") {
        cursor = Math.max(0, instructions.length - 1);
        return "handled";
      }
      if (name === "n" || name === "PageDown") {
        page(1);
        return "handled";
      }
      if (name === "p" || name === "PageUp") {
        page(-1);
        return "handled";
      }
      if (name === "i") {
        follow_ip();
        return "handled";
      }
      if (name === "r") {
        const it = instructions[cursor];
        fetch((it && it.address) || center);
        return "handled";
      }
      if (name === "Enter") {
        const it = instructions[cursor];
        if (it) toggle_instruction_breakpoint(session, it.address);
        return "handled";
      }
      if (name === "o") {
        const it = instructions[cursor];
        const loc = it && it.location;
        if (loc && loc.path) {
          helix.open_file(loc.path, { row: Math.max(0, (it.line || 1) - 1) });
        } else {
          say("这条指令没有源码位置");
        }
        return "handled";
      }
      return "handled";
    },
  });
  return close;
}

const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/** base64 → 字节数组（adapter 的 `readMemory` 用 base64）。 */
function b64_decode(text) {
  const clean = String(text || "").replace(/[^A-Za-z0-9+/]/g, "");
  const out = [];
  let buf = 0;
  let bits = 0;
  for (const ch of clean) {
    const v = B64.indexOf(ch);
    if (v < 0) continue;
    buf = (buf << 6) | v;
    bits += 6;
    if (bits >= 8) {
      bits -= 8;
      out.push((buf >> bits) & 0xff);
    }
  }
  return out;
}

/** 字节数组 → base64（`writeMemory` 用）。 */
function b64_encode(bytes) {
  const input = bytes || [];
  let out = "";
  for (let i = 0; i < input.length; i += 3) {
    const a = input[i] & 0xff;
    const b = i + 1 < input.length ? input[i + 1] & 0xff : 0;
    const c = i + 2 < input.length ? input[i + 2] & 0xff : 0;
    const n = (a << 16) | (b << 8) | c;
    out += B64[(n >> 18) & 63] + B64[(n >> 12) & 63];
    out += i + 1 < input.length ? B64[(n >> 6) & 63] : "=";
    out += i + 2 < input.length ? B64[n & 63] : "=";
  }
  return out;
}

function parse_address(addr) {
  const n = Number.parseInt(String(addr || "").replace(/^0x/i, ""), 16);
  return Number.isFinite(n) ? n : null;
}

/** 十六进制 dump：`地址  xx xx …  |ascii|`。 */
function hexdump_lines(bytes, base) {
  const list = bytes || [];
  const start = parse_address(base);
  const lines = [];
  for (let off = 0; off < list.length; off += 16) {
    const chunk = list.slice(off, off + 16);
    const hex = chunk.map((b) => b.toString(16).padStart(2, "0")).join(" ");
    const ascii = chunk
      .map((b) => (b >= 32 && b < 127 ? String.fromCharCode(b) : "."))
      .join("");
    const where =
      start === null
        ? `+${off.toString(16).padStart(4, "0")}`
        : `0x${(start + off).toString(16).padStart(8, "0")}`;
    lines.push(`${where}  ${hex.padEnd(47)}  |${ascii}|`);
  }
  return lines;
}

const MEMORY_VIEW = 14;

/** 内存查看器：`j/k` 滚动、`n/p` 翻页、`a` 换地址、`w` 写内存（adapter 支持时）、`r` 刷新。 */
function open_memory(session, address, count) {
  if (!session) return say("没有调试会话");
  if (!(session.caps && session.caps.memory)) {
    return say("这个 adapter 不支持读内存");
  }
  address = String(address || "").trim();
  if (!address) return say("没有内存地址");
  const state = {
    address,
    count: Math.max(16, Math.min(4096, Math.floor(Number(count)) || 512)),
    actual: address,
    bytes: [],
    scroll: 0,
    loading: true,
    error: "",
  };
  let popup_id = 0;
  const close = () => {
    try {
      helix.close_popup(popup_id);
    } catch (e) {
      /* ignore */
    }
  };
  // 弹层内的输入不要走 ask_text：它在提交后会 refocus 面板，抢走内存弹层的焦点。
  const prompt = (title, initial, cb) => {
    if (!helix.dialog || !helix.dialog.prompt) {
      return say("这个版本没有输入弹层");
    }
    helix.dialog.prompt({
      title,
      value: initial || "",
      on_submit: cb,
      on_cancel: () => {},
    });
  };
  const fetch = () => {
    state.loading = true;
    state.error = "";
    dap_read_memory(state.address, state.count, 0).then((r) => {
        state.actual = (r && r.address) || state.address;
        state.bytes = b64_decode((r && r.data) || "");
        state.loading = false;
        state.scroll = 0;
        if (state.bytes.length === 0) state.error = "(没有读到数据)";
      })
      .catch((e) => {
        state.loading = false;
        state.error = err_msg(e);
      });
  };
  const page = (dir) => {
    const base = parse_address(state.actual);
    if (base === null) return say("地址不是十六进制");
    const step = Math.max(16, state.bytes.length || state.count);
    state.address = "0x" + (base + dir * step).toString(16);
    fetch();
  };
  const write = () => {
    if (!(session.caps && session.caps.writeMemory)) {
      return say("这个 adapter 不支持写内存");
    }
    prompt(`写内存（0x 前缀可改地址；当前 ${state.address}）`, "", (v) => {
      const parts = String(v || "").trim().split(/\s+/).filter(Boolean);
      if (parts.length === 0) return;
      let addr = state.address;
      if (/^0x[0-9a-f]+$/i.test(parts[0])) addr = parts.shift();
      const hex = parts.join("").replace(/0x/gi, "").replace(/[^0-9a-f]/gi, "");
      if (!hex || hex.length % 2 !== 0) return say("十六进制字节格式不正确");
      const bytes = [];
      for (let i = 0; i < hex.length; i += 2) {
        bytes.push(Number.parseInt(hex.slice(i, i + 2), 16));
      }
      helix.dap
        dap_write_memory(String(addr), b64_encode(bytes), 0)
        .then(() => {
          say(`已写入 ${bytes.length} 字节`);
          state.address = String(addr);
          fetch();
        })
        .catch((e) => say("写内存失败: " + err_msg(e)));
    });
  };
  fetch();
  popup_id = helix.open_popup({
    render: () => {
      const lines = [];
      if (state.loading) {
        lines.push(helix.el("text", "loading…", { style: "ui.virtual" }));
      } else if (state.error) {
        lines.push(helix.el("text", state.error, { style: "ui.virtual" }));
      } else {
        const dump = hexdump_lines(state.bytes, state.actual);
        const from = Math.min(
          state.scroll,
          Math.max(0, dump.length - MEMORY_VIEW),
        );
        for (const line of dump.slice(from, from + MEMORY_VIEW)) {
          lines.push(helix.el("text", line));
        }
        lines.push(
          helix.el(
            "text",
            `${state.bytes.length} 字节 · j/k 滚动 · n/p 翻页 · a 地址 · w 写内存 · r 刷新 · Esc 关闭`,
            { style: "ui.help" },
          ),
        );
      }
      return helix.el("col", lines, {
        border: "round",
        title: ` memory ${state.address} `,
      });
    },
    onKey: (k) => {
      const name = k && k.name;
      if (name === "q" || name === "Esc") return "close";
      const rows = Math.max(0, Math.ceil(state.bytes.length / 16) - MEMORY_VIEW);
      if (name === "j" || name === "Down") {
        state.scroll = Math.min(rows, state.scroll + 1);
        return "handled";
      }
      if (name === "k" || name === "Up") {
        state.scroll = Math.max(0, state.scroll - 1);
        return "handled";
      }
      if (name === "g") {
        state.scroll = 0;
        return "handled";
      }
      if (name === "G") {
        state.scroll = rows;
        return "handled";
      }
      if (name === "n" || name === "PageDown") {
        page(1);
        return "handled";
      }
      if (name === "p" || name === "PageUp") {
        page(-1);
        return "handled";
      }
      if (name === "r") {
        fetch();
        return "handled";
      }
      if (name === "a") {
        prompt("内存地址", state.address, (v) => {
          const next = String(v || "").trim();
          if (!next) return;
          state.address = next;
          fetch();
        });
        return "handled";
      }
      if (name === "w") {
        write();
        return "handled";
      }
      return "handled";
    },
  });
  return close;
}

/** `:dapui-disassemble [address]`；无地址用当前帧的 instructionPointerReference。 */
function cmd_disassemble() {
  const session = active_session();
  if (!session) return say("没有调试会话");
  if (!(session.caps && session.caps.disassemble)) {
    return say("这个 adapter 不支持反汇编");
  }
  let address = "";
  try {
    address = String((helix.command_args() || [])[0] || "").trim();
  } catch (e) {
    /* ignore */
  }
  if (address) return open_disassembly(session, address);
  frame_instruction_pointer(session)
    .then((ip) => {
      if (ip) open_disassembly(session, ip);
      else ask_text("反汇编地址", "", (v) => open_disassembly(session, String(v || "").trim()));
    })
    .catch((e) => say("取栈帧失败: " + err_msg(e)));
}

/** `:dapui-memory [address] [count]`；无地址用当前帧 IP。 */
function cmd_memory() {
  const session = active_session();
  if (!session) return say("没有调试会话");
  if (!(session.caps && session.caps.memory)) {
    return say("这个 adapter 不支持读内存");
  }
  let args = [];
  try {
    args = helix.command_args() || [];
  } catch (e) {
    /* ignore */
  }
  const address = String(args[0] || "").trim();
  const count = Math.floor(Number(args[1])) || 512;
  if (address) return open_memory(session, address, count);
  frame_instruction_pointer(session)
    .then((ip) => {
      if (ip) open_memory(session, ip, count);
      else ask_text("内存地址", "", (v) => open_memory(session, String(v || "").trim(), count));
    })
    .catch((e) => say("取栈帧失败: " + err_msg(e)));
}

/** `M`：adapter 报告的已加载模块（DAP `modules`）。 */
function module_rows(sid) {
  return [...modules_of(sid).values()]
    .sort((a, b) =>
      String(a.name || "").localeCompare(String(b.name || "")) ||
      String(a.path || "").localeCompare(String(b.path || "")),
    )
    .map((m) => ({
      cells: [m.name || "?", m.path || "", m.version || ""],
      // payload 只放路径：Enter 打开；没有源码路径的行提示
      payload: [m.path || ""],
    }));
}

function load_modules(sid) {
  return dap_modules(0, 1000).then((mods) => {
    // 请求期间切了会话 ⇒ 别把旧会话的模块塞进新 Picker
    if (!active_session() || active_session().id !== sid) return [];
    const m = modules_of(sid);
    m.clear();
    for (const mod of mods || []) {
        const key = String(mod.id !== undefined && mod.id !== null ? mod.id : mod.name || "?");
        m.set(key, mod);
      }
      return module_rows(sid);
    });
}

function open_modules_picker() {
  const session = active_session();
  if (!session) return say("没有调试会话");
  if (!(session.caps && session.caps.modules)) return say("这个 adapter 不支持 modules");
  if (!helix.picker || !helix.picker.define || !helix.picker.run) {
    return say("当前版本没有 helix.picker");
  }
  const sid = session.id;
  helix.picker.define("dapui-modules", {
    columns: ["模块", "路径", "版本"],
    items: () => {
      const cached = module_rows(sid);
      if (cached.length === 0) return load_modules(sid);
      // 先用缓存立即显示；后台刷新，下次打开拿到最新列表
      load_modules(sid).catch(() => {});
      return cached;
    },
    action: (row) => {
      const path = row && row[0];
      if (!path) return say("这个模块没有源码路径");
      helix.open_file(path);
    },
  });
  helix.picker.run("dapui-modules");
}

/** `L`：adapter 报告的已加载源码（DAP `loadedSources`）。 */
function source_rows(sid) {
  return [...sources_of(sid).values()]
    .sort((a, b) =>
      String(a.name || a.path || "").localeCompare(String(b.name || b.path || "")),
    )
    .map((s) => ({
      cells: [
        s.name || "?",
        s.path || (s.sourceReference !== null && s.sourceReference !== undefined
          ? "#" + s.sourceReference
          : ""),
      ],
      payload: [s.path || ""],
    }));
}

function load_sources(sid) {
  return dap_loaded_sources().then((sources) => {
    if (!active_session() || active_session().id !== sid) return [];
    const m = sources_of(sid);
    m.clear();
    for (const src of sources || []) m.set(source_cache_key(src), src);
    return source_rows(sid);
  });
}

function open_loaded_sources_picker() {
  const session = active_session();
  if (!session) return say("没有调试会话");
  if (!(session.caps && session.caps.loadedSources)) {
    return say("这个 adapter 不支持 loadedSources");
  }
  if (!helix.picker || !helix.picker.define || !helix.picker.run) {
    return say("当前版本没有 helix.picker");
  }
  const sid = session.id;
  helix.picker.define("dapui-loaded-sources", {
    columns: ["源码", "路径"],
    items: () => {
      const cached = source_rows(sid);
      if (cached.length === 0) return load_sources(sid);
      load_sources(sid).catch(() => {});
      return cached;
    },
    action: (row) => {
      const path = row && row[0];
      if (!path) return say("这个源码没有本地路径（adapter 只给了 sourceReference）");
      helix.open_file(path);
    },
  });
  helix.picker.run("dapui-loaded-sources");
}

function key_tree(key, doc) {
  if (key.name === "F6") return focus_cycle();
  const fkey = panel_debug_fkey(key);
  if (fkey) return fkey;
  if (key.ctrl || key.alt) {
    if (is_focus_editor_key(key)) return focus_editor();
    return "ignore";
  }
  const action = tree_scope_action(key);
  if (action === "done") return "handled";
  switch (action) {
    // Esc 由作用域 `esc: "blur"` 兜底，不在 onKey 里重复实现。
    case "close":
      close_tree();
      return "handled";
    case "up":
      T.cursor = Math.max(0, T.cursor - 1);
      sync_selection();
      return "handled";
    case "down":
      T.cursor = Math.min(Math.max(0, T.nodes.length - 1), T.cursor + 1);
      sync_selection();
      return "handled";
    case "expand": {
      const node = T.nodes[T.cursor];
      if (node && node.session && T.ctx && node.session !== T.ctx.id) {
        helix.dap
          .switch_session(node.session)
          .then(() => {
            sync_fn_breakpoints();
            sync_watches();
            send_function_breakpoints(true);
            load_roots();
          })
          .catch((e) => say("切会话失败: " + err_msg(e)));
        return "handled";
      }
      expand_node(node, 0);
      return "handled";
    }
    case "collapse":
      collapse_node(T.nodes[T.cursor]);
      return "handled";
    case "top":
      T.cursor = 0;
      sync_selection();
      return "handled";
    case "bottom":
      T.cursor = Math.max(0, T.nodes.length - 1);
      sync_selection();
      return "handled";
    case "next-section":
      return jump_section(1);
    case "prev-section":
      return jump_section(-1);
    case "menu":
      open_action_menu("tree");
      return "handled";
    case "select":
      return tree_action("select");
    case "help":
      helix.run_command("debug-help");
      return "handled";
    // 业务动作：菜单/命令的唯一实现都在 tree_action。
    default:
      return tree_action(action, doc);
  }
}

/** 右栏宽度：保留至少 60 列给编辑器；小屏自动收窄。 */
function tree_width() {
  const want = LAYOUT.panel_size || num("panel_size", 40);
  let vw = 120;
  try {
    const vp = helix.viewport ? helix.viewport() : null;
    if (vp && vp[0] > 0) vw = vp[0];
  } catch (e) {
    /* 拿不到视口就用默认 */
  }
  const maxByEditor = Math.max(20, vw - 60);
  return Math.max(20, Math.min(want, maxByEditor, Math.floor(vw * 0.45)));
}

function open_tree(auto) {
  if (T.panel_id !== null) {
    helix.pane.focus_panel(T.panel_id);
    note_focus("tree");
    return;
  }
  if (auto) AUTO.tree = true;
  // **先把焦点交给编辑器再开**：`open_panel` 是在**当前活动叶子**上分裂的，
  // 焦点若在底部面板/别处，右侧栏就会在"那半块区域"里开出来（只有半屏高、位置也不对）。
  // 让编辑器做锚点 ⇒ 右栏永远是"整块编辑区右边的全高列"。
  focus_editor();
  T.panel_id = helix.open_panel({
    side: "right",
    size: tree_width(),
    // 绑键位作用域（B 阶段）：徽标 `DAPUI` + Esc 兜底（`esc: "blur"`）
    scope: SCOPE,
    // 注意：**不要**写 `rail: true`。rail 是"贴边全高轨道"，全局**只能有一条** ——
    // 注册新的会把旧的取掉（filetree 也是侧栏，两个一起用会互相驱逐）。
    // 面板打开后本身就是活动叶子 ⇒ 按键直达 `onKey`（`tests/test/window_rail.rs` 有断言）。
    render: render_tree,
    onKey: key_tree,
    focusable: true,
    onClose: () => {
      AUTO.tree = false;
      T.panel_id = null;
    },
  });
  last_panel = "tree";
  load_roots();
}

function close_tree() {
  if (T.panel_id !== null) {
    helix.close_panel(T.panel_id);
    T.panel_id = null;
  }
}

function toggle_tree() {
  if (T.panel_id !== null) close_tree();
  else open_tree();
}

// ============================ 底部面板：REPL / Output ============================

/// REPL 历史持久化（`~/.cache/helix/dapui-repl-history`，最多 200 条）。
const REPL_FS = { path: null };

/**
 * 懒加载历史（第一次打开 REPL 页时；**同步**读——`run_async` 的 promise 在插件
 * 初始化/页面切换这些时机不一定泵得到，实测 then/catch 都不进，会静默丢历史）。
 * 家目录用 `helix.home_dir()`（跨平台，不经过 shell）；要的是"现在就确定"，不要 promise。
 */
function repl_history_load() {
  if (B.hist_loaded) return;
  B.hist_loaded = true;
  try {
    const home = String(helix.home_dir() || "").trim();
    if (!home) return;
    REPL_FS.path = `${home}/.cache/helix/dapui-repl-history`;
    const text = helix.read_file(REPL_FS.path);
    const lines = String(text || "")
      .split("\n")
      .map((l) => l.trimEnd().split("\\n").join("\n")) // 还原多行转义
      .filter(Boolean);
    const seen = new Set();
    const uniq = [];
    for (let i = lines.length - 1; i >= 0; i--) {
      if (seen.has(lines[i])) continue;
      seen.add(lines[i]);
      uniq.unshift(lines[i]);
    }
    B.history = uniq.slice(-200);
  } catch (e) {
    /* 首次运行没有这个文件：正常（也就没有历史） */
  }
}

/// 监视表达式的持久化：**按工作区**（`~/.cache/helix/dapui-watches-<cwd 的 slug>`）。
///
/// 为什么按工作区：早先是全局一份 ⇒ 打开另一个项目时，上一个项目的 `a` 还在列表里，
/// 而且求值失败（那个变量在新程序里不存在）。分区之后就互不干扰了。
const WATCH_FS = { path: null, loaded: false };

/** 工作区 slug：`/home/u/proj` → `home-u-proj`。 */
function workspace_slug() {
  let cwd = "";
  try {
    cwd = String(helix.cwd() || "");
  } catch (e) {
    cwd = "";
  }
  return cwd.replace(/^\/+|\/+$/g, "").replace(/[^A-Za-z0-9._-]+/g, "-") || "default";
}

/** 懒加载监视表（第一次建树时；同步读，理由同 REPL 历史）。 */
function watches_load() {
  if (WATCH_FS.loaded) return;
  WATCH_FS.loaded = true;
  if (bool_opt("persist_watches", true) === false) return;
  try {
    const home = String(helix.home_dir() || "").trim();
    if (!home) return;
    WATCH_FS.path = `${home}/.cache/helix/dapui-watches-${workspace_slug()}`;
    const text = helix.read_file(WATCH_FS.path);
    const list = String(text || "")
      .split("\n")
      .map((l) => l.trim())
      .filter(Boolean);
    for (const expr of list) {
      if (!T.watches.includes(expr)) T.watches.push(expr);
    }
  } catch (e) {
    /* 首次运行没有这个文件：正常 */
  }
}

/** 落盘（写失败不影响调试）。 */
function watches_save() {
  if (bool_opt("persist_watches", true) === false) return;
  if (!WATCH_FS.path) {
    // 还没解析过家目录（例如刚启动就加监视）：先解析一次
    try {
      const home = String(helix.home_dir() || "").trim();
      if (home) WATCH_FS.path = `${home}/.cache/helix/dapui-watches-${workspace_slug()}`;
    } catch (e) {
      return;
    }
  }
  if (!WATCH_FS.path) return;
  try {
    helix.write_file(WATCH_FS.path, T.watches.join("\n") + (T.watches.length ? "\n" : ""));
  } catch (e) {
    /* ignore */
  }
}

/** 落盘（最多 200 条）。写失败不影响调试。 */
function repl_history_save() {
  if (!REPL_FS.path) return;
  try {
    const text = B.history
      .slice(-200)
      .map((e) => String(e).split("\n").join("\\n")) // 多行表达式压成一行（`\n` 转义）
      .join("\n");
    helix.write_file(REPL_FS.path, text + "\n");
  } catch (e) {
    /* ignore */
  }
}

/** 括号是否还没配平（决定 Enter 是"续行"还是"求值"）。忽略字符串内容。 */
function unclosed_brackets(text) {
  let depth = 0;
  let quote = null;
  for (const ch of text) {
    if (quote) {
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === "(" || ch === "[" || ch === "{") depth++;
    else if (ch === ")" || ch === "]" || ch === "}") depth--;
  }
  return depth > 0 || text.endsWith("\\");
}

function repl_push(text, style) {
  B.transcript.push({ text, style: style || null });
  if (B.transcript.length > output_cap()) B.transcript.shift();
}

/// 每个 `会话:channel` 的**未完成行**（adapter 的输出块可能不含结尾换行）。
const OUT_PARTIAL = new Map();

/// 输出总上限（所有会话共享，保持原来的 500 行环形缓冲语义）。
/** 追加一段原始输出：按 `\n` 拆行；最后一段（可能是半行）留着等下一块。 */
function output_feed(chunk, category, style, sid) {
  // **CRLF 归一**：adapter 常给 `line0\r\nline1\r\n`；若把 `\r` 留在行里，
  // 面板 draw.text 画出来时光标会被拉回行首 ⇒ 后画的字覆盖前面的（看着像"没换行/乱码"）。
  const text = String(chunk || "").replace(/\r\n/g, "\n").replace(/\r/g, "");
  if (!text) return;
  const key = `${sid || 0}:${category || "stdout"}`;
  const buf = (OUT_PARTIAL.get(key) || "") + text;
  const parts = buf.split("\n");
  const tail = parts.pop(); // 末尾可能是没写完的一行
  for (const line of parts) output_push(line, style, sid);
  OUT_PARTIAL.set(key, tail || "");
}

/** 会话结束/切页时把缓存里的半行刷出来（否则最后一行会丢）。 */
function output_flush() {
  for (const [key, tail] of OUT_PARTIAL) {
    if (tail) {
      const sep = key.indexOf(":");
      const sid = Number(key.slice(0, sep)) || 0;
      output_push(tail, key.slice(sep + 1) === "stderr" ? "error" : null, sid);
    }
  }
  OUT_PARTIAL.clear();
}

function output_push(text, style, sid) {
  B.output.push({ text, style: style || null, sid: sid || 0, ts: Date.now() });
  if (B.output.length > output_cap()) B.output.shift();
  if (B.follow) B.scroll = 0;
}

/// 当前应该显示的输出：默认全部（含全局 id 0 的构建/启动器输出）；
/// 选定会话后只看 `out_session` + 全局。
function visible_output() {
  if (B.out_session === null || B.out_session === undefined) return B.output;
  return B.output.filter((e) => e.sid === 0 || e.sid === B.out_session);
}

/** 可在 Output 页切换的会话 id（现有会话 + 缓冲里出现过的）。 */
function output_session_ids() {
  const ids = new Set();
  for (const s of helix.dap.sessions() || []) {
    if (s && s.id !== undefined && s.id !== null) ids.add(s.id);
  }
  for (const e of B.output) {
    if (e.sid) ids.add(e.sid);
  }
  return [...ids].sort((a, b) => a - b);
}

/** `s`：全部 → 会话 #1 → #2 → … → 全部。 */
function cycle_output_session() {
  const options = [null, ...output_session_ids()];
  const at = options.indexOf(B.out_session);
  B.out_session = options[(at + 1) % options.length];
  B.scroll = 0;
  B.follow = true;
  say(B.out_session === null ? "输出: 全部" : `输出: 会话 #${B.out_session}`);
}

/** 当前会话输出再按 `/` 过滤串筛选（大小写不敏感）。 */
function output_view() {
  const all = visible_output();
  const needle = String(B.out_filter || "").trim().toLowerCase();
  if (!needle) return all;
  return all.filter((e) => String(e.text || "").toLowerCase().includes(needle));
}

/** Output 一行的显示文本（可选时间戳前缀）。 */
function output_line_text(e) {
  if (!e) return "";
  if (!bool_opt("output_timestamps", false)) return String(e.text || "");
  try {
    const d = new Date(e.ts || Date.now());
    const p = (n) => String(n).padStart(2, "0");
    return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())} ${e.text || ""}`;
  } catch (err) {
    return String(e.text || "");
  }
}

/**
 * REPL 补全（`completions` 请求；lldb-dap 的 `supportsCompletionsRequest` 为 true）。
 *
 * 交互与 shell 一致：第一次 `Tab` 拉候选并补第一个，之后 `Tab`/`Shift-Tab` 在候选间循环；
 * 任何一个字符/退格/回车都会清掉候选。候选条画在提示行**上一行**。
 */
function repl_complete(backward) {
  const items = B.comp.items || [];
  if (items.length > 0) {
    const n = items.length;
    const idx = B.comp.idx < 0 ? 0 : (((B.comp.idx + (backward ? -1 : 1)) % n) + n) % n;
    B.comp.idx = idx;
    apply_completion(items[idx]);
    return;
  }
  const text = B.input;
  if (!text.trim()) return;
  const sid = T.ctx ? T.ctx.id : null;
  const frame = T.ctx ? T.ctx.frame : null;
  dap_completions(text, text.length + 1, frame)
    .then((targets) => {
      // 请求期间用户继续打字/切页/切会话 ⇒ 这份候选已经过期，别把新输入覆盖掉。
      if (B.tab !== "repl" || B.input !== text) return;
      if ((T.ctx ? T.ctx.id : null) !== sid) return;
      if ((T.ctx ? T.ctx.frame : null) !== frame) return;
      const list = targets || [];
      if (list.length === 0) {
        say("没有补全候选");
        return;
      }
      // lldb 会塞一个空候选（label/text 都空）⇒ 过滤掉，否则第一次 Tab 等于没反应
      const items = list.filter((t) => String(t.label || t.text || "").trim().length > 0);
      if (items.length === 0) {
        say("没有可用的补全候选");
        return;
      }
      B.comp = { items, idx: -1 };
      repl_complete(backward);
      flatten();
    })
    .catch((e) => say("补全失败: " + err_msg(e)));
}

/** 把候选应用到输入框（`text` 优先：DAP 的 text 是"替换后的整行"）。 */
function apply_completion(item) {
  if (!item) return;
  // lldb 常把文档字符串塞进 `label`（`  s -- int &`），所以：`text` 优先、都空就别动输入框
  const text = item.text && String(item.text).trim() ? String(item.text) : "";
  // lldb 的 label 形如 `s -- int &`；插入时只取第一个词
  const word = String(item.label || "").trim().split(/\s+/)[0] || "";
  const cur = B.input.replace(/\n/g, "");
  // 谁"以当前输入为前缀"就用谁（lldb 的 `text` 有时给的是整行原文 ⇒ 不能盲用它）
  let rep = "";
  if (word && word.startsWith(cur)) rep = word;
  else if (text && text.startsWith(cur)) rep = text;
  else rep = word || text;
  if (!rep) return;
  B.input = rep;
}

function repl_eval() {
  const expr = B.input.trim();
  B.input = "";
  B.more = false;
  if (!expr) return;
  B.history.push(expr);
  repl_history_save();
  B.pos = -1;
  repl_push("(f) " + expr, "ui.virtual");
  const frame = T.ctx ? T.ctx.frame : undefined;
  helix.dap
    .eval(expr, frame)
    .then((r) => {
      repl_push(
        `${expr} => ${r && r.result !== null && r.result !== undefined ? r.result : ""}` +
          `${r && r.type ? " (" + r.type + ")" : ""}`,
      );
    })
    .catch((e) => {
      // 失败落在 REPL 里（不 echo：状态栏刷屏更烦）
      repl_push(`${expr} !! ${err_msg(e)}`, "error");
    });
}

/** 把函数断点表推给 adapter；没有会话就等 created/dap-session。 */
function send_function_breakpoints(force) {
  if (!has_session() || !helix.dap || !helix.dap.request) return;
  if (!force && T.fnBreakpoints.length === 0) return;
  dap_set_function_breakpoints(T.fnBreakpoints.map((name) => ({ name })))
    .catch((e) => say("设置函数断点失败: " + err_msg(e)));
}

// ============================ 断点持久化 ============================

let BP_LOADED = false;
let BP_LOADING = false;

function bp_store_path() {
  try {
    const cwd = String(helix.cwd() || "").replace(/[\\/]+$/, "");
    return cwd ? cwd + "/.helix/breakpoints.json" : null;
  } catch (e) {
    return null;
  }
}

/** 把当前断点表（含条件/命中/日志/启用状态）写回工作区。 */
function breakpoints_save() {
  if (BP_LOADING || !bool_opt("persist_breakpoints", true)) return;
  const path = bp_store_path();
  if (!path || typeof helix.write_file !== "function") return;
  try {
    const list = (helix.dap.list_breakpoints() || []).map((b) => ({
      kind: "file",
      path: b.path,
      line: b.line,
      column: b.column || null,
      condition: b.condition || null,
      hit: b.hit || null,
      log: b.log || null,
      enabled: b.enabled !== false,
    }));
    for (const [adapter, names] of FN_BPS_BY_ADAPTER) {
      for (const name of names) list.push({ kind: "function", name, adapter });
    }
    for (const name of FN_BPS_LEGACY) list.push({ kind: "function", name });
    for (const s of DATA_BP_SPECS) {
      const path = data_spec_path(s);
      if (path.length < 2) continue;
      list.push({
        kind: "data",
        adapter: s.adapter,
        path,
        accessType: s.accessType,
      });
    }
    const excAdapters = new Set([
      ...EX_FILTERS_BY_ADAPTER.keys(),
      ...EX_CONDITIONS_BY_ADAPTER.keys(),
    ]);
    for (const adapter of excAdapters) {
      const filters = EX_FILTERS_BY_ADAPTER.get(adapter) || [];
      const conds = EX_CONDITIONS_BY_ADAPTER.get(adapter) || new Map();
      if (filters.length === 0 && conds.size === 0) continue;
      list.push({
        kind: "exception",
        adapter,
        filters,
        conditions: Object.fromEntries(conds),
      });
    }
    for (const s of INSTR_BP_SPECS) {
      if (!s.address) continue;
      list.push({
        kind: "instruction",
        adapter: s.adapter,
        address: String(s.address),
      });
    }
    helix.write_file(path, JSON.stringify(list, null, 2) + "\n");
  } catch (e) {
    /* 只读工作区/权限不足：静默，别打断调试 */
  }
}

/** 启动时把工作区 `.helix/breakpoints.json` 灌回核心表（无会话时只写本地）。 */
function breakpoints_load() {
  if (BP_LOADED) return;
  BP_LOADED = true;
  if (!bool_opt("persist_breakpoints", true)) return;
  const path = bp_store_path();
  if (!path || typeof helix.read_file !== "function") return;
  let text = "";
  try {
    text = helix.read_file(path);
  } catch (e) {
    return; // 文件不存在 = 正常
  }
  if (!text.trim()) return;
  let list = [];
  try {
    list = JSON.parse(text);
  } catch (e) {
    return;
  }
  BP_LOADING = true;
  try {
    for (const b of list || []) {
      if (!b) continue;
      if (b.kind === "instruction") {
        const address = String(b.address || "").trim();
        if (address) {
          INSTR_BP_SPECS.push({ adapter: b.adapter || "", address });
        }
        continue;
      }
      if (b.kind === "exception") {
        const adapter = String(b.adapter || "").trim();
        if (!adapter) continue;
        const filters = Array.isArray(b.filters) ? b.filters.map(String) : [];
        EX_FILTERS_BY_ADAPTER.set(adapter, filters);
        const conds = new Map();
        for (const [filter, condition] of Object.entries(b.conditions || {})) {
          if (condition !== null && condition !== undefined && String(condition).trim() !== "") {
            conds.set(String(filter), String(condition));
          }
        }
        if (conds.size > 0) EX_CONDITIONS_BY_ADAPTER.set(adapter, conds);
        else EX_CONDITIONS_BY_ADAPTER.delete(adapter);
        continue;
      }
      if (b.kind === "data") {
        let path = Array.isArray(b.path) ? b.path.map(String).filter(Boolean) : [];
        if (path.length === 0) {
          // 旧格式：scope + name ⇒ 两段路径
          const name = String(b.name || "").trim();
          if (b.scope) path.push(String(b.scope));
          if (name) path.push(name);
        }
        if (path.length < 2) continue;
        DATA_BP_SPECS.push({
          adapter: b.adapter || "",
          path,
          name: path[path.length - 1],
          accessType: b.accessType || "write",
        });
        continue;
      }
      if (b.kind === "function") {
        const name = String(b.name || "").trim();
        if (!name) continue;
        const adapter = b.adapter ? String(b.adapter) : "";
        let list;
        if (adapter) {
          if (!FN_BPS_BY_ADAPTER.has(adapter)) FN_BPS_BY_ADAPTER.set(adapter, []);
          list = FN_BPS_BY_ADAPTER.get(adapter);
        } else {
          list = FN_BPS_LEGACY;
        }
        if (!list.includes(name)) list.push(name);
        continue;
      }
      if (typeof b.path !== "string") continue;
      helix.dap.set_breakpoint(b.path, Number(b.line) || 0, {
        column: b.column || null,
        condition: b.condition || null,
        hit: b.hit || null,
        log: b.log || null,
        enabled: b.enabled !== false,
      });
    }
  } catch (e) {
    /* 单条坏数据不阻塞其余条目 */
  } finally {
    BP_LOADING = false;
  }
}

// ============================ 断点列表（底部面板的第三个 tab） ============================
// 为什么不是 Picker:核心合同规定**纯字符键永不交给 picker 的 onKey**(拾字安全阀),
// 所以 d/c/l 在 picker 里根本收不到。底部面板的 onKey 收全部键 ⇒ 放这里。

function bp_list() {
  const files = (helix.dap.list_breakpoints() || []).map((b) => ({ ...b, kind: "file" }));
  const funcs = T.fnBreakpoints.map((name, i) => ({
    kind: "function",
    path: "(functions)",
    name,
    line: i,
    verified: false,
    enabled: true,
    condition: null,
    hit: null,
    log: null,
  }));
  const sid = active_session() ? active_session().id : null;
  const data = data_bps_for(sid).map((b, i) => ({
    kind: "data",
    path: "(data)",
    name: b.name,
    var_path: b.path || [],
    dataId: b.dataId,
    accessType: b.accessType,
    line: i,
    verified: true,
    enabled: true,
    condition: null,
    hit: null,
    log: null,
  }));
  const session = active_session();
  const instr = (session ? instr_specs_for(session) : []).map((b, i) => ({
    kind: "instruction",
    path: "(instruction)",
    name: String(b.address),
    address: String(b.address),
    line: i,
    verified: true,
    enabled: true,
    condition: null,
    hit: null,
    log: null,
  }));
  return data.concat(instr, funcs, files).sort((a, b) =>
    a.path < b.path ? -1 : a.path > b.path ? 1 : a.line - b.line,
  );
}

/** 断点行 = 若干段样式（图标 / 位置 / 条件 / 日志），由 `render_bp_row` 按列拼。 */
function bp_parts(b) {
  if (b.kind === "function") {
    return { mark: "ƒ", where: b.name, cond: "", log: "", hit: "", note: "" };
  }
  if (b.kind === "data") {
    return {
      mark: "◆",
      where: `${b.name} [${b.accessType}]`,
      cond: "",
      log: "",
      hit: "",
      note: "",
    };
  }
  if (b.kind === "instruction") {
    return {
      mark: "⌖",
      where: b.address,
      cond: "",
      log: "",
      hit: "",
      note: "",
    };
  }
  return {
    mark: b.enabled === false ? "⊘" : b.verified ? "●" : "◯",
    // 路径取**末两段**（`src/a.c`）：既紧凑又能区分同名文件
    where: `${path_tail(b.path, 2)}:${b.line + 1}${b.column ? ":" + b.column : ""}`,
    cond: b.condition ? b.condition : "",
    log: b.log ? b.log : "",
    hit: b.hit ? b.hit : "",
    note: !b.verified && b.message ? b.message : "",
  };
}

/** 一行的富文本（各列宽度由整页的最长内容决定 → 逐行对齐）。 */
function bp_spans(b, cols, selected) {
  const p = bp_parts(b);
  const disabled = b.enabled === false;
  const isFn = b.kind === "function";
  const disabled_style = theme_style("dap.breakpoint.disabled", "ui.virtual");
  const base = selected ? "ui.selection" : disabled ? disabled_style : null;
  const dim = selected ? "ui.selection" : "ui.virtual";
  const marked = B.bp_marks && B.bp_marks.has(bp_key(b));
  const spans = [
    {
      text: (marked ? "*" : " ") + p.mark + " ",
      style: selected
        ? "ui.selection"
        : disabled
          ? disabled_style
          : isFn
            ? "ui.text"
            : b.verified
              ? "ui.text"
              : "error",
    },
    { text: helix.text.pad(p.where, cols.where), style: base },
  ];
  if (p.cond) spans.push({ text: "  条件: " + helix.text.truncate(p.cond, cols.cond), style: dim });
  else if (p.log) spans.push({ text: "  日志: " + helix.text.truncate(p.log, cols.log), style: dim });
  if (p.hit) spans.push({ text: "  命中: " + helix.text.truncate(p.hit, cols.hit), style: dim });
  if (p.note) spans.push({ text: "  !" + p.note, style: selected ? "ui.selection" : "error" });
  return spans;
}

/** 路径末 n 段（`/a/b/c.c` → `b/c.c`）。 */
/** 错误压成一句短话（去掉 `Error:` 前缀、取第一行、超长**从中间截**）。
 *
 * 为什么从中间截：lldb 的错误是 `<user expression 1>:1:1: use of undeclared identifier 'v'`
 * —— 开头那段（表达式序号）没用，真正有用的在**尾巴**上。只截尾巴会把关键信息丢掉。
 */
function short_err(e) {
  let m = e && e.message ? String(e.message) : String(e || "");
  m = m.replace(/^Error:\s*/i, "").split("\n")[0].trim();
  const LIMIT = 40;
  if (m.length <= LIMIT) return m;
  const head = 10;
  const tail = LIMIT - head - 1;
  return m.slice(0, head) + "…" + m.slice(-tail);
}

/** 栈帧名缩短（纯字符串；demangle 已经在核心做过）。
 *
 * `frame_name` 三档：
 *   short  = `add` / `len`（默认；重名时自动补 `(rsdbg)` 消歧）
 *   keeper = 保留类型限定 `Point::len`
 *   full   = `rsdbg::add` / `core::ptr::drop_in_place`
 */
function frame_display(raw, mode) {
  let name = String(raw || "").trim();
  if (mode === "full") return name;
  // 去 lldb 残留修饰
  name = name.replace(/^\[inlined\]\s*/, "");
  const atIdx = name.indexOf(" at ");
  if (atIdx > 0) name = name.slice(0, atIdx);
  // 去泛型参数（尖括号配平；`operator<<` 这种 << 不是模板，靠"能配平到末尾"判断）
  name = strip_generics(name);
  // 去 hash（legacy `::h1234…` / v0 残留）
  name = name.replace(/::h[0-9a-f]{16}$/i, "");
  // 去闭包后缀
  name = name.replace(/::\{closure#\d+\}$/, "").replace(/\{\{closure\}\}/g, "");
  name = name.replace(/\{closure#\d+\}/g, "closure");
  if (mode === "keeper") {
    // 保留 `Type::method`：去掉前面的**模块**路径（保留最后两段）
    const segs = name.split("::").filter(Boolean);
    return segs.slice(-2).join("::");
  }
  const segs = name.split("::").filter(Boolean);
  return segs.length ? segs[segs.length - 1] : name;
}

/** 删掉 `<...>`（配平；括号不配平就原样返回，别把 `operator<<` 吃掉）。 */
function strip_generics(s) {
  let out = "";
  let depth = 0;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (ch === "<") {
      depth++;
      continue;
    }
    if (ch === ">") {
      if (depth > 0) {
        depth--;
        continue;
      }
      out += ch;
      continue;
    }
    if (depth === 0) out += ch;
  }
  if (depth !== 0) return s; // 不配平 ⇒ 不动
  return out;
}

/// 当前工作区（缓存；`:cd` 后下次 render 会重取）。
let WS_CACHE = { cwd: null, at: 0 };

function workspace_root() {
  const now = Date.now();
  if (WS_CACHE.cwd !== null && now - WS_CACHE.at < 2000) return WS_CACHE.cwd;
  let cwd = "";
  try {
    cwd = String(helix.cwd() || "");
  } catch (e) {
    cwd = "";
  }
  WS_CACHE = { cwd, at: now };
  return cwd;
}

/** 源码是否在**当前工作区**里（std/core 的库源码在 rustup 目录 ⇒ 不算）。 */
function in_workspace(path) {
  const root = workspace_root();
  if (!root || !path) return true; // 判不了就别乱折叠
  const norm = String(path).replace(/\\/g, "/");
  return norm === root || norm.startsWith(root.endsWith("/") ? root : root + "/");
}

/** 全是 mangled 符号（`^_R…` / `^_ZN…`）⇒ 当系统帧折叠，别铺在顶层。 */
function looks_mangled(name) {
  return /^_R[A-Za-z0-9_]+$/.test(String(name || "")) || /^_ZN[0-9]/.test(String(name || ""));
}

function path_tail(p, n) {
  const parts = String(p || "").split("/").filter(Boolean);
  return parts.slice(-(n || 2)).join("/") || String(p || "");
}

function bp_columns(list, w) {
  let where = 0;
  let cond = 0;
  let log = 0;
  let hit = 0;
  for (const b of list) {
    const p = bp_parts(b);
    where = Math.max(where, helix.text.width(p.where));
    if (p.cond) cond = Math.max(cond, helix.text.width(p.cond));
    if (p.log) log = Math.max(log, helix.text.width(p.log));
    if (p.hit) hit = Math.max(hit, helix.text.width(p.hit));
  }
  const maxWhere = Math.max(12, Math.floor(w * 0.45));
  const room = Math.max(8, w - Math.min(where, maxWhere) - 12);
  return {
    where: Math.min(where, maxWhere),
    cond: Math.min(cond, room),
    log: Math.min(log, room),
    hit: Math.min(hit, room),
  };
}

/** 改单项时把另几项原样带上:核心的 set_breakpoint 是**整组覆盖**(缺省 = 清空)。 */
function set_bp_field(b, field, value) {
  const opts = {
    column: b.column || null,
    condition: field === "condition" ? value || null : b.condition || null,
    log: field === "log" ? value || null : b.log || null,
    hit: field === "hit" ? value || null : b.hit || null,
  };
  helix.dap
    .set_breakpoint(b.path, b.line, opts)
    .then(() => say(`${short_path(b.path)}:${b.line + 1} 已更新`))
    .catch((e) => say("改断点失败: " + err_msg(e)));
}

function render_bottom(focus, ctx) {
  const { w, h } = panel_box(focus, ctx, 80, num("bottom_size", 12));
  // ① tab 条：手绘（面板没有 tab 原语）
  const out_label =
    B.out_session === null || B.out_session === undefined
      ? "Output·all"
      : `Output·#${B.out_session}`;
  const tab_bar = ["repl", "output", "breakpoints"]
    .map(
      (t) =>
        (B.tab === t ? "▸" : " ") +
        (t === "repl" ? "REPL" : t === "output" ? out_label : "Breakpoints"),
    )
    .join("  ");
  helix.draw.text(0, 0, tab_bar, { style: "ui.text" });
  // 树开着时树头已经有会话 badge；底部只在树关闭或多会话时重复显示。
  const sessCount = (helix.dap.sessions() || []).length;
  const badge = T.panel_id === null || sessCount > 1 ? session_badge() : "";
  if (badge && badge.length + 8 < w) {
    helix.draw.text(w - badge.length - 1, 0, badge, { style: "ui.virtual" });
  }
  helix.draw.hline(0, 1, w, { style: "ui.virtual" });

  const body_h = Math.max(1, h - 2);
  if (B.tab === "repl") {
    // 多行草稿：占最后 showN 行（最多 4 行 / 一半面板），转录区相应收缩。
    const draft = B.input.split("\n");
    const maxDraft = Math.max(1, Math.min(4, Math.floor(body_h / 2)));
    const showN = Math.min(draft.length, maxDraft);
    const from = draft.length - showN;
    const listH = Math.max(1, body_h - showN);
    const lines = B.transcript.slice(-(listH - 1));
    for (let i = 0; i < lines.length; i++) {
      helix.draw.text(0, 2 + i, helix.text.truncate(lines[i].text, w), {
        style: lines[i].style,
      });
    }
    // 候选条：紧贴草稿上方
    const items = (B.comp && B.comp.items) || [];
    if (items.length > 0) {
      const cur = B.comp.idx >= 0 ? B.comp.idx + 1 : 1;
      const bar =
        `[${cur}/${items.length}] ` +
        items.map((i) => String(i.label || i.text || "").trim()).join("  ");
      helix.draw.text(0, h - 1 - showN, helix.text.truncate(bar, w), { style: "ui.virtual" });
    }
    // 草稿逐行画：首行带提示符（续行 `... `，被裁掉过则 `… `），末行带光标块
    for (let i = 0; i < showN; i++) {
      const prefix = i === 0 ? (from > 0 ? "… " : B.more ? "... " : "> ") : "  ";
      const tail = i === showN - 1 ? "█" : "";
      const text = prefix + draft[from + i] + tail;
      helix.draw.text(0, h - showN + i, helix.text.truncate(text, w), {
        style: "ui.text.focus",
      });
    }
  } else if (B.tab === "breakpoints") {
    const list = bp_visible_list();
    if (list.length === 0) {
      const msg = B.bp_filter
        ? `(当前文件没有断点；:dapui-breakpoint-filter-file 可切回全部)`
        : "(没有断点：在编辑器里按 F9 / <space>G b 打一个)";
      helix.draw.text(0, 2, msg, { style: "ui.virtual" });
    } else {
      if (B.bp_cursor >= list.length) B.bp_cursor = Math.max(0, list.length - 1);
      const top = Math.min(
        Math.max(0, B.bp_cursor - Math.floor((body_h - 1) / 2)),
        Math.max(0, list.length - body_h),
      );
      const cols = bp_columns(list, w);
      for (let i = 0; i < body_h - 1 && top + i < list.length; i++) {
        const idx = top + i;
        helix.draw.text(0, 2 + i, bp_spans(list[idx], cols, idx === B.bp_cursor), {
          style: null,
        });
      }
    }
    helix.draw.text(0, h - 1, helix.text.truncate(" j/k 移动 · m 标记 · Enter 跳源码 · a 动作 · ? 帮助 · q 关", w), {
      style: "ui.help",
    });
  } else {
    const out = output_view();
    const start = Math.max(0, out.length - body_h - B.scroll);
    const lines = out.slice(start, start + body_h);
    for (let i = 0; i < lines.length; i++) {
      helix.draw.text(0, 2 + i, helix.text.truncate(output_line_text(lines[i]), w), {
        style: lines[i].style,
      });
    }
    if (out.length === 0) {
      helix.draw.text(0, 2, "(no output yet)", { style: "ui.virtual" });
    }
    helix.draw.text(0, h - 1, helix.text.truncate(" j/k 滚动 · / 过滤 · a 动作 · ? 帮助 · q 关 · Esc 回编辑器", w), {
      style: "ui.help",
    });
  }
  return helix.draw.done();
}

/** `E`：异常过滤器编辑（启用状态 + condition），单个弹层内完成。 */
function open_exception_editor() {
  const session = active_session();
  if (!session) return say("没有调试会话");
  const filters = session.filters || [];
  if (filters.length === 0) return say("这个 adapter 没有异常断点过滤器");
  if (!helix.open_popup) return say("这个版本没有弹层支持");
  const sid = session.id;
  const saved = EX_FILTERS_BY_SESSION.get(sid);
  const enabled = new Set(
    saved || filters.filter((f) => f.default).map((f) => f.filter),
  );
  const conds = ex_conditions(sid);
  const rows = filters.map((f) => ({
    filter: f.filter,
    label: f.label || f.filter,
    supportsCondition: !!f.supportsCondition,
    on: enabled.has(f.filter),
    cond: conds.get(f.filter) || "",
  }));
  let cursor = 0;
  let popup_id = 0;
  const close = () => {
    try {
      helix.close_popup(popup_id);
    } catch (e) {
      /* ignore */
    }
  };
  const commit = () => {
    const picked = rows.filter((r) => r.on).map((r) => r.filter);
    EX_FILTERS_BY_SESSION.set(sid, picked.slice());
    for (const r of rows) {
      if (!r.supportsCondition) continue;
      if (r.cond) conds.set(r.filter, r.cond);
      else conds.delete(r.filter);
    }
    remember_exception_state(session);
    send_exception_filters(session, picked)
      .then(() => say(`异常断点: ${picked.length ? picked.join(", ") : "全部关闭"}`))
      .catch((e) => say("设异常断点失败: " + err_msg(e)));
  };
  const row_spans = (r, sel) => {
    const spans = [
      { text: sel ? "▸ " : "  ", style: "ui.selection" },
      { text: r.on ? "[x] " : "[ ] ", style: sel ? "ui.selection" : "ui.text" },
      { text: r.label, style: sel ? "ui.selection" : "ui.text" },
    ];
    if (r.cond) {
      spans.push({
        text: `  ⟨${r.cond}⟩`,
        style: sel ? "ui.selection" : "ui.virtual",
      });
    }
    if (!r.supportsCondition) {
      spans.push({ text: "  (无条件)", style: sel ? "ui.selection" : "ui.virtual" });
    }
    return spans;
  };
  // 条件编辑走核心 prompt（输入/IME/粘贴全归核心）；提交后回到同一个编辑器。
  // 先关编辑器再开 prompt：两者层不同，但关掉能避免 `refocus` 之类的干扰。
  const edit_condition = (r) => {
    close();
    const back = () => open();
    if (!helix.dialog || !helix.dialog.prompt) {
      say("这个版本没有 helix.dialog.prompt（条件编辑不可用）");
      back();
      return;
    }
    helix.dialog.prompt({
      title: `异常条件 · ${r.label}`,
      value: r.cond || "",
      on_submit: (v) => {
        r.cond = String(v || "").trim();
        back();
      },
      on_cancel: back,
    });
  };
  const open = () => {
    popup_id = helix.open_popup({
      render: () => {
        const lines = rows.map((r, i) => helix.el("text", row_spans(r, i === cursor)));
        lines.push(
          helix.el(
            "text",
            "Space 切换 · c 编辑条件 · Enter 应用 · Esc 取消",
            { style: "ui.help" },
          ),
        );
        return helix.el("col", lines, { border: "round", title: " exception filters " });
      },
      onKey: (k) => {
        const name = k && k.name;
        if (name === "j" || name === "Down") {
          cursor = Math.min(rows.length - 1, cursor + 1);
          return "handled";
        }
        if (name === "k" || name === "Up") {
          cursor = Math.max(0, cursor - 1);
          return "handled";
        }
        if (name === "g") {
          cursor = 0;
          return "handled";
        }
        if (name === "G") {
          cursor = rows.length - 1;
          return "handled";
        }
        if (name === " " || name === "Space") {
          const r = rows[cursor];
          if (r) r.on = !r.on;
          return "handled";
        }
        if (name === "c") {
          const r = rows[cursor];
          if (!r) return "handled";
          if (!r.supportsCondition) {
            say(`${r.label} 不支持条件`);
            return "handled";
          }
          edit_condition(r);
          return "handled";
        }
        if (name === "Enter") {
          commit();
          close();
          return "close";
        }
        if (name === "Esc") return "close";
        return "handled";
      },
    });
  };
  open();
  return "handled";
}

/** `L`：查询断点行的所有位置（模板/内联代码），选一个落成断点。 */
function open_breakpoint_locations(path, row) {
  const session = active_session();
  if (!session) return say("没有调试会话");
  if (!(session.caps && session.caps.breakpointLocations)) {
    return say("这个 adapter 不支持 breakpointLocations");
  }
  const bp =
    bp_list().find((b) => b.kind === "file" && b.path === path && b.line === row) || {};
  const apply = (loc) => {
    const opts = {
      column: loc.column || null,
      condition: bp.condition || null,
      hit: bp.hit || null,
      log: bp.log || null,
      enabled: bp.enabled !== false,
    };
    const set = () =>
      helix.dap
        .set_breakpoint(path, loc.line, opts)
        .then(() => {
          breakpoints_save();
          say(
            `断点 ${short_path(path)}:${loc.line + 1}${loc.column ? ":" + loc.column : ""}`,
          );
        })
        .catch((e) => say("设断点失败: " + err_msg(e)));
    // adapter 可能把位置挪到另一行：先摘掉原行再落新行，避免一行变两条
    if (loc.line !== row) {
      return helix.dap
        .remove_breakpoint(path, row)
        .then(set)
        .catch(() => set());
    }
    set();
  };
  helix.dap
    .breakpoint_locations(path, row)
    .then((locs) => {
      if (!locs || locs.length === 0) return say("这一行没有可用的断点位置");
      if (locs.length === 1) return apply(locs[0]);
      ask_choice(
        `断点位置 ${short_path(path)}:${row + 1}`,
        locs.map((loc, i) => ({
          label: `${loc.line + 1}${loc.column ? ":" + loc.column : ""}`,
          value: i,
        })),
        (i) => apply(locs[i]),
      );
    })
    .catch((e) => say("查询断点位置失败: " + err_msg(e)));
}

/** 断点身份：批量标记跨重新排序仍然稳定。 */
function bp_key(b) {
  if (!b) return "";
  if (b.kind === "file") return `f:${b.path}:${b.line}:${b.column || 0}`;
  if (b.kind === "function") return `fn:${b.name}`;
  if (b.kind === "data") return `d:${b.dataId}`;
  if (b.kind === "instruction") return `i:${b.address}`;
  return "";
}

/** 断点页当前可见列表（可按当前文件过滤）。 */
function bp_visible_list() {
  const list = bp_list();
  if (!B.bp_filter) return list;
  return list.filter((b) => b.kind === "file" && b.path === B.bp_filter);
}

/** 断点页的“当前项”；所有断点业务动作都从这里取，菜单/命令共用。 */
function bp_current() {
  const list = bp_visible_list();
  if (B.bp_cursor >= list.length) B.bp_cursor = Math.max(0, list.length - 1);
  return list[B.bp_cursor] || null;
}

/** 当前可见且被标记的断点。 */
function bp_marked() {
  return bp_visible_list().filter((b) => B.bp_marks.has(bp_key(b)));
}

/** 批量启停：只对文件断点有效；其它类型会被 `bp_action("toggle")` 提示跳过。 */
function bp_batch_toggle() {
  const list = bp_marked();
  if (list.length === 0) return say("没有标记的断点（断点页按 m 标记）");
  for (const b of list) {
    const idx = bp_visible_list().findIndex((x) => bp_key(x) === bp_key(b));
    if (idx < 0) continue;
    B.bp_cursor = idx;
    bp_action("toggle");
  }
  say(`已切换 ${list.length} 个标记断点`);
  return "handled";
}

/** 批量删除标记断点；逐个走同一套删除逻辑（文件断点会异步回包）。 */
function bp_batch_delete() {
  const keys = bp_marked().map(bp_key);
  if (keys.length === 0) return say("没有标记的断点（断点页按 m 标记）");
  for (const key of keys) {
    const idx = bp_visible_list().findIndex((x) => bp_key(x) === key);
    if (idx < 0) continue;
    B.bp_cursor = idx;
    bp_action("delete");
  }
  B.bp_marks.clear();
  say(`已删除 ${keys.length} 个标记断点`);
  return "handled";
}

/** 断点页业务动作的唯一实现；`a` 菜单和 `:dapui-breakpoint-*` 命令都走这里。 */
function bp_action(action) {
  const b = bp_current();
  switch (action) {
    case "mark": {
      if (!b) return say("没有断点");
      const key = bp_key(b);
      if (B.bp_marks.has(key)) B.bp_marks.delete(key);
      else B.bp_marks.add(key);
      say(`${B.bp_marks.has(key) ? "已标记" : "已取消标记"} ${b.name || b.path || ""}`);
      return "handled";
    }
    case "clear-marks":
      B.bp_marks.clear();
      say("已清除断点标记");
      return "handled";
    case "toggle-marked":
      return bp_batch_toggle();
    case "delete-marked":
      return bp_batch_delete();
    case "filter-file": {
      const doc = active_doc_path();
      if (!doc) return say("当前文档没有本地路径");
      const path = doc.path;
      B.bp_filter = B.bp_filter === path ? null : path;
      B.bp_marks.clear();
      B.bp_cursor = 0;
      say(B.bp_filter ? `只看 ${short_path(path)} 的断点` : "显示全部断点");
      return "handled";
    }
    case "add-function":
      ask_text("函数断点", "", (v) => {
        const name = String(v || "").trim();
        if (!name) return say("函数名不能为空");
        if (!T.fnBreakpoints.includes(name)) T.fnBreakpoints.push(name);
        breakpoints_save();
        send_function_breakpoints();
        say(`函数断点: ${name}`);
      });
      return "handled";
    case "exception-editor":
      return open_exception_editor();
    case "exception-filters": {
      const session = active_session();
      const filters = (session && session.filters) || [];
      if (filters.length === 0) return say("这个 adapter 没有异常断点过滤器");
      const saved = EX_FILTERS_BY_SESSION.get(session.id);
      const enabled = new Set(
        saved || filters.filter((f) => f.default).map((f) => f.filter),
      );
      ask_multi(
        `异常断点（会话 #${session.id}）`,
        filters.map((f) => ({ label: f.label || f.filter, value: f.filter })),
        enabled,
        (picked) => {
          EX_FILTERS_BY_SESSION.set(session.id, picked.slice());
          remember_exception_state(session);
          send_exception_filters(session, picked)
            .then(() => say(`异常断点: ${picked.length ? picked.join(", ") : "全部关闭"}`))
            .catch((e) => say("设异常断点失败: " + err_msg(e)));
        },
      );
      return "handled";
    }
    case "copy": {
      if (!b) return say("没有断点");
      let text = "";
      if (b.kind === "file") {
        text = `${b.path}:${b.line + 1}${b.column ? ":" + b.column : ""}`;
      } else if (b.kind === "function" || b.kind === "data") {
        text = String(b.name || b.path || "");
      } else if (b.kind === "instruction") {
        text = String(b.address || "");
      }
      if (!text) return say("这条断点没有可复制的位置");
      helix.set_register(text);
      say(`已复制 ${text}`);
      return "handled";
    }
    case "locations":
      if (!b) return say("没有断点");
      if (b.kind !== "file") return say("只有文件断点有多个位置");
      open_breakpoint_locations(b.path, b.line);
      return "handled";
    case "open":
      if (!b) return say("没有断点");
      if (b.kind === "function") return say("函数断点没有源码位置");
      if (b.kind === "data") return say("数据断点没有源码位置");
      if (b.kind === "instruction") return say("指令断点没有源码位置");
      helix.open_file(b.path, { row: b.line });
      return "handled";
    case "delete": {
      if (!b) return say("没有断点");
      if (b.kind === "data") {
        const sid = active_session() ? active_session().id : null;
        const list = data_bps_for(sid).slice();
        const at = list.findIndex((x) => x.dataId === b.dataId);
        if (at >= 0) list.splice(at, 1);
        const spec = DATA_BP_SPECS.findIndex(
          (x) =>
            x.adapter === (active_session() || {}).name &&
            same_path(data_spec_path(x), b.var_path),
        );
        if (spec >= 0) DATA_BP_SPECS.splice(spec, 1);
        breakpoints_save();
        data_bp_apply(sid, list, `已删数据断点 ${b.name}`);
        const left = bp_visible_list().length;
        if (B.bp_cursor >= left) B.bp_cursor = Math.max(0, left - 1);
        return "handled";
      }
      if (b.kind === "instruction") {
        const session = active_session();
        const at = INSTR_BP_SPECS.findIndex(
          (x) =>
            (!x.adapter || x.adapter === (session || {}).name) &&
            same_instr(x.address, b.address),
        );
        if (at >= 0) INSTR_BP_SPECS.splice(at, 1);
        breakpoints_save();
        send_instruction_breakpoints(session, `已删指令断点 ${b.address}`);
        const left = bp_visible_list().length;
        if (B.bp_cursor >= left) B.bp_cursor = Math.max(0, left - 1);
        return "handled";
      }
      if (b.kind === "function") {
        const at = T.fnBreakpoints.indexOf(b.name);
        if (at >= 0) T.fnBreakpoints.splice(at, 1);
        breakpoints_save();
        send_function_breakpoints(true);
        const left = bp_visible_list().length;
        if (B.bp_cursor >= left) B.bp_cursor = Math.max(0, left - 1);
        say(`已删函数断点 ${b.name}`);
        return "handled";
      }
      helix.dap
        .remove_breakpoint(b.path, b.line)
        .then(() => {
          const left = bp_visible_list().length;
          if (B.bp_cursor >= left) B.bp_cursor = Math.max(0, left - 1);
          say(`已删 ${short_path(b.path)}:${b.line + 1}`);
        })
        .catch((e) => say("删断点失败: " + err_msg(e)));
      return "handled";
    }
    case "condition": {
      if (!b) return say("没有断点");
      if (b.kind === "data") {
        ask_choice(
          `访问类型: ${b.name}`,
          ["read", "write", "readWrite"].map((t) => ({ label: t, value: t })),
          (accessType) => {
            const sid = active_session() ? active_session().id : null;
            const list = data_bps_for(sid).slice();
            const item = list.find((x) => x.dataId === b.dataId);
            if (!item) return say("数据断点已不存在");
            item.accessType = accessType;
            const spec = DATA_BP_SPECS.find(
              (s) =>
                s.adapter === (active_session() || {}).name &&
                same_path(data_spec_path(s), b.var_path),
            );
            if (spec) spec.accessType = accessType;
            breakpoints_save();
            data_bp_apply(sid, list, `数据断点 ${b.name}: ${accessType}`);
          },
        );
        return "handled";
      }
      if (b.kind === "function") return say("函数断点不支持条件");
      if (b.kind === "instruction") return say("指令断点不支持条件");
      ask_text(`条件 ${short_path(b.path)}:${b.line + 1}`, b.condition || "", (v) =>
        set_bp_field(b, "condition", v),
      );
      return "handled";
    }
    case "log":
      if (!b) return say("没有断点");
      if (b.kind === "data") return say("数据断点不支持日志");
      if (b.kind === "function") return say("函数断点不支持日志");
      if (b.kind === "instruction") return say("指令断点不支持日志");
      ask_text(`日志消息 ${short_path(b.path)}:${b.line + 1}`, b.log || "", (v) =>
        set_bp_field(b, "log", v),
      );
      return "handled";
    case "hit":
      if (!b) return say("没有断点");
      if (b.kind === "data") return say("数据断点不支持命中条件");
      if (b.kind === "function") return say("函数断点不支持命中条件");
      if (b.kind === "instruction") return say("指令断点不支持命中条件");
      ask_text(`命中条件 ${short_path(b.path)}:${b.line + 1}`, b.hit || "", (v) =>
        set_bp_field(b, "hit", v),
      );
      return "handled";
    case "toggle": {
      if (!b) return say("没有断点");
      if (b.kind === "data") return say("数据断点请用删除动作");
      if (b.kind === "instruction") return say("指令断点请用删除动作");
      if (b.kind === "function") return say("函数断点请用添加/删除动作");
      const enabled = b.enabled === false;
      helix.dap
        .set_breakpoint(b.path, b.line, {
          column: b.column || null,
          condition: b.condition || null,
          log: b.log || null,
          hit: b.hit || null,
          enabled,
        })
        .then(() => say(`${enabled ? "启用" : "禁用"} ${short_path(b.path)}:${b.line + 1}`))
        .catch((e) => say("切换断点失败: " + err_msg(e)));
      return "handled";
    }
    default:
      return "ignore";
  }
}

/** 断点页只剩导航/激活；业务动作走 `a` 菜单或命令。 */
function key_breakpoints(key) {
  const action = bottom_scope_action(key);
  if (action === "done") return "handled";
  switch (action) {
    case "up":
      B.bp_cursor = Math.max(0, B.bp_cursor - 1);
      return "handled";
    case "down":
      B.bp_cursor = Math.min(Math.max(0, bp_visible_list().length - 1), B.bp_cursor + 1);
      return "handled";
    case "top":
      B.bp_cursor = 0;
      return "handled";
    case "bottom":
      B.bp_cursor = Math.max(0, bp_visible_list().length - 1);
      return "handled";
    case "activate":
      return bp_action("open");
    case "mark":
      return bp_action("mark");
    case "filter":
      return bp_action("filter-file");
    default:
      return "ignore";
  }
}

/** 当前 Output 行（与 `y` 复制的行同一个定位）。 */
function output_current_entry() {
  const out = output_view();
  const idx = Math.max(0, out.length - 1 - B.scroll);
  return out[idx] || null;
}

/** 从一行输出里找 `path:line[:col]` / `path(line[,col])`。 */
function output_jump_target(text) {
  const s = String(text || "");
  let m = s.match(/((?:[A-Za-z]:)?[^\s:()\[\]]+):(\d+)(?::(\d+))?/);
  if (!m) m = s.match(/([^\s()]+)\((\d+)(?:,(\d+))?\)/);
  if (!m) return null;
  const row = Number(m[2]);
  if (!Number.isFinite(row) || row <= 0) return null;
  return {
    path: m[1],
    row: row - 1,
    col: m[3] ? Math.max(0, Number(m[3]) - 1) : 0,
  };
}

/** Output 页业务动作；`a` 菜单和 `:dapui-output-*` 命令共用。 */
function output_action(action) {
  switch (action) {
    case "session":
      cycle_output_session();
      return "handled";
    case "filter":
      ask_text("过滤输出", B.out_filter || "", (v) => {
        B.out_filter = String(v || "").trim();
        B.scroll = 0;
        B.follow = true;
        say(B.out_filter ? `输出过滤: ${B.out_filter}` : "已清除输出过滤");
      });
      return "handled";
    case "clear":
      B.output.length = 0;
      B.out_filter = "";
      B.scroll = 0;
      B.follow = true;
      say("已清空输出");
      return "handled";
    case "copy": {
      const out = output_view();
      const idx = Math.max(0, out.length - 1 - B.scroll);
      const line = out[idx];
      if (!line) return say("没有可复制的输出");
      helix.set_register(output_line_text(line));
      return "handled";
    }
    case "copy-all": {
      const out = output_view();
      if (out.length === 0) return say("没有可复制的输出");
      helix.set_register(out.map(output_line_text).join("\n"));
      say(`已复制 ${out.length} 行输出`);
      return "handled";
    }
    case "open": {
      const line = output_current_entry();
      if (!line) return say("没有可跳转的输出行");
      const target = output_jump_target(line.text);
      if (!target) return say("这一行没有 path:line");
      helix.open_file(target.path, { row: target.row, col: target.col });
      return "handled";
    }
    default:
      return "ignore";
  }
}

/** 底部 REPL：文本输入优先，面板动作键在这里都是普通字符。 */
function key_repl(key) {
  if (key.name === "Esc") {
    if (B.input.length > 0) {
      B.input = "";
      B.more = false;
      return "handled";
    }
    return focus_editor();
  }
  if (key.ctrl && key.name === "l") {
    B.transcript.length = 0;
    B.more = false;
    return "handled";
  }
  if (key.ctrl || key.alt) {
    if (is_focus_editor_key(key)) return focus_editor();
    return "ignore";
  }
  switch (key.name) {
    case "Tab":
    case "S-Tab":
      if (B.input.length > 0) {
        repl_complete(key.name === "S-Tab");
        return "handled";
      }
      if (key.name === "Tab") B.tab = "output";
      else B.tab = "breakpoints";
      return "handled";
    case "Enter":
      if (unclosed_brackets(B.input)) {
        B.input += "\n";
        B.more = true;
        return "handled";
      }
      repl_eval();
      return "handled";
    case "Backspace":
      B.input = B.input.slice(0, -1);
      B.comp = { items: [], idx: -1 };
      return "handled";
    case "Up":
    case "Down": {
      if (B.history.length === 0) return "handled";
      if (key.name === "Up") B.pos = Math.min(B.history.length - 1, B.pos + 1);
      else B.pos = Math.max(-1, B.pos - 1);
      B.input = B.pos >= 0 ? B.history[B.history.length - 1 - B.pos] : "";
      return "handled";
    }
    default:
      if (typeof key.name === "string" && key.name.length === 1) {
        B.input += key.name;
        B.comp = { items: [], idx: -1 };
        return "handled";
      }
      return "ignore";
  }
}

function key_bottom(key) {
  if (key.name === "F6") return focus_cycle();
  const fkey = panel_debug_fkey(key);
  if (fkey) return fkey;

  // REPL 是文本框：可打印键先归输入，面板动作键不在这里抢。
  if (B.tab === "repl") return key_repl(key);

  if (key.ctrl || key.alt) {
    if (is_focus_editor_key(key)) return focus_editor();
    return "ignore";
  }
  if (key.name === "Esc") return focus_editor();

  const action = bottom_scope_action(key);
  if (action === "done") return "handled";
  switch (action) {
    case "close":
      close_bottom();
      return "handled";
    case "next-page":
      B.tab = B.tab === "output" ? "breakpoints" : "repl";
      return "handled";
    case "prev-page":
      B.tab = B.tab === "breakpoints" ? "output" : "repl";
      return "handled";
    case "menu":
      open_action_menu("bottom");
      return "handled";
    case "help":
      helix.run_command("debug-help");
      return "handled";
  }

  if (B.tab === "breakpoints") return key_breakpoints(key);

  // Output：只剩导航/过滤；清空、复制、会话过滤走 a 菜单/命令。
  switch (action) {
    case "up":
      B.scroll = Math.min(Math.max(0, output_view().length - 1), B.scroll + 1);
      B.follow = false;
      return "handled";
    case "down":
      B.scroll = Math.max(0, B.scroll - 1);
      if (B.scroll === 0) B.follow = true;
      return "handled";
    case "top":
      B.scroll = Math.max(0, output_view().length - 1);
      B.follow = false;
      return "handled";
    case "bottom":
      B.scroll = 0;
      B.follow = true;
      return "handled";
    case "filter":
      return output_action("filter");
    case "activate":
      return output_action("open");
    default:
      return "ignore";
  }
}

/** 当前面板的上下文动作表；菜单项的值就是命令名。 */
function menu_items(where) {
  if (where === "bottom") {
    if (B.tab === "breakpoints") {
      const b = bp_current();
      const items = [
        { label: "启用/禁用断点", value: "dapui-breakpoint-toggle" },
        { label: "删除断点", value: "dapui-breakpoint-delete" },
        { label: "编辑条件", value: "dapui-breakpoint-condition" },
        { label: "编辑日志消息", value: "dapui-breakpoint-log" },
        { label: "编辑命中条件", value: "dapui-breakpoint-hit" },
        { label: "复制位置/名字", value: "dapui-breakpoint-copy" },
        { label: "标记/取消标记当前断点", value: "dapui-breakpoint-mark" },
        { label: "添加函数断点", value: "dapui-function-breakpoint" },
        { label: "异常断点过滤器", value: "dapui-exception-filters" },
        { label: "异常过滤器图形编辑", value: "dapui-exception-editor" },
      ];
      const marked = bp_marked().length;
      if (marked > 0) {
        items.push({ label: `启用/禁用标记的 ${marked} 个断点`, value: "dapui-breakpoint-toggle-marked" });
        items.push({ label: `删除标记的 ${marked} 个断点`, value: "dapui-breakpoint-delete-marked" });
        items.push({ label: "清除断点标记", value: "dapui-breakpoint-clear-marks" });
      }
      items.push({
        label: B.bp_filter ? "显示全部断点" : "只看当前文件断点",
        value: "dapui-breakpoint-filter-file",
      });
      if (b && b.kind === "file") {
        items.push({ label: "断点所有位置", value: "dapui-breakpoint-locations" });
        items.push({ label: "跳转到源码", value: "dapui-breakpoint-open" });
      }
      return items;
    }
    if (B.tab === "output") {
      return [
        { label: "切换输出会话", value: "dapui-output-session" },
        { label: "跳转到源码位置", value: "dapui-output-open" },
        { label: "过滤输出", value: "dapui-output-filter" },
        { label: "清空输出", value: "dapui-output-clear" },
        { label: "复制当前行", value: "dapui-output-copy" },
        { label: "复制全部可见输出", value: "dapui-output-copy-all" },
      ];
    }
    return [{ label: "清空 REPL 转录", value: "dapui-repl-clear" }];
  }

  if (T.multi) {
    const nodes = selected_nodes();
    const vars = nodes.filter((n) => n.kind === "var" || n.is_watch).length;
    const watches = nodes.filter((n) => n.is_watch).length;
    const items = [
      { label: `复制选中的 ${nodes.length} 个节点`, value: "dapui-select-copy" },
    ];
    if (vars > 0) items.push({ label: `把选中的 ${vars} 个变量加监视`, value: "dapui-select-watch" });
    if (watches > 0) {
      items.push({ label: `删除选中的 ${watches} 条监视`, value: "dapui-select-delete-watches" });
    }
    items.push({ label: "退出多选", value: "dapui-select-clear" });
    return items;
  }

  const node = T.nodes[T.cursor];
  if (node && node.session !== undefined && node.session !== null) {
    return [
      { label: "重命名会话", value: "dapui-session-rename" },
      {
        label: SESSION_PINS.has(node.session) ? "取消固定会话" : "固定会话",
        value: "dapui-session-pin",
      },
      { label: "关闭会话", value: "dapui-session-close" },
    ];
  }
  const session = active_session();
  const caps = (session && session.caps) || {};
  const items = [{ label: "监视选中变量", value: "dapui-watch" }];
  if (node && (node.parent_ref || node.is_watch)) {
    items.push({ label: "设置变量值", value: "dapui-set-value" });
  }
  if (node && /^w\d+$/.test(String(node.id || ""))) {
    items.push({ label: "编辑监视表达式", value: "dapui-edit-watch" });
    items.push({ label: "删除这条监视", value: "dapui-delete-watch" });
  }
  if (node && node.kind === "var" && caps.dataBreakpoints) {
    items.push({ label: "数据断点", value: "dapui-data-breakpoint" });
  }
  if (node) items.push({ label: "复制值/位置", value: "dapui-copy-value" });
  if (node) items.push({ label: "复制整棵子树", value: "dapui-copy-subtree" });
  if (node && node.expandable) items.push({ label: "展开已加载分支", value: "dapui-expand-branch" });
  if (node && node.frame) items.push({ label: "预览栈帧源码", value: "dapui-preview-frame" });
  items.push({ label: "过滤变量", value: "dapui-search" });
  items.push({ label: "全部折叠", value: "dapui-collapse-all" });
  if (T.watches.length > 0) items.push({ label: "清空监视", value: "dapui-clear-watches" });
  if (watch_group_nodes().some((n) => n.is_watch && n.error)) {
    items.push({ label: "只删失败的监视", value: "dapui-clear-failed-watches" });
  }
  if (caps.modules) items.push({ label: "已加载模块", value: "dapui-modules" });
  if (caps.loadedSources) items.push({ label: "已加载源码", value: "dapui-loaded-sources" });
  if (caps.disassemble) items.push({ label: "反汇编当前帧", value: "dapui-disassemble" });
  items.push({ label: "打开 adapter 源码", value: "debug-source" });
  return items;
}

/** 命令入口：动作没有上下文可执行时给一句提示。 */
function tree_command(action, msg) {
  const r = tree_action(action);
  if (r === "ignore" && msg) say(msg);
}

/** `a`：按当前焦点/页打开动作菜单。 */
function open_action_menu(where) {
  let target = where;
  if (!target) {
    if (T.panel_id !== null && B.panel_id !== null) target = last_panel;
    else if (T.panel_id !== null) target = "tree";
    else if (B.panel_id !== null) target = "bottom";
    else target = last_panel;
  }
  if (target === "bottom" && B.tab === "repl") {
    return say("REPL 里按 Esc 退出输入后再打开动作菜单");
  }
  const items = menu_items(target);
  if (!helix.dialog || !helix.dialog.select) {
    return say("当前版本没有动作菜单（helix.dialog.select 不可用）");
  }
  helix.dialog.select({
    title: target === "tree" ? "DAP 变量树动作" : "DAP 底部动作",
    multi: false,
    items,
    on_pick: (picked) => {
      const cmd = picked && picked.length ? picked[0] : null;
      if (!cmd) return;
      helix.run_command(cmd);
      // 菜单关闭后焦点可能落在编辑器；把焦点还给原面板（命令弹出的下一层弹窗仍在最上面）。
      refocus_panel();
    },
  });
}

/// 底部面板高度（行）：核心按"size / 当前视口行数"算比例，小终端上 12 行会吃掉半个屏，
/// 所以按视口行数收一收（最多 40%）。
function bottom_rows() {
  const want = LAYOUT.bottom_size || num("bottom_size", 12);
  let rows = 40;
  try {
    const vp = helix.viewport();
    if (vp && vp[1] > 8) rows = vp[1];
  } catch (e) {
    /* 无 viewport：用默认行数 */
  }
  return Math.max(5, Math.min(want, Math.floor(rows * 0.4)));
}

function open_bottom(tab, auto) {
  if (tab) B.tab = tab;
  // REPL 页第一次打开时加载历史（这里在命令/按键上下文，promise 才泵得动）
  if (B.tab === "repl" && !B.hist_loaded) repl_history_load();
  if (B.panel_id !== null) {
    // 已经开着：只切 tab 并把焦点送进去（`open_panel` 的 id ⇒ focus_panel）
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
    return;
  }
  if (auto) AUTO.bottom = true;
  // 底部面板要**横跨整宽**（而"在当前叶上分裂"会缩进右栏那一列里）⇒ 用 `rail: true`
  // 让核心把它**停靠到底部**（`register_dock_bottom`，与左右 rail 对称）。
  B.panel_id = helix.open_panel({
    side: "bottom",
    rail: true,
    size: bottom_rows(),
    // 底部面板独立作用域：动作都在 `a` 菜单/命令里，导航键和树分开，which-key 不串。
    scope: BOTTOM_SCOPE,
    render: render_bottom,
    onKey: key_bottom,
    focusable: true,
    onClose: () => {
      AUTO.bottom = false;
      B.panel_id = null;
    },
  });
  last_panel = "bottom";
}

function close_bottom() {
  if (B.panel_id !== null) {
    helix.close_panel(B.panel_id);
    B.panel_id = null;
  }
}

// ============================ 状态栏段 ============================

function reason_label(reason) {
  const map = {
    step: "step",
    breakpoint: "breakpoint",
    exception: "exception",
    pause: "pause",
    entry: "entry",
    "function breakpoint": "fn breakpoint",
    "data breakpoint": "data breakpoint",
    "instruction breakpoint": "insn breakpoint",
  };
  return map[reason] || reason;
}

/** `statusline` 插件是否已加载（它负责 debug 工作区的 `DBG(...)` 徽标）。 */
function statusline_plugin_loaded() {
  try {
    const list = helix.loaded_plugins ? helix.loaded_plugins() : [];
    return (list || []).some((name) => String(name).includes("statusline"));
  } catch (e) {
    return false;
  }
}

function statusline_segment() {
  // debug 工作区的状态由 statusline `layers` 的 `DBG(...)` 统一表达；
  // 但 statusline 被禁用/卸载时必须由 dapui 自己兜底，否则整个 HUD 消失。
  if (in_debug_workspace() && statusline_plugin_loaded()) return null;
  // 层徽标由 `statusline` 插件的 `layers` 段统一显示（`\uf188 DEBUG`）——
  // 这里**只报会话**，否则 `[DEBUG]` 会出现两次。
  const session = active_session();
  if (!session) return null;
  const full = (cfg().status_style || "full") !== "compact";
  let text = `#${session.id} ${state_icon(session.state)}`;
  if (session.state === "stopped") {
    if (full && session.frame) {
      const file = T.ctx && T.ctx.source ? path_tail(T.ctx.source, 1) : "";
      const loc = `${file ? file + ":" : ""}${session.frame.line + 1}`;
      text += ` ${loc} ${session.frame.name}`;
    }
    if (session.thread !== null && session.thread !== undefined) {
      text += ` t${session.thread}`;
    }
    if (full && T.lastStopReason) {
      text += ` · ${reason_label(T.lastStopReason)}`;
    }
    const detail = T.lastStopText || T.lastStopDescription || "";
    if (full && detail) {
      text += ` ${helix.text.truncate(detail, 40)}`;
    }
  }
  return {
    text,
    style:
      session.state === "stopped"
        ? theme_style("dap.stopped", "error")
        : theme_style("dap.running", "ui.virtual"),
  };
}

// ============================ 内联值（默认关） ============================

/// 当前执行行用的 scope。主题定义了就用；否则从 `ui.cursorline.primary` / `ui.selection`
/// 的底色派生一个注册（`set_theme` 是合并语义，不会抹掉别人的 scope）。
let current_line_scope_cache;
function current_line_scope() {
  if (current_line_scope_cache !== undefined) return current_line_scope_cache;
  const want = cfg().current_line_scope || "dap.current-line";
  let scope = want;
  try {
    if (!helix.get_style(want)) {
      const base = helix.get_style("ui.cursorline.primary") || helix.get_style("ui.selection");
      const bg = base && base.bg;
      if (bg) {
        helix.set_theme({ [want]: { bg: bg } });
      } else {
        // 主题里连 cursorline/selection 都没有 ⇒ 直接借用（渲染成主题默认，不报错）
        scope = "ui.cursorline.primary";
      }
    }
  } catch (e) {
    scope = "ui.cursorline.primary";
  }
  current_line_scope_cache = scope;
  return scope;
}

/// 重写当前帧的所有装饰。
///
/// **必须一次写齐**：Rust 侧按文档处理这一批装饰请求时是**整组替换**
/// （`virtual_text` 与 `highlights` 一起换），所以"先清空再只写一类"会让另一类消失。
/// 这里起手 `set_virtual_text(path)` = Clear（VT + highlight 一起清），再按开关写回。
function refresh_decorations() {
  const path = T.ctx && T.ctx.source;
  if (!path) return;
  try {
    helix.set_virtual_text(path); // Clear：VT + highlight 一起清
  } catch (e) {
    return;
  }
  const row = T.ctx.line || 0;
  // ① 当前执行行高亮（默认开）
  if (cfg().highlight_current_line !== false) {
    try {
      helix.set_highlight(path, row, 0, row + 1, 0, current_line_scope());
    } catch (e) {
      /* 行号越界等，忽略 */
    }
  }
  // ② 行尾内联值（默认开）
  apply_inline_values();
  // ③ 断点行标记（**最后画**：`apply_inline_values` 不再 Clear，但顺序上更安全）
  draw_breakpoint_marks(path);
}

/** 当前帧 Locals 的一行摘要（`a=2 b=3`）：树头部显示 + 内联值共用。 */
function locals_summary(limit) {
  if (!T.ctx) return "";
  const group = variables_group_node();
  const scopes = (group && group.children) || [];
  const locals = find_scope_by_name(scopes, "locals");
  const vars = (locals && (T.cache[locals.id] || locals.children)) || [];
  return vars
    .slice(0, limit || 6)
    .filter((n) => n.raw || n.value)
    .map((n) => `${n.label}=${n.raw ?? n.value}`)
    .join(" ");
}

/** 这个节点**自身**命中当前搜索吗（祖先节点只是因为子节点命中才留下）。 */
function own_match(node) {
  const f = String(T.filter || "").trim().toLowerCase();
  if (!f || !node) return false;
  const hay = `${node.label || ""} ${node.value || ""}`.toLowerCase();
  return hay.includes(f);
}

/** 在 `T.nodes` 里找下一个/上一个"自身命中"的节点并跳过去（循环）。 */
function jump_match(dir) {
  const n = T.nodes.length;
  if (n === 0) return "handled";
  for (let i = 1; i <= n; i++) {
    const idx = (T.cursor + dir * i + n * 2) % n;
    if (own_match(T.nodes[idx])) {
      T.cursor = idx;
      return "handled";
    }
  }
  say("没有更多匹配");
  return "handled";
}

/** 按**原始作用域名**找（标签可能是中文，不能拿 label 比）。 */
function find_scope_by_name(scopes, want) {
  return (scopes || []).find(
    (sc) => String(sc.raw_name || "").toLowerCase() === want || /^locals$/i.test(String(sc.label)),
  );
}

/** 只重画行尾内联值（scopes/variables 到位后调用，避免重复写高亮）。 */
function apply_inline_values() {
  const path = T.ctx && T.ctx.source;
  if (!path || !cfg().inline_values) return;
  const row = T.ctx.line || 0;
  const group = variables_group_node();
  const scopes = (group && group.children) || [];
  const locals = find_scope_by_name(scopes, "locals");
  const vars = (locals && (T.cache[locals.id] || locals.children)) || [];
  const text = vars
    .slice(0, num("inline_count", 8))
    .filter((n) => n.raw || n.value)
    .map((n) => `${n.label}=${n.raw ?? n.value}`)
    .join(" ");
  if (!text) return;
  // 放到**行尾**而不是列 0：列 0 会把整行代码右移。`by_path` 只查已打开 buffer，
  // 拿不到就退回列 0（老行为）。
  let col = 0;
  try {
    const doc = helix.by_path ? helix.by_path(path) : null;
    if (doc && typeof doc.text === "string") {
      const lines = doc.text.split("\n");
      col = (lines[row] || "").length;
    }
  } catch (e) {
    col = 0;
  }
  try {
    helix.set_virtual_text(path, row, col, "  " + text, "ui.virtual");
  } catch (e) {
    /* 忽略 */
  }
}

/// 清掉装饰（继续执行/会话结束）：`set_virtual_text(path)` = Clear。
function clear_decorations() {
  const path = T.ctx && T.ctx.source;
  if (!path) return;
  try {
    helix.set_virtual_text(path);
  } catch (e) {
    /* ignore */
  }
}

/**
 * 在**当前文档**的断点行首画标记（`●` 已验证 / `◯` 未验证）。
 *
 * 为什么用虚拟文本:`set_virtual_text` 是唯一的"往缓冲区里写东西"的插件 API，
 * 且只能插在**列 0** ⇒ 断点行会整体右移 1 格（有 `breakpoint_marks=false` 可关）。
 * 调用点：断点变更（b/d、Breakpoints 页）、命中/继续、打开文档。
 */
function refresh_breakpoint_marks() {
  if (!cfg().breakpoint_marks) return;
  // 有会话上下文 ⇒ 交给 `refresh_decorations()`（它会先 Clear 再把高亮/内联/标记一起画）
  if (T.ctx) {
    refresh_decorations();
    return;
  }
  const doc = active_doc_path();
  if (!doc) return;
  try {
    helix.set_virtual_text(doc.path); // 无会话：自己清一次
  } catch (e) {
    return;
  }
  draw_breakpoint_marks(doc.path);
}

/** 只画标记（**不清屏**：Clear 会抹掉同文件的高亮/内联值）。 */
function draw_breakpoint_marks(path) {
  if (!cfg().breakpoint_marks) return;
  for (const bp of helix.dap.list_breakpoints(path) || []) {
    if (bp.path !== path) continue;
    try {
      helix.set_virtual_text(path, bp.line, 0, bp.verified ? "●" : "◯", "error");
    } catch (e) {
      /* 行号越界等，忽略 */
    }
  }
}

/** 当前编辑器文档（`{path}`）；拿不到 shell 信息时返回 null。 */
function active_doc_path() {
  try {
    const list = helix.buffer && helix.buffer.list ? helix.buffer.list() : null;
    const id = helix.buffer && helix.buffer.current ? helix.buffer.current() : null;
    if (!list || id === null || id === undefined) return null;
    const doc = list.find((b) => b.id === id);
    return doc && doc.path ? { path: doc.path } : null;
  } catch (e) {
    return null;
  }
}

/** `readonly_on_stop`：停止时上锁（走核心的 `:read-only [all]`，不新增 API）。 */
function apply_readonly() {
  const mode = cfg().readonly_on_stop || "off";
  if (mode === "off" || RO.applied) return;
  try {
    helix.set_readonly(true, mode === "all");
    RO.applied = true;
    say(`只读已开（${mode}）：编辑被拦，Esc 退出调试态后可改，:read-only 解除`);
  } catch (e) {
    say("设置只读失败: " + err_msg(e));
  }
}

/** 继续/结束时撤销（只撤销我们置的；用户手动开的只读不动）。 */
function clear_readonly() {
  if (!RO.applied) return;
  RO.applied = false;
  try {
    helix.set_readonly(false, (cfg().readonly_on_stop || "off") === "all");
  } catch (e) {
    /* ignore */
  }
}

// ============================ 事件 ============================

// 新会话建成 ⇒ Output 清空：不清的话每次 `:dapui-output` 看到的都是**上一条会话**的残留。
// 只认 `kind === "created"`（`running` 那种在 continue 之后也会发，清空会误伤）。
helix.on("dap-session", (payload) => {
  breakpoints_load();
  layout_load();
  if (!payload || payload.kind !== "created") return;
  // 新会话（含重启复用 id）：旧会话的数据断点/异常过滤器状态已失效。
  if (payload.id !== undefined && payload.id !== null) {
    DATA_BPS.delete(payload.id);
    EX_FILTERS_BY_SESSION.delete(payload.id);
    EX_CONDITIONS_BY_SESSION.delete(payload.id);
    clear_session_caches(payload.id);
    const snap = (helix.dap.sessions() || []).find((s) => s.id === payload.id);
    seed_exception_state(payload.id, payload.name || (snap && snap.name) || "");
  }
  // 只清这个会话自己的旧输出（id 可能被 adapter 复用）；别的会话和全局构建输出留着。
  const sid = payload.id || 0;
  B.output = B.output.filter((e) => e.sid !== sid);
  for (const key of Array.from(OUT_PARTIAL.keys())) {
    if (Number(key.slice(0, key.indexOf(":"))) === sid) OUT_PARTIAL.delete(key);
  }
  // open_on = "start"：会话一创建就把调试布局展开，显示 running 状态。
  if (payload.kind === "created") {
    sync_fn_breakpoints();
    sync_watches();
    send_function_breakpoints();
  }
  if (cfg().open_on === "start" && in_debug_workspace()) {
    const opened = apply_layout(true);
    if (opened && cfg().focus_on_auto_open !== true) focus_editor();
    load_roots();
  }
});

helix.on("workspace-change", (payload) => {
  if (!payload) return;
  if (payload.active !== "debug") return;
  // 面板本来就留在 debug tree；回到调试工作区只刷新行首标记。
  refresh_breakpoint_marks();
  if (cfg().open_on === "off") return;
  // 两边都被关掉时按 preset 补回调试布局（有 stop 上下文，或 open_on=start）。
  if (
    has_session() &&
    (T.ctx || cfg().open_on === "start") &&
    T.panel_id === null &&
    B.panel_id === null
  ) {
    const opened = apply_layout(false);
    if (opened && cfg().focus_on_auto_open !== true) focus_editor();
  }
});

helix.on("dap-stopped", (payload) => {
  if (!is_active_event(payload)) return;
  T.lastStopReason = payload && payload.reason ? String(payload.reason) : "";
  T.lastStopText = payload && payload.text ? String(payload.text) : "";
  T.lastStopDescription = payload && payload.description ? String(payload.description) : "";
  T.exceptionInfo = null;
  if (T.lastStopText || T.lastStopDescription) {
    const detail = [T.lastStopDescription, T.lastStopText].filter(Boolean).join(" · ");
    const sid = active_session() ? active_session().id : 0;
    output_push(`[stop] ${detail}`, "error", sid);
  }
  if (T.lastStopReason === "exception" && payload.thread_id !== undefined && payload.thread_id !== null) {
    dap_exception_info(payload.thread_id)
      .then((info) => {
        if (!is_active_event(payload)) return;
        T.exceptionInfo = info || null;
        const id = active_session() ? active_session().id : 0;
        const head = [info && info.exceptionId, info && info.description].filter(Boolean).join(": ");
        if (head) output_push(`[exception] ${head}`, "error", id);
        for (const line of exception_details_text(info).split("\n")) {
          if (line.trim()) output_push(line, "error", id);
        }
      })
      .catch(() => {
        /* adapter 不支持 exceptionInfo 时不打扰 */
      });
  }
  if (T.lastStopReason !== "step") {
    // 断点/异常/attch 停在库里也要停给人看 ⇒ 重新计数
    SKIP.hops = 0;
    SKIP.total = 0;
  }
  apply_readonly();
  refresh_breakpoint_marks();
  // 自动打开**不抢焦点**：命中那一刻你要的是继续看代码/按 step，不是先按 Esc 逃出来。
  // 面板只在 debug 工作区里展开，避免在 user 布局里误开调试面板。
  if (in_debug_workspace()) {
    const opened = apply_layout(true);
    if (opened && cfg().focus_on_auto_open !== true) focus_editor();
  }
  load_roots();
  restore_data_breakpoints(active_session());
  restore_instruction_breakpoints(active_session());
});

/** 事件属于"当前 active 会话"吗？（多会话 / 重启时旧会话的收尾事件不能动新会话的装饰） */
function is_active_event(payload) {
  if (!payload || payload.id === undefined || payload.id === null) return true;
  const s = active_session();
  return !s || s.id === payload.id;
}

helix.on("dap-continued", (payload) => {
  if (!is_active_event(payload)) return;
  T.epoch++;
  clear_readonly();
  refresh_breakpoint_marks();
  clear_decorations();
  T.ctx = null;
  T.exceptionInfo = null;
  reset_tree();
});

helix.on("dap-terminated", (payload) => {
  if (!is_active_event(payload)) return;
  if (payload && payload.id !== undefined && payload.id !== null) {
    DATA_BPS.delete(payload.id);
    EX_FILTERS_BY_SESSION.delete(payload.id);
    EX_CONDITIONS_BY_SESSION.delete(payload.id);
    clear_session_caches(payload.id);
  }
  T.epoch++;
  clear_readonly();
  refresh_breakpoint_marks();
  clear_decorations();
  T.ctx = null;
  T.exceptionInfo = null;
  reset_tree();
  // 会话没了 ⇒ 树没有栈帧可看，收掉；**异常退出**才把底部（Output）留着给你看输出
  output_flush();
  // 正过滤的会话结束 ⇒ 回「全部」（输出仍留在缓冲里可回看）
  if (
    payload &&
    payload.id !== undefined &&
    payload.id !== null &&
    B.out_session === payload.id
  ) {
    B.out_session = null;
    B.scroll = 0;
    B.follow = true;
  }
  const crashed = T.exit !== null && T.exit !== 0;
  close_auto_opened(crashed);
  T.exit = null;
});

/**
 * 关掉"我们自动打开"的面板；用户手动开的不动。
 *
 * `keep_bottom`：异常退出时留着底部（切到 Output，让你看得见崩溃输出）。
 */
function close_auto_opened(keep_bottom) {
  if (AUTO.bottom) {
    AUTO.bottom = false;
    if (keep_bottom) {
      B.tab = "output"; // 留着给你看崩溃输出
    } else {
      close_bottom();
    }
  }
  if (AUTO.tree) {
    AUTO.tree = false;
    close_tree();
  }
}

helix.on("dap-exited", (payload) => {
  if (!is_active_event(payload)) return;
  clear_decorations();
  const code = payload && payload.exit_code;
  T.exit = code === undefined || code === null ? null : code;
  if (code && code !== 0) {
    // 异常退出：把底部切到 Output（崩溃信息在那儿），状态栏报退出码
    if (B.panel_id === null) open_bottom("output", true);
    B.tab = "output";
    say(`进程退出码 ${code}（Output 里有输出）`);
  } else if (code === 0) {
    say("进程正常退出（0）");
  }
});

// 换主题 ⇒ 派生 scope 的底色失效，下次重新解析
helix.on("theme-change", () => {
  current_line_scope_cache = undefined;
});

// 断点表**本地**变了（切花/删除/条件/日志/编辑重映射）⇒ 重画行首 `●/◯`。
// 这条不能靠 `dap-breakpoint`：那个只在 adapter 回 `setBreakpoints` 时才有，
// 而"还没启动会话就打断点"根本没有回包。
helix.on("dap-breakpoints", () => {
  refresh_breakpoint_marks();
  breakpoints_save();
});

helix.on("startup", () => {
  breakpoints_load();
  layout_load();
});

helix.on("dap-invalidated", (payload) => {
  if (!is_active_event(payload)) return;
  const areas = (payload && payload.areas) || [];
  if (areas.includes("all") || areas.includes("variables") || areas.includes("stacks")) {
    // 变量/栈引用已失效：清缓存并重建当前树（停在别的页面时也不受影响）
    T.cache = {};
    if (T.ctx) {
      load_roots({ keep: { thread: T.ctx.thread, frame: T.ctx.frame } });
    } else {
      flatten();
    }
  }
});

helix.on("dap-module", (payload) => {
  if (!payload || !payload.id) return;
  const m = modules_of(payload.id);
  const mod = payload.module || {};
  const key = String(mod.id !== undefined && mod.id !== null ? mod.id : mod.name || "?");
  if (payload.reason === "removed") m.delete(key);
  else m.set(key, mod);
});

helix.on("dap-loaded-source", (payload) => {
  if (!payload || !payload.id) return;
  const m = sources_of(payload.id);
  const src = payload.source || {};
  const key = source_cache_key(src);
  if (payload.reason === "removed") m.delete(key);
  else m.set(key, src);
});

helix.on("dap-process", (payload) => {
  if (!payload) return;
  const sid = payload.id || 0;
  const pid =
    payload.system_process_id !== null && payload.system_process_id !== undefined
      ? ` (pid ${payload.system_process_id})`
      : "";
  output_push(`[process] ${payload.name || "?"}${pid}`, "ui.virtual", sid);
});

helix.on("dap-output", (payload) => {
  if (!payload) return;
  const style =
    payload.category === "stderr"
      ? "error"
      : payload.category === "console"
        ? "ui.virtual"
        : null;
  // 逐行喂（adapter 的输出块里可能有多行，也可能只有半行）；按会话 id 分桶。
  // 默认全部可见；Output 页按 `s` 只看一个会话（构建输出 id=0 始终可见）。
  output_feed(payload.output, payload.category, style, payload.id || 0);
  // 构建输出是**流式**来的：第一行到达就把底部切到 Output（否则用户看不到进度，
  // 会以为 `:debug-start` 卡死）。只在还没开面板时动，不抢焦点。
  if (payload.category === "build" || payload.category === "stderr") {
    try {
      if (B.panel_id === null) open_bottom("output", true);
      else if (B.tab !== "output") B.tab = "output";
    } catch (e) {
      /* 面板打不开不影响输出本身（都在 B.output 里，手动 :dapui-output 也能看） */
    }
  }
});

// ============================ 命令 ============================

helix.register_command("dapui", () => toggle_tree(), "开/关右侧变量树");
helix.register_command("dapui-repl", () => open_bottom("repl"), "底部切到 REPL 页（求值输入框）");
helix.register_command("dapui-output", () => open_bottom("output"), "底部切到 Output 页（构建/程序输出）");
helix.register_command(
  "dapui-output-session",
  () => {
    let arg = "";
    try {
      arg = String((helix.command_args() || [])[0] || "").trim();
    } catch (e) {
      /* 拿不到参数就当没给 */
    }
    if (!arg) {
      cycle_output_session();
      return;
    }
    if (arg === "all" || arg === "0") {
      B.out_session = null;
      B.scroll = 0;
      B.follow = true;
      say("输出: 全部");
      return;
    }
    const sid = Number(arg);
    if (!Number.isFinite(sid)) {
      say("用法: :dapui-output-session [all|<id>]");
      return;
    }
    B.out_session = sid;
    B.scroll = 0;
    B.follow = true;
    say(`输出: 会话 #${sid}`);
  },
  "Output 页按会话过滤：:dapui-output-session [all|<id>]",
);
helix.register_command("dapui-breakpoints", () => open_bottom("breakpoints"), "底部切到断点页（a 动作菜单 · Enter 跳转）");
helix.register_command(
  "dapui-disassemble",
  () => cmd_disassemble(),
  "反汇编当前帧或指定地址：:dapui-disassemble [address]",
);
helix.register_command(
  "dapui-memory",
  () => cmd_memory(),
  "查看内存：:dapui-memory [address] [count]",
);
helix.register_command(
  "dapui-sort-variables",
  () => {
    let arg = "";
    try {
      arg = String((helix.command_args() || [])[0] || "").trim();
    } catch (e) {
      arg = "";
    }
    const modes = ["none", "name", "value", "type"];
    if (!arg) {
      const at = modes.indexOf(sort_mode());
      SORT_OVERRIDE = modes[(at + 1) % modes.length];
    } else if (!modes.includes(arg)) {
      return say("用法: :dapui-sort-variables [none|name|value|type]");
    } else {
      SORT_OVERRIDE = arg;
    }
    resort_tree(T.roots);
    flatten();
    say(`变量排序: ${sort_mode()}`);
  },
  "变量树排序（none/name/value/type；省略参数 = 循环）",
);

helix.register_command("dapui-exception-condition", () => {
  const args = helix.command_args() || [];
  const filter = String(args[0] || "").trim();
  const condition = args.slice(1).join(" ").trim();
  const session = active_session();
  if (!session) return say("没有调试会话");
  const known = (session.filters || []).find((f) => f.filter === filter);
  if (!known) return say(`未知异常过滤器: ${filter || "(空)"}`);
  if (condition && !known.supportsCondition) {
    return say(`异常过滤器 ${filter} 不支持条件`);
  }
  const conds = ex_conditions(session.id);
  if (condition) conds.set(filter, condition);
  else conds.delete(filter);
  remember_exception_state(session);
  send_exception_filters(session, current_exception_filters(session))
    .then(() =>
      say(
        condition
          ? `异常过滤器 ${filter} 条件: ${condition}`
          : `已清除异常过滤器 ${filter} 的条件`,
      ),
    )
    .catch((e) => say("设异常断点失败: " + err_msg(e)));
}, "给异常过滤器加条件：:dapui-exception-condition <filter> <condition>");

helix.register_command("dapui-function-breakpoint", () => {
  let name = "";
  try {
    name = (helix.command_args() || []).join(" ").trim();
  } catch (e) {
    /* ignore */
  }
  const add = (v) => {
    const n = String(v || "").trim();
    if (!n) return;
    if (!T.fnBreakpoints.includes(n)) T.fnBreakpoints.push(n);
    breakpoints_save();
    send_function_breakpoints();
    say(`函数断点: ${n}`);
  };
  if (name) add(name);
  else ask_text("函数断点", "", add);
}, "添加函数断点（DAP setFunctionBreakpoints）");
/**
 * 把焦点送进 dapui 面板（auto_open 不再抢焦点之后，这是"进面板"的显式入口）。
 *
 * 实现用**方向聚焦**（`pane.focus_dir(编辑器id, dir)`）：面板是布局叶子，按方向移动是
 * 核心既有的能力，不必再给核心加"按面板 id 聚焦"的新 API。默认往右（变量树那一列）。
 */
/**
 * `:dapui-focus [tree|bottom]`：把焦点送进 dapui 面板（auto_open 不抢焦点之后的"回去"入口）。
 *
 * 不带参数时**在两个面板之间轮换**（只开了一个就聚焦它；都没开就开右侧树）——
 * 这样从编辑器回来只要重复同一条命令/同一个键，就能在"右树 ↔ 底面板"之间跳。
 * 带参数则直达：`:dapui-focus bottom`（不需要先知道上次停在哪个）。
 */
helix.register_command("dapui-focus", () => {
  let want = null;
  try {
    want = (helix.command_args() || [])[0] || null;
  } catch (e) {
    /* 拿不到参数就当没给 */
  }
  const has_tree = T.panel_id !== null;
  const has_bottom = B.panel_id !== null;
  const focus_tree = () => {
    last_panel = "tree";
    helix.pane.focus_panel(T.panel_id);
    note_focus("tree");
  };
  const focus_bottom = () => {
    last_panel = "bottom";
    helix.pane.focus_panel(B.panel_id);
    note_focus("bottom");
  };

  if (want === "tree" || want === "bottom") {
    if (want === "tree") {
      has_tree ? focus_tree() : open_tree();
    } else {
      has_bottom ? focus_bottom() : open_bottom(B.tab || "output");
    }
    return;
  }

  // 无参数：编辑器 → 树 → 底 → 编辑器（与 F6 同一循环）。
  return focus_cycle();
}, "焦点送进 dapui 面板（无参数在两个面板间轮换；tree|bottom 指定）");

/** 单行/多行结果的只读浮层：y 复制，Esc/q 关闭。 */
function show_eval(result) {
  const text = result && result.result !== undefined ? String(result.result) : "";
  const type = result && result.type ? String(result.type) : "";
  const lines = text.split("\n");
  let popup_id = 0;
  const close = () => {
    try { helix.close_popup(popup_id); } catch (e) { /* ignore */ }
  };
  popup_id = helix.open_popup({
    render: () =>
      helix.el("col", [
        ...lines.map((line) => helix.el("text", line)),
        ...(type ? [helix.el("text", "类型: " + type, { style: "ui.virtual" })] : []),
        helix.el("text", "y 复制 · Esc 关闭", { style: "ui.help" }),
      ], { border: "round", title: " eval " }),
    onKey: (k) => {
      if (k.name === "y" || k.name === "Y") {
        helix.set_register(text);
        close();
        return "handled";
      }
      if (k.name === "Esc" || k.name === "q") return "close";
      return "handled";
    },
  });
}

function show_exception() {
  const info = T.exceptionInfo;
  if (!info) return say("没有异常详情（可能不是异常停止，或 adapter 不支持 exceptionInfo）");
  const head = [info.exceptionId, info.description].filter(Boolean).join(": ");
  const lines = [head, ...exception_details_text(info).split("\n")].filter(
    (l) => l && l.trim(),
  );
  let popup_id = 0;
  const close = () => {
    try { helix.close_popup(popup_id); } catch (e) { /* ignore */ }
  };
  popup_id = helix.open_popup({
    render: () =>
      helix.el("col", [
        ...lines.map((line) => helix.el("text", line)),
        helix.el("text", "y 复制 · Esc 关闭", { style: "ui.help" }),
      ], { border: "round", title: " exception " }),
    onKey: (k) => {
      if (k.name === "y" || k.name === "Y") {
        helix.set_register(lines.join("\n"));
        close();
        return "handled";
      }
      if (k.name === "Esc" || k.name === "q") return "close";
      return "handled";
    },
  });
}

helix.register_command("dapui-exception", () => show_exception(), "显示最近一次异常停止的详情（exceptionInfo）");

helix.register_command("dapui-eval", async () => {
  const session = active_session();
  if (!session) return say("没有调试会话；F5 启动");
  let expr = "";
  try {
    expr = (helix.command_args() || []).join(" ").trim();
  } catch (e) {
    /* ignore */
  }
  if (!expr) {
    ask_text("求值表达式", "", (v) => {
      const text = String(v || "").trim();
      if (!text) return;
      eval_and_show(text);
    });
    return;
  }
  eval_and_show(expr);
});

function eval_and_show(expr) {
  const frame = (T.ctx && T.ctx.frame) || (active_session() && active_session().frame && active_session().frame.id) || undefined;
  helix.dap
    .eval(expr, frame)
    .then((result) => show_eval(result))
    .catch((e) => say("求值失败: " + err_msg(e)));
}

helix.register_command(
  "dapui-modules",
  () => open_modules_picker(),
  "查看 adapter 已加载的模块（DAP modules）",
);

helix.register_command(
  "dapui-loaded-sources",
  () => open_loaded_sources_picker(),
  "查看 adapter 已加载的源码（DAP loadedSources）",
);

helix.register_command(
  "dapui-layout",
  () => {
    const args = helix.command_args() || [];
    const want = String(args[0] || "").trim();
    const order = ["full", "compact", "console"];
    let next = want;
    if (!order.includes(next)) {
      if (want) {
        say(`未知布局 ${want}（full|compact|console）`);
        return;
      }
      const cur = layout_name();
      next = order[(order.indexOf(cur) + 1) % order.length];
    }
    if (has_session() && !in_debug_workspace()) {
      say("先 space G w 切到调试工作区");
      return;
    }
    LAYOUT.override = next;
    layout_save();
    apply_layout(false);
    say(`dapui layout: ${next}`);
  },
  "切换 dapui 布局：full|compact|console",
);

helix.register_command(
  "dapui-resize",
  () => {
    const args = helix.command_args() || [];
    const target = String(args[0] || "").trim().toLowerCase();
    const size = Math.floor(Number(args[1]));
    if (!["tree", "bottom"].includes(target) || !Number.isFinite(size) || size <= 0) {
      say("用法: :dapui-resize tree|bottom <列/行>");
      return;
    }
    if (has_session() && !in_debug_workspace()) {
      say("先 space G w 切到调试工作区");
      return;
    }
    if (target === "tree") {
      LAYOUT.panel_size = size;
      if (T.panel_id !== null) {
        close_tree();
        open_tree(false);
      }
    } else {
      LAYOUT.bottom_size = size;
      if (B.panel_id !== null) {
        const tab = B.tab;
        close_bottom();
        open_bottom(tab, false);
      }
    }
    layout_save();
    say(`dapui ${target} size: ${size}`);
  },
  "调整 dapui 右栏宽度 / 底部高度，并写入布局文件",
);

helix.register_command("dapui-watch", () => tree_action("watch"), "监视当前变量/选中文本");
helix.register_command(
  "dapui-set-value",
  () => tree_command("edit-value", "请选中变量或监视表达式"),
  "设置当前变量/监视表达式的值",
);
helix.register_command(
  "dapui-edit-watch",
  () => tree_action("edit-watch"),
  "编辑当前监视表达式",
);
helix.register_command(
  "dapui-delete-watch",
  () => tree_command("delete-watch", "请选中一条监视表达式"),
  "删除当前监视表达式",
);
helix.register_command(
  "dapui-data-breakpoint",
  () => tree_action("data-breakpoint"),
  "给当前变量加/删数据断点",
);
helix.register_command(
  "dapui-copy-value",
  () => tree_command("yank", "没有可复制的值或位置"),
  "复制当前变量值/栈帧位置",
);
helix.register_command("dapui-session-rename", () => session_rename(), "重命名当前/选中的调试会话");
helix.register_command("dapui-session-pin", () => session_toggle_pin(), "固定/取消固定当前/选中的调试会话");
helix.register_command("dapui-session-close", () => session_close(), "关闭当前/选中的调试会话");
helix.register_command("dapui-select-toggle", () => tree_action("select"), "进入/退出变量树多选");
helix.register_command(
  "dapui-select-copy",
  () => tree_action("select-copy"),
  "复制多选节点的子树",
);
helix.register_command(
  "dapui-select-watch",
  () => tree_action("select-watch"),
  "把多选变量加入监视",
);
helix.register_command(
  "dapui-select-delete-watches",
  () => tree_action("select-delete-watches"),
  "删除多选里的监视表达式",
);
helix.register_command("dapui-select-clear", () => tree_action("select-clear"), "退出多选");
helix.register_command(
  "dapui-copy-subtree",
  () => tree_command("copy-subtree", "请选中一个节点"),
  "复制当前变量子树（缩进文本）",
);
helix.register_command(
  "dapui-expand-branch",
  () => tree_command("expand-branch", "这个节点不可展开"),
  "展开当前分支里已经加载的节点",
);
helix.register_command(
  "dapui-clear-failed-watches",
  () => tree_action("clear-failed-watches"),
  "只删除求值失败的监视表达式",
);
helix.register_command(
  "dapui-preview-frame",
  () => tree_action("preview-frame"),
  "预览当前栈帧源码位置",
);
helix.register_command("dapui-search", () => tree_action("search"), "过滤变量（名字或值）");
helix.register_command(
  "dapui-next-match",
  () => tree_command("next-match", "先按 / 过滤变量"),
  "跳到下一个过滤匹配",
);
helix.register_command(
  "dapui-prev-match",
  () => tree_command("prev-match", "先按 / 过滤变量"),
  "跳到上一个过滤匹配",
);
helix.register_command("dapui-collapse-all", () => collapse_all(), "折叠整棵变量树");
helix.register_command(
  "dapui-clear-watches",
  () => tree_action("clear-watches"),
  "清空所有监视表达式",
);

helix.register_command(
  "dapui-breakpoint-toggle",
  () => bp_action("toggle"),
  "启用/禁用当前断点",
);
helix.register_command(
  "dapui-breakpoint-delete",
  () => bp_action("delete"),
  "删除当前断点",
);
helix.register_command(
  "dapui-breakpoint-condition",
  () => bp_action("condition"),
  "编辑当前断点条件",
);
helix.register_command(
  "dapui-breakpoint-log",
  () => bp_action("log"),
  "编辑当前断点日志消息",
);
helix.register_command(
  "dapui-breakpoint-hit",
  () => bp_action("hit"),
  "编辑当前断点命中条件",
);
helix.register_command(
  "dapui-breakpoint-locations",
  () => bp_action("locations"),
  "查询当前断点的所有位置",
);
helix.register_command(
  "dapui-breakpoint-open",
  () => bp_action("open"),
  "跳到当前断点的源码位置",
);
helix.register_command(
  "dapui-breakpoint-copy",
  () => bp_action("copy"),
  "复制当前断点的位置/名字",
);
helix.register_command(
  "dapui-breakpoint-mark",
  () => bp_action("mark"),
  "标记/取消标记当前断点（批量操作）",
);
helix.register_command(
  "dapui-breakpoint-toggle-marked",
  () => bp_action("toggle-marked"),
  "启用/禁用所有标记断点",
);
helix.register_command(
  "dapui-breakpoint-delete-marked",
  () => bp_action("delete-marked"),
  "删除所有标记断点",
);
helix.register_command(
  "dapui-breakpoint-clear-marks",
  () => bp_action("clear-marks"),
  "清除所有断点标记",
);
helix.register_command(
  "dapui-breakpoint-filter-file",
  () => bp_action("filter-file"),
  "只看/显示全部：按当前文件过滤断点页",
);
helix.register_command(
  "dapui-exception-filters",
  () => bp_action("exception-filters"),
  "选择异常断点过滤器",
);
helix.register_command(
  "dapui-exception-editor",
  () => bp_action("exception-editor"),
  "图形化编辑异常过滤器与条件",
);

helix.register_command(
  "dapui-output-open",
  () => output_action("open"),
  "跳转到当前输出行里的 path:line",
);
helix.register_command(
  "dapui-output-filter",
  () => output_action("filter"),
  "过滤当前输出",
);
helix.register_command(
  "dapui-output-clear",
  () => output_action("clear"),
  "清空输出与过滤",
);
helix.register_command(
  "dapui-output-copy",
  () => output_action("copy"),
  "复制当前输出行",
);
helix.register_command(
  "dapui-output-copy-all",
  () => output_action("copy-all"),
  "复制全部可见输出",
);
helix.register_command(
  "dapui-repl-clear",
  () => {
    B.transcript.length = 0;
    B.more = false;
  },
  "清空 REPL 转录",
);
helix.register_command("dapui-menu", () => open_action_menu(null), "打开当前面板的动作菜单");
helix.register_command("dapui-help", () => helix.run_command("debug-help"), "显示调试面板与全局调试键位");

helix.register_command(
  "dapui-close",
  () => {
    close_tree();
    close_bottom();
  },
  "关掉 dapui 的所有面板",
);

// F6 全局绑定：面板焦点时 key_tree/key_bottom 也会先处理；编辑器焦点时走这里。
if (helix.map) helix.map("normal", "F6", "dapui-focus");


helix.register_statusline_segment("dap", statusline_segment);

// REPL 历史在**第一次打开 REPL 页**时懒加载（见 `open_bottom`）——load 期调用
// 那把 promise 不会兑现（实测：then/catch 都不进），所以挪到命令/按键上下文里。

helix.export({
  popup_box,
  layout_name,
  apply_layout,
  jump_section,
  open_tree,
  close_tree,
  toggle_tree,
  open_bottom,
  close_bottom,
  visible_output,
  output_line_text,
  sort_var_nodes,
  sort_mode,
  collapse_all,
  refresh: load_roots,
  render_tree,
  flatten,
  render_bottom,
  bottom_rows,
  key_tree,
  key_bottom,
  key_breakpoints,
  focus_editor,
  is_focus_editor_key,
  is_active_event,
  apply_readonly,
  clear_readonly,
  watches_load,
  watches_save,
  refresh_breakpoint_marks,
  draw_breakpoint_marks,
  active_doc_path,
  locals_summary,
  frame_display,
  trim_value,
  own_match,
  jump_match,
  strip_generics,
  looks_mangled,
  fit_value,
  compute_columns,
  repl_eval,
  repl_complete,
  apply_completion,
  repl_history_load,
  repl_history_save,
  unclosed_brackets,
  refocus_panel,
  selection_text,
  add_watch,
  refresh_watches,
  toggle_data_breakpoint,
  data_bps_for,
  data_specs_for,
  bp_key,
  bp_visible_list,
  bp_marked,
  instr_specs_for,
  toggle_instruction_breakpoint,
  restore_instruction_breakpoints,
  frame_instruction_pointer,
  open_disassembly,
  open_memory,
  b64_decode,
  b64_encode,
  dap_disassemble,
  dap_read_memory,
  dap_write_memory,
  dap_data_breakpoint_info,
  dap_set_data_breakpoints,
  dap_set_function_breakpoints,
  dap_set_instruction_breakpoints,
  hexdump_lines,
  open_modules_picker,
  open_loaded_sources_picker,
  sync_fn_breakpoints,
  sync_watches,
  set_variable,
  set_expression,
  load_roots,
  bp_parts,
  bp_spans,
  path_tail,
  expand_node,
  map_scopes,
  map_variables,
  ask_text,
  ask_choice,
  ask_multi,
  breakpoints_load,
  breakpoints_save,
  bp_list,
  set_bp_field,
  statusline_segment,
  statusline_plugin_loaded,
  T,
  B,
});
