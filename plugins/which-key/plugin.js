// which-key/plugin.js — 快捷键提示(方案 3:keymapHint 模板接管原生 Info)
// 依赖:definePlugin template `keymapHint` (ctx => 多行文本|null)
// ctx = { title: 前缀名, entries: [{keys, doc}] }
// 平级模式(C-g Locked / C-p Pane；Pane 内 r=Resize / y=Scroll)由 compositor
// 在进入时调 keymap_hint("C-p", ...) 等 → 本文件返回对应中文键位表。
let PLUGIN = null;
const I18N = helix.load("./lib/i18n.js");
const LAYOUT = helix.load("./lib/layout.js");

// (图标已收进核心:需要时直接用 helix.icons.*,零依赖)
const HINT_SCOPE = "which-key";
const HELP_SCOPE = "which-key.help";
const HINT_KEYS = {
  "C-f": { action: "next-page", desc: "下一页", desc_en: "next page" },
  PageDown: { action: "next-page", desc: "下一页", desc_en: "next page" },
  "C-b": { action: "prev-page", desc: "上一页", desc_en: "previous page" },
  PageUp: { action: "prev-page", desc: "上一页", desc_en: "previous page" },
  esc: { action: "close", desc: "关闭", desc_en: "close" },
};
const HELP_KEYS = {
  esc: { action: "close", desc: "关闭", desc_en: "close" },
  q: { action: "close", desc: "关闭", desc_en: "close" },
  "?": { action: "close", desc: "关闭", desc_en: "close" },
};
const STATE = {
  langOverride: null,
  popup: {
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
  },
  cache: {
    cfgRev: null,
    cfg: null,
    frecRev: null,
    frecency: null,
    panesRev: null,
    panelAreas: null,
  },
};

// 一次 render 只取一次宿主修订号；作用域段也按帧缓存。
let FRAME_REV = null;
let SCOPE_CACHE;

function host_revision() {
  if (FRAME_REV) return FRAME_REV;
  return PLUGIN.revision() || {};
}

// 配置按 `revision().config` 缓存：版本不变就不再次跨边界取配置。
function current_cfg() {
  const rev = host_revision();
  const cfgRev = rev.config == null ? 0 : rev.config;
  const cache = STATE.cache;
  if (cache.cfgRev === cfgRev && cache.cfg) return cache.cfg;
  const cfg = PLUGIN.config() || {};
  cache.cfgRev = cfgRev;
  cache.cfg = cfg;
  return cfg;
}

/// 运行时覆盖（`:which-key-language`）：不写盘，`:plugin-reload` 后回到配置值。
function current_language(cfg) {
  return (STATE.langOverride || cfg.language) === "zh-CN" ? "zh-CN" : "en";
}

/** 小段界面文案：zh 优先，en 回退。 */
function tr(cfg, zh, en) {
  return current_language(cfg) === "zh-CN" ? zh : en;
}

/** 当前是否在核心的 debug 工作区。拿不到 layout（旧宿主）时按 false 处理。 */
function in_debug_workspace() {
  try {
    const layout = PLUGIN.layout ? PLUGIN.layout() : null;
    return !!(layout && layout.workspace === "debug");
  } catch (e) {
    return false;
  }
}

(function () {
  const { CN, WINDOW_CN, PREFIX_KEY } = I18N;
  const {
    display_width, truncate_to, pad_to, resolve_max_dim, layout_rows, row_width, row_spans,
    box_at, overlap_area, key_bar, scope_box,
  } = LAYOUT;

  // ── 提示框位置:躲开插件面板 ─────────────────────────────────────────────
  // 为什么要算:pane 是有 `area`(绝对单元格几何)的,而插件面板正好占住右侧/底部,
  // 提示框固定"右下"就会糊在面板上(实测:变量树 + 底面板 + which-key 三层叠在一起)。
  // 策略:配置的 position 只当**首选**,首选与面板重叠就按优先级换下一个角;都重叠取重叠最小的。
  const CANDIDATE_POSITIONS = ["bottom-right", "bottom-left", "top-right", "top-left"];

  /** 插件面板占的矩形(视口坐标)。没有 pane API / 没面板 ⇒ 空数组。
   *  按 `revision().panes` 缓存：窗格几何变化才重新取 pane 清单。 */
  function panel_areas() {
    const rev = host_revision();
    const panesRev = rev.panes == null ? 0 : rev.panes;
    const cache = STATE.cache;
    if (cache.panesRev === panesRev && cache.panelAreas) return cache.panelAreas;
    try {
      const list = PLUGIN.paneList();
      cache.panelAreas = list
        .filter((p) => p && p.kind === "PluginPanel" && p.area && p.area.w > 0 && p.area.h > 0)
        .map((p) => p.area);
    } catch (e) {
      cache.panelAreas = [];
    }
    cache.panesRev = panesRev;
    return cache.panelAreas;
  }

  /** 选位置:首选(配置)→ 其余三个角;全重叠时取重叠面积最小的那个。 */
  function pick_position(cfg, text) {
    const preferred = cfg.position || "bottom-right";
    if (cfg.avoid_panels === false) return preferred;
    const areas = panel_areas();
    if (areas.length === 0) return preferred;

    const lines = text.split("\n");
    const w = lines.reduce((m, l) => Math.max(m, display_width(l)), 0) + 2; // 与 Info 的 width 同口径
    const h = lines.length;
    let vw = 80;
    let vh = 24;
    try {
      const vp = PLUGIN.viewport();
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

  /** v2：按引擎给的按键统计重排（没数据就原样）。按 `revision().frecency` 缓存。 */
  function sort_entries(entries) {
    if (!current_cfg().sort_by_frecency) return entries;
    const rev = host_revision();
    const frecRev = rev.frecency == null ? 0 : rev.frecency;
    const cache = STATE.cache;
    if (cache.frecRev !== frecRev || !cache.frecency) {
      try {
        cache.frecency = PLUGIN.keyFrecency() || {};
      } catch (e) {
        cache.frecency = {};
      }
      cache.frecRev = frecRev;
    }
    const stats = cache.frecency;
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
      const vp = PLUGIN.viewport();
      const w = vp && vp[0] > 8 ? vp[0] - 2 : 120;
      return PLUGIN.textTruncate(line, w);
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
        PLUGIN.echo(line);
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
        PLUGIN.echo(detail);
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
    let scope = null;
    let table = null;
    try {
      scope = PLUGIN.keymapActiveScope();
      if (!scope) return [];
      const rows = PLUGIN.keymapScopeEntries(scope);
      const lang = current_language(cfg);
      table = rows.length
        ? rows
            .map((e) => {
              const doc = lang === "en" ? e.docEn || e.doc : e.doc;
              return e.keys + "  " + doc;
            })
            .join("\n")
        : null;
      if (!table) table = PLUGIN.keymapHints(scope);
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
  const popup_view = STATE.popup;

  function close_popup_view() {
    const id = popup_view.id;
    popup_view.id = null;
    if (id != null) PLUGIN.closePopup(id);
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
    const [vw, vh] = PLUGIN.viewport() || [80, 24];
    const maxWidth = resolve_max_dim(cfg, "popup_width", "popup_width_pct", vw, 98);
    const maxHeight = resolve_max_dim(cfg, "popup_height", "popup_height_pct", vh, 18);
    // 宽度按内容自适应：总宽不超过 popup_width / 百分比上限；左右至少留 4 列边距。
    const maxContentW = Math.max(1, maxWidth - 2);
    const layoutMaxW = Math.max(1, Math.min(maxContentW, Math.max(1, vw - 8)));
    const rows = layout_rows(items || [], layoutMaxW);
    const extras = (extra || []).map((s) => String(s));
    let contentW = Math.max(16, display_width(title) + 2);
    for (const row of rows) contentW = Math.max(contentW, row_width(row));
    for (const line of extras) contentW = Math.max(contentW, display_width(line));
    // Keep the historical 12×5 minimum on normal viewports, but never larger than
    // the available viewport on tiny terminals.
    const minWidth = Math.min(12, Math.max(1, vw - 2));
    const minHeight = Math.min(5, Math.max(1, vh - 3));
    const width = Math.max(
      minWidth,
      Math.min(maxWidth, Math.max(1, vw - 2), contentW + 2),
    );
    // 高度 = 内容行 + 边框(2) + footer(1)；popup_height / 百分比只作上限。
    const contentRows = rows.length + extras.length;
    // 小终端再压一层：最多占 60% 高度，避免 40×20 时几乎全屏（多出的分页）。
    const height = Math.max(
      minHeight,
      Math.min(
        maxHeight,
        contentRows + 3,
        Math.max(minHeight, vh - 3),
        Math.max(minHeight, Math.floor(vh * 0.6)),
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
    const id = PLUGIN.openPopup({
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
            ? PLUGIN.el("text", entry.extra, { style: "ui.virtual" })
            : PLUGIN.el("text", row_spans(entry)),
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
          children.push(PLUGIN.el("text", "", { style: "ui.virtual" }));
        }
        children.push(PLUGIN.el("text", footer, { style: "ui.text.inactive" }));
        return PLUGIN.ui.box(children, {
          title: [{ text: " " + truncate_to(String(title), Math.max(1, w - 6)) + " ", style: "ui.text" }],
          width: w,
          height: h,
        });
      },
      onKey: (key) => {
        const hit = PLUGIN.keymapResolve(HINT_SCOPE, key);
        const action = hit && hit.action;
        // 翻页键全部来自声明式 scope（Emacs/Helix C-f、C-b；PageUp/PageDown 别名）。
        const next = action === "next-page";
        const prev = action === "prev-page";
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
    const badges = PLUGIN.inputBadges();
    const tag = (title) => (badges ? `[${badges}] ${title}` : title);
    const pm = PLUGIN.paneModeKeymap();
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
    FRAME_REV = PLUGIN.revision() || {};
    SCOPE_CACHE = undefined;
    try {
      return render_impl(ctx);
    } finally {
      FRAME_REV = null;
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
    let cfg = current_cfg();
    // debug 工作区：默认只 echo 到状态栏（零额外行）；`off` = 连前缀菜单都不提示。
    if (in_debug_workspace() && cfg.debug_workspace_mode === "off") {
      close_popup_view();
      return { hide: true };
    }
    if (in_debug_workspace() && cfg.debug_workspace_mode) {
      // 配置对象跨帧缓存 ⇒ 不就地改缓存，派生本次生效的副本。
      cfg = Object.assign({}, cfg, { mode: cfg.debug_workspace_mode });
    }
    const paused_debug = is_paused_debug_hint(ctx);
    // Debug 的 off/status 策略不画浮层。这里只负责关掉上一个前缀留下的 popup，
    // 然后落到下面统一的 Debug 策略分支；不能让 render_popup 再把它打开。
    const debug_policy = paused_debug ? cfg.on_debug_hint || "status" : null;
    if (cfg.mode !== "popup") close_popup_view();
    if (cfg.mode === "popup" && debug_policy && debug_policy !== "full") {
      close_popup_view();
    } else if (cfg.mode === "popup" && PLUGIN.openPopup) {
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
    const badges = PLUGIN.inputBadges();
    const tag = (title) => (badges ? `[${badges}] ${title}` : title);
    // 平级模式:键位表的**唯一来源是引擎** —— helix.pane_mode.keymap() 由 compositor
    // 的 pane_mode_entries 推出。本文件**不再维护第二份**键位表(早先那份 PANE_HINTS
    // 硬编码表已删):两处维护必然漂移。引擎不在模式里时自然落到下面的普通 entries 路径。
    {
      // 优先用引擎推来的键位表(单一来源:compositor 的 pane_mode_entries),
      // 引擎没给(旧版/未进模式)才退回本文件的内置表。
      const pm = PLUGIN.paneModeKeymap();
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
          last_bar_position = pick_position(cfg, key_bar(lines, 24));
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
      last_bar_position = pick_position(cfg, key_bar(all, 24));
      return emit_bar(tag(ctx.title || "keys"), all);
    }
    if (cfg.mode === "hintline") {
      return emit_hintline(ctx.title || "keys", all);
    }
    last_line = null; // 回到 box 形态时清掉状态栏去重记忆
    // box 形态是核心 Info 文本回退（`keymapHint` 模板的 {text, position} 路径）：
    // 由核心 ui.popup.info 绘制，不复用 plugin.ui.box；默认 popup 与 :which-key 弹层才是统一外观。
    const text = all.join("\n");
    return { text, position: pick_position(cfg, text) };
  }

  /** 作用域键位行 → 与主弹层一致的双色 spans（键 `ui.text.directory` / 说明 `ui.virtual`）。 */
  function scope_line_spans(line) {
    const s = String(line || "");
    const i = s.indexOf("  ");
    if (i < 0) return [{ text: s, style: "ui.text.directory" }];
    const key = s.slice(0, i);
    const desc = s.slice(i + 2);
    if (!desc) return [{ text: key, style: "ui.text.directory" }];
    return [
      { text: key, style: "ui.text.directory" },
      { text: "  " + desc, style: "ui.virtual" },
    ];
  }

  /** 把**当前插件层**的键位表渲染成一个弹窗；不在插件层 ⇒ 状态栏一句话 */
  function show_scope_keys() {
    const scope = PLUGIN.keymapActiveScope();
    if (!scope) {
      PLUGIN.echo(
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
      {
        const rows = PLUGIN.keymapScopeEntries(scope);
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
    if (!table) table = PLUGIN.keymapHints(scope);
    if (!table) {
      PLUGIN.echo(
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
      const vp = PLUGIN.viewport();
      if (vp && vp[0] > 0 && vp[1] > 0) {
        vw = vp[0];
        vh = vp[1];
      }
    } catch (e) {
      /* 没有视口信息 ⇒ 用兜底值 */
    }
    const cell = (t) => PLUGIN.textWidth(t);
    const cfg = current_cfg();
    const title = tr(
      cfg,
      scope + " 的键位（[plugins." + scope.split(".")[0] + ".keys] 可改）",
      scope + " keys ([plugins." + scope.split(".")[0] + ".keys] to change)",
    );
    const widest = lines.reduce((m, l) => Math.max(m, cell(l)), 20);
    const geo = scope_box(lines.length, widest, vw, vh, cell(title));
    const visibleLines = geo.need_scroll
      ? (() => {
          const head = Math.max(0, geo.body_h - 1);
          const rest = Math.max(0, lines.length - head);
          return lines.slice(0, head).concat([
            tr(
              cfg,
              "… 还有 " + rest + " 条（:keys 查看全部）",
              "… " + rest + " more (see :keys)",
            ),
          ]);
        })()
      : lines;
    PLUGIN.openPopup({
      width: geo.width,
      height: geo.height,
      position: "center",
      render: () =>
        PLUGIN.ui.box(
          [
            ...visibleLines.map((l) => PLUGIN.el("text", scope_line_spans(l))),
            PLUGIN.el(
              "text",
              tr(
                cfg,
                geo.need_scroll ? "Esc/q 关闭 · 共 " + lines.length + " 条" : "Esc/q 关闭",
                geo.need_scroll ? "Esc/q close · " + lines.length + " entries" : "Esc/q close",
              ),
              { style: "ui.text.inactive" },
            ),
          ],
          {
            title: [{ text: " " + title + " ", style: "ui.text" }],
            width: geo.width,
            height: geo.height,
          },
        ),
      onKey: (key) => {
        const hit = PLUGIN.keymapResolve(HELP_SCOPE, key);
        if (hit && hit.action === "close") return "close";
        return "handled";
      },
    });
    return true;
  }

  /// `:which-key-language [zh-CN|en]`：运行时切换说明语言（不写盘；省略 = 在两者间切换）。
  function toggle_language() {
    let arg = "";
    try {
      arg = String(PLUGIN.commandArgs()[0] || "").trim();
    } catch (e) {
      arg = "";
    }
    if (!arg) {
      const next = current_language(current_cfg()) === "zh-CN" ? "en" : "zh-CN";
      STATE.langOverride = next;
      PLUGIN.echo("which-key language: " + next);
      return;
    }
    if (arg !== "zh-CN" && arg !== "en") {
      PLUGIN.echo("用法: :which-key-language [zh-CN|en]");
      return;
    }
    STATE.langOverride = arg;
    PLUGIN.echo("which-key language: " + arg);
  }

  if (typeof definePlugin === "function") {
    PLUGIN = definePlugin({
      name: "which-key",
      deps: [],
      permissions: {},
      state: STATE,
      keymapScopes: {
        [HINT_SCOPE]: { keys: HINT_KEYS, passthrough: [":", "C-w", "C-p"] },
        [HELP_SCOPE]: { keys: HELP_KEYS, passthrough: [":", "C-w", "C-p"] },
      },
      commands: {
        "which-key": { doc: "显示当前插件层的键位（作用域表）", run: show_scope_keys },
        "which-key-language": {
          doc: "切换 which-key 说明语言（zh-CN / en）",
          run: toggle_language,
        },
      },
      events: {
        "pane-mode-change": (_state, mode) => {
          if (mode === "Normal") close_popup_view();
        },
      },
      exports: { pick_position, panel_areas, box_at, render, show_scope_keys, scope_box, resolve_max_dim },
    });
  }

  if (PLUGIN) {
    const startCfg = PLUGIN.config ? PLUGIN.config() || {} : {};
    if ((startCfg.renderer || "plugin") === "plugin") {
      PLUGIN.setTemplate("keymapHint", render);
    }
  }
})();
