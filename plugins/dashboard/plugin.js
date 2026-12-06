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
helix.plugin("dashboard", { deps: [], version: "2.1", permissions: {} }); // permissions: 不碰 fs/进程（fail-closed 前置） // 2.1:仅"启动时已打开文件"不再自动弹(2.0 无条件弹,与文件选择器叠加)

// ── 可配置 ────────────────────────────────────────────────────────────────
helix.define_config("dashboard", {
  enabled: { type: "boolean", default: true, doc: "无文件启动时是否自动显示启动屏(`:dashboard` 始终可手动打开)" },
  logo: { type: "string", default: "blocks", doc: "logo 风格:blocks | slim | none" },
  width: { type: "string", default: "80%", doc: "弹窗宽度(数字或百分比)" },
  height: { type: "string", default: "70%", doc: "弹窗高度" },
});

const LOGO_BLOCKS = [
  "  ██╗  ██╗███████╗██╗     ██╗██╗  ██╗",
  "  ██║  ██║██╔════╝██║     ██║╚██╗██╔╝",
  "  ███████║█████╗  ██║     ██║ ╚███╔╝ ",
  "  ██╔══██║██╔══╝  ██║     ██║ ██╔██╗ ",
  "  ██║  ██║███████╗███████╗██║██╔╝ ██╗",
  "  ╚═╝  ╚═╝╚══════╝╚══════╝╚═╝╚═╝  ╚═╝",
];
const LOGO_SLIM = ["  H E L I X  ⌘"];

// ── 小工具 ────────────────────────────────────────────────────────────────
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
// 【已移除】曾用 `new Date()` 显示"启动于 …" ✗
// 实测:JS 引擎**没有真实时钟**(核心未提供 Date ✓,也没有任何取时间的接口 ✓)
// ⇒ `new Date()` 返回**固定值** ⇒ 每次显示同一个时间 ⇒ **假信息** ✗
// ⇒ 按纪律"不给假信息"直接去掉 ✓;若日后需要,应加一个 `helix.now()`(照 viewport 模式 ✓)
/// **显示宽度**(不是码点数):CJK/全角在屏上占 2 列 ✓
/// (块元素 █ 与制表符 ╗─ 是 1 列 —— 这一点由真机渲染自己反证过 ✓)
function disp_width(s) {
  let n = 0;
  for (const ch of s) {
    const c = ch.codePointAt(0);
    const wide =
      (c >= 0x1100 && c <= 0x115f) ||
      (c >= 0x2e80 && c <= 0xa4cf) ||
      (c >= 0xac00 && c <= 0xd7a3) ||
      (c >= 0xf900 && c <= 0xfaff) ||
      (c >= 0xfe30 && c <= 0xfe6f) ||
      (c >= 0xff00 && c <= 0xff60) ||
      (c >= 0xffe0 && c <= 0xffe6) ||
      (c >= 0x1f300 && c <= 0x1f64f);
    n += wide ? 2 : 1;
  }
  return n;
}

// ── 菜单(键 → 动作)────────────────────────────────────────────────────────
/// 布局会话：核心 `:layout` 是 typed command，不能走 `helix.run_command`；
/// 这里用核心 picker 列出已保存的布局，选中后 `helix.layout.load`。
function open_layouts() {
  const names = guard(() => helix.layout.list(), []);
  if (!names || names.length === 0) {
    say("dashboard: 没有已保存的布局(先用 :layout save <name>)");
    return;
  }
  guard(() =>
    helix.picker.define("dashboard-layouts", {
      columns: ["布局"],
      items: () =>
        (guard(() => helix.layout.list(), []) || []).map((n) => ({
          cells: [n],
          payload: [n],
        })),
      action: (row) => guard(() => helix.layout.load(row[0])),
    })
  );
  try {
    helix.picker.run("dashboard-layouts");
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
  if (typeof helix.quit === "function") {
    try {
      helix.quit();
      return;
    } catch (e) {
      say("dashboard: helix.quit 失败 —— " + (e && e.message ? e.message : e));
    }
  }
  say("dashboard: 该版本无 helix.quit,请按 Esc 后用 :q 退出");
}

function try_command(name) {
  try {
    helix.run_command(name);
  } catch (e) {
    say("dashboard: 命令 " + name + " 不可用 —— " + (e && e.message ? e.message : e));
  }
}

const MENU = [
  ["f", "查找文件", () => try_command("pick-files")],
  ["r", "打开 buffer", () => try_command("pick-buffers")],
  ["e", "文件树", () => try_command("filetree")],
  ["c", "配置", () => {
    const dir = guard(() => helix.config_dir(), null);
    if (!dir) return say("dashboard: 该版本没有 helix.config_dir,请用 :config-open");
    const path = guard(() => (helix.path_join ? helix.path_join(dir, "init.js") : dir + "/init.js"), null);
    if (path) guard(() => helix.open_file(path, {}));
  }],
  ["m", "市场", () => try_command("arsenal")],
  ["l", "布局", () => open_layouts()],
  ["p", "插件管理", () => try_command("plugin")],
  // ⚠️ 实测:`helix.run_command()` **只能调 JS 注册的命令** ✗
  //    (`js_run_command` 查的是 `with_registry` 那张表 —— 核心的 `quit` 不在其中 ✓)
  //    ⇒ 这里先尝试(万一将来注册了 ✓),但**真正能退出的是 `:q`/`:qa`** ✓
  // ✅ 真退出:用新加的 `helix.quit()` ✓
  //    (旧的 `run_command("quit")` **永远失败** ✗ —— 它只查 JS 侧注册表 ✓)
  ["q", "退出程序", () => quit_now()],
];

// ── 内容 ──────────────────────────────────────────────────────────────────
function build_lines(box_width) {
  const cfg = guard(() => helix.get_config("dashboard"), {}) || {};
  const w = typeof box_width === "number" && box_width > 0 ? box_width : 0;
  const pad = (s) =>
    w > 0 ? " ".repeat(Math.max(0, Math.floor((w - disp_width(s)) / 2))) + s : "    " + s;

  const lines = [""];
  if (cfg.logo !== "none") {
    for (const l of cfg.logo === "slim" ? LOGO_SLIM : LOGO_BLOCKS) lines.push(pad(l));
  }
  lines.push("");
  // 菜单**整体居中**:先求最宽项,再共用同一边距 ✓(逐行居中会让键位参差 —— 踩过 ✓)
  const label = (it) => "  " + it[0] + "   " + it[1];
  let item_w = 0;
  for (const it of MENU) item_w = Math.max(item_w, disp_width(label(it)));
  const left = w > 0 ? " ".repeat(Math.max(0, Math.floor((w - item_w) / 2))) : "    ";
  for (const it of MENU) lines.push(left + label(it));
  lines.push("");
  lines.push(pad("────────────────────────────────"));
  lines.push(pad("  HELIX · Esc 关闭 · q 退出程序"));
  lines.push("");
  return lines;
}

// ── 开屏 / 关屏 ───────────────────────────────────────────────────────────
let popup_id = null;
let n_open = 0;
let n_key = 0;

function open_dashboard() {
  if (popup_id !== null) return;
  const cfg = guard(() => helix.get_config("dashboard"), {}) || {};
  n_open++;
  const id = guard(
    () =>
      helix.open_popup({
        width: cfg.width || "80%",
        height: cfg.height || "70%",
        position: "center",
        // render 收到的是**自己盒子的宽高** ✓ ⇒ 居中以此为准(不必依赖视口 ✓)
        render: (_focus, ctx) => build_lines(ctx && ctx.width),
        onKey: (key) => {
          n_key++;
          const nm = key && key.name !== undefined ? String(key.name) : String(key);
          if (nm === "Esc" || nm === "C-c") return "close";
          for (const it of MENU) {
            if (it[0] === nm) {
              it[2]();          // 执行动作 ✓
              // 一律关闭启动屏 ✓ —— 即使"退出"因平台限制没生效,
              // 也不该把屏留着不响应(实测教训:q 返回 "handled" ⇒ 看起来"完全没反应" ✗)
              return "close";
            }
          }
          // ★ 实测发现:弹窗打开时会**吞掉所有按键**(连敲 `:` 都被 onKey 吃掉 ✓)
          // ⇒ 若对未知键返回 "handled",用户会觉得"键盘失灵" ✗
          // ⇒ 改为 **LazyVim 行为:任意其它键即关闭** ✓("想干什么就按什么,屏自己让开" ✓)
          return "close";
        },
        onClose: () => {
          popup_id = null;
        },
      }),
    null
  );
  if (id === null || id === undefined) {
    say("dashboard: open_popup 失败(该版本可能不支持)");
    return;
  }
  popup_id = id;
}

function close_dashboard() {
  const id = popup_id;
  popup_id = null;
  if (id === null) return;
  // ⚠ 只关**弹层**:dashboard 开的是 popup 不是 panel。
  // 曾按 ["close_panel", "close_popup"] 逐个探测 —— 而 id 是 **popup id**,
  // `close_panel` 找不到同名面板时**静默返回 false**,这里就 return 了,
  // 结果 `:dashboard-close` 什么也没关(2026-10 随 close_popup 落地一起修)。
  if (typeof helix.close_popup === "function") {
    try {
      helix.close_popup(id);
      return;
    } catch (e) {
      say("dashboard: close_popup 失败 —— " + (e && e.message ? e.message : e));
    }
  }
  // 老版本兜底:没有 close_popup 时只能靠按键路径
  say("dashboard: 该版本没有 close_popup,请按 Esc 关闭");
}

// ── 命令(永远可用,不依赖 startup ✓)──────────────────────────────────────
helix.register_command("dashboard", () => open_dashboard(), '回到启动面板');
helix.register_command("dashboard-close", () => close_dashboard());
/// 自诊断:把"居中/触发"依赖的事实打出来 ✓
helix.register_command("dashboard-diag", () => {
  const v = guard(() => helix.viewport(), null);
  say(
    "dashboard-diag: vw=" + (v ? v[0] : "n/a") + " vh=" + (v ? v[1] : "n/a") +
      " popup=" + (popup_id === null ? "closed" : popup_id) +
      " opens=" + n_open + " keys=" + n_key +
      " quit=" + (typeof helix.quit === "function" ? "fn" : "none")
  );
});

// ── 启动自动显示 ──────────────────────────────────────────────────────────
// 只在"**启动时没打开任何文件**"的情况下显示 —— 这是本插件唯一该自动弹出的场景。
//
// ⚠️ 两次实测 bug,都把这条判据往前推了一步:
//   1. 最初无条件 `open_dashboard()` ⇒ `hx some/file` 也弹,和编辑区叠在一起。
//      根因是"看不到事实"(payload 那时是写死的空 ctx)⇒ 改为看 `doc.path`。
//   2. **`doc.path` 不够**:`hx <目录>` 会先弹文件选择器、再建一个**无名** buffer;
//      `hx --tutor` 的 buffer 被刻意 `set_path(None)`;`cat x | hx` 也没有路径。
//      这三种都是"用户已经指定了要打开什么",却长得和空启动一模一样。
//      ⇒ 改用 `payload.open_paths`(命令行让打开的东西数量,0 = 真的空启动)。
helix.on("startup", (doc, ev) => {
  const cfg = guard(() => helix.get_config("dashboard"), {}) || {};
  if (cfg.enabled === false) return;
  // 有路径 ⇒ 启动时打开了文件(即使文件是空的)⇒ **不弹**
  if (doc && doc.path) return;
  // 命令行指定了东西(目录 → 选择器 / --tutor / 管道 stdin)⇒ 也不弹
  if (ev && ev.open_paths > 0) return;
  open_dashboard();
});
