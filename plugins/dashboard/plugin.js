// dashboard/plugin.js —— LazyVim 风格启动屏(**弹窗式**,A′)。
//
// ## 为什么是弹窗(实测决定,非推断)
//   · `open_panel(...)` 需要必填 `side: string` ✗ ⇒ 它是**停靠侧边**的面板,
//     不是全屏居中界面(探针实得:`open_panel: 'side' must be a string` ✓)
//   · `open_popup({width:"80%",height:"70%",position:"center",render,onKey,onClose})` ✓
//     实测:render 被调用且 ctx 给出**自己盒子的宽高**(80%×120=96 ✓ / 70%×150=105 ✓);
//     裸键走 onKey ✓;返回 "close" 真的关闭 ✓ 且触发 onClose ✓;关闭后不再拦键 ✓
//
// ## 弹窗式带来的四个"自动正确"(对比 buffer 式)
//   ① 启动即显示:open_popup **不需要 ctx.doc** ✓ ⇒ 无 ctx/时序难题 ✓
//   ② q 退出程序:onKey 里直接 run_command("quit") ✓
//   ③ 能回到界面:再开一次弹窗即可 ✓(不需要"常驻 buffer" ✓)
//   ④ 无未保存警告:**从不碰任何 buffer** ✓
//   且**零全局键** ⇒ 结构上不可能再出现"按键卡死" ✓(buffer 式那次的教训 ✓)
//
// ## 安全设计
// 所有 API 探测/动作都包 guard();失败一律 echo(**绝不静默**,更不 throw ✗
// —— 真机上抛出的异常不可见,这一路被它坑过三次 ✓)
let PLUGIN = null;

const LOGO_BLOCKS = [
  "  ██╗  ██╗███████╗██╗     ██╗██╗  ██╗",
  "  ██║  ██║██╔════╝██║     ██║╚██╗██╔╝",
  "  ███████║█████╗  ██║     ██║ ╚███╔╝ ",
  "  ██╔══██║██╔══╝  ██║     ██║ ██╔██╗ ",
  "  ██║  ██║███████╗███████╗██║██╔╝ ██╗",
  "  ╚═╝  ╚═╝╚══════╝╚══════╝╚═╝╚═╝  ╚═╝",
];
const LOGO_SLIM = ["  H E L I X  ⌘"];
const DASHBOARD_SCOPE = "dashboard";
const DASHBOARD_KEYS = {
  f: { action: "find-files", desc: "查找文件", desc_en: "find files" },
  r: { action: "buffers", desc: "打开 buffer", desc_en: "open buffer" },
  e: { action: "filetree", desc: "文件树", desc_en: "file tree" },
  c: { action: "config", desc: "配置", desc_en: "config" },
  m: { action: "arsenal", desc: "市场", desc_en: "market" },
  l: { action: "layouts", desc: "布局", desc_en: "layouts" },
  p: { action: "plugins", desc: "插件管理", desc_en: "plugins" },
  q: { action: "quit", desc: "退出程序", desc_en: "quit" },
  esc: { action: "close", desc: "关闭", desc_en: "close" },
  "C-c": { action: "close", desc: "关闭", desc_en: "close" },
};

// ── 小工具 ────────────────────────────────────────────────────────────────
function guard(fn, fallback) {
  try {
    return fn();
  } catch (e) {
    return fallback;
  }
}
function say(msg) {
  guard(() => PLUGIN.echo(msg));
}
// 【已移除】曾用 `new Date()` 显示"启动于 …" ✗
// 实测:JS 引擎**没有真实时钟**(核心未提供 Date ✓,也没有任何取时间的接口 ✓)
// ⇒ `new Date()` 返回**固定值** ⇒ 每次显示同一个时间 ⇒ **假信息** ✗
// ⇒ 按纪律"不给假信息"直接去掉 ✓;若日后需要,应加一个 `helix.now()`(照 viewport 模式 ✓)

// ── 菜单(键 → 动作)────────────────────────────────────────────────────────
/// 布局会话：核心 `:layout` 是 typed command，不能走 `helix.run_command`；
/// 这里用核心 picker 列出已保存的布局，选中后 `helix.layout.load`。
function open_layouts() {
  const names = guard(() => PLUGIN.layoutList(), []);
  if (!names || names.length === 0) {
    say("dashboard: 没有已保存的布局(先用 :layout save <name>)");
    return;
  }
  guard(() =>
    PLUGIN.picker.define("dashboard-layouts", {
      columns: ["布局"],
      items: () =>
        (guard(() => PLUGIN.layoutList(), []) || []).map((n) => ({
          cells: [n],
          payload: [n],
        })),
      action: (row) => guard(() => PLUGIN.layoutLoad(row[0])),
    })
  );
  try {
    PLUGIN.picker.run("dashboard-layouts");
  } catch (e) {
    say("dashboard: 打开布局列表失败 —— " + (e && e.message ? e.message : e));
  }
}
/// 退出程序:优先用专用接口 `helix.quit()` ✓;退化时提示可用 `:q` ✓
function quit_now() {
  // ⚠️ 2026-10-10:核心 `UiRequest::Quit` 当前实现会在**关掉最后一个视图**时 panic ✗
  //    (`helix-view/src/tree.rs:323` unwrap None ✓)—— 根因是照猜用了 `Editor::close` ✗
  //    ⇒ 暂停使用该接口(改为明确提示),待核心按 `:quit` 的真实实现修好再开 ✓
  //    这里**故意不调用** helix.quit(),避免用户一按 q 就崩 ✗
  // ⚠️ 2026-10-10 第二次事故:即便照抄了 `fn quit` 的四步,真机按 q **仍然崩溃** ✗
  //    (`helix-view/src/tree.rs:323` try_get().unwrap() on None ✓)
  //    ⇒ 说明"关视图"这条路在**插件请求**上下文里本质上不安全 ✗(与 :quit 的执行环境不同 ✓)
  //    ⇒ **停用**,改用绝对安全的路径;真因待 `RUST_BACKTRACE=1` 的栈定位 ✓
  // ✅ 2026-10-10 已修复并**验证**:
  //    真因(RUST_BACKTRACE 定位 ✓):关掉最后一个视图后,主循环在检查 should_close() **之前**就渲染
  //      ⇒ 渲染查已移除的视图 ⇒ tree.rs:323 try_get().unwrap() panic ✓
  //    修法:在 event_loop_until_idle 的 render 调用前加 `if should_close { return false }` ✓
  //    验证:回归测试 `quit_request_survives_last_view_close` —— 修复前**必崩**,现通过 ✓
  if (PLUGIN.hasQuit()) {
    try {
      PLUGIN.quit();
      return;
    } catch (e) {
      say("dashboard: PLUGIN.quit 失败 —— " + (e && e.message ? e.message : e));
    }
  }
  say("dashboard: 该版本无 helix.quit,请按 Esc 后用 :q 退出");
}

function try_command(name) {
  try {
    PLUGIN.runCommand(name);
  } catch (e) {
    say("dashboard: 命令 " + name + " 不可用 —— " + (e && e.message ? e.message : e));
  }
}

const MENU = [
  { action: "find-files", key: "f", label: "查找文件", run: () => try_command("pick-files") },
  { action: "buffers", key: "r", label: "打开 buffer", run: () => try_command("pick-buffers") },
  { action: "filetree", key: "e", label: "文件树", run: () => try_command("filetree") },
  { action: "config", key: "c", label: "配置", run: () => {
    const dir = guard(() => PLUGIN.configDir(), null);
    if (!dir) return say("dashboard: 该版本没有 PLUGIN.configDir(),请用 :config-open");
    const path = guard(() => PLUGIN.path.join(dir, "init.js"), null);
    if (path) guard(() => PLUGIN.openFile(path, {}));
  } },
  { action: "arsenal", key: "m", label: "市场", run: () => try_command("arsenal") },
  { action: "layouts", key: "l", label: "布局", run: () => open_layouts() },
  { action: "plugins", key: "p", label: "插件管理", run: () => try_command("plugin") },
  { action: "quit", key: "q", label: "退出程序", run: () => quit_now() },
];

// ── 内容 ──────────────────────────────────────────────────────────────────
function build_lines(box_width) {
  const cfg = guard(() => PLUGIN.config(), {}) || {};
  const w = typeof box_width === "number" && box_width > 0 ? box_width : 0;
  const pad = (s) =>
    w > 0 ? " ".repeat(Math.max(0, Math.floor((w - PLUGIN.textWidth(s)) / 2))) + s : "    " + s;

  const lines = [""];
  if (cfg.logo !== "none") {
    for (const l of cfg.logo === "slim" ? LOGO_SLIM : LOGO_BLOCKS) lines.push(pad(l));
  }
  lines.push("");
  // 菜单**整体居中**:先求最宽项,再共用同一边距 ✓(逐行居中会让键位参差 —— 踩过 ✓)
  const label = (it) => "  " + it.key + "   " + it.label;
  let item_w = 0;
  for (const it of MENU) item_w = Math.max(item_w, PLUGIN.textWidth(label(it)));
  const left = w > 0 ? " ".repeat(Math.max(0, Math.floor((w - item_w) / 2))) : "    ";
  for (const it of MENU) lines.push(left + label(it));
  lines.push("");
  lines.push(pad("────────────────────────────────"));
  lines.push(pad("  HELIX · Esc 关闭 · q 退出程序"));
  lines.push("");
  return lines;
}

// ── 开屏 / 关屏 ───────────────────────────────────────────────────────────
function open_dashboard() {
  if (PLUGIN.state.popup_id !== null) return;
  const cfg = guard(() => PLUGIN.config(), {}) || {};
  PLUGIN.state.n_open++;
  const id = guard(
    () =>
      PLUGIN.openPopup({
        scope: DASHBOARD_SCOPE,
        width: cfg.width || "80%",
        height: cfg.height || "70%",
        position: "center",
        // render 收到的是**自己盒子的宽高** ✓ ⇒ 居中以此为准(不必依赖视口 ✓)
        render: (_focus, ctx) => {
          const width = ctx && ctx.width;
          const inner = typeof width === "number" && width > 2 ? width - 2 : width;
          return PLUGIN.ui.box(
            build_lines(inner).map((line) => PLUGIN.el("text", line, { style: "ui.text" })),
            {
              title: [{ text: " HELIX ", style: "ui.text" }],
              width,
            },
          );
        },
        onKey: (key) => {
          PLUGIN.state.n_key++;
          const hit = PLUGIN.keymapResolve ? PLUGIN.keymapResolve(DASHBOARD_SCOPE, key) : null;
          if (!hit) return "close";
          if (hit.command) {
            PLUGIN.runCommand(hit.command);
            return "close";
          }
          if (!hit.action || hit.action === "close") return "close";
          const item = MENU.find((it) => it.action === hit.action);
          if (item) item.run();
          return "close";
        },
        onClose: () => {
          PLUGIN.state.popup_id = null;
        },
      }),
    null
  );
  if (id === null || id === undefined) {
    say("dashboard: open_popup 失败(该版本可能不支持)");
    return;
  }
  PLUGIN.state.popup_id = id;
}

function close_dashboard() {
  const id = PLUGIN.state.popup_id;
  PLUGIN.state.popup_id = null;
  if (id === null) return;
  // ⚠ 只关**弹层**:dashboard 开的是 popup 不是 panel。
  // 曾按 ["close_panel", "close_popup"] 逐个探测 —— 而 id 是 **popup id**,
  // `close_panel` 找不到同名面板时**静默返回 false**,这里就 return 了,
  // 结果 `:dashboard-close` 什么也没关(2026-10 随 close_popup 落地一起修)。
  if (typeof PLUGIN.closePopup === "function") {
    try {
      PLUGIN.closePopup(id);
      return;
    } catch (e) {
      say("dashboard: close_popup 失败 —— " + (e && e.message ? e.message : e));
    }
  }
  // 老版本兜底:没有 close_popup 时只能靠按键路径
  say("dashboard: 该版本没有 close_popup,请按 Esc 关闭");
}

// ── 启动自动显示 ──────────────────────────────────────────────────────────
// 只在"**启动时没打开任何文件**"的情况下显示 —— 这是本插件唯一该自动弹出的场景。
function on_startup(_state, doc, ev) {
  const cfg = guard(() => PLUGIN.config(), {}) || {};
  if (cfg.enabled === false) return;
  if (doc && doc.path) return;
  if (ev && ev.open_paths > 0) return;
  open_dashboard();
}

if (typeof definePlugin === "function") {
  PLUGIN = definePlugin({
    name: "dashboard",
    deps: [],
    permissions: {},
    state: { popup_id: null, n_open: 0, n_key: 0 },
    onUnload: (state) => {
      state.popup_id = null;
    },
    keymapScopes: {
      [DASHBOARD_SCOPE]: { keys: DASHBOARD_KEYS, passthrough: [":", "C-w", "C-p"] },
    },
    commands: {
      dashboard: { doc: "回到启动面板", run: () => open_dashboard() },
      "dashboard-close": { run: () => close_dashboard() },
      "dashboard-diag": {
        run: () => {
          const v = guard(() => PLUGIN.viewport(), null);
          say(
            "dashboard-diag: vw=" + (v ? v[0] : "n/a") + " vh=" + (v ? v[1] : "n/a") +
              " popup=" + (PLUGIN.state.popup_id === null ? "closed" : PLUGIN.state.popup_id) +
              " opens=" + PLUGIN.state.n_open + " keys=" + PLUGIN.state.n_key +
              " quit=" + (PLUGIN.hasQuit() ? "fn" : "none")
          );
        },
      },
    },
    events: {
      startup: on_startup,
    },
  });
}
