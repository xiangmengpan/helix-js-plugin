// terminal.js — 终端管理器（lazyvim 风格）：浮动 toggle、分屏、列表、按 id 关闭
// 依赖清单：无（独立功能）
let PLUGIN = null;
// 依赖 Rust 增强：浮动终端层（set_terminal_mode "floating"）、C-\ 模式穿透、
// 滚动缓冲查看、term_list/term_close、宽字符。Unix pty（Windows 不可用）。
// 交互：
//   - 终端内 C-\ → 终端 normal 模式（j/k/gg/G/PageUp/PageDown 滚动缓冲；i/a/Esc 回输入）
//   - 终端 normal 模式再 C-\ → 收起浮窗回编辑器（若浮动）
//   - 终端 insert 模式 Esc → 关闭终端

// 插件配置(方案 C):config.toml [plugins.terminal]
// 注意 `shell` 与核心 `[editor] shell` **不是一回事**:后者是 `:sh`/管道用的数组,
// 这里是终端的单个可执行名(留空 ⇒ 读 `$SHELL`,再回退 bash)。
const SETTINGS = {
  shell: { type: "string", default: "", doc: "终端用的 shell 可执行名;留空 = 读 $SHELL,再回退 bash" },
  float_size: { type: "number", default: 10, doc: ":term 浮动终端的初始高度(行,>0)" },
  vterm_size: { type: "number", default: 40, doc: ":vterm 右侧分屏的宽度(列,>0)" },
  hterm_size: { type: "number", default: 15, doc: ":hterm 底部分屏的高度(行,>0)" },
};
// 取值一律**现取**(不在顶层缓存对象):`:config-reload` 只重建配置缓存、不重跑插件脚本,
// 缓存下来的旧对象会让改配置"没反应"。filetree 那种 `const CFG = ...` 是同一个坑的旧写法。
//
// 尺寸兜底:0/负数/非数字一律回到默认(没人想要 0 行的终端)
const size_of = (v, dflt) => (typeof v === "number" && v > 0 ? Math.floor(v) : dflt);

// ============================ 状态 ============================

let floatId = null;        // 浮动单例终端的 view_id（toggle 用）
let lastId = null;         // 最近打开的终端（term-close 默认目标）

// 用 const 箭头函数而非 function 声明：boa 0.21 下 function 声明与 let 绑定同作用域
// 时闭包槽位会错乱（第二次调用读到的 shell 是 floatId 的数字值 → "not a callable function"）
const shell = () => {
  // ① 显式配置优先（[plugins.terminal] shell）
  const cfg = (PLUGIN.config() || {}).shell;
  if (typeof cfg === "string" && cfg.trim()) return cfg.trim();
  // ② 否则读环境变量（每次现取，`:cd`/改环境后仍正确）
  try {
    const s = PLUGIN.process.run("echo ${SHELL:-bash}").trim();
    return s || "bash";
  } catch (e) {
    return "cmd";
  }
};

// ============================ 命令 ============================

/// 统一开终端：记录 id，并在 **pty 退出**时清掉本地句柄（不再等下一次 buffer-open 轮询）。
function open_term(opts, as_float) {
  let id = null;
  const on_exit = () => {
    if (floatId === id) floatId = null;
    if (lastId === id) lastId = null;
  };
  id = PLUGIN.openTerminal({ ...opts, onExit: on_exit });
  if (as_float) floatId = id;
  else lastId = id;
  return id;
}

// 浮动终端 toggle：开 → 复用单例浮窗；再开 → 关闭
function cmd_term() {
  if (floatId !== null && PLUGIN.termList().some((t) => t.view_id === floatId)) {
    PLUGIN.termClose(floatId);
    floatId = null;
    return;
  }
  const id = open_term(
    {
      cmd: shell(),
      side: "bottom",
      size: size_of((PLUGIN.config() || {}).float_size, 10),
    },
    true
  );
  PLUGIN.setTerminalMode(id, "floating");
}

// 分屏终端：vterm 右侧 / hterm 底部
function cmd_vterm() {
  open_term({
    cmd: shell(),
    side: "right",
    size: size_of((PLUGIN.config() || {}).vterm_size, 40),
  });
}
function cmd_hterm() {
  open_term({
    cmd: shell(),
    side: "bottom",
    size: size_of((PLUGIN.config() || {}).hterm_size, 15),
  });
}

// 整宽/整高的分屏终端：在**整个区域**上切一刀（不是切当前窗口）。
// `ed1|ed2` 之上再按 `:hterm-root` ⇒ 终端横跨整宽贴在底边（zellij/tmux 里要 split -f）。
// 想一键化就在 plugins/init.js 里绑：helix.map("normal", "space-t", "hterm-root")
function cmd_hterm_root() {
  open_term({
    cmd: shell(),
    side: "bottom",
    size: size_of((PLUGIN.config() || {}).hterm_size, 15),
    at: "root",
  });
}
function cmd_vterm_root() {
  open_term({
    cmd: shell(),
    side: "right",
    size: size_of((PLUGIN.config() || {}).vterm_size, 40),
    at: "root",
  });
}

// 列出所有终端（view_id + cmd）
function cmd_term_list() {
  const terms = PLUGIN.termList();
  PLUGIN.echo(
    terms.length
      ? terms.map((t) => "[" + t.view_id + "] " + t.cmd).join("  ")
      : "无终端"
  );
}

// 关闭终端：默认最近打开的；传参不可用（插件命令无参）——用浮动单例或最近
function cmd_term_close() {
  const terms = PLUGIN.termList();
  const target =
    lastId !== null && terms.some((t) => t.view_id === lastId)
      ? lastId
      : terms.length
        ? terms[terms.length - 1].view_id
        : null;
  if (target !== null) {
    PLUGIN.termClose(target);
    if (floatId === target) floatId = null;
    if (lastId === target) lastId = null;
  } else {
    PLUGIN.echo("无终端");
  }
}

// 持久化保存终端内容（scrollback + 屏幕）到文件：默认
// ~/.cache/helix/term-<view_id>.log；终端内 normal 模式 y 可复制可视区到剪贴板
function cmd_term_save() {
  const terms = PLUGIN.termList();
  const t =
    (lastId !== null && terms.find((x) => x.view_id === lastId)) ||
    terms.find((x) => x.view_id === floatId) ||
    terms[terms.length - 1];
  if (!t) {
    PLUGIN.echo("无终端");
    return;
  }
  PLUGIN.termSave(t.view_id);
}

if (typeof definePlugin === "function") {
  PLUGIN = definePlugin({
    name: "terminal",
    deps: [],
    permissions: { process: true },
    settings: SETTINGS,
    contentProviders: [
      { id: "terminal", title: "终端", kind: "terminal", default_key: "t", command: "hterm" },
    ],
    commands: {
      "term": { doc: "底部打开终端", run: cmd_term },
      "vterm": { doc: "右侧竖分屏开终端", run: cmd_vterm },
      "hterm": { doc: "下侧横分屏开终端", run: cmd_hterm },
      "hterm-root": { doc: "底部整宽开终端(跨整个区域)", run: cmd_hterm_root },
      "vterm-root": { doc: "右侧整高开终端(跨整个区域)", run: cmd_vterm_root },
      "term-list": { doc: "列出所有终端", run: cmd_term_list },
      "term-close": { doc: "关掉当前终端", run: cmd_term_close },
      "term-save": { doc: "把终端缓冲存成文件", run: cmd_term_save }
    },
    events: {
      // 终端退出（pty 进程结束）→ 清理浮动单例引用
      "buffer-open": () => {
        if (floatId !== null && !PLUGIN.termList().some((t) => t.view_id === floatId)) {
          floatId = null;
        }
      },
    },
    onUnload: () => {
      const ids = new Set([floatId, lastId].filter((x) => x !== null));
      for (const id of ids) {
        try {
          if (PLUGIN.termList().some((t) => t.view_id === id)) PLUGIN.termClose(id);
        } catch (e) {
          /* 旧版本没有 term_list ⇒ 无法安全关闭，交给核心回收 */
        }
      }
      floatId = null;
      lastId = null;
    },
  });
}
