// arsenal.js — mason 式工具市场窗(M3 主视图;M4 动作菜单/版本输入/信息/批量进度)
// 用法:init.js 里 helix.load("arsenal")(裸名 → arsenal/plugin.js),:arsenal 打开市场窗。
// UI 改版 v2(spec 2026-09-07):自绘窗框(顶框嵌标题/底框) · 分类页签条(Tab/Shift+Tab
// 切换,all/lsp/dap/linter/formatter/installed/local)· `/` 模态搜索(SEARCH 内一切
// 可打印字符进查询,Backspace 删尾,↑↓ 移动,Esc 清查询回 NORMAL)· 全英文文案 ·
// 行布局按显示列宽计算(宽字符 CJK 双宽),状态列右锚贴框,描述超长以 … 截断不越界。
// 容器:主窗走核心 `dialog.panel`(高度 70%,layer "arsenal");信息/动作菜单/版本
//       输入/帮助各自独立 layer 叠于主窗上(同层再开=替换;子层 Esc 关自己回主窗)。
//       JS 侧无 popup 层移除请求,关闭一律走按键路径——onKey 返回 "close" 由 term
//       按 layer 移除,onClose 兜底置空。
// 键位:NORMAL——↑↓/j k 移动 · / 进搜索 · Enter 动作菜单(有标记时含批量项)·
//       i 安装 · t 标记 · U 全部升级 · ? 帮助 · Tab/Shift+Tab 切页签 · Esc 关窗。
//       SEARCH——一切可打印字符进查询 · Backspace 删尾 · ↑↓ 移动 · Enter 动作 ·
//       Tab 切页签(查询保留)· Esc 清查询回 NORMAL。`q` 不是关闭键。
// 任务运行中(S.busy)拒绝再提交(run_action/batch_run/版本 Enter 入口 echo 提示)。
// 数据:PLUGIN.server.rows(cb) 回传行 {name,kind,languages,installed,local,version,
//       description,homepage,installable,upgradable,needs_version,bin,source};
//       upgradable → 状态列 ▲(受管且可升级);needs_version 行:install 无记忆弹输入、
//       update 恒弹输入(升级重询,记忆锁不死换版入口);C/Shift+C 清版本记忆;
//       bin/source 供信息弹窗显示命令路径与下载源。

// permissions: arsenal 会调 helix.server.*(下载/安装/卸载受管工具 + 运行时挂接)。
// 这些 API 自 2026-10 起受 `process` 能力检查(内置插件本就 grandfathered,显式声明是为了
// 让 manifest 与事实一致 —— 用户层同名覆盖时按第三方对待,声明才不会被询问)。
let PLUGIN = null;

const BUSY_MSG = "arsenal: a task is running, please wait…";
const LAYERS = {
  main: "arsenal",
  menu: "arsenal-menu",
  input: "arsenal-input",
  info: "arsenal-info",
  confirm: "arsenal-confirm",
  help: "arsenal-help",
};

// 分类页签序(all 与 installed/local 为状态过滤,其余 kind 过滤)
const KINDS = ["all", "lsp", "dap", "linter", "formatter", "installed", "local"];
// 窄窗页签缩写(只在内容宽 < 86 时使用,省出右侧计数空间)
const KIND_COMPACT = { linter: "lint", formatter: "fmt", installed: "inst" };

const ARSENAL_SCOPE = "arsenal";
const HELP_SCOPE = "arsenal.help";
const INFO_SCOPE = "arsenal.info";
const CONFIRM_SCOPE = "arsenal.confirm";
const ARSENAL_KEYS = {
  Tab: { action: "next-tab", desc: "下一页签", desc_en: "next tab" },
  "S-Tab": { action: "prev-tab", desc: "上一页签", desc_en: "previous tab" },
  "?": { action: "help", desc: "帮助", desc_en: "help" },
  i: { action: "install", desc: "安装", desc_en: "install" },
  t: { action: "mark", desc: "标记", desc_en: "mark" },
  U: { action: "update-all", desc: "全部升级", desc_en: "update all" },
};
const HELP_KEYS = {
  esc: { action: "close", desc: "关闭", desc_en: "close" },
  Enter: { action: "close", desc: "关闭", desc_en: "close" },
  "?": { action: "close", desc: "关闭", desc_en: "close" },
};
const INFO_KEYS = {
  esc: { action: "close", desc: "关闭", desc_en: "close" },
  Enter: { action: "close", desc: "关闭", desc_en: "close" },
};
const CONFIRM_KEYS = {
  Enter: { action: "confirm", desc: "确认", desc_en: "confirm" },
  y: { action: "confirm", desc: "确认", desc_en: "confirm" },
  esc: { action: "cancel", desc: "取消", desc_en: "cancel" },
  n: { action: "cancel", desc: "取消", desc_en: "cancel" },
};

// 显示列宽助手统一走 sdk_prelude 的 host 实现（宽字符/截断/补齐只保留一份规则）。
const wc_len = (s) => PLUGIN.textWidth(String(s ?? ""));
const wc_trunc = (s, cols) => PLUGIN.textTruncate(String(s ?? ""), Math.max(1, cols));
const wc_ell = (s, cols) => PLUGIN.textEllipsis(String(s ?? ""), cols);
const wc_pad = (s, cols) => PLUGIN.textPad(String(s ?? ""), cols);

const S = {
  popup: null, // 主窗 open_popup id(null = 未打开)
  rows: [], // 全部配方行(server.rows 回传)
  loaded: false, // 至少成功回传过一次(首帧显示 loading 而不是"没有服务器")
  kind: "all", // 当前页签
  query: "", // 当前搜索串（由核心 items(query) 回灌，动作/批量必须用同一份）
  sel: 0, // 选中行索引(visible 序)
  marks: new Set(), // 标记集合(name;Enter 批量)
  vinput: null, // 版本输入弹窗状态 { op, name, val };非空 = 输入弹窗开
  // name → 最近一次输入的版本。install 有记忆快捷直发(批量复用);update 恒弹窗不受记忆
  // 短路(换版本靠弹窗重输);Shift+C 清选中行记忆、无则清全部(弹窗内 C 清当前行)。
  vinputs: {},
  busy: null, // 批量进度 { task_id, items, idx, done, fail, pct };非空 = 任务在跑
  row_busy: {}, // name → { phase, pct };行状态优先显示(进度覆写)
};

// 下载/任务事件 → S.row_busy / S.busy;kind 见 helix.server.task 事件约定
function on_task_event(ev) {
  if (!S.busy || ev.task_id !== S.busy.task_id) return; // 非本批次(旧任务残留)忽略
  if (ev.kind === "phase") {
    S.row_busy[ev.name] = { phase: ev.msg || "…", pct: null };
    return;
  }
  if (ev.kind === "progress") {
    const b = S.row_busy[ev.name] || { phase: "downloading", pct: null };
    b.pct = ev.total > 0 ? Math.floor((100 * ev.bytes) / ev.total) : null;
    S.row_busy[ev.name] = b;
    S.busy.pct = b.pct;
    return;
  }
  if (ev.kind === "canceled") {
    delete S.row_busy[ev.name];
    S.busy.canceled = (S.busy.canceled || 0) + 1;
    S.busy.idx += 1;
    S.busy.cur = S.busy.items[S.busy.idx] || null;
    if (S.busy.done + S.busy.fail.length + S.busy.canceled >= S.busy.items.length) {
      S.busy = null; S.row_busy = {}; fetch_rows();
    }
    return;
  }
  // done / error = 当前项终态:worker 串行,按序推进 cur
  delete S.row_busy[ev.name];
  if (ev.kind === "done") {
    S.busy.done += 1;
    if (S.busy.fail.length === 0 && ev.msg) PLUGIN.echo(ev.msg); // 单项成功可直报(done 事件 msg)
    S.busy.idx += 1;
  } else if (ev.kind === "error") {
    if (ev.name) {
      // 失败摘要压成一行（核心的错误可能很长，含换行/提示）
      const one = (ev.msg || "").split("\n")[0];
      S.busy.fail.push(ev.name + (one ? " — " + (one.length > 70 ? one.slice(0, 69) + "…" : one) : ""));
      S.busy.idx += 1;
    } else {
      // 批级 panic(name="";run_batch catch 兜底事件):worker 已不执行本批剩余 item,
      // 不会再发事件 → 剩余项逐个补 error 终态,防 busy 卡底栏(done+fail 永不到总量)
      if (ev.msg) S.busy.fail.push("batch worker panic: " + ev.msg + " (remaining aborted)");
      for (let i = S.busy.idx; i < S.busy.items.length; i++) {
        S.busy.fail.push(S.busy.items[i].name);
      }
      S.busy.idx = S.busy.items.length;
    }
  }
  S.busy.cur = S.busy.items[S.busy.idx] || null;
  if (S.busy.done + S.busy.fail.length >= S.busy.items.length) {
    const { done, fail, items } = S.busy;
    // 单项成功:done 事件 msg 已直报,不再补汇总(防双 echo);失败或批量才汇总
    if (items.length > 1 || fail.length > 0) {
      const all_done = fail.length === 0;
      PLUGIN.echo(
        "arsenal: batch done " + done + "/" + items.length + (all_done ? "" : ", failed: " + fail.join(" "))
      );
    }
    S.busy = null;
    S.row_busy = {};
    // 批量结束再刷新一次行状态(原实现每个 done/error 都全量刷新:50 项 = 50 次
    // 注册表重算 + 版本探测,而每项的进度已由 S.row_busy 就地显示)。
    fetch_rows();
  }
}

// 提交流程任务(单/批量共用):helix.server.task 入队即回;busy 底栏 + 行进度。
// I4 重入守卫:任务进行中(S.busy 非空)拒绝新提交——run_action/batch_run/版本输入
// Enter 全部汇到这里,守卫一处覆盖三入口。
function begin_task(items) {
  if (S.busy) {
    PLUGIN.echo(BUSY_MSG);
    return;
  }
  const task_items = items.map((it) => {
    const o = { op: it.op, name: it.name };
    if (it.version) o.version = it.version;
    return o;
  });
  S.busy = {
    task_id: 0,
    items: task_items,
    idx: 0,
    done: 0,
    fail: [],
    pct: null,
    cur: task_items[0] || null,
  };
  try {
    S.busy.task_id = PLUGIN.server.task(task_items, on_task_event);
  } catch (e) {
    S.busy = null;
    S.row_busy = {};
    PLUGIN.echo("arsenal: task start failed: " + (e && e.message ? e.message : e));
  }
}

function fetch_rows() {
  PLUGIN.server.rows((rows) => {
    S.rows = rows || [];
    S.loaded = true;
    const n = visible(S.query).length;
    if (S.sel >= n) S.sel = Math.max(0, n - 1);
  });
}

function selected_row() {
  const rows = visible(S.query);
  return rows.length ? rows[Math.min(S.sel, rows.length - 1)] : null;
}

function row_by_name(name) {
  return S.rows.find((r) => r.name === name) || null;
}

function move(d) {
  const n = visible(S.query).length;
  if (!n) return;
  S.sel = Math.max(0, Math.min(S.sel + d, n - 1));
}

// Tab 页签循环:Tab 下一个 / Shift+Tab 上一个;切页签重置选中
function tab_step(dir) {
  const i = KINDS.indexOf(S.kind);
  S.kind = KINDS[(i + dir + KINDS.length) % KINDS.length];
  S.sel = 0;
}
function tab_next() {
  tab_step(1);
}
function tab_prev() {
  tab_step(-1);
}

function toggle_mark(row) {
  const r = row || selected_row();
  if (!r) return;
  if (S.marks.has(r.name)) S.marks.delete(r.name);
  else S.marks.add(r.name);
}

// 排序优先级:可升级 → 受管已装 → 本机已有 → 未装可装 → 无下载源。
// 同档保持配方原顺序(稳定排序),避免每次刷新跳动。
function row_rank(r) {
  if (r.installed && !r.local && r.upgradable) return 0;
  if (r.installed && !r.local) return 1;
  if (r.local) return 2;
  if (r.installable) return 3;
  return 4;
}
function sort_rows(rows) {
  return (rows || [])
    .map((r, i) => ({ r, i }))
    .sort((a, b) => row_rank(a.r) - row_rank(b.r) || a.i - b.i)
    .map((x) => x.r);
}

// 过滤:页签 + 查询(名/语言/描述子串;大小写不敏感),再按状态优先级排序。
// 查询串**由核心弹层传入**（`items(query)`）—— 搜索输入不再由本插件维护。
function visible(query) {
  const f = String(query === undefined || query === null ? "" : query).toLowerCase();
  const rows = S.rows.filter((r) => {
    if (S.kind === "installed" && !r.installed) return false;
    if (S.kind === "local" && !r.local) return false;
    if (S.kind !== "all" && S.kind !== "installed" && S.kind !== "local" && r.kind !== S.kind)
      return false;
    if (!f) return true;
    return (r.name + " " + (r.bin || "") + " " + (r.languages || []).join(" ") + " " + (r.description || ""))
      .toLowerCase()
      .includes(f);
  });
  return sort_rows(rows);
}

// 行状态:行 busy 进度 > 可升级 ▲/✓/local/–;upgradable 字段驱动 ▲
function status_text(r) {
  const busy = S.row_busy[r.name];
  if (busy) {
    if (busy.pct != null) {
      const n = Math.max(0, Math.min(8, Math.round(busy.pct / 12.5)));
      return "█".repeat(n) + "░".repeat(8 - n) + " " + busy.pct + "%";
    }
    return (busy.phase || "…").replace(/^\[\d+\/\d+\]\s*/, "");
  }
  // 缺前置工具链先于"可装 –"显示：否则用户点了才失败（mason 的 prerequisite）
  const need = r.missing_requires || [];
  if (!r.installed && need.length) return "needs " + need.join("/");
  if (r.installed && r.local) return r.version ? "local " + r.version : "local";
  if (r.installed) return (r.upgradable ? "▲ " : "✓ ") + (r.version || "");
  if (r.installable) return "–";
  return "no source";
}

// 状态列颜色:warning/error 是主题通用 scope;其余复用现有 ui.*。
function status_style(r) {
  if (S.row_busy[r.name]) return "ui.text.focus";
  const need = r.missing_requires || [];
  if (!r.installed && need.length) return "warning";
  if (r.installed && r.local) return "ui.text.inactive";
  if (r.installed && r.upgradable) return "warning";
  if (r.installed) return "ui.text";
  return "ui.virtual";
}

// ────────────────────────── 自绘窗框与行版式(按显示列宽) ──────────────────────────

// 顶框:┌ arsenal ──…── 3/52 recipes ─┐(title 左、right 右,中间 ─ 填充)
function frame_top(W, title, right) {
  const innerW = Math.max(0, W - 2);
  const tl = " " + title + " ";
  const rr = right ? " " + right + " " : "";
  let fill = innerW - wc_len(tl) - wc_len(rr);
  if (fill < 0) {
    // 极端窄:优先裁右侧计数,再裁标题
    const t2 = wc_ell(tl, innerW);
    return "┌" + wc_pad(t2, innerW) + "┐";
  }
  return "┌" + tl + "─".repeat(fill) + rr + "┐";
}
function frame_mid(W, inner) {
  return "│" + wc_pad(inner, Math.max(0, W - 2)) + "│";
}
function frame_bottom(W) {
  return "└" + "─".repeat(Math.max(0, W - 2)) + "┘";
}
// 小弹窗(菜单/信息/版本输入)整框构建:返回 [text节点...];body = [{text, style?}]
function build_box(title, W, body) {
  const nodes = [PLUGIN.el("text", frame_top(W, title, ""), { style: "ui.virtual" })];
  for (const b of body) {
    nodes.push(PLUGIN.el("text", frame_mid(W, b.text), b.style ? { style: b.style } : {}));
  }
  nodes.push(PLUGIN.el("text", frame_bottom(W), { style: "ui.virtual" }));
  return nodes;
}

// 头部行：页签（当前页签 `▸` + focus 色）+ 右侧更新/计数。
// `width` = 内容区列宽；左右各留 1 格，挤不下时先裁右侧可选信息。
function header_spans(width) {
  const innerW = Math.max(10, width | 0);
  const avail = Math.max(1, innerW - 2);
  const compact = avail < 86;
  const spans = [{ text: " ", style: "ui.virtual" }];
  let tabsW = 0;
  KINDS.forEach((k) => {
    const label = compact ? KIND_COMPACT[k] || k : k;
    const active = k === S.kind;
    // 非激活也保留 1 格前缀，切页签时整条不左右跳。
    const txt = (active ? "▸" : " ") + label + " ";
    spans.push({ text: txt, style: active ? "ui.text.focus" : "ui.virtual" });
    tabsW += wc_len(txt);
  });

  const rows = visible(S.query);
  const upd = S.rows.filter((r) => r.upgradable).length;
  const mk_right = (with_upd) => {
    const parts = [];
    if (with_upd && upd) parts.push({ text: "▲" + upd, style: "warning" });
    parts.push({ text: rows.length + "/" + S.rows.length, style: "ui.virtual" });
    const out = [];
    parts.forEach((p, i) => {
      if (i) out.push({ text: " · ", style: "ui.virtual" });
      out.push(p);
    });
    return out;
  };
  const width_of = (arr) => arr.reduce((n, s) => n + wc_len(s.text), 0);
  const maxRight = Math.max(0, avail - tabsW);
  let right = mk_right(true);
  let rightW = width_of(right);
  if (rightW > maxRight) {
    right = mk_right(false);
    rightW = width_of(right);
  }
  if (rightW > maxRight) {
    const txt = right.map((s) => s.text).join("");
    right = maxRight > 0 ? [{ text: wc_ell(txt, maxRight), style: "ui.virtual" }] : [];
    rightW = width_of(right);
  }

  const pad = Math.max(0, avail - tabsW - rightW);
  if (pad) spans.push({ text: " ".repeat(pad), style: "ui.virtual" });
  spans.push(...right);
  spans.push({ text: " ", style: "ui.virtual" });
  return spans;
}

// 主窗行：留白 + 游标(2) + 标记(1) + 空格 + 名称 + 2 + 描述 + 2 + 状态 + 留白。
// 框由核心弹层画（`dialog.panel`），这里只产**内容 spans**；`width` = 内容区列宽。
function row_spans(r, cursor, width) {
  const innerW = Math.max(10, width | 0);
  const avail = Math.max(1, innerW - 2);
  if (innerW < 30) {
    const txt = wc_ell(r.name || "", Math.max(1, innerW - 2));
    return [
      { text: " " + wc_pad(txt, Math.max(1, innerW - 2)), style: cursor ? "ui.selection" : "ui.text" },
      { text: " ", style: cursor ? "ui.selection" : "ui.text" },
    ];
  }
  const stW = Math.min(avail >= 84 ? 16 : 13, Math.max(4, avail - 20));
  const nameW = Math.max(8, Math.min(26, Math.floor(avail * 0.3)));
  const descW = Math.max(0, avail - nameW - stW - 8);
  const nameTxt = wc_pad(wc_ell(r.name || "", nameW), nameW);
  const descTxt = wc_pad(wc_ell(r.description || "", descW), descW);
  const stTxt = wc_pad(wc_ell(status_text(r), stW), stW);
  const marked = S.marks.has(r.name);

  // 核心的 j/k 不会调到 on_key ⇒ 在这里同步游标，footer 的行动作提示才跟手。
  if (cursor) {
    const idx = visible(S.query).findIndex((x) => x.name === r.name);
    if (idx >= 0) S.sel = idx;
  }

  const sel = (style) => (cursor ? "ui.selection" : style);
  return [
    { text: " ", style: sel("ui.virtual") },
    { text: cursor ? "▸ " : "  ", style: sel("ui.text") },
    { text: marked ? "▣" : " ", style: sel(marked ? "ui.text.focus" : "ui.virtual") },
    { text: " ", style: sel("ui.virtual") },
    { text: nameTxt, style: sel("ui.text") },
    { text: "  ", style: sel("ui.virtual") },
    { text: descTxt, style: sel("ui.virtual") },
    { text: "  ", style: sel("ui.virtual") },
    { text: stTxt, style: sel(status_style(r)) },
    { text: " ", style: sel("ui.virtual") },
  ];
}
// 脚注：busy 进度条 > 标记批量 > 当前行可用动作 > 空列表/加载中。
// 只留高频键；完整键位在 `?` 帮助。右侧贴 `当前/总数`（长列表位置感）。
// 搜索中的 `/查询` 由核心弹层自己显示，这里不管。
function footer_text(W, cur) {
  const innerW = Math.max(10, W | 0);
  const avail = Math.max(0, innerW - 2);
  const b = S.busy;
  if (b) {
    const fin = b.done + b.fail.length;
    const pct = b.pct != null ? b.pct : b.items.length ? Math.floor((100 * fin) / b.items.length) : 0;
    const bar = "▮".repeat(Math.round(pct / 10)) + "▯".repeat(10 - Math.round(pct / 10));
    const cur2 = b.cur ? b.cur.op + " " + b.cur.name : "";
    return " " + wc_pad(wc_ell(bar + " " + pct + "% (" + b.done + "/" + b.items.length + ") " + cur2, avail), avail) + " ";
  }
  if (cur && cur.stuck) return " " + wc_pad(wc_ell(cur.stuck, avail), avail) + " ";

  const exit = S.query ? "Esc clear/close" : "Esc close";
  const row = cur || selected_row();
  let hint;
  if (S.marks.size) {
    hint = S.marks.size + " marked · Enter actions · t unmark · ? keys · " + exit;
  } else if (!row) {
    if (S.query) hint = "no matches · " + exit;
    else if (!S.loaded) hint = "loading servers… · " + exit;
    else hint = "no servers · ? keys · " + exit;
  } else if (!row.installed && row.installable) {
    hint = "Enter actions · i install · t mark · ? keys · " + exit;
  } else {
    hint = "Enter actions · t mark · ? keys · " + exit;
  }

  const n = visible(S.query).length;
  const pos = n ? Math.min(S.sel + 1, n) + "/" + n : "";
  if (!pos) return " " + wc_pad(wc_ell(hint, avail), avail) + " ";
  const rightW = wc_len(pos);
  const maxLeft = Math.max(0, avail - rightW - 1);
  const left = wc_ell(hint, maxLeft);
  const gap = Math.max(0, avail - wc_len(left) - rightW);
  return " " + left + " ".repeat(gap) + pos + " ";
}

/// 空列表文案(纯函数,便于测):**加载完**才说"没有服务器",否则说 loading ——
/// 原实现无条件说 "no servers yet",而 `server.rows` 是异步的,打开瞬间必闪一句误导。
function empty_list_text(query) {
  if (query) return "no matches for '" + wc_trunc(String(query), 40) + "'";
  return S.loaded ? "no servers yet — reopen :arsenal to refresh" : "loading servers…";
}

/// **主窗规格**：交给核心弹层（`helix.dialog.panel`）。
///
/// 迁移前这里是 `main_render` + `handle_key` 里的一整段：自画窗框（┌│└）、自算窗口化、
/// 自己维护 `S.sel` 与 `S.searching/S.filter`。现在这些都在核心里，本插件只给：
/// **数据**（`items(query)`）· **行/头/脚注的画法** · **动作键**。
function panel_spec() {
  const [vw] = (PLUGIN.viewport && PLUGIN.viewport()) || [120, 40];
  // 只按 name 算宽会把描述/状态列挤成省略号；留出两侧空间后取 64..110。
  const width = Math.max(64, Math.min(110, Number(vw || 120) - 8));
  return {
    title: "arsenal",
    layer: LAYERS.main, // 与叠在它上面的菜单/信息窗分层，菜单关掉后主窗还在
    wrap: true, // 页内 j/k 到头回绕（迁移前就是这手感）
    search: true, // `/` 过滤（核心维护查询串，字符不再走本插件的命令表）
    width,
    items: (query) => {
      S.query = String(query === undefined || query === null ? "" : query);
      return visible(S.query).map((r) => ({ label: r.name, value: r.name }));
    },
    render: ({ label, cursor, width }) => {
      const r = row_by_name(label);
      if (!r) return [{ text: label }];
      return row_spans(r, cursor, width);
    },
    header: ({ width }) => header_spans(width),
    footer: ({ width }) => footer_text(width),
    on_key: (key, ctx) => {
      // 第一个参数是键名字符串；ctx 给当前游标/查询/修饰键（核心在 native_dialog_key 里构造）。
      const mods = ctx || {};
      if (mods.ctrl || mods.alt) return;
      if (typeof mods.index === "number") S.sel = mods.index;
      const cur = mods.value ? row_by_name(mods.value) : selected_row();
      // 当前行可为空：Tab/l/r/U 等全局键仍必须传到 handle_action_key，
      // 否则过滤到空页签后所有按键都会被这里吞掉（表现为“卡死”）。
      const name = typeof key === "string" ? key : key && key.name;
      return handle_action_key(
        { name, shift: !!mods.shift, ctrl: !!mods.ctrl, alt: !!mods.alt },
        cur,
      );
    },
    on_pick: (values) => {
      // Enter 一律开菜单；有标记时菜单顶部由 open_action_menu 追加批量项。
      const name = values && values[0];
      const r = name ? row_by_name(name) : selected_row();
      open_action_menu(r);
    },
  };
}

// ────────────────────────── 动作(M4:真实任务执行/菜单/版本输入) ──────────────────────────

// 行可用动作清单(菜单项与 x/u 直达的判定源;label = op 英文短词)
function row_actions(r) {
  const acts = [];
  if (r.installed && r.local) acts.push({ op: "unmanage", label: "unmanage" });
  else if (r.installed && !r.local) {
    acts.push({ op: "update", label: "update" });
    acts.push({ op: "remove", label: "remove" });
  } else if (r.installable) acts.push({ op: "install", label: "install" });
  return acts;
}

// 打开版本输入弹窗(needs_version 的 install/update 先取版本)。
// e:update 恒弹(升级重询——记忆只在弹窗里预填,绝不跳过输入直发);
//    install 无记忆才弹(有记忆走 run_action 快捷直发);弹窗内 C(Shift+c)清该行记忆(换版本逃生)。
function open_version_input(r, op) {
  S.vinput = { op: op || (r.installed ? "update" : "install"), name: r.name, val: S.vinputs[r.name] || "" };
  const W = 58;
  PLUGIN.openPopup({
    layer: LAYERS.input,
    position: "center",
    width: W,
    height: 5,
    render: () =>
      PLUGIN.el(
        "col",
        build_box(S.vinput.name + " · explicit version", W, [
          { text: "source URL contains {version} placeholder — type a tag" },
          { text: "> " + S.vinput.val + "▏", style: "ui.selection" },
          { text: "type chars · Enter submit · C clear memory · Backspace delete · Esc cancel" },
        ])
      ),
    onClose: () => {
      S.vinput = null; // 引擎非按键关闭时自愈(任务 9 防抖)
    },
    onKey: (key) => {
      if (key.ctrl || key.alt) return "handled";
      const k = key.name;
      if (k === "Esc") {
        S.vinput = null;
        return "close";
      }
      if (k === "Enter") {
        if (S.busy) {
          // I4:任务进行中拒新提交——保留弹窗与已输内容(不吞输入)
          PLUGIN.echo(BUSY_MSG);
          return "handled";
        }
        const v = (S.vinput.val || "").trim();
        const { op, name } = S.vinput;
        S.vinput = null;
        if (!v) {
          PLUGIN.echo("arsenal: version empty, cancelled");
          return "close";
        }
        S.vinputs[name] = v;
        begin_task([{ op, name, version: v }]);
        return "close";
      }
      if (k === "C") {
        // C(Shift+c):清该行版本记忆并清空预填——否则该记忆会锁死后续 install 的快捷直发
        delete S.vinputs[S.vinput.name];
        S.vinput.val = "";
        return "handled";
      }
      if (k === "Backspace") {
        S.vinput.val = S.vinput.val.slice(0, -1);
        return "handled";
      }
      if (k.length === 1) {
        S.vinput.val += k;
        return "handled";
      }
      return "handled";
    },
  });
}

/// 卸载 / 取消挂接的确认弹层（从 `Enter` 动作菜单进入）。
///
/// 为什么要确认(2026-10):原实现单键即 `run_action("remove")`,手滑就卸载掉受管安装
/// (并移除运行时挂接),没有撤销。弹层里 Enter/y 确认、Esc/n 取消。
function open_remove_confirm(r) {
  const op = r.local ? "unmanage" : "remove";
  const W = 62;
  const line1 =
    op === "remove"
      ? "uninstall managed tool? (runtime attachment is removed)"
      : "stop auto-wiring this local tool? (it stays on PATH)";
  PLUGIN.openPopup({
    layer: LAYERS.confirm,
    scope: CONFIRM_SCOPE,
    position: "center",
    width: W,
    height: 4,
    render: () =>
      PLUGIN.el(
        "col",
        build_box(r.name + " · confirm", W, [
          { text: line1 },
          { text: "Enter/y confirm · Esc/n cancel", style: "ui.virtual" },
        ])
      ),
    onKey: (key) => {
      const hit = PLUGIN.keymapResolve ? PLUGIN.keymapResolve(CONFIRM_SCOPE, key) : null;
      const action = hit && hit.action;
      if (action === "cancel") return "close";
      if (action === "confirm") {
        run_action(op, r.name);
        return "close";
      }
      return "handled";
    },
  });
}

// 信息弹窗(M4:补命令路径 bin / 下载源 source / 版本需求)
function open_info(row) {
  const r = row || selected_row();
  if (!r) return;
  const lang = (r.languages || []).join(", ") || "—";
  // 状态列与信息弹窗不双份重复:版本只经 status_text 出现一次(可升级以 ▲ 字样 + 括注提示)
  const st = status_text(r);
  const status = st + (r.installed && !r.local && r.upgradable ? " (upgradable)" : "");
  const lines = [
    r.name + "  [" + r.kind + "]",
    "status: " + status,
    "languages: " + lang,
    "description: " + (r.description || "—"),
    "homepage: " + (r.homepage || "—"),
    "command: " + (r.bin || (r.installable ? "(not installed)" : "—")),
    "source: " + (r.source || "—"),
    r.needs_version ? "version: explicit tag required ({version} in source)" : r.installed ? "version: pinned by recipe" : "",
  ].filter((l) => l !== "");
  lines.push("Enter/Esc close");
  const W = 70;
  PLUGIN.openPopup({
    layer: LAYERS.info,
    scope: INFO_SCOPE,
    position: "center",
    width: W,
    height: lines.length + 2,
    render: () =>
      PLUGIN.el(
        "col",
        build_box(r.name + " · info", W, lines.map((l) => ({ text: wc_trunc(l, W - 2) })))
      ),
    onKey: (key) => {
      const hit = PLUGIN.keymapResolve ? PLUGIN.keymapResolve(INFO_SCOPE, key) : null;
      return hit && hit.action === "close" ? "close" : "handled";
    },
  });
}

// 执行单个动作(op∈unmanage/update/install/remove/info):needs_version 的安装/升级先弹版本输入
function run_action(op, name) {
  const r = row_by_name(name) || selected_row();
  if (!r) return;
  if (op === "info") return open_info(r);
  if (S.busy) {
    // I4:任务进行中拒新提交(信息查看不受限;写动作全拦)
    PLUGIN.echo(BUSY_MSG);
    return;
  }
  if (op === "install" || op === "update") {
    // e:needs_version 的 update 恒弹输入(升级重询——防记忆把换版入口锁死);install 有记忆才直发(快捷)
    if (r.needs_version && (op === "update" || !S.vinputs[r.name])) return open_version_input(r, op);
    const version = r.needs_version ? S.vinputs[r.name] : undefined;
    begin_task([{ op, name: r.name, version }]);
    return;
  }
  begin_task([{ op, name: r.name }]);
}

// 动作菜单的内容：有标记时先给批量项，再给当前行操作。
// 行操作按状态分组，保证未装/受管/本机/无源都能看到自己需要的动作。
function menu_actions(r) {
  const acts = [];
  if (S.marks.size) {
    acts.push({ op: "batch", label: "batch install/update (" + S.marks.size + ")" });
    acts.push({ op: "unmark", label: "unmark all" });
  }
  if (!r) return acts;
  if (r.installed && r.local) {
    acts.push({ op: "info", label: "info" });
    acts.push({ op: "doctor", label: "doctor" });
    acts.push({ op: "log", label: "log" });
    acts.push({ op: "copy", label: "copy path" });
    acts.push({ op: "unmanage", label: "unmanage" });
  } else if (r.installed) {
    acts.push({ op: "update", label: "update" });
    acts.push({ op: "info", label: "info" });
    if (r.needs_version) acts.push({ op: "version", label: "version…" });
    acts.push({ op: "remove", label: "remove" });
    acts.push({ op: "doctor", label: "doctor" });
    acts.push({ op: "log", label: "log" });
    acts.push({ op: "copy", label: "copy path" });
  } else if (r.installable) {
    acts.push({ op: "install", label: "install" });
    acts.push({ op: "info", label: "info" });
    if (r.needs_version) acts.push({ op: "version", label: "version…" });
    acts.push({ op: "copy", label: "copy name" });
  } else {
    acts.push({ op: "info", label: "info" });
    acts.push({ op: "copy", label: "copy name" });
  }
  acts.push({ op: "toggle_mark", label: S.marks.has(r.name) ? "unmark" : "mark" });
  return acts;
}

// 动作菜单：`Enter` 打开，交给核心列表弹层（`helix.dialog.select`）。
// 菜单内只用 j/k/Enter/Esc；不再有 i/q 等额外键。
function open_action_menu(row) {
  const r = row || selected_row();
  const acts = menu_actions(r);
  if (!acts.length) {
    PLUGIN.echo("arsenal: no row selected");
    return;
  }
  if (!PLUGIN.dialog || !PLUGIN.dialog.select) {
    PLUGIN.echo("arsenal: this build has no helix.dialog.select (action menu unavailable)");
    return;
  }
  const title =
    (S.marks.size ? S.marks.size + " marked · " : "") + (r ? r.name + " · " : "") + "actions";
  PLUGIN.dialog.select({
    title,
    width: 64, // 给 `▸ 动作 + 名字` 留够宽度，避免名字被框裁掉
    hint: "↑↓/j k move · Enter run · Esc close",
    wrap: true, // 末项按 j 回到首项
    items: acts.map((it, i) => ({ label: it.label, value: String(i) })),
    render: ({ label, cursor }) => [
      { text: cursor ? "▸ " : "  ", style: "ui.selection" },
      { text: wc_pad(wc_ell(label, 24), 24), style: cursor ? "ui.selection" : "ui.text" },
      { text: r ? r.name : "", style: "ui.virtual" },
    ],
    on_pick: (picked) => {
      const it = acts[Number(picked && picked[0])];
      if (!it) return;
      if (it.op === "batch") return batch_run();
      if (it.op === "unmark") {
        S.marks.clear();
        return;
      }
      if (it.op === "version") {
        return open_version_input(r, r.installed ? "update" : "install");
      }
      if (it.op === "remove" || it.op === "unmanage") return open_remove_confirm(r);
      if (it.op === "doctor") return open_doctor(r);
      if (it.op === "log") return open_log(r);
      if (it.op === "copy") return copy_bin(r);
      if (it.op === "toggle_mark") return toggle_mark(r);
      run_action(it.op, r.name);
    },
  });
}

// `?` 帮助：完整键位表（常用 + 高级 + 子弹窗）。
function open_help() {
  const W = 62;
  const lines = [
    "j k ↑ ↓      move",
    "g G          first / last",
    "/            search (name / lang / desc)",
    "Tab S-Tab    next / prev tab",
    "Enter        action menu",
    "i            install selected",
    "t            mark / unmark",
    "U            update all upgradable",
    "?            this help",
    "Esc          clear search / close",
    "",
    "menu        j k move · Enter run · Esc close",
    "version     type · Enter submit · C clear · Esc cancel",
    "confirm     Enter/y yes · Esc/n no",
  ];
  PLUGIN.openPopup({
    layer: LAYERS.help,
    scope: HELP_SCOPE,
    position: "center",
    width: W,
    height: lines.length + 2,
    render: () =>
      PLUGIN.el(
        "col",
        build_box(
          "arsenal · keys",
          W,
          lines.map((l) => ({ text: wc_trunc(l, W - 2) }))
        )
      ),
    onKey: (key) => {
      const hit = PLUGIN.keymapResolve ? PLUGIN.keymapResolve(HELP_SCOPE, key) : null;
      return hit && hit.action === "close" ? "close" : "handled";
    },
  });
}

// 批量:marks 集合快照 → 仅可安装项(未装+installable)install;版本用 vinputs 记忆
/// 批量提交的**纯**规划(不碰 helix / 不改 S):把标记行按「可见性 + 状态」分流。
///
/// 三条规则都是实测 bug 换来的(2026-10-17):
///  1. **只处理当前可见的行** —— 标记跨页签/搜索保留,原实现用全量 `S.rows` 过滤,
///     会把看不见的页签里的行也提交(标 3 行切到 lsp,Enter 装了 dap 的);
///  2. **已装(受管)行 → update**(原实现只装未装,批量升级根本不存在);
///  3. **needs_version 且无版本记忆 → 跳过并报告** —— 原实现照发,
///     让 server 端逐项报「配方未给固定 version」,等于 N 条错误。
///
/// 返回 `{ items, skipped: { hidden, local, noSource, needsVersion } }`;
/// `items` 直接就是 `helix.server.task` 的载荷(去掉 undefined 字段)。
function plan_batch(rows, marks, visibleNames, vinputs) {
  const items = [];
  const skipped = { hidden: [], local: [], noSource: [], needsVersion: [] };
  const seen = new Set();
  for (const name of marks) {
    if (seen.has(name)) continue;
    seen.add(name);
    const r = rows.find((x) => x.name === name);
    if (!r) continue;
    if (visibleNames && !visibleNames.has(name)) {
      skipped.hidden.push(name);
      continue;
    }
    if (r.installed && r.local) {
      skipped.local.push(name); // 本机已有:既不能装也不能卸(batch 不做 unmanage)
      continue;
    }
    if (r.installed) {
      // 受管已装 → update。needs_version 的 update **恒需显式版本**(不读记忆,防锁死换版入口)
      if (r.needs_version) {
        skipped.needsVersion.push(name);
        continue;
      }
      items.push({ op: "update", name });
      continue;
    }
    if (!r.installable) {
      skipped.noSource.push(name);
      continue;
    }
    const version = r.needs_version ? (vinputs || {})[name] : undefined;
    if (r.needs_version && !version) {
      skipped.needsVersion.push(name); // 没有记忆就不猜版本
      continue;
    }
    items.push(version ? { op: "install", name, version } : { op: "install", name });
  }
  return { items, skipped };
}

function batch_run() {
  if (S.busy) {
    // I4:守卫在清 marks 之前——拒绝时保留标记,可稍后重试
    PLUGIN.echo(BUSY_MSG);
    return;
  }
  if (!S.marks.size) {
    PLUGIN.echo("arsenal: no rows marked — press t to mark, then Enter → batch");
    return;
  }
  const visibleNames = new Set(visible(S.query).map((r) => r.name));
  const { items, skipped } = plan_batch(S.rows, S.marks, visibleNames, S.vinputs);
  const notes = [];
  if (skipped.hidden.length) notes.push(skipped.hidden.length + " hidden by tab/search");
  if (skipped.local.length) notes.push(skipped.local.length + " local (not managed)");
  if (skipped.noSource.length) notes.push(skipped.noSource.length + " without download source");
  if (skipped.needsVersion.length) notes.push(skipped.needsVersion.length + " need an explicit version (run individually)");
  if (!items.length) {
    PLUGIN.echo("arsenal: nothing batchable among marked rows" + (notes.length ? " — " + notes.join("; ") : ""));
    return;
  }
  // 快照即提交:只清**已提交**行的标记;跳过的保留(便于逐行处理/重试)
  for (const it of items) S.marks.delete(it.name);
  begin_task(items);
  if (notes.length) PLUGIN.echo("arsenal: queued " + items.length + "; skipped " + notes.join("; "));
}

// ── v2 动作 ──────────────────────────────────────────────
function open_doctor(r) {
  if (!r) return;
  try {
    if (PLUGIN.server && typeof PLUGIN.server.doctor === "function") PLUGIN.server.doctor(r.name);
    else PLUGIN.echo("arsenal: this build has no helix.server.doctor; use :server doctor " + r.name);
  } catch (e) {
    PLUGIN.echo("arsenal: doctor failed: " + (e && e.message ? e.message : e));
  }
}
function open_log(r) {
  if (!r) return;
  try {
    if (PLUGIN.server && typeof PLUGIN.server.log === "function") PLUGIN.server.log(r.name);
    else PLUGIN.echo("arsenal: this build has no helix.server.log; use :server log " + r.name);
  } catch (e) {
    PLUGIN.echo("arsenal: log failed: " + (e && e.message ? e.message : e));
  }
}
function copy_bin(r) {
  if (!r) return;
  try { PLUGIN.setRegister(r.bin || r.name); PLUGIN.echo("arsenal: copied " + (r.bin || r.name)); }
  catch (e) { PLUGIN.echo("arsenal: copy failed: " + e); }
}
function update_all() {
  const items = [];
  const skipped = [];
  for (const r of S.rows) {
    if (!(r.upgradable && r.installed && !r.local)) continue;
    // needs_version 的升级必须逐行弹版本输入；批量里没有安全默认值，跳过。
    if (r.needs_version) {
      skipped.push(r.name);
      continue;
    }
    items.push({ op: "update", name: r.name });
  }
  if (!items.length) {
    PLUGIN.echo(
      "arsenal: nothing to update" +
        (skipped.length ? " — " + skipped.length + " need an explicit version (run individually)" : ""),
    );
    return;
  }
  begin_task(items);
  if (skipped.length) {
    PLUGIN.echo(
      "arsenal: updating " + items.length + "; skipped " + skipped.length +
        " needing explicit version",
    );
  }
}
function open_arsenal() {
  // 自愈:层可能被 reload / 别的弹层替换掉 ⇒ 用 `popup_exists` 自查本地句柄是否还有效
  if (
    S.popup !== null &&
    typeof PLUGIN.popupExists === "function" &&
    !PLUGIN.popupExists(S.popup)
  ) {
    S.popup = null;
  }
  if (S.popup !== null) {
    PLUGIN.echo("arsenal: already open (Esc to close)");
    return;
  }
  if (!PLUGIN.dialog || !PLUGIN.dialog.panel) {
    PLUGIN.echo("arsenal: this build has no helix.dialog.panel (main window unavailable)");
    return;
  }
  S.query = "";
  S.sel = 0;
  S.marks.clear();
  fetch_rows();
  S.popup = PLUGIN.dialog.panel(panel_spec());
}

function toggle_arsenal() {
  // 打开失败必须可见：早先异常被吞掉 ⇒ `:arsenal` "什么都不发生"，无法诊断。
  try {
    open_arsenal();
  } catch (e) {
    PLUGIN.echo("arsenal: open failed: " + (e && e.message ? e.message : e));
    throw e;
  }
}

// ────────────────────────── 动作键（主窗） ──────────────────────────

/// 动作键（主窗）。导航 / 搜索 / Enter / Esc 已归核心弹层：
/// 这里只处理"对当前行走一个动作"的键，`cur` = 当前游标行（核心给的）。
/// 主窗只保留：Tab / ? / i(install) / t(mark) / U(update all)。
function handle_action_key(key, cur) {
  const hit = PLUGIN.keymapResolve ? PLUGIN.keymapResolve(ARSENAL_SCOPE, key) : null;
  if (!hit) return;
  if (hit.command) {
    PLUGIN.runCommand(hit.command);
    return;
  }
  const action = hit.action;
  if (action === "next-tab" || action === "prev-tab") {
    tab_step(action === "prev-tab" ? -1 : 1);
    return;
  }
  if (action === "help") return open_help();
  if (action === "install") {
    const r = cur || selected_row();
    if (!r) return;
    if (!r.installed && r.installable) return run_action("install", r.name);
    if (r.installed) {
      PLUGIN.echo("arsenal: " + r.name + " is already installed — Enter for actions");
    } else {
      PLUGIN.echo("arsenal: " + r.name + " has no download source — Enter for info");
    }
    return;
  }
  if (action === "mark") {
    toggle_mark(cur);
    return;
  }
  if (action === "update-all") return update_all();
}

// ────────────────────────── 注册(node 环境跳过) ──────────────────────────

if (typeof definePlugin === "function") {
  PLUGIN = definePlugin({
    name: "arsenal",
    deps: [],
    permissions: { process: true },
    keymapScopes: {
      [ARSENAL_SCOPE]: { keys: ARSENAL_KEYS, passthrough: [":", "C-w", "C-p"] },
      [HELP_SCOPE]: { keys: HELP_KEYS, passthrough: [":", "C-w", "C-p"] },
      [INFO_SCOPE]: { keys: INFO_KEYS, passthrough: [":", "C-w", "C-p"] },
      [CONFIRM_SCOPE]: { keys: CONFIRM_KEYS, passthrough: [":", "C-w", "C-p"] },
    },
    // v3：状态分色 + 已装优先排序 + Enter 动作菜单 + i 安装 + ? 帮助 + 去 q
    commands: {
      arsenal: {
        doc: "Open the LSP/tool manager market (tabs, /-search, Enter actions)",
        run: () => toggle_arsenal(),
      },
    },
    onUnload: () => {
      // 弹层由核心按属主回收；这里只清本地状态（在途 task 无法取消，但不再更新 UI）。
      S.popup = null;
      S.busy = null;
      S.row_busy = {};
      S.marks.clear();
    },
  });
}

if (typeof module !== "undefined" && module.exports) {
  module.exports = {
    S, KINDS, LAYERS,
    wc_len, wc_trunc, wc_ell, wc_pad,
    row_rank, sort_rows, visible, status_text, status_style, move,
    tab_step, tab_next, tab_prev, toggle_mark,
    handle_action_key, panel_spec, row_spans, header_spans,
    row_actions, menu_actions, open_action_menu, open_help,
    run_action, batch_run, plan_batch,
    open_remove_confirm, open_info, empty_list_text, open_arsenal, footer_text,
    update_all,
  };
}
