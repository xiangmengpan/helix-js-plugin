// which-key/plugin.js — 快捷键提示(方案 3:set_keymap_hint 接管原生 Info)
// 依赖:helix.set_keymap_hint(ctx => 多行文本|null)
// ctx = { title: 前缀名, entries: [{keys, doc}] }
// 平级模式(C-g Locked / C-p Pane；Pane 内 r=Resize / y=Scroll)由 compositor
// 在进入时调 keymap_hint("C-p", ...) 等 → 本文件返回对应中文键位表。
helix.plugin("which-key", {
  deps: [],
  permissions: {},
  // v2：渐进披露三件套（截断指路 / min_entries 消噪音 / 按按键频率重排）+ 通用 `:keys`
  // 2.1：popup 改成 LazyVim 风格（居中 + 圆角边框 + 标题 + 键/说明双色 + 底部提示）
  version: "2.1",
}); // permissions: 纯渲染 // 曾声明 deps: ["lib/icons.js"],但本文件根本不用图标
// (图标已收进核心:需要时直接用 helix.icons.*,零依赖)

// 插件配置(方案 C):init.js `helix.setup({ plugins: { "which-key": { ... } } })`
helix.define_config("which-key", {
  position: { type: "enum", default: "bottom-right", options: ["bottom-right", "bottom-left", "top-right", "top-left", "center"], doc: "提示框位置" },
  language: { type: "enum", default: "en", options: ["zh-CN", "en"], doc: "说明文字的语言:en 用英文(引擎 doc + desc_en) / zh-CN 用本文件的中文表" },
  show_docs: { type: "boolean", default: true, doc: "zh-CN 下未命中中文映射时是否显示英文说明(en 下不看这个开关)" },
  avoid_panels: { type: "boolean", default: true, doc: "自动躲开插件面板(dapui/filetree 等):按 pane.list() 的 area 挑一个不重叠的角" },
  mode: {
    type: "enum",
    default: "popup",
    options: ["popup", "box", "line", "status", "hintline"],
    doc: "popup=居中浮层+分页(默认,LazyVim 风格) / box=完整浮层(可避让面板) / line=1 行浮层只列键名+状态栏摘要 / status=完全不画浮层,只 echo 状态栏 / hintline=状态栏上方临时覆盖一行（不预留布局）",
  },
  debug_workspace_mode: {
    type: "enum",
    default: "off",
    options: ["popup", "box", "line", "status", "hintline", "off"],
    doc: "在 debug 工作区里强制使用的提示形态（默认 off：完全不提示；status=只 echo 状态栏）",
  },
  max_lines: { type: "number", default: 18, doc: "box 模式最多几行(0=不限);popup 模式不截断（分页显示全部）" },
  popup_width: { type: "number", default: 98, doc: "popup 模式浮层总宽度上限(含边框)；会 clamp 到视口" },
  popup_height: { type: "number", default: 18, doc: "popup 模式浮层总高度上限(含边框)；会 clamp 到视口" },
  popup_width_pct: { type: "number", default: 0, doc: ">0 时额外用屏宽百分比作为宽度上限（与 popup_width 取更小值）" },
  popup_height_pct: { type: "number", default: 0, doc: ">0 时额外用屏高百分比作为高度上限（与 popup_height 取更小值）" },
  popup_position: {
    type: "enum",
    default: "bottom",
    options: ["bottom", "center"],
    doc: "popup 模式位置：bottom=贴底居中(默认,少挡编辑区) / center=屏幕正中",
  },
  // v2：渐进披露三件套
  min_entries: {
    type: "number",
    default: 1,
    doc: "当前层子键少于这个数就不提示（0/1 = 永远提示）；默认 1 表示有键就显示",
  },
  sort_by_frecency: {
    type: "boolean",
    default: true,
    doc: "按**最近/最常按**重排候选（截断时先丢不常用的）；数据来自引擎的按键统计",
  },
  keys_help_command: {
    type: "string",
    default: ":keys",
    doc: "提示里「按 ? 看全部」的实际入口（默认 `:keys`；改成空串就去掉这句指路）",
  },
  show_scope_keys: {
    type: "boolean",
    default: true,
    doc: "在提示里追加当前插件作用域（面板/弹层）的键位",
  },
  // 调试命中时引擎会推一次 `Debug` 键位表（每次停下都弹，容易烦）：
  //   off    = 什么都不显示（想看按 `?`）
  //   status = 只写一行状态栏（不占屏幕格子）
  //   full   = 按上面 `mode` 的形态画（默认；和前缀菜单一致）
  on_debug_hint: {
    type: "enum",
    default: "off",
    options: ["off", "status", "full"],
    doc: "调试命中时那行键位提示的形态：off 不显示（默认，键位在面板 footer） / status 只写状态栏 / full 按 mode 画",
  },
});
// cfg 每次 render 读取(config-reload 后即时生效)。
// 动态 `:plugin-load` 时 define_config 的默认值不一定已经合并到宿主配置里，
// 所以插件侧必须自带同一份默认值，否则会出现"默认 popup 却跑成 box"。
const DEFAULT_CFG = {
  position: "bottom-right",
  language: "en",
  show_docs: true,
  avoid_panels: true,
  mode: "popup",
  debug_workspace_mode: "off",
  max_lines: 18,
  popup_width: 98,
  popup_height: 18,
  popup_width_pct: 0,
  popup_height_pct: 0,
  popup_position: "bottom",
  min_entries: 1,
  sort_by_frecency: true,
  keys_help_command: ":keys",
  show_scope_keys: true,
  on_debug_hint: "off",
};

// 一次 render 只取一次配置/频率/面板几何（这几个都是跨边界调用，热路径上很贵）。
let CFG_CACHE = null;
let FRECENCY_CACHE = null;
let PANEL_AREAS_CACHE = null;
let SCOPE_CACHE;

function current_cfg() {
  if (CFG_CACHE) return CFG_CACHE;
  return Object.assign({}, DEFAULT_CFG, helix.get_config("which-key") || {});
}

/// 运行时覆盖（`:which-key-language`）：不写盘，`:plugin-reload` 后回到配置值。
let LANG_OVERRIDE = null;

function current_language(cfg) {
  return (LANG_OVERRIDE || cfg.language) === "zh-CN" ? "zh-CN" : "en";
}

/** 小段界面文案：zh 优先，en 回退。 */
function tr(cfg, zh, en) {
  return current_language(cfg) === "zh-CN" ? zh : en;
}

/** 当前是否在核心的 debug 工作区。拿不到 layout（旧宿主）时按 false 处理。 */
function in_debug_workspace() {
  try {
    const layout = helix.layout && helix.layout.get ? helix.layout.get() : null;
    return !!(layout && layout.workspace === "debug");
  } catch (e) {
    return false;
  }
}

(function () {
  // ── 提示框位置:躲开插件面板 ─────────────────────────────────────────────
  // 为什么要算:pane 是有 `area`(绝对单元格几何)的,而 dapui 这类面板正好占住右侧/底部,
  // 提示框固定"右下"就会糊在面板上(实测:变量树 + 底面板 + which-key 三层叠在一起)。
  // 策略:配置的 position 只当**首选**,首选与面板重叠就按优先级换下一个角;都重叠取重叠最小的。
  const CANDIDATE_POSITIONS = ["bottom-right", "bottom-left", "top-right", "top-left"];

  /** 插件面板占的矩形(视口坐标)。没有 pane API / 没面板 ⇒ 空数组。 */
  function panel_areas() {
    if (PANEL_AREAS_CACHE) return PANEL_AREAS_CACHE;
    try {
      const list = (helix.pane && helix.pane.list && helix.pane.list()) || [];
      PANEL_AREAS_CACHE = list
        .filter((p) => p && p.kind === "PluginPanel" && p.area && p.area.w > 0 && p.area.h > 0)
        .map((p) => p.area);
      return PANEL_AREAS_CACHE;
    } catch (e) {
      PANEL_AREAS_CACHE = [];
      return PANEL_AREAS_CACHE;
    }
  }

  /** 某个角上的提示框矩形(宽高按文本行数/最长行估算,与核心的 Info 尺寸同一口径)。 */
  function box_at(position, w, h, vw, vh) {
    const x = position.endsWith("right") ? Math.max(0, vw - w) : 0;
    const y = position.startsWith("bottom") ? Math.max(0, vh - h) : 0;
    return { x, y, w: Math.min(w, vw), h: Math.min(h, vh) };
  }

  function overlap_area(a, b) {
    const dx = Math.min(a.x + a.w, b.x + b.w) - Math.max(a.x, b.x);
    const dy = Math.min(a.y + a.h, b.y + b.h) - Math.max(a.y, b.y);
    return dx > 0 && dy > 0 ? dx * dy : 0;
  }

  /** 选位置:首选(配置)→ 其余三个角;全重叠时取重叠面积最小的那个。 */
  function pick_position(cfg, text) {
    const preferred = cfg.position || "bottom-right";
    if (cfg.avoid_panels === false) return preferred;
    const areas = panel_areas();
    if (areas.length === 0) return preferred;

    const lines = text.split("\n");
    const w = lines.reduce((m, l) => Math.max(m, l.length), 0) + 2; // 与 Info 的 width 同口径
    const h = lines.length;
    let vw = 80;
    let vh = 24;
    try {
      const vp = helix.viewport ? helix.viewport() : null;
      if (vp && vp[0] > 0 && vp[1] > 0) {
        vw = vp[0];
        vh = vp[1];
      }
    } catch (e) {
      /* 拿不到视口:用保守默认,反正只影响避让精度 */
    }

    const order = [preferred]
      .concat(CANDIDATE_POSITIONS)
      .filter((p, i, a) => a.indexOf(p) === i);
    let best = preferred;
    let best_overlap = Infinity;
    for (const pos of order) {
      const box = box_at(pos, w, h, vw, vh);
      const total = areas.reduce((sum, a) => sum + overlap_area(box, a), 0);
      if (total === 0) return pos; // 完全不碰面板:就它
      if (total < best_overlap) {
        best_overlap = total;
        best = pos;
      }
    }
    return best;
  }

  function minEntries() {
    const n = Number(current_cfg().min_entries);
    return Number.isFinite(n) && n > 0 ? Math.floor(n) : 0;
  }

  /** 「剩下的去哪看」那句指路（可关：`keys_help_command = ""`）。 */
  function more_hint(n) {
    const cfg = current_cfg();
    const cmd = String(cfg.keys_help_command ?? ":keys").trim();
    if (current_language(cfg) === "zh-CN") {
      return cmd ? `… 还有 ${n} 个键（${cmd} 看全部）` : `… 还有 ${n} 个键`;
    }
    return cmd ? `… ${n} more keys (${cmd} for all)` : `… ${n} more keys`;
  }

  /** v2：按引擎给的按键统计重排（没数据就原样）。 */
  function sort_entries(entries) {
    if (!current_cfg().sort_by_frecency) return entries;
    if (FRECENCY_CACHE === null) {
      try {
        FRECENCY_CACHE = (helix.key_frecency ? helix.key_frecency() : null) || {};
      } catch (e) {
        FRECENCY_CACHE = {};
      }
    }
    const stats = FRECENCY_CACHE;
    if (!stats || typeof stats !== "object") return entries;
    const score = (e) => Number(stats[e.keys] || stats[String(e.keys).trim()] || 0);
    // 稳定排序：分数相同保持引擎顺序（引擎顺序 = 作者定义顺序，有语义）
    return entries
      .map((e, i) => ({ e, i, s: score(e) }))
      .sort((a, b) => b.s - a.s || a.i - b.i)
      .map((x) => x.e);
  }

  /** box 模式:多于 `max_lines` 行就收成「前 n-1 行 + … 还有 N 个键（:keys 看全部）」。 */
  function cap_lines(lines, max) {
    const n = Number(max);
    if (!Number.isFinite(n) || n <= 0 || lines.length <= n) return lines;
    const keep = Math.max(1, n - 1);
    return lines.slice(0, keep).concat([more_hint(lines.length - keep)]);
  }

  /** line 模式:只列键名的**一行**（浮层用,宽度小到几乎不可能冲突）。 */
  function key_bar(lines, max) {
    const keys = lines
      .map((l) => l.split(/\s{2,}/)[0].trim())
      .filter(Boolean)
      .slice(0, max && max > 0 ? max : 24);
    return keys.join(" ");
  }

  /** 带说明的一行摘要（状态栏用）。 */
  function summarize(title, lines) {
    const head = lines.slice(0, 6).map((l) => l.replace(/\s+/g, " ").trim());
    const cfg = current_cfg();
    const help = String(cfg.keys_help_command ?? ":keys").trim();
    const more =
      lines.length > head.length
        ? tr(
            cfg,
            ` … +${lines.length - head.length}${help ? "（" + help + " 看全部）" : ""}`,
            ` … +${lines.length - head.length}${help ? " (" + help + " for all)" : ""}`,
          )
        : "";
    const line = `${title} ▸ ${head.join(" · ")}${more}`;
    try {
      const vp = helix.viewport ? helix.viewport() : null;
      const w = vp && vp[0] > 8 ? vp[0] - 2 : 120;
      return helix.text && helix.text.truncate ? helix.text.truncate(line, w) : line;
    } catch (e) {
      return line;
    }
  }

  let last_line = null;
  /** status 模式：只有状态栏的一行（可能被别的消息盖掉，见 mode 的文档）。 */
  function emit_status(title, lines) {
    const line = summarize(title, lines);
    if (line !== last_line) {
      last_line = line;
      try {
        helix.echo(line);
      } catch (e) {
        /* 没有 echo（测试桩）就只吞掉 */
      }
    }
    return { hide: true }; // 核心据此一个格子都不画
  }

  /**
   * line 模式：**1 行浮层**（只有键名）+ 状态栏一行带说明的摘要。
   *
   * 为什么不再只靠状态栏：状态栏是**共享**的消息位，dap/LSP/异步回包都会 `set_status`，
   * 一行提示很容易被盖掉（实测：调试时按前缀键，摘要一闪就没了）。
   * 1 行浮层的宽度只有几十列、高度 1，配合 `pick_position` 几乎总能找到空位，
   * 而且它是 autoinfo（按键期间持久），不会被任何消息吞。
   */
  function emit_bar(title, lines) {
    const detail = summarize(title, lines);
    if (detail !== last_line) {
      last_line = detail;
      try {
        helix.echo(detail);
      } catch (e) {
        /* 同上 */
      }
    }
    return { text: key_bar(lines, 24), position: last_bar_position };
  }

  /** hintline：状态栏上方的一行覆盖提示；不 echo、不画浮层、也不预留布局行。 */
  function emit_hintline(title, lines) {
    // title 由核心 Info 渲染时补 `title ▸`；这里只给按键。
    return { text: key_bar(lines, 999), position: "hintline" };
  }

  // 1 行浮层的候选位置（比完整浮层更自由：一行高几乎总能塞下）
  let last_bar_position = "bottom-right";

  // 中文说明:键组合 → 中文(按 keys 字符串匹配;未命中显示原 doc)
  const CN = {
    // ── 移动 ──
    "h": "左移一字符", "l": "右移一字符", "j": "下移一行", "k": "上移一行",
    "w": "前进一词", "b": "后退一词", "e": "词尾",
    "W": "前进一词(空白分隔)", "B": "后退一词(空白)", "E": "词尾(空白)",
    "t": "查找字符(光标前)", "f": "查找字符(光标后)",
    "T": "向前查找字符", "F": "向后查找字符",
    "0": "行首(第 0 列)", "$": "行尾", "home": "行首", "end": "行尾",
    "gg": "文档首行", "G": "跳转到行", "H": "屏幕顶行", "M": "屏幕中行", "L": "屏幕底行",
    "{": "上一段落", "}": "下一段落",
    "C-b": "上翻页", "C-f": "下翻页", "C-u": "上半页", "C-d": "下半页",
    "A-.": "重复上次移动",
    // ── 编辑 ──
    "i": "插入(光标前)", "a": "插入(光标后)", "I": "行首插入", "A": "行尾插入",
    "o": "下方新行", "O": "上方新行",
    "d": "删除选中", "dd": "删除整行",
    "A-d": "删除(不存入寄存器)", "c": "更改(删除并插入)", "A-c": "更改(不存寄存器)",
    "u": "撤销", "U": "重做", "A-u": "更早", "A-U": "更晚",
    "y": "复制选中", "yy": "复制整行", "p": "粘贴(后)", "P": "粘贴(前)",
    "r": "替换字符", "R": "用寄存器替换", "~": "切换大小写", "`": "转小写",
    ".": "重复上次操作",
    "C-c": "切换注释",
    "C-i": "前进跳转", "tab": "前进跳转", "C-o": "后退跳转",
    "C-s": "保存选择",
    // ── 选择 ──
    "v": "进入选择模式", "V": "行选择", "C-v": "块选择",
    "s": "正则选择", "S": "分割选择", "A-s": "按换行分割选择",
    ";": "折叠选择", "A-;": "翻转选择",
    "%": "全选", "x": "向下扩展行", "X": "扩展到行边界", "A-x": "收缩到行边界",
    "C": "下一行复制选择", "A-C": "上一行复制选择",
    "A-o": "扩展选择", "A-i": "收缩选择", "A-p": "上一同级", "A-n": "下一同级",
    "A-a": "选择全部同级",
    "J": "合并选择", "A-J": "空格合并", "K": "保留选择", "A-K": "移除选择",
    ",": "保留主选择", "A-,": "移除主选择",
    "&": "对齐选择", "_": "修剪选择",
    "(": "旋转选择(后)", ")": "旋转选择(前)",
    "A-(": "旋转内容(后)", "A-)": "旋转内容(前)", "A-:": "确保选择向前",
    // ── 搜索 ──
    "/": "搜索", "?": "反向搜索", "n": "下一匹配", "N": "上一匹配",
    "*": "搜索选中词", "A-*": "搜索选中(无词界)",
    // ── 宏 ──
    "Q": "录制宏", "q": "重放宏",
    // ── 缩进/格式 ──
    ">": "缩进", "<": "反缩进", "=": "格式化",
    // ── g 前缀 ──
    "g g": "文档首行", "g |": "跳转列", "g e": "跳转末行", "g f": "打开文件",
    "g h": "行首", "g l": "行尾", "g s": "行首非空白",
    "g d": "跳转定义", "g D": "跳转声明", "g y": "跳转类型定义",
    "g r": "跳转引用", "g i": "跳转实现",
    "g t": "窗口顶行", "g c": "窗口中间", "g b": "窗口底行",
    "g a": "上次访问文件", "g m": "上次修改文件",
    "g n": "下一缓冲", "g p": "上一缓冲",
    "g k": "上移一行", "g j": "下移一行",
    "g .": "上次修改", "g w": "跳转词", "g o": "符号大纲",
    // g 前缀下没有「代码操作/切换注释/重命名符号」(那是 space 的):它们曾被重复写进 g 段,
    // 对象字面量后写者覆盖前者 ⇒ g 菜单的 a/c/r 显示成 space 的意思。已删,勿再加。
    // ── m 前缀(匹配/包围) ──
    "m m": "匹配括号", "m s": "添加包围", "m r": "替换包围", "m d": "删除包围",
    "m a": "选择环绕(外)", "m i": "选择环绕(内)",
    // ── [ 前缀 ──
    "[ d": "上一诊断", "[ D": "首个诊断", "[ g": "上一修改", "[ G": "首次修改",
    "[ f": "上一函数", "[ t": "上一类", "[ a": "上一参数", "[ c": "上一注释",
    "[ e": "上一条目", "[ T": "上一测试", "[ p": "上一段落", "[ x": "上一 XML 元素",
    "[ space": "上方新行",
    // ── ] 前缀 ──
    "] d": "下一诊断", "] D": "末诊断", "] g": "下一修改", "] G": "末修改",
    "] f": "下一函数", "] t": "下一类", "] a": "下一参数", "] c": "下一注释",
    "] e": "下一条目", "] T": "下一测试", "] p": "下一段落", "] x": "下一 XML 元素",
    "] space": "下方新行",
    // ── space 前缀 ──
    "space f": "文件选择器", "space F": "当前目录文件", "space e": "文件浏览器",
    "space .": "当前目录浏览器", "space b": "缓冲选择器", "space j": "跳转列表",
    "space s": "符号大纲", "space S": "工作区符号",
    "space d": "诊断列表", "space D": "工作区诊断", "space g": "修改文件",
    "space a": "代码操作", "space '": "上次选择器",
    "space G": "调试(DAP)", "space w": "窗口操作",
    // 暂停时（调试层提示表）—— 前缀 "dap "
    "dap r": "重启", "dap T": "结束会话", "dap c": "继续", "dap p": "暂停",
    "dap n": "单步跳过", "dap s": "单步进入", "dap o": "单步跳出",
    "dap t": "切换线程", "dap f": "切换栈帧", "dap S": "切换会话",
    "dap b": "切换断点", "dap v": "变量弹层",
    "dap K": "光标下求值", "dap R": "跑到光标", "dap ?": "键位速查",
    "dap C-c": "条件断点", "dap C-l": "日志断点",
    "dap e": "启用异常断点", "dap E": "禁用异常断点",
    "space y": "复制到剪贴板", "space Y": "复制主选择",
    "space p": "粘贴剪贴板(后)", "space P": "粘贴剪贴板(前)", "space R": "剪贴板替换",
    "space /": "全局搜索", "space k": "悬停", "space r": "重命名符号",
    "space h": "选择引用", "space c": "切换注释", "space C": "块注释",
    "space ?": "命令面板",
    // K / A-c 没有短中文时回退 49/33 列的英文,会把 popup 从 4 列挤回 2 列。
    "space K": "显示当前层全部键位", "space A-c": "整行注释/取消注释",
    // ── space G 前缀(DAP 调试) ──
    // 必须写全 "space G <键>":Debug 子菜单里的 l/v/c/i/t/s 都是单键,
    // 少了前缀就会退回下面的单键匹配,显示成别的前缀里的中文(如 v → 进入选择模式)。
    "space G l": "启动调试", "space G r": "重启调试会话",
    "space G b": "切换断点", "space G c": "继续执行", "space G h": "暂停执行",
    "space G i": "单步进入", "space G o": "单步跳出", "space G n": "单步跳过",
    "space G v": "变量视图", "space G t": "结束调试会话",
    "space G C-c": "编辑断点条件", "space G C-l": "编辑断点日志",
    "space G s": "切换线程/栈帧",
    "space G s t": "切换线程", "space G s f": "切换栈帧",
    "space G S": "切换调试会话",
    "space G e": "启用异常断点", "space G E": "禁用异常断点",
    // ── z/Z 前缀(视图) ──
    "z z": "居中视图", "z c": "居中视图", "z t": "顶部对齐", "z b": "底部对齐",
    "z m": "中间对齐", "z k": "上滚", "z j": "下滚",
    "z C-b": "上翻页", "z C-f": "下翻页", "z C-u": "上半页", "z C-d": "下半页",
    "z /": "搜索", "z ?": "反向搜索", "z n": "下一匹配", "z N": "上一匹配",
    // ── 其他 ──
    "esc": "返回普通模式", "space": "空间模式(命令组)",
    "C-p": "窗口模式(Pane)", "C-n": "调整尺寸", "C-h": "移动窗口",
    "C-y": "滚动回看", "C-g": "锁定(全部键交给窗口)",
    "C-space": "空间模式",
  };

  // Window 菜单在 C-w 与 space w 下是同一棵树：同一份中文展开到两种前缀。
  const WINDOW_CN = {
    "C-w": "下一个窗口", "w": "下一个窗口",
    "C-s": "下分屏", "s": "下分屏",
    "C-v": "右分屏", "v": "右分屏",
    "C-t": "转置分屏", "t": "转置分屏",
    "f": "在下分屏打开文件",
    "F": "在右分屏打开文件",
    "C-q": "关闭窗口", "q": "关闭窗口",
    "C-o": "只保留当前窗口", "o": "只保留当前窗口",
    "C-h": "聚焦左窗口", "h": "聚焦左窗口", "left": "聚焦左窗口",
    "C-j": "聚焦下窗口", "j": "聚焦下窗口", "down": "聚焦下窗口",
    "C-k": "聚焦上窗口", "k": "聚焦上窗口", "up": "聚焦上窗口",
    "C-l": "聚焦右窗口", "l": "聚焦右窗口", "right": "聚焦右窗口",
    "H": "与左窗口交换", "J": "与下窗口交换",
    "K": "与上窗口交换", "L": "与右窗口交换",
    "n": "新分屏空 buffer",
  };
  for (const base of ["C-w", "space w"]) {
    for (const [k, v] of Object.entries(WINDOW_CN)) {
      CN[base + " " + k] = v;
    }
    CN[base + " n C-s"] = "下分屏空 buffer";
    CN[base + " n s"] = "下分屏空 buffer";
    CN[base + " n C-v"] = "右分屏空 buffer";
    CN[base + " n v"] = "右分屏空 buffer";
  }

  // 平级模式中文键位表(阶段①)。compositor 进入某模式时以 title=该模式前缀键调用。
  // 条目与 Rust 侧 pane_mode_hint / pane_mode_key 的键位表一一对应。
  // 前缀名(title) → 前缀键(拼完整键序列用)
  const PREFIX_KEY = {
    "Goto": "g", "Match": "m",
    "Left bracket": "[", "Right bracket": "]",
    "Space": "space", "View": "z",
    // 标题取自引擎的 keymap 名(default.rs 的 `{ "..." ... }`),**不是**我们起的名字。
    // DAP 子菜单的真实标题是 "Debug (experimental)";写成 "Debug" 就匹配不上 →
    // 前缀丢失 → 退回单键匹配 → 整张表的中文全是别人的(这就是原来的错描述)。
    "Debug (experimental)": "space G",
    // 暂停时引擎推来的"调试层"提示表，标题就是 "Debug"（input_router::hints）
    "Debug": "dap",
    "Switch": "space G s", // space G 下的 s 子菜单
    // 旧宿主没有 ctx.prefix 时用它兜底；C-w 与 space w 是同一张表。
    "Window": "C-w",
  };

  /// 当前插件层的作用域键位，变成「分隔行 + 若干 键/说明」；不在插件层 ⇒ 空数组。
  /// 数据源与 `?`/`:keys` 完全同一份（`helix.keymap.hints`）。
  function scope_section(cfg) {
    // 同一帧里 popup 与 scope 命令会各取一次；`active_scope/scope_entries` 都是
    // 跨 JS 边界的调用 ⇒ 按帧缓存。
    if (SCOPE_CACHE !== undefined) return SCOPE_CACHE;
    SCOPE_CACHE = compute_scope_section(cfg);
    return SCOPE_CACHE;
  }

  function compute_scope_section(cfg) {
    if (cfg.show_scope_keys === false) return [];
    if (!helix.keymap || !helix.keymap.active_scope) return [];
    let scope = null;
    let table = null;
    try {
      scope = helix.keymap.active_scope();
      if (!scope) return [];
      if (helix.keymap.scope_entries) {
        const rows = helix.keymap.scope_entries(scope);
        const lang = current_language(cfg);
        table = rows.length
          ? rows
              .map((e) => {
                const doc = lang === "en" ? e.docEn || e.doc : e.doc;
                return e.keys + "  " + doc;
              })
              .join("\n")
          : null;
      }
      if (!table && helix.keymap.hints) table = helix.keymap.hints(scope);
    } catch (e) {
      return [];
    }
    if (!table) return [];
    const head = tr(
      cfg,
      "── " + scope + " 面板键位（[plugins." + scope.split(".")[0] + ".keys] 可改）──",
      "── " + scope + " panel keys ([plugins." + scope.split(".")[0] + ".keys] to change) ──",
    );
    return [head].concat(table.split("\n"));
  }

  // ── 底部 floating popup + 分页（mode = "popup"）──────────────
  //
  // 为什么不是 autoinfo：Info 只有四角/居中，没有分页输入。
  // 为什么不是 LayoutTree dock：prefix 每次出现/消失都 reflow，抖动大。
  // 这里用 compositor 浮层：不挤压 pane；分页只切当前 entries（不是全量 keymap）。
  //
  // 关键顺序：非翻页键必须先 close_popup（入队），再返回 "ignore"；
  // 这样当前键先被编辑器消费，旧弹层在事件结束后移除。反过来会吞键。
  const POPUP_LAYER = "which-key";
  const popup_view = {
    id: null,
    page: 0,
    page_size: 1,
    title: "",
    items: [],
    extra: [],
    rows: [],
    total_rows: 0,
    inner_width: 80,
    inner_height: 18,
    keep_pane_mode: false,
  };

  function close_popup_view() {
    const id = popup_view.id;
    popup_view.id = null;
    if (id != null && helix.close_popup) {
      try {
        helix.close_popup(id);
      } catch (e) {
        /* 旧宿主/已关闭：忽略 */
      }
    }
  }

  function display_width(s) {
    return helix.text && helix.text.width
      ? helix.text.width(String(s))
      : String(s).length;
  }

  /** 解析一个尺寸上限：绝对值与可选视口百分比取更小值。 */
  function resolve_max_dim(cfg, abs_key, pct_key, viewport, fallback) {
    const abs = Number(cfg && cfg[abs_key]);
    const base = Number.isFinite(abs) && abs > 0 ? abs : fallback;
    const pct = Number(cfg && cfg[pct_key]);
    if (Number.isFinite(pct) && pct > 0) {
      return Math.max(1, Math.min(base, Math.floor((viewport * pct) / 100)));
    }
    return Math.max(1, base);
  }

  function truncate_to(s, width) {
    if (width <= 0) return "";
    if (helix.text && helix.text.truncate) {
      return helix.text.truncate(String(s), width);
    }
    return String(s).slice(0, width);
  }

  function pad_to(s, width) {
    const w = display_width(s);
    return w >= width ? s : s + " ".repeat(width - w);
  }

  /**
   * 把条目排成多列，返回**结构化行**（每格保留 key / desc，渲染时才能分别上色）。
   * 列数从多到少试，直到“列宽总和 + 间隔”塞得下；窄终端退化成 1 列并截断说明。
   */
  function layout_rows(items, width, gap) {
    const n = items.length;
    if (!n) return [];
    const g = gap == null ? 2 : gap;
    const cells = items.map((it) => ({
      key: String(it.key || ""),
      desc: String(it.desc || ""),
    }));
    const max_cols = Math.max(1, Math.min(n, 6));
    for (let cols = max_cols; cols >= 1; cols--) {
      const key_widths = new Array(cols).fill(0);
      const desc_widths = new Array(cols).fill(0);
      for (let i = 0; i < n; i++) {
        const c = i % cols;
        key_widths[c] = Math.max(key_widths[c], display_width(cells[i].key));
        desc_widths[c] = Math.max(desc_widths[c], display_width(cells[i].desc));
      }
      let col_widths = key_widths.map(
        (kw, c) => kw + (desc_widths[c] ? 2 + desc_widths[c] : 0),
      );
      let total = col_widths.reduce((a, b) => a + b, 0) + g * (cols - 1);
      if (cols !== 1 && total > width) continue;
      if (cols === 1) {
        // 单列必须塞进给定宽度：先压说明，再压 key（key 很短，通常轮不到）。
        const avail_desc = Math.max(0, width - key_widths[0] - 2);
        desc_widths[0] = Math.min(desc_widths[0], avail_desc);
        col_widths[0] = key_widths[0] + (desc_widths[0] ? 2 + desc_widths[0] : 0);
        total = col_widths[0];
      }

      const rows = Math.ceil(n / cols);
      const out = [];
      for (let r = 0; r < rows; r++) {
        const row = [];
        for (let c = 0; c < cols; c++) {
          const i = r * cols + c;
          if (i >= n) break;
          let key = cells[i].key;
          let desc = cells[i].desc;
          if (display_width(key) > key_widths[c]) key = truncate_to(key, key_widths[c]);
          if (display_width(desc) > desc_widths[c]) desc = truncate_to(desc, desc_widths[c]);
          row.push({
            key: pad_to(key, key_widths[c]),
            desc: pad_to(desc, desc_widths[c]),
            has_desc: desc_widths[c] > 0,
          });
        }
        out.push(row);
      }
      return out;
    }
    // 理论上到不了这里（cols=1 永远成立），保底仍返回单列。
    return cells.map((c) => [{ key: c.key, desc: c.desc, has_desc: !!c.desc }]);
  }

  function row_width(row, gap) {
    let w = 0;
    for (let i = 0; i < row.length; i++) {
      if (i) w += gap == null ? 2 : gap;
      w += display_width(row[i].key);
      if (row[i].has_desc) w += 2 + display_width(row[i].desc);
    }
    return w;
  }

  function row_spans(row, gap) {
    const spans = [];
    const g = gap == null ? 2 : gap;
    for (let i = 0; i < row.length; i++) {
      if (i) spans.push({ text: " ".repeat(g) });
      spans.push({ text: row[i].key, style: "ui.text.directory" });
      if (row[i].has_desc) {
        spans.push({ text: "  " + row[i].desc, style: "ui.virtual" });
      }
    }
    return spans;
  }

  function reflow_popup(inner_width, inner_height) {
    const width = Math.max(1, Number(inner_width) || 1);
    const height = Math.max(1, Number(inner_height) || 1);
    const rows = layout_rows(popup_view.items, width);
    const extras = (popup_view.extra || []).map((s) => ({
      extra: truncate_to(String(s), width),
    }));
    const all = rows.concat(extras);
    popup_view.rows = all;
    popup_view.total_rows = all.length;
    popup_view.inner_width = width;
    popup_view.inner_height = height;
    // 高度已经扣掉边框和 footer ⇒ 这里每一行都能放一条。
    popup_view.page_size = Math.max(1, height);
    const pages = Math.max(1, Math.ceil(all.length / popup_view.page_size));
    if (popup_view.page >= pages) popup_view.page = pages - 1;
    if (popup_view.page < 0) popup_view.page = 0;
  }

  function popup_page_count() {
    const size = Math.max(1, popup_view.page_size || 1);
    return Math.max(1, Math.ceil((popup_view.total_rows || 0) / size));
  }

  function show_popup_view(cfg, title, items, extra, keepPaneMode) {
    const [vw, vh] = helix.viewport ? helix.viewport() : [80, 24];
    const maxWidth = resolve_max_dim(cfg, "popup_width", "popup_width_pct", vw, 98);
    const maxHeight = resolve_max_dim(cfg, "popup_height", "popup_height_pct", vh, 18);
    // 宽度按内容自适应：总宽不超过 popup_width / 百分比上限；左右至少留 4 列边距。
    const maxContentW = Math.max(1, maxWidth - 2);
    const layoutMaxW = Math.max(12, Math.min(maxContentW, Math.max(1, vw - 8)));
    const rows = layout_rows(items || [], layoutMaxW);
    const extras = (extra || []).map((s) => String(s));
    let contentW = Math.max(16, display_width(title) + 2);
    for (const row of rows) contentW = Math.max(contentW, row_width(row));
    for (const line of extras) contentW = Math.max(contentW, display_width(line));
    const width = Math.max(
      12,
      Math.min(maxWidth, Math.max(1, vw - 2), contentW + 2),
    );
    // 高度 = 内容行 + 边框(2) + footer(1)；popup_height / 百分比只作上限。
    const contentRows = rows.length + extras.length;
    // 小终端再压一层：最多占 60% 高度，避免 40×20 时几乎全屏（多出的分页）。
    const height = Math.max(
      5,
      Math.min(
        maxHeight,
        contentRows + 3,
        Math.max(5, vh - 3),
        Math.max(5, Math.floor(vh * 0.6)),
      ),
    );
    popup_view.title = title;
    popup_view.items = items || [];
    popup_view.extra = extra || [];
    popup_view.keep_pane_mode = !!keepPaneMode;
    // 初次打开时先按估的尺寸排一版；真正渲染时用 pctx 的实际宽高再校正。
    reflow_popup(Math.max(1, width - 2), Math.max(1, height - 3));
    // 重开前先关旧实例：宿主 `replace_or_push` 只替换 compositor 层，
    // 不会注销旧 popup 的 JS 注册表（render/onKey/onClose 闭包 + 属主绑定），
    // 不关就会每翻一页泄漏一份。关闭与打开都只是入队，同帧完成，不会闪。
    if (popup_view.id != null) close_popup_view();
    const id = helix.open_popup({
      layer: POPUP_LAYER,
      width,
      height,
      // 默认贴底居中：不挡编辑区中间；`popup_position = "center"` 可切回屏幕正中。
      position: cfg.popup_position === "center" ? "center" : "bottom",
      keep_pane_mode: popup_view.keep_pane_mode,
      // 非翻页键由 onKey 先 close_popup 再返回 "ignore"；外层不要做 Esc 自关/Page 兜底。
      delegate_unhandled: true,
      render: (_focus, pctx) => {
        const w = pctx && pctx.width ? pctx.width : width;
        const h = pctx && pctx.height ? pctx.height : height;
        reflow_popup(Math.max(1, w - 2), Math.max(1, h - 3));
        const pages = popup_page_count();
        const start = popup_view.page * popup_view.page_size;
        const body = popup_view.rows.slice(start, start + popup_view.page_size);
        const children = body.map((entry) =>
          entry.extra != null
            ? helix.el("text", entry.extra, { style: "ui.virtual" })
            : helix.el("text", row_spans(entry)),
        );
        const innerW = Math.max(1, w - 2);
        const page = `${popup_view.page + 1}/${pages}`;
        let footer;
        if (pages > 1) {
          const full = tr(
            cfg,
            `${page}  C-f/C-b 翻页 · Esc 关闭`,
            `${page}  C-f/C-b page · Esc close`,
          );
          const compact = `${page} · C-f/C-b · Esc`;
          footer =
            display_width(full) <= innerW
              ? full
              : display_width(compact) <= innerW
                ? compact
                : page;
        } else {
          const close = tr(cfg, "Esc 关闭", "Esc close");
          footer = display_width(close) <= innerW ? close : "Esc";
        }
        // body 不满一页时补空行：footer 固定在浮层最后一行，不能跟着内容上移。
        while (children.length < popup_view.page_size) {
          children.push(helix.el("text", "", { style: "ui.virtual" }));
        }
        children.push(helix.el("text", footer, { style: "ui.text.inactive" }));
        return helix.el("box", children, {
          border: "round",
          title: [{ text: " " + truncate_to(String(title), Math.max(1, w - 6)) + " ", style: "ui.text" }],
          // 不用带 bg 的 scope（如 onelight 的 `ui.window`）：文字 span 没有 bg，
          // DiffRenderer 会回退到 `ui.background`，浅色主题会在每个字符格留下白块。
          style: "ui.virtual",
          width: w,
          height: h,
        });
      },
      onKey: (key) => {
        const name = String((key && key.name) || "");
        const ctrl = !!(key && key.ctrl);
        // Emacs 风格翻页（也是 Helix 的 page down/up）：C-f 下一页 / C-b 上一页。
        // PageUp/PageDown 保留为别名。Tab 不再参与翻页：Pane/Locked 模式里它是模式键。
        const next = (ctrl && name === "f") || name === "PageDown";
        const prev = (ctrl && name === "b") || name === "PageUp";
        if (next || prev) {
          const pages = popup_page_count();
          if (pages > 1) {
            popup_view.page = next
              ? (popup_view.page + 1) % pages
              : (popup_view.page - 1 + pages) % pages;
            // 没有通用 request_redraw；重开同 layer 触发重绘（show_popup_view 会先注销旧实例）。
            show_popup_view(
              current_cfg(),
              popup_view.title,
              popup_view.items,
              popup_view.extra,
              popup_view.keep_pane_mode,
            );
            return "handled";
          }
          // 单页时 Pane/Locked 提示保持不动（别因为按了翻页键就把它关掉）。
          if (popup_view.keep_pane_mode) return "handled";
          // 普通模式单页：落下去，按“不认识的键”关闭并透传。
        }
        // 关闭先入队，当前键再透传给编辑器；顺序不能反。
        close_popup_view();
        return "ignore";
      },
      onClose: () => {
        // 旧弹层被同 layer 替换时，id 已经指向新层；不要误清新 id。
        if (popup_view.id === id) popup_view.id = null;
      },
    });
    popup_view.id = id;
  }

  /// 提示前缀：优先用 Rust 给的 `ctx.prefix`（"C-w" / "space w" / "space G s"）；
  /// 暂停提示/sticky 没有前缀时回退到 title 映射。
  function hint_prefix(ctx) {
    if (ctx.prefix) return String(ctx.prefix);
    return PREFIX_KEY[ctx.title] || "";
  }

  /// 中文查询：有前缀时只查「前缀 + 键」，未命中返回 null（调用方回退真实 doc）。
  /// 绝不回退到无前缀单键：`space w` 的 `s` 会因此变成根键位的“正则选择”。
  function cn_lookup(ctx, keys) {
    const prefix = hint_prefix(ctx);
    const variants = String(keys).split(", ");
    if (prefix) {
      for (const k of variants) {
        const hit = CN[prefix + " " + k];
        if (hit) return hit;
      }
      return null;
    }
    for (const k of variants) {
      const hit = CN[k];
      if (hit) return hit;
    }
    return null;
  }

  function entry_item(e, ctx, cfg) {
    const lang = current_language(cfg);
    const zh = lang === "en" ? null : cn_lookup(ctx, e.keys);
    const desc = zh || (lang === "en" || cfg.show_docs !== false ? e.doc : "");
    return { key: e.keys, desc: desc || "" };
  }

  function render_popup(ctx, cfg) {
    const badges = helix.input_badges ? helix.input_badges() : "";
    const tag = (title) => (badges ? `[${badges}] ${title}` : title);
    const pm = helix.pane_mode && helix.pane_mode.keymap ? helix.pane_mode.keymap() : null;
    const in_pane = !!(pm && pm.keys && pm.keys.length);
    let title;
    let items;
    let extra = [];
    if (in_pane) {
      title = pm.title || pm.mode || ctx.title || "mode";
      const lang = current_language(cfg);
      items = pm.keys.map((e) => {
        const desc = lang === "en" ? e.desc_en || e.desc : e.desc;
        const reason = lang === "en" ? e.reason_en || e.reason : e.reason;
        return {
          key: e.key,
          desc: desc + (e.enabled ? "" : `(${reason || "unimplemented"})`),
        };
      });
    } else {
      // 标题优先用真实键序列：space 菜单显示 `space`，g 菜单显示 `g`。
      title = ctx.prefix || ctx.title || "keys";
      items = sort_entries(ctx.entries || []).map((e) => entry_item(e, ctx, cfg));
      // 面板作用域段仍追加在后面（面板是非模态的，未绑定键会冒泡）。
      extra = scope_section(cfg);
    }

    if (items.length === 0 && extra.length === 0) {
      close_popup_view();
      return { hide: true };
    }
    if (items.length > 0 && items.length < minEntries()) {
      close_popup_view();
      return { hide: true };
    }
    popup_view.page = 0;
    show_popup_view(cfg, tag(title), items, extra, in_pane);
    // 不再画 autoinfo；弹层本身就是提示。
    return { hide: true };
  }

  function render(ctx) {
    CFG_CACHE = Object.assign({}, DEFAULT_CFG, helix.get_config("which-key") || {});
    FRECENCY_CACHE = null;
    PANEL_AREAS_CACHE = null;
    SCOPE_CACHE = undefined;
    try {
      return render_impl(ctx);
    } finally {
      CFG_CACHE = null;
      FRECENCY_CACHE = null;
      PANEL_AREAS_CACHE = null;
      SCOPE_CACHE = undefined;
    }
  }

  // `space G` 的菜单也叫 "Debug"，和“暂停时接管”的键位表同名。
  // 区分依据：暂停摘要走 sticky 的 `hint_info`（只有 title/entries，没有 prefix）；
  // 普通 `space G` 子菜单走 pending 的 `hint_info_for`（带 mode/prefix）。
  function is_paused_debug_hint(ctx) {
    return ctx.title === "Debug" && !ctx.prefix;
  }

  function render_impl(ctx) {
    const cfg = current_cfg();
    // debug 工作区：默认只 echo 到状态栏（零额外行）；`off` = 连前缀菜单都不提示。
    if (in_debug_workspace() && cfg.debug_workspace_mode === "off") {
      close_popup_view();
      return { hide: true };
    }
    if (in_debug_workspace() && cfg.debug_workspace_mode) {
      cfg.mode = cfg.debug_workspace_mode;
    }
    const paused_debug = is_paused_debug_hint(ctx);
    // Debug 的 off/status 策略不画浮层。这里只负责关掉上一个前缀留下的 popup，
    // 然后落到下面统一的 Debug 策略分支；不能让 render_popup 再把它打开。
    const debug_policy = paused_debug ? cfg.on_debug_hint || "status" : null;
    if (cfg.mode !== "popup") close_popup_view();
    if (cfg.mode === "popup" && debug_policy && debug_policy !== "full") {
      close_popup_view();
    } else if (cfg.mode === "popup" && helix.open_popup) {
      try {
        return render_popup(ctx, cfg);
      } catch (e) {
        close_popup_view();
        // 旧宿主/浮层失败：落回下面的 box/autoinfo 路径
      }
    }
    // 调试命中提示：单独一条策略（每次停下都会推一次，默认只写状态栏免得挡屏幕）
    if (paused_debug) {
      const policy = cfg.on_debug_hint || "status";
      if (policy === "off") return { hide: true };
      if (policy === "status") {
        if (ctx.entries && ctx.entries.length) {
          const list = sort_entries(ctx.entries);
          const zh_cn = current_language(cfg) !== "en";
          const lines = list.map((e) => {
            const zh = zh_cn ? CN["dap " + e.keys] || CN[e.keys] : null;
            return e.keys + (zh ? "  " + zh : e.doc ? "  " + e.doc : "");
          });
          // debug 工作区选了 hintline：暂停提示也走那一行（覆盖，不抢状态栏、不预留布局）。
          if (in_debug_workspace() && cfg.debug_workspace_mode === "hintline") {
            return emit_hintline("Debug", lines);
          }
          return emit_status("Debug", lines);
        }
        return { hide: true };
      }
      // full ⇒ 继续走下面的常规路径（按 mode 渲染）
    }
    // 输入层徽标（栈序，来自引擎的 input_router::badges）：`[DEBUG│PANE] …`
    const badges = helix.input_badges ? helix.input_badges() : "";
    const tag = (title) => (badges ? `[${badges}] ${title}` : title);
    // 平级模式:键位表的**唯一来源是引擎** —— helix.pane_mode.keymap() 由 compositor
    // 的 pane_mode_entries 推出。本文件**不再维护第二份**键位表(早先那份 PANE_HINTS
    // 硬编码表已删):两处维护必然漂移。引擎不在模式里时自然落到下面的普通 entries 路径。
    {
      // 优先用引擎推来的键位表(单一来源:compositor 的 pane_mode_entries),
      // 引擎没给(旧版/未进模式)才退回本文件的内置表。
      const pm = helix.pane_mode && helix.pane_mode.keymap ? helix.pane_mode.keymap() : null;
      if (pm && pm.keys && pm.keys.length) {
        if (pm.keys.length < minEntries()) return { hide: true };
        const lang = current_language(cfg);
        const lines = pm.keys.map((e) => {
          const desc = lang === "en" ? e.desc_en || e.desc : e.desc;
          const reason = lang === "en" ? e.reason_en || e.reason : e.reason;
          return e.key.padEnd(12) + ` ${desc}${e.enabled ? "" : `(${reason || "unimplemented"})`}`;
        });
        if (cfg.mode === "status") return emit_status(tag(pm.mode || ctx.title || "mode"), lines);
        if (cfg.mode === "line") {
          last_bar_position = pick_position(cfg, "*");
          return emit_bar(tag(pm.mode || ctx.title || "mode"), lines);
        }
        if (cfg.mode === "hintline") {
          return emit_hintline(pm.mode || ctx.title || "mode", lines);
        }
        const text = cap_lines(lines, cfg.max_lines).join("\n");
        return { text, position: pick_position(cfg, text) };
      }
    }
    if (!ctx.entries || ctx.entries.length === 0) return null;
    // v2「噪音控制」：当前层子键太少就不弹（j/k/dd 那层弹出来纯属打扰）
    if (ctx.entries.length < minEntries()) return { hide: true };
    // v2「频次优先」：按引擎的按键统计重排，截断时先丢不常用的
    const ordered = sort_entries(ctx.entries);
    // 语言开关(init.js setup.plugins["which-key"].language):
    //   "zh-CN"(默认)= 走下面的中文表,未命中再退回引擎 doc(show_docs 控制)
    //   "en"       = 完全不碰中文表,直接显示引擎 doc —— 也就是原生 Info 的样子
    // 注意:平级模式(C-p 等)那张表来自引擎(compositor),不受此开关影响。
    const zh_cn = current_language(cfg) !== "en";
    // 当前在插件层（面板/弹层）⇒ 把该作用域的键**追加**在后面。
    // 为什么不是"替换"：前缀键的原生表仍然有效（面板是非模态的，未绑定的键会冒泡给编辑器），
    // 用户按 `space` 时既想看 space 的子表，也想看"这个面板里还能按什么"。
    const scope_lines = scope_section(cfg);

    const lines = ordered.map((e) => {
      const zh = zh_cn ? cn_lookup(ctx, e.keys) : null;
      const desc = zh || (!zh_cn || cfg.show_docs !== false ? e.doc : "");
      return e.keys + (desc ? "  " + desc : "");
    });
    // **只对原生表做截断**，作用域段原样追加在后：否则原生子表很大时
    // "… 还有 N 个键" 会把作用域段整段挤掉（实测：space 有 60 个子键 ⇒ 面板键位一行都看不到）。
    const capped = cap_lines(lines, cfg.max_lines);
    const all = scope_lines.length ? capped.concat(scope_lines) : capped;
    if (cfg.mode === "status") return emit_status(ctx.title || "keys", all);
    if (cfg.mode === "line") {
      last_bar_position = pick_position(cfg, "*");
      return emit_bar(tag(ctx.title || "keys"), all);
    }
    if (cfg.mode === "hintline") {
      return emit_hintline(ctx.title || "keys", all);
    }
    last_line = null; // 回到 box 形态时清掉状态栏去重记忆
    const text = all.join("\n");
    return { text, position: pick_position(cfg, text) };
  }

  // ── 插件作用域键位（B 阶段）─────────────────────────────────────────────
  // 面板/弹层里的键位表在 `helix.keymap`（与 `?` 帮助、`:keys` 同源）。which-key 只多提供
  // **一个统一入口** `:which-key`：不用记每个插件自己把帮助放在哪个键上。
  // 弹层尺寸按视口算（与 filetree/dapui 的弹窗同一套做法），放不下就滚动。
  function scope_box(line_count, widest, vw, vh, title_w) {
    const CHROME = 3; // 标题 + footer + 上下边框
    const width = Math.min(Math.max(title_w || 24, widest + 2) + 4, Math.max(20, vw - 4));
    const max_body = Math.max(3, vh - CHROME - 2);
    return {
      width,
      height: Math.min(Math.max(line_count, 1), max_body) + CHROME,
      body_h: Math.min(Math.max(line_count, 1), max_body),
      need_scroll: line_count > max_body,
    };
  }

  /** 把**当前插件层**的键位表渲染成一个弹窗；不在插件层 ⇒ 状态栏一句话 */
  function show_scope_keys() {
    const scope =
      helix.keymap && helix.keymap.active_scope ? helix.keymap.active_scope() : null;
    if (!scope) {
      helix.echo(
        tr(
          current_cfg(),
          "which-key: 当前不在插件层（作用域键位只在面板/弹层里显示）",
          "which-key: not in a plugin scope (panel/popup keys only)",
        ),
      );
      return false;
    }
    const lang = current_language(current_cfg());
    let table = null;
    try {
      if (helix.keymap.scope_entries) {
        const rows = helix.keymap.scope_entries(scope);
        if (rows.length) {
          table = rows
            .map((e) => {
              const doc = lang === "en" ? e.docEn || e.doc : e.doc;
              return e.keys + "  " + doc;
            })
            .join("\n");
        }
      }
    } catch (e) {
      table = null;
    }
    if (!table) table = helix.keymap.hints(scope);
    if (!table) {
      helix.echo(
        tr(
          current_cfg(),
          "which-key: 作用域 `" + scope + "` 没有可显示的键位",
          "which-key: scope `" + scope + "` has no keys",
        ),
      );
      return false;
    }
    const lines = table.split("\n");
    let vw = 80;
    let vh = 24;
    try {
      const vp = helix.viewport ? helix.viewport() : null;
      if (vp && vp[0] > 0 && vp[1] > 0) {
        vw = vp[0];
        vh = vp[1];
      }
    } catch (e) {
      /* 没有视口信息 ⇒ 用兜底值 */
    }
    const cell = (t) =>
      helix.text && helix.text.width ? helix.text.width(t) : String(t).length;
    const cfg = current_cfg();
    const title = tr(
      cfg,
      scope + " 的键位（[plugins." + scope.split(".")[0] + ".keys] 可改）",
      scope + " keys ([plugins." + scope.split(".")[0] + ".keys] to change)",
    );
    const widest = lines.reduce((m, l) => Math.max(m, cell(l)), 20);
    const geo = scope_box(lines.length, widest, vw, vh, cell(title));
    helix.open_popup({
      width: geo.width,
      height: geo.height,
      position: "center",
      render: () =>
        helix.el("col", [
          helix.el("text", title, { style: "ui.virtual" }),
          ...lines.map((l) => helix.el("text", l, { style: "ui.popup" })),
          helix.el(
            "text",
            tr(
              cfg,
              geo.need_scroll ? "Esc/q 关闭 · 共 " + lines.length + " 条" : "Esc/q 关闭",
              geo.need_scroll ? "Esc/q close · " + lines.length + " entries" : "Esc/q close",
            ),
            { style: "ui.help" },
          ),
        ], { gap: 0 }),
      onKey: (key) => {
        const nm = key && key.name !== undefined ? String(key.name) : String(key);
        if (nm === "Esc" || nm === "q" || nm === "?") return "close";
        return "handled";
      },
    });
    return true;
  }

  helix.register_command("which-key", show_scope_keys, "显示当前插件层的键位（作用域表）");

  /// `:which-key-language [zh-CN|en]`：运行时切换说明语言（不写盘；省略 = 在两者间切换）。
  helix.register_command(
    "which-key-language",
    () => {
      let arg = "";
      try {
        arg = String((helix.command_args && helix.command_args()[0]) || "").trim();
      } catch (e) {
        arg = "";
      }
      if (!arg) {
        const next = current_language(current_cfg()) === "zh-CN" ? "en" : "zh-CN";
        LANG_OVERRIDE = next;
        helix.echo("which-key language: " + next);
        return;
      }
      if (arg !== "zh-CN" && arg !== "en") {
        helix.echo("用法: :which-key-language [zh-CN|en]");
        return;
      }
      LANG_OVERRIDE = arg;
      helix.echo("which-key language: " + arg);
    },
    "切换 which-key 说明语言（zh-CN / en）",
  );

  // 仅供 node --test 直测（渲染路径不受影响）：位置选择是纯函数
  helix.export({ pick_position, panel_areas, box_at, render, show_scope_keys, scope_box, resolve_max_dim });

  // 平级模式退出时引擎只清 autoinfo，不会再有 hint 回调 ⇒ 主动收起模式浮层，
  // 否则 C-p / C-g 退出后底部弹层会一直挂在屏幕上，直到下一次按键。
  if (helix.on) {
    try {
      helix.on("pane-mode-change", (mode) => {
        if (mode === "Normal") close_popup_view();
      });
    } catch (e) {
      /* 旧宿主没有事件接口：忽略 */
    }
  }

  helix.set_keymap_hint(render);
})();
