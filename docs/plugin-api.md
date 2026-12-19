# Helix JS 插件系统:总览、API 参考与索引

> **Breaking change（契约 v2）**：插件 manifest 必须为 `schema_version: 2`，入口使用 `definePlugin(spec)` 声明式 SDK；v1 manifest / 协议帧不再兼容。旧 `helix.*` 注册写法与 v2 SDK 的替换表、manifest 升级步骤见 [`plugin-migration-v2.md`](plugin-migration-v2.md)。内置插件经协议运行时（`inprocess` 传输）加载，第三方插件默认 `process`；声明式 SDK 与契约消息是新的插件作者入口。
>
> 本文档描述 helix 魔改版的 JavaScript 插件系统(`helix-js` crate,boa 引擎)。插件为 `.js` 文件。
> 所有 API 通过全局 `helix` 对象暴露。**本文是唯一权威文档：总览、各域详细说明（签名/示例/优缺点）、能力模型与速查索引都在这里。**

## 目录

- [1. 架构与执行模型](#1-架构与执行模型)
- [2. API 索引(按域)](#2-api-索引按域)
- [3. 综合示例:文件树面板](#3-综合示例文件树面板)
- [4. API 详细参考](#4-api-详细参考)
- [5. 已知限制](#5-已知限制)
- [6. API 速查索引](#6-api-速查索引)

---

## 1. 架构与执行模型

理解执行模型是正确使用插件的前提:

```
┌─ 主线程(唯一 JS 线程)───────────────────────────────┐
│  boa Context(!Send,全部 JS 状态/回调都在这)          │
│  · 命令、事件、render、onKey 都在主线程同步执行        │
│  · 队列:UI_REQUESTS(渲染/布局请求,命令边界 drain)    │
│  · 队列:MESSAGES(echo 消息,状态栏刷新)               │
├─ worker 线程(std::thread,无 JS)─────────────────────┤
│  · 进程执行(run_async / spawn / pty)→ TermEvent      │
│  · 异步 fs(read_file_async 等)→ AsyncEvent           │
│  · 结果经 mpsc 通道送回主线程,drain 后 resolve 到回调  │
└──────────────────────────────────────────────────────┘
```

- **JS 永远只在主线程跑**(boa 的 `Context` 是 `!Send`),所以 JS 侧无并发问题。
- **耗时操作必须用异步 API**(`run_async` / `spawn` / `*_async`),它们在 worker 线程执行,promise 恢复(`.then`/`.catch`)回到主线程事件循环。
- **`helix.run`(同步)会阻塞编辑器主线程**——仅作为显式同步调试后门保留；新代码/耗时命令优先用 `helix.run_async` / `helix.spawn`（异步效果经 runtime 执行并回灌事件；阶段 5 进程化后进一步收紧或移除）。
- 弹窗/面板/终端现在是**布局树叶子**(面板和终端会真实收缩编辑器布局,不再只是覆盖层)。
- 渲染模型:JS `render` 回调每次重绘全量返回内容 → 布局引擎拍平成 `StyledLine`(多 span)→ 脏格 diff 只写变化的格。

---

## 2. API 索引(按域)

### 与 `init.js` / `config.toml` 的分工(先看这条)

用户配置的主入口是 `~/.config/helix/init.js`：启动期用 `helix.setup({...})` 声明数据，
运行期用 `helix.map` / `helix.set_theme` 等覆盖。**`init.js` 存在时不再读取 `config.toml`**；
没有 `init.js` 时才走 legacy `config.toml` 兼容路径。

同一件事可能两处都能配(键位、主题),规则是**后发生者生效**:JS 运行期 > 启动期 setup;
但 `editor.*`(无 JS 写入口)、`setup.plugins.<name>`(插件配置数据通道)、`setup.theme`
初值(首帧要用)是"只有一条路"。表格、`:config-reload` 与 `:plugin-reload` 各自管什么、
以及"改键位要重启"这类坑,见 [`config-precedence.md`](config-precedence.md)。

### 进程内模糊匹配

`helix.fuzzy.session(items)` / `run(id, query, opts?)` / `drop(id)` —— nucleo，与核心 picker 同一套。
**会话式**：条目只搬一次。5000 行从 7.1ms/按键降到 2.0ms（2026-10-21 横评）；
一次性 `filter(query, items)` 那种形状反而更慢（11.0ms，搬运成本 > 打分）。

→ 详细见 §4.17

### 加载 / 命令 / 消息 / 键位

`helix.load(name)`(缓存加载)、`helix.export(obj)`(导出)、`helix.lazy(name, ...commands)`(懒加载桩)、`helix.run_command(name, ctx?)`、`helix.register_command(name, fn, doc?)`(一个命令 = 一次撤销)、`helix.echo(text)`、`helix.log([level,] msg)`(插件日志,见下)、`helix.map(mode, key, command|fn)`。

- 优点:init.js 单一入口;懒加载减启动开销;命令原子应用;键位支持多键序列/回调。
- 局限:跨插件状态只能走 `helix.*` API;boa 嵌套 eval 污染(依赖必须用 `helix.plugin` deps);键位重启失效。

→ 详细见 §4.1

### 插件日志（`helix.log` + `:js-log`）

`helix.log(msg)` / `helix.log(level, msg)`，`level` ∈ `error|warn|info|debug`（认不出按 `info`，**不静默丢**）。
条目自动带插件名，进**内存环缓冲（最近 500 条）**并转发到 `log` crate（即 `~/.cache/helix/helix.log`）。

| 查看 | `:js-log [level]`（核心命令：**不依赖任何插件** —— 插件坏了才最需要看日志）· `level` ∈ `error\|warn\|info\|debug`，语义是"**至少**这么严重"（`:js-log warn` = warn + error），省略 = 全部；认不出的级别**报错**（不静默退化）· `:js-log-clear` 清空 · `:log-open` 看完整 helix.log |
| 自动收录 | 插件命令抛异常、`helix.on(...)` 处理器失败、picker 行宽/reject、`onUnload` 失败、cursor/edit/decoration 应用失败、layout-change 派发失败 —— 这些**同时**仍会进状态栏 |

- 为什么要有它：状态栏是**单槽**（`editor.status_msg = Some(..)`，下一条消息直接盖掉）⇒ 插件错误
  事后无从查起；而 `helix-js` 刻意不依赖 `log` crate，所以插件错误以前**从不落盘**。
- 局限：缓冲只写不读（没有「读日志」的 JS API）；时间戳是 UTC（不引时区依赖）。

→ 详细见 §4.18

### 插件配置

`helix.define_config(name, {key: {type, default, doc, startup?}})`(脚本加载时声明)、`helix.get_config(name, { withSource? })`(默认值 + 用户 `setup.plugins.<name>` 覆盖,只读;`withSource: true` 时每键返回 `{ value, source }`,source 为 `"default"|"setup"|"runtime"`)、`helix.get_config_docs(name)`(键/类型/默认值/说明/startup,自建设置面板用)、`helix.settings()`(统一设置注册表:编辑器选项 + 插件配置的 schema/默认值/来源/startup,只读)。类型只有 `boolean`/`number`/`string`/`enum`/`array`(`array` 可带 `items: "boolean"|"number"|"string"` 逐元素校验,第几项/实际类型会进错误串);写错回退默认值并报错,**拼错的键也报错**(不静默)。

- 优点:声明式 + 类型校验;插件 load / reload / 懒加载后自动重建(装完插件不会读到 null);用户覆盖走 `init.js` 的 `setup.plugins`（legacy 为 `config.toml`），不用改插件。
- 局限:只支持标量(无嵌套对象/数组);只读、无写入 API(改了走 `:config-reload`);`setup.plugins`（legacy `[plugins]`）顶层键暂无读取入口。

→ 详细见 §4.6

### 文档编辑与选区

命令 `ctx` = 只读快照 + 编辑队列(`ctx.doc.insert/replace/delete`,0-based,越界 clamp,一次命令一次撤销);`helix.begin_edit()/end_edit()`(批量事务,async 跨 await 用);`helix.by_path(path)`(跨 buffer 编辑);`helix.set_virtual_text/set_highlight`(装饰/标记);`helix.set_cursor/set_selection`(光标/选区,多选区数组)。

- 优点:快照模型无偏移;批量事务;跨 buffer;装饰不污染文本。
- 局限:快照坐标跨 await 会过期;by_path 只查已打开 buffer;装饰坐标不随文本重映射;无多光标编辑。

→ 详细见 §4.4

### 进程执行与异步文件系统

`helix.run(cmd)`(同步调试后门,**阻塞**；优先异步)、`helix.run_async(cmd)`(Promise)、`helix.spawn({cmd, pty?, onChunk, onExit})`(流式);`helix.read_dir`(同步)、`read_file_async/write_file_async/mkdir_async/stat_async/glob_async/read_tree`(异步 Promise);
路径数学用 `helix.path_join/path_parent/path_name`(**别自己拼 `/`**:Windows 上是 `\`)

- 优点:异步不阻塞;read_tree 递归+排序+depth;glob `**` 跨目录。
- 局限:run 阻塞(仅显式同步调试后门);spawn 无超时;read_dir 同步不递归;read_tree 一次性返回。

→ 详细见 §4.12

### 事件钩子

`helix.on(event, fn)`:文档系(`save` 前/mode-change/buffer-open/close/doc-change 带合并范围/theme-change)、**工作目录(`cwd-change`)**、诊断/光标(`lsp-diagnostics`/`cursor-move`/`selection-change`)、终端系(`term-open/mode-change/exit/close/resize/title/key`)、`component-event`。

- 布局系:`layout-change` —— 回调形状**恒定** `(kind, doc)`,`kind` 缺省时为 `null`;详见 §4.7。

- 优点:事件丰富;多处理器按序;抛错不阻断;doc-change 带合并范围。
- 局限:只带当前文档;doc 只读快照;doc-change 250ms 防抖。

→ 详细见 §4.7

### 弹窗 / 组件树 / 面板 / 界面定制

`helix.open_popup`(模态层,onKey 三态)、`helix.el` 组件树(text/row/col/scroll/button/input,焦点系统 + 引擎权威 input)、`helix.open_panel`(布局叶子)/`close_panel`/`move_panel`;`helix.set_statusline`、`set_buffer_icon`、`set_completion_icon`(kind 列图标)、`set_completion_render`(候选行 JS 渲染,回退原生两列)、`set_diagnostic_icons`、`set_component_render`(组件外观)、`set_picker_render`(整块内置 picker 外观)、`get_component_state`、`set_keymap_hint`(which-key)。

- 优点:声明式树 + 焦点;input 引擎权威;渲染脏格 diff;补全/组件外观全可定制且回退安全。
- 局限:scroll O(内容);flex/换行后的命中是近似值;面板节点焦点需显式开启;completion 行钩子每帧每行(勿跑重逻辑)。

#### 核心弹窗（`helix.dialog.prompt` / `confirm`）

要一个"输一行"或"确认一下"的弹窗时，**不要手写** —— 核心已经有：

```js
helix.dialog.prompt({
  title: "重命名 a.rs", value: "a.rs",
  on_submit: (v) => rename(v),     // Enter 提交，收到引擎维护的最终值
  on_cancel: () => {},             // Esc
});
helix.dialog.confirm({ title: "删除 /tmp/x ?", on_ok: () => remove() });

// 列表（单选 / 多选）：渲染、窗口化、j/k/Space/Enter 全在核心
helix.dialog.select({
  title: "选一个符号", items: ["alpha", "beta"],            // 或 [{label, value}]
  on_pick: (values) => open(values[0]),                     // 单选也交回数组
});
helix.dialog.select({
  title: "异常断点", multi: true, items: [{ label: "Catch", value: "catch" }],
  initial: ["catch"], on_pick: (values) => setFilters(values),
});

// 富行（图标/多列）+ 额外按键：行内容与"菜单里再按 i"都由插件决定
helix.dialog.select({
  title: "rust-analyzer · actions",
  items: [{ label: "update", value: "0" }],
  render: ({ label, cursor }) => [
    { text: cursor ? "▸ " : "  ", style: "ui.selection" },
    { text: label.padEnd(10), style: "ui.text" },
    { text: "◍ ", style: "ui.virtual" },
  ],
  wrap: true,                                         // j/k 到头回绕（缺省夹住）
  hint: "↑↓/j k move · Enter run · Esc close",        // 可选：覆盖底部提示
  on_key: (k) => (k === "q" ? "close" : undefined),   // 不关层 ⇒ 什么都不返回
  on_pick: (values) => run(values[0]),
});
```

渲染（圆角框 + 标题）、输入（值/光标/`←→ Home End Backspace Delete`/**粘贴/IME**）、
`Esc`/`Enter` 全归核心；尺寸跟视口走；输入框**自动聚焦**。组件默认提示统一英文
（`dialog.select` 可用 `hint` 覆盖）。早期各插件自己拼字符时的已知天花板
（"不支持粘贴/IME"）随之消失。

#### 自定义外观：`helix.el("input")`

弹窗里的输入**不要自己拼字符** —— 核心的 input 节点已经把值、光标、编辑键都做好了：

```js
let value = initial, id = 0;
const submit = () => { on_submit(value); helix.close_popup(id); };
id = helix.open_popup({
  render: () => helix.el("box", [
    helix.el("input", {
      id: "my-input", value, width: 40,
      onChange: (v) => { value = v; },              // 引擎权威：每次编辑回调一次
      onKey: (k) => { if (k.name === "Enter") submit(); return "handled"; },
    }),
    helix.el("text", "Enter 确认 · Esc 取消", { style: "ui.help" }),
  ], { border: "round", title: " 重命名 ", width: 44, height: 4 }),
  onKey: (k) => (k.name === "Esc" ? "close" : "handled"),
});
```

- **弹窗里第一个 input/button 自动拿焦点**（面板不自动抢，面板的焦点是 Tab 进 / Esc 出）。
- 编辑键归核心：字符 · `Backspace` · `Delete` · `←→ Home End` · 粘贴/IME；`multiline: true` 时
  `Enter` 换行、`↑↓` 行间移动。
- **单行 input 的 `Enter` 路由给该节点自己的 `onKey`**（不是弹窗的 `onKey`）⇒ 提交逻辑写在这里；
  节点回调的返回值被忽略，要关弹层请调 `helix.close_popup(id)`。
- 文本输入弹窗**不要绑 `passthrough: [":"]`** —— 那里 `:` 是要输入的字符。

#### 插件作用域键位（`helix.keymap.*`，2026-11-04）

面板/弹窗的按键不再硬编码在插件里，改成**声明表**：

```js
helix.keymap.scope("filetree", {
  extends: "panel",                                  // 预设：q close / Esc blur / ? / / / j k / g
  keys: {
    "q":      { action: "close", desc: "关闭面板", desc_en: "close panel" },
    "C-\\":   "leave",                               // 简写：值就是动作名
    "S-Tab":  { action: "prev", desc: "上一个" },
  },
});

// onKey 里只按动作分派，不再认键名：
const hit = helix.keymap.resolve("filetree", key);   // 对象或 "C-\\" 字符串都收
if (hit && hit.action === "close") { close_panel(); return "handled"; }
if (hit && hit.command) { helix.run_command(hit.command); return "handled"; }
```

* 用户可在 `init.js` 的 `setup.plugins.filetree.keys`（legacy `[plugins.filetree.keys]`）覆盖
  （值写成 `":命令"`，键名用核心写法 `esc`/`C-s`）：**覆盖优先于插件声明**，且 `:config-reload`
  即生效。命令在插件加载后才解析，所以 `":filetree-find"` 这种**插件自己的命令**也能直接写
  （解析期只校验键名）。一个插件的**多个作用域**用嵌套对象表达：
  `setup.plugins.filetree.keys.help`（legacy `[plugins.filetree.keys.help]`）⇒ scope 名 `filetree.help`。
* 提示只有一份：`helix.keymap.hints(scope)` = `?` 帮助 = `:keys` 列表 / `:keys-buffer` 的"插件作用域"段。
* **`active_scope()`（B 阶段）**：当前占着键盘的插件作用域名。两个消费方：
  ① which-key 的 `:which-key` 据此弹出**当前插件层**的键位表；
  ② 更顺手的路径 —— **前缀键提示里自动追加**该层的键位（面板是非模态的，未绑定的前缀键
  会冒泡给编辑器触发 which-key，比如在 filetree 面板里按 `space` 就能同时看到 space 子表和面板键位）。
  两者与 `?`/`:keys`/`:keys-buffer` 读的是同一份 `hints()`。
* **状态栏徽标（B 阶段）**：弹层/面板带 `scope` 时，`helix.input_badges()` 里多一层作用域名
  （大写，如 `FILETREE`）⇒ 状态栏 `layers` 段自动显示"键现在归谁"。
* **Esc 兜底（B 阶段）**：`esc: "blur"` ⇒ 插件层没消费 Esc 时，核心把焦点挪回编辑器、**面板保留**
  （叶子式面板才有效；弹层是模态的，"Esc 关闭"请照旧在 `onKey` 里返回 `"close"`）。
* **弹层不再吞掉一切（B 阶段）**：给 `open_popup`/`open_panel` 传 `scope`，再在作用域里声明
  `passthrough: [":", "C-w"]` ⇒ 这些**全局前缀**在弹层里照常可用（核心在调 `onKey` **之前**放行）；
  `swallow: "unmapped"` ⇒ JS 没给明确答复（`undefined`）时交回编辑器。
  `unmapped: "consume"` ⇒ JS 返回 `"ignore"` 时由面板**吞掉**，不落给编辑器；
  暂停时核心会先查 `debug_keymap()`（含 `[keys.debug]` 覆盖），所以 dapui 的 `n/s/o` 仍生效。
  通常和 `passthrough: [":", "space", "C-w", "C-p"]` 一起用。
  **不要**把 `:` 加给文本输入弹层 —— 那里 `:` 是要输入的字符。

* 同一个键在**多个插件**里互不影响（作用域隔离）；`:plugin-unload/reload` 按属主自动清理，
  也可手动 `helix.keymap.unregister(scope)`。
* 已知限制：作用域键位只支持**单键**（`"gg"` 这类序列暂不支持）；键名用核心写法（`esc`，不是 `<esc>`），
  写错会在启动时提示一条。

#### 状态栏的外部段(`register_statusline_segment`)

`statusline` 插件的段是**闭集**(它自己的 `SEGMENTS` 表)，`set_statusline` 的**追加模式**又会被
`replace: true` 短路 ⇒ 其他插件本来无法往状态栏加段。现在两道 API 把这个口子做成正式契约：

```js
// 注册方（比如 dapui）
helix.register_statusline_segment("dap", (ctx) => (dapRunning ? { text: "#1 ⏸", style: "error" } : null));
// 用户配置：setup.plugins.statusline.right = ["position", "dap"]（legacy [plugins.statusline]）

// 渲染方（statusline 插件内部，由它自己调）
helix.statusline_segment("dap", ctx);   // → 段函数结果，原样当段用
```

- **内置段名优先**：与内置段同名时内置实现生效（核心不做命名空间隔离）；
- **名字未注册 ⇒ 抛错**（渲染方据此显示 `!段名`，让拼错可见）；
- **段函数抛错 ⇒ 返回 `null`**：状态栏每帧渲染，一个插件的 bug 不能把整条拖没；
- 属主按**注册方**绑，`:plugin-unload` 时自动从段表里摘掉。


→ 详细见 §4.8

### Picker 与主题

**图标(`helix.icons.*`)**:`file(path)` / `dir(expanded)` / `mode(mode)` / `diagnostic(sev)` /
`git(status)` / `completion(kind)` / `sys(kind)`(`cpu` / `mem`,状态栏用) / `enabled(on?)`。图标表在**核心**
(`helix-js/src/icons.rs` + `runtime/icons/default.toml`,8 组 147 条)，所以**所有插件零依赖可用**。
换主题/降级走 `helix.setup({ icons: { theme: "<name>", glyph_set: "nerd"|"ascii"|"none" } })`；
`enabled(false)` 仍可用(等价 `glyph_set = "ascii"`)。主题文件：内置 `runtime/icons/<name>.toml`，
用户 `<config>/runtime/icons/<name>.toml`；`:config-reload` 会重新应用。旧的
`setup.plugins.icons.nerd_font` 仅作兼容映射。见 §4.6。

`helix.picker.define/run`(定义数据源,调起**原生 Picker**:nucleo 模糊匹配/滚动/预览/核心键位(插件可用源的 onKey 认领**核心不认识的**键);行格式数组或 `{cells, payload}` 分离;常用源 files/grep/buffers/symbols/changes **本身就是 JS**(`plugins/picker/plugin.js` 用 `helix.picker.define` 定义);核心只提供**注册表 + 分发**与**原生 UI**(nucleo 模糊匹配/滚动/预览/键位));`helix.set_theme`(scope 级实时覆盖)/`reset_theme`/`get_style`/`theme_info`/`set_theme_name`/`on("theme-change")`。

- 优点:picker 性能原生 + 插件可定义任意源;主题覆盖即时生效。
- 局限:picker 候选一次性返回;无旋钮透传;预览仅文件;主题颜色不支持引用 scope;`onKey` 只能**加**键,不能**改**核心键。

→ 详细见 §4.10

### 终端与布局树

`helix.open_terminal`(原生 pty 面板,可 `embed` 进 PluginPanel)/`term_write/feed/show/kill/list/close/resize/clear/save`/`set_terminal_mode`(dock/fullscreen/floating/minimized)/`term_state`(跨会话持久化);布局:`buffer_open`(开新叶)/`pane.close`/`pane.zoom`/`pane.unzoom`/`pane.resize`/`layout.*`/`pane.focus`/`layout.get`/`layout.restore`;窗口管理走 compositor 层的**zellij 式平级模式**(`C-g` Locked / `C-w` Pane;Pane 内 `r` resize、`y` scroll、`v` 垂直切分;旧 `C-n`/`C-y` 已删，`C-h` 仅兼容进/出 Pane；`C-w` 与上游 Window 前缀一致，`C-p` 保留为兼容别名，`space w` 仍打开旧 keymap Window 菜单),模式与键位表对插件可见:`helix.pane_mode.current()/keymap()` + `pane-mode-change` 事件;`helix.pane.list()` 给出统一 pane 清单(含浮窗)。`open_panel({side:"left"/"right", rail:true})` 注册**侧栏 rail**(贴边全高、不被窗口分割;`layout.get` 叶子带 `rail` 标记)。**filetree 用的是普通分屏面板(不是 rail)** —— 它要靠 `:filetree-open` 同时挂两个(rail 全局只能有一条)。

- 优点:原生 pty(引擎为 `alacritty_terminal`:真实 reflow、鼠标上报、括号粘贴、CJK/组合字符);四种显示模式;滚动缓冲;zellij 式平级模式 + 多浮窗;layout_fix;布局可还原。
- 局限:OSC 4/10/11 查颜色与 OSC52 **读**剪贴板未接;PTY 仅 Unix。堆叠组**已**进 `layout.get()`(重启可还原)。

→ 详细见 §4.13

### 统一对象模型（Phase 5）

`helix.objects.kinds/list/get/current/describe/alive/relations` —— 给 buffer / window / pane
等对象稳定 `{kind,id,gen}` 引用；关闭/复用后可检测 stale。Phase 2 补齐
`helix.window.*`（ref/describe/focus/set_buffer/selection/set_selection）与
`helix.pane.ref/describe`，并用窗口快照打通 buffer↔window↔pane 关系。Phase 3 增加
`helix.command.list/get/define/override/run`：native 命令可列出/查询，JS 命令可定义、
覆盖和执行；`run` 也接受 native 命令（入队，命令边界执行）。`advise/unadvise/override_native/advice_list`
给命令加 before/after 或替换（`runOriginal()` 以 raw 重新入队）。Phase 4 增加
`helix.keymap.list/lookup/layers`：只读展开核心 keymap，支持按模式/键序列查询、
按 owner 分层统计；写绑定仍走 `helix.map`。Phase 5 增加
`helix.var.get/set/unset/list/ref`：`global` / `buffer` / `window` / `pane` /
`content` 五层 JS 变量存储，支持稳定 var ref、owner 卸载清理和对象关闭后的惰性 prune。
内容协议完成后 `ObjectKind` 又增加 `content`，内容也能拿 `{kind:"content",id,gen}`
引用；读写仍走 `helix.content.*`。终端网格与通用视图仍未接。

### 内容协议（Phase C）

Phase B 把内容协议变成真正的 `pane -> ContentId` 内容表：`C-w b/q/x/X` 分别放入
buffer、关闭 pane、隐藏非 buffer 内容、销毁非 buffer 内容；核心不硬编码 `C-w g`/`C-w t`，
terminal/filetree 通过 `helix.content.register_provider({id,title,kind,default_key,command})`
注册 provider，未加载时对应键和 `space p` 菜单项不存在。`:pane-close`（关闭）/`:content-hide`（隐藏）/`:content-close`（销毁）与 `:bc`
严格区分。

Phase C 把内容表暴露给 JS：`helix.pane.content()` 查询当前内容，
`helix.content.list/get/describe` 读内容元数据，`helix.content.close` 销毁非 buffer
内容，`helix.pane.set_content(pane, ref)` 把隐藏内容挂回 pane；
`helix.pane.set_buffer(pane, bufferRef)` 在目标 pane 用新 View 显示同一 Document
（同 buffer 多窗口，不共享 ContentId）。`pane.list()` 增加
`content_id/content_kind/title/caps/provider`；旧 `kind` 保留。内容事件：
`content-open` / `content-close` / `content-focus` / `content-blur` /
`pane-content-change`（payload 带 `content_id/kind/pane_id/title`）。
`helix.content.buffer(ref)` 把带 `view_id` 的内容解析为统一 buffer 引用，
terminal/panel 返回 null。

→ 详细见 §4.9、§4.2、§4.3、§4.11、§4.5

### 插件管理

`:plugin install/update/pin/unpin/remove/list/status/reload/doctor`(manifest 来源追踪,本地/git 源;**实现全在 JS 侧** `plugins/plugin-manager/plugin.js`)+ `:plugin-unload <name>`(单插件卸载,按属主回收;详见 §4.18 的「卸载一个插件」一节);JS API `helix.plugin(name, {deps, onUnload})`(加载期依赖 + 卸载钩子,核心)+ `helix.plugin.unload(name)`(单插件卸载,**入队**到命令边界)+ `helix.plugin.install/update/remove`(**该插件挂上的**兼容层)。

- 优点:来源追踪(manifest:source/kind/installed_at/pinned/commit/files);卸载/更新闭环;写/删走核心的**限域**文件 API(相对路径 + 拒 `..` + 必须在插件根内)。
- 局限:JS API fire-and-forget(结果看状态栏);git 操作同步阻塞;装完不自动加载(需 `:plugin-reload`);**安装期依赖解析(git 仓库 `plugin.json` 递归)已删除**,只剩加载期 `deps`;`:plugin reload` **已实装**(2026-10-19):走 `helix.reload_plugins()` 入队、命令边界执行,与 `:plugin-reload` 同一实现。

→ 详细见 §4.18

### server 管理(非插件特性;JS 可镜像调用)

`:server list/search/panel/install/update/remove/status/doctor/log`(mason 式 LSP/DAP/linter/formatter 管理器):统一注册表 + mirror/sha256 下载安装,安装后把工具运行时挂接进语言配置（不再生成 `managed/languages.toml`）。JS API `helix.server.list/search/install/update/remove/status/doctor/log`(经 `UiRequest::ServerOp`,单向,结果看状态栏或打开对应 buffer)+ `helix.server.rows(cb)`(行回传)/`helix.server.task(items,cb)`(入队后台任务,phase/progress/done 事件泵回)——arsenal 浮层市场窗(见下)即基于 rows/task 的典型用法。

- 优点:注册表/受管目录单一;浮层市场窗(arsenal)提供即搜/分类/标记批量/版本输入/进度;命令行族可脚本化。
- 局限:JS 单向调用结果看状态栏;版本需显式输入(下载源含 `{version}` 且未固定 version 时);运行中语言配置需重启加载。

→ 详细见 [`server-manager.md`](server-manager.md) 与 [`arsenal.md`](arsenal.md)

### LSP

`helix.lsp.hover/completion/goto_definition/document_symbols`(查询)+ `format/rename/code_actions/execute_code_action`(编辑,自动应用)+ `request(method, params?)`(任意 LSP 请求的逃生通道)。返回 LSP 协议原始 JSON;失败 resolve null 不悬挂;超时(默认 20s)reject。

- 优点:查询/编辑全链路;`path` 便利字段;版本校验(rename)。
- 局限:execute 冻结主线程;format 不校验版本。

→ 详细见 §4.14

---

## 3. 综合示例:文件树面板

组合 fs + 组件树 + 面板 + 文档打开,写一个最小文件树:

```js
// filetree.js
let cwd = helix.cwd();                  // 起始目录(每次现取;跟随变更监听 cwd-change)
let entries = [];
let expanded = {};                      // 目录展开状态(JS 侧自己维护)

function loadDir(dir) {
  expanded[dir] = true;
  entries = helix.read_dir(dir);
}

helix.register_command("filetree", () => {
  loadDir(cwd);
  const id = helix.open_panel({
    side: "left",
    size: 32,
    render: (focus) => {
      // 每行一个 text:目录可再展开,文件可打开
      const rows = entries.map((e) =>
        helix.el("text",
          (e.is_dir ? "[d] " : "    ") + e.name,
          { style: focus === "tree-" + e.path ? "ui.selection" : (e.is_dir ? "ui.virtual" : null) })
      );
      return helix.el("col", rows, { gap: 0 });
    },
    onKey: (key, doc) => {
      if (key.name === "Enter") {              // 打开/进入
        const hit = entries[key._row ?? 0];    // 简化:JS 需自行维护行命中(见 §5 已知限制)
        if (hit.is_dir) loadDir(hit.path);
        else helix.open_file(hit.path);
        return "handled";
      }
      return "ignore";
    },
  });
});
```

> 注:组件树目前**没有节点级点击命中**——树内导航(上下移动选中行)需要 JS 自己维护当前行号,并在 `render` 里按行号高亮(上例做了简化)。

---

## 4. API 详细参考

### 4.1 加载、生命周期与命令

#### 加载与生命周期

- **唯一入口**：启动只自动加载 `~/.config/helix/init.js`（兼容旧位置 `plugins/init.js`）；其他插件脚本必须经 `helix.load` 导入。
- `init.js` 的顶层代码在真实 JS 宿主中执行；bootstrap 预解析只识别顶层字面量 `helix.setup(...)`。**启动入口 `start` 目前没有运行期实现**，启动逻辑直接写顶层，或用 `helix.load` 导入插件。
- `:config-reload` 只重读 `helix.setup`；要重跑 `init.js` 顶层代码和插件脚本，用 `:plugin-reload` 或 `:config-reload all`。
- `:plugin-load <path>` 可手动加载任意文件；`:plugin-reload`（或 `:plugin reload`）清空全部插件状态并按加载顺序重跑（模块文件重读磁盘）。
- `:plugin-reload <name>` 只重载该插件：先跑 `onUnload` 并回收它的命令/事件/键位/advice，再从磁盘重读脚本。**不自动重载依赖**（与 Emacs `load-file` 一致）。
- 每个插件在**独立 IIFE 作用域**求值：顶层 `let`/`const` 不跨插件共享；`helix` 全局对象除外。
- 插件间共享状态只能通过 `helix.*` API（命令、事件、导出）或你自己的外部文件。

```js
// ~/.config/helix/init.js —— 唯一入口示例
helix.load("filetree");                       // 立即导入
helix.lazy("terminal.js", "term");            // 懒加载：首次 :term 才加载
```

##### `helix.load(name)` / `helix.export(obj)` / `helix.lazy(name, ...commands)`

```js
// mod.js 内：
helix.export({ helper: () => 42 });

// init.js 内：
const mod = helix.load("mod.js");   // 裸名解析到插件目录；重复加载返回缓存
mod.helper();                       // 42

// 插件私有模块：相对**当前脚本目录**（不依赖 plugin roots / 加载路径）
const lib = helix.load("./lib/util.js");
lib.helper();
```

- `helix.lazy("git.js", "gitbranch", "gitstatus")`：注册命令桩，首次调用任一命令时才加载插件再转执行真实命令。

**优缺点**
- 优点：init.js 单一入口清晰；懒加载减少启动开销；IIFE 隔离防止插件互相污染。
- 局限：跨插件状态只能走 `helix.*` API（无共享作用域）；**boa 0.21 嵌套 eval 污染**——依赖必须用 `helix.plugin` 的 `deps` 声明，不要在回调里 `helix.load` 未缓存脚本（见 plugin-api §5 已知限制）。

##### 开发闭环：`:js` / `:js-advice`

```text
:js helix.get_option("line-number")
:js (() => { const d = helix.by_path("a.txt"); return d ? d.text.length : null })()
```

- 在活动宿主里求值，结果写状态栏（`= <toString>`）；异常 message 回显、完整栈进 `:js-log`。
- 用户手输 ⇒ 信任上下文（fs/process 不询问）；引擎不能已借出，所以只能在命令边界执行。
- `:js-advice` 列出当前的 native advice / override（命令 / 相位 / 属主）。

##### `helix.run_command(name, ctx?)`

程序化调用命令（`ctx` 可选，缺省空快照）。lazy 桩的内部底座，也可直接脚本化。

先查 JS 注册表；未命中时回退到**原生命令队列**（与 `helix.command.run` 同一条路径）：
`dap_next` 这类 static 命令和 `keys` / `quit` 这类 typed 命令都可执行，失败在命令边界写状态栏。
核心命令需要 `Editor + Jobs`，所以是**入队、命令边界执行**，不是同步返回。

```js
helix.run_command("keys");       // typed
helix.run_command("dap_next");   // static
helix.run_command(":keys");      // 显式 typed
```


#### 命令与消息

##### `helix.register_command(name, fn, doc?)`

注册 `:name` 命令。`doc`（可选字符串）在命令行输入 `:name` 时显示在提示区。

```js
helix.register_command("hello", (ctx) => {
  helix.echo("world");
}, "打印 world");
```

- `fn(ctx)` 的 `ctx` 见 editing.md。
- 命令内可编辑文档、移动光标、开弹窗/面板/终端；全部效果在命令返回后原子应用（**一个命令 = 一次撤销**）。
- 命令内发起的 UI 请求（`open_file`/`move_panel`/`set_terminal_mode`/`split` 等）在命令边界 drain 并即时应用。

**优缺点**：优点：一个命令一次撤销；UI 请求自动应用。局限：主线程同步，重活用异步 API。

##### `helix.echo(text)`

在状态栏显示消息。

**优缺点**：优点：最简单调试手段。局限：覆盖式无历史；被下一条消息覆盖即丢（可用 `:yank-error` 复制错误，`echo` 内容无 yank 出口）。

#### 键位绑定

##### `helix.map(mode, key, commandOrFn, options?)`

| 参数 | 说明 |
|------|------|
| `mode` | `"normal" \| "insert" \| "select"` |
| `key` | 键序列：单键 `"K"`、修饰键 `"C-n"`、空格分隔多键 `"C-n gd"`、逐字符多键 `"gd"` |
| `commandOrFn` | 命令名字符串（内置或已注册插件命令）**或** JS 回调（自动注册为隐藏命令 `__mapped_N`） |
| `options.doc` | 单条绑定的说明；字符串命令默认取 `register_command` 的 doc |
| `options.unbind` | `true` = 摘掉这条绑定 |

```js
helix.register_command("show-where", fn, "显示当前位置");
helix.map("normal", "W", "show-where");              // 推荐：说明来自命令 doc

helix.map("normal", "gD", () => { ... }, { doc: "执行某事" });
helix.map("normal", ";", "fileicon");                // 覆盖内置键位
helix.map("normal", "W", "", { unbind: true });      // 解绑
```

- 重复绑定 = 覆盖；绑定立即生效；重启失效（插件启动时重新注册）。
- 回调收到 `(ctx)`（同命令 ctx）。
- 键位提示（which-key / `?` / `:keys` / `:keys-buffer`）优先显示 `options.doc`，其次命令注册表 doc；
  没有 doc 时显示命令名，不会显示空白。
- 插件 keymap 的前缀标题使用插件名（owner）；无法识别 owner 时显示 `[prefix]`。

**优缺点**：优点：支持多键序列/修饰键；回调形式免注册命令。局限：重启失效；Shift-Tab 不可表示（boa KeyCode 无 BackTab）。

---

### 4.2 命令注册表

>
> **状态**：native 命令可 `list` / `get` / **`run`**（入队，命令边界执行），
> 并可 `advise` / `override_native`。JS 命令仍走 `define` / `override` / `run`。
> 同步 `around` 不在本版本（`runOriginal()` 是重新入队，见下）。

#### 目标

统一对象模型里的 command 不是一个可变的 Rust 函数指针，而是一份**命令元数据**
加一个执行入口：

```text
{ name, kind, source, doc, aliases, owner? }
```

- `kind`：native 的 `static` / `typed`，或 JS 的 `plugin`
- `source`：`native` / `plugin`
- `doc`：帮助文本；没有时为 `null`
- `aliases`：native 命令的别名；JS 命令当前为空数组
- `owner`：JS 命令的注册插件；native 命令没有这个字段

native 命令由 Rust 在启动时注入一次，不进入每帧路径。JS 命令仍使用原来的
`helix.register_command` 注册表，`helix.command.*` 只是它的统一入口。

#### 通用 API

```js
helix.command.list()
// → CommandInfo[]，native + JS；隐藏的 __mapped_* 不会出现

helix.command.get("write")
// → CommandInfo | null；也接受 native alias

helix.command.get("no-such-command")
// → null
```

#### 定义与覆盖 JS 命令

```js
const info = helix.command.define("my-command", (ctx) => {
  helix.echo("hello");
}, "我的命令");

helix.command.override("my-command", (ctx) => {
  helix.echo("replaced");
});
```

规则：

- `define` 不允许与 native 命令/别名冲突，也不允许重复注册同名 JS 命令；
- 想替换已有 JS 命令请用 `override`；
- `override` 只接受已经注册的 JS 命令，不能覆盖 native 命令；
- `override` 不传 `doc` 时保留原文档；
- 函数参数收到的 `ctx` 与 `helix.register_command` 一致；
- 命令的 owner 绑定与插件卸载回收沿用现有实现。

#### 执行命令

```js
// JS 命令：同步执行
helix.command.run("my-command");
helix.command.run("my-command", { path: "/tmp/a.txt", text: "abc" });

// native 命令：入队，命令边界执行（不等待完成）
helix.command.run("write");
helix.command.run("write", { args: "a.txt" });
helix.command.run("move_char_left");           // static
helix.key("normal_mode");                       // 只要 static 时
helix.cmd("open", "src/main.rs");               // typed + args 语法糖
```

native 命令需要完整的 `commands::Context`（含 `Jobs`），`apply_ui_requests`
拿不到；所以它是**入队**，由 `Application::drain_native_commands` 在命令边界
用真实 Context 执行：

- 结果/错误进状态栏 + `:js-log`；
- 深度上限 8，防插件互相触发导致无限循环；
- 需要"调用自身"时用 `{ raw: true }`（跳过 advice）。

#### advice / override native

```js
const id = helix.command.advise("write", {
  before: (ctx) => helix.log("about to write " + ctx.path),
  after: (ctx, { ok }) => helix.log("write ok=" + ok),
});

helix.command.unadvise("write", id);

helix.command.override_native("write", (ctx, runOriginal) => {
  if (ctx.text.trim() === "") {
    helix.echo("refuse to write empty file");
    return;
  }
  runOriginal();   // 原命令以 raw 重新入队，下一拍执行
});
```

- `before` 按注册顺序，`after` 逆序；单个回调抛错只进 `:js-log`/状态栏。
- `override` 每命令一个；替换后不再执行原命令（除非回调自己调 `runOriginal()`）。
- `runOriginal()` **不是同步 around**：它把原命令入队，当前 JS 栈退出后执行。
- `:js-advice` 列出当前的 advice / override。
- 需要 `editor` 能力（`:js-permission`）；内置插件自动放行。

#### 与旧 API 的关系

- `helix.register_command(name, fn, doc?)` 保持原行为；
- `helix.run_command(name, ctx?)` 优先运行 JS 命令，未命中时回退到 native 命令队列（与 `helix.command.run` 相同）；
- `helix.command.define` 是 `register_command` 的带返回值封装；
- `helix.command.run` 支持 native（入队）与 JS 命令（同步）；
- `helix.command.list` 不会列出 `helix.map` 生成的隐藏 `__mapped_*` 命令。

#### 限制

- native 命令的 `run` 是**异步**的（下一拍执行），不能靠返回值拿结果；
- `override_native` 没有同步 around；需要"执行原命令之后再做事"用 `after`；
- 不暴露 `MappableCommand` / `TypableCommand` / keymap 内部结构；
- 没有命令参数补全、命令历史或动态重绑能力；
- 没有 native 命令的 `owner`（它们不属于某个插件）；
- 命令列表是启动时快照，不随 `:config-reload` 变化；JS 命令注册表则实时可查。

#### 验收示例

```js
const write = helix.command.get("write");
if (!write || write.source !== "native") throw new Error("missing native write");

const names = helix.command.list().map((c) => c.name);
if (names.includes("__mapped_0")) throw new Error("hidden command leaked");

helix.command.define("demo", () => helix.echo("demo"));
if (helix.command.get("demo")?.source !== "plugin") throw new Error("define failed");

let rejected = false;
try {
  helix.command.override("write", () => {});
} catch {
  rejected = true;
}
if (!rejected) throw new Error("native override should be rejected");
```

---

### 4.3 键位

>
> **状态**：Phase 4 提供核心 keymap 的只读展开快照：`list` / `lookup` /
> `layers`。写绑定仍走 `helix.map`（底层 `UiRequest::MapKey`），本阶段没有
> 新增写接口。

#### 和插件作用域键位的区别

`helix.keymap` 命名空间里有两套东西：

- `list` / `lookup` / `layers`：**核心 keymap**，也就是 `:keys` / `:keys-buffer` 看到的那张表，
  包含默认键位、用户 `init.js` 的 `setup.keys.*` 覆盖（legacy `[keys.*]`）和插件 `helix.map` 绑定。
- `scope` / `resolve` / `hints` / `scope_entries` / `unregister` / `active_scope`：
  **面板/弹窗的插件作用域键位**，只服务 `open_panel` / `open_popup` 的单键声明。

两套机制不要混用。想查“`g` 前缀下有什么”“`x` 现在绑了什么”用前者；想声明
一个面板自己的单键动作表用后者。

#### 快照形状

```js
helix.keymap.list("normal")
// → KeymapEntry[]

helix.keymap.lookup("normal", "x")
// → KeymapEntry | null

helix.keymap.lookup("normal", ["g", "g"])
// → KeymapEntry | null

helix.keymap.layers("normal")
// → KeymapLayer[]
```

`KeymapEntry`：

```ts
{
  mode: "normal" | "select" | "insert";
  keys: string;                 // "gg" / "<space>f"
  kind: "command" | "macro" | "sequence" | "node";
  command?: string;             // kind = command/macro
  commands?: string[];          // kind = sequence
  label?: string;               // kind = node
  doc?: string;
  owner?: string;               // 插件绑定属主
  sticky: boolean;              // 仅 node 可能为 true
}
```

- `kind: "node"` 是前缀节点（例如 `g`），用于 lookup，不是可执行绑定。
- `kind: "macro"` 对应 `MappableCommand::Macro`；`doc` 仍是宏名。
- `no_op` 占位绑定不会出现在快照里。
- `keys` 是核心统一的显示串；`lookup` 也接受 `"g g"` 或 `["g", "g"]`，
  内部会去掉空白后比较。
- `list()` 省略 mode 时返回三个模式的全部条目。

`KeymapLayer`：

```ts
{
  mode: "normal" | "select" | "insert";
  name: string;                 // "base" | "plugin:<owner>"
  source: "native" | "plugin";
  owner: string | null;
  entries: number;              // 该层可执行绑定数量（不含 node）
}
```

`base` 是核心/用户配置层；插件通过 `helix.map` 写入的绑定按 owner 归到
`plugin:<owner>`。同一 owner 覆盖多个键时只出现一个层，`entries` 是数量。

#### 示例：查键和诊断覆盖

```js
const x = helix.keymap.lookup("normal", "x");
if (x?.kind === "command") {
  helix.echo(`x → ${x.command}`);
}

const layers = helix.keymap.layers("normal");
for (const layer of layers) {
  helix.echo(`${layer.name}: ${layer.entries}`);
}
```

`lookup` 是只读查询：不改变 pending 键序列，不会触发命令，也不会执行宏。

#### 刷新时机

快照由 `helix-term` 在以下时机推给 JS 宿主：

1. `Application::new` 启动时；
2. `:config-reload` 重建 keymap 并重放插件绑定后；
3. `helix.map` / 解绑的 `UiRequest::MapKey` 应用后。

因此 `helix.keymap.*` 读到的是当前运行时表，不是启动时的旧快照。

#### 局部键位（filetype / buffer）

```js
helix.map("normal", "K", "rust-doc", { filetype: "rust" });
helix.map("normal", "gd", "my-goto", { buffer: "/abs/path/main.rs" });
helix.map("normal", "gd", "my-goto", { buffer: 12 });       // doc id
helix.map("normal", "K", "", { filetype: "rust", unbind: true });
```

- 优先级：`buffer` > `filetype` > 全局；局部层只覆盖它声明的键，其余键仍回落到全局。
- `filetype` 匹配 `doc.language_name()`（如 `rust` / `toml`），不是扩展名。
- `buffer` 接受绝对路径或数字 doc id；buffer 关闭后该层自动回收。
- `filetype` 与 `buffer` 互斥（同一次调用）。
- 多键前缀仍按"起手那一层"解析：局部 `gd` 不会吞掉全局 `gg`。

#### 限制

- `helix.keymap.list/lookup/layers` 只展开**全局**表（局部层暂不列入快照）。
- 不暴露 `KeyTrie` / `KeyEvent` 裸对象，只给展开后的字符串与元数据。
- 原生命令的执行见 §4.2。


#### 插件作用域结构化查询

```js
helix.keymap.scope_entries("filetree")
// → [{ keys:"g", doc:"跳到顶部", docEn:"jump to top", command:null, owner:"filetree" }, ...]
```

- 顺序与 `hints()` 一致：用户 `setup.plugins.<name>.keys`（legacy `[plugins.<name>.keys]`）覆盖在前，插件声明表去重。
- `command` 非空表示该键被用户覆盖成了命令；`action` 形式不在这个字段里。
- `owner` 是 scope 注册者，便于 which-key 分组。
- `docEn` 是可选英文说明（声明时写 `desc_en`）；which-key 在 `language = "en"` 时优先用它，
  `:keys` / `:keys-buffer` / `?` 仍用 `doc`，不改变核心帮助语言。
- 仍然只支持单键 scope，不支持 `gg` 这类序列。

---

### 4.4 编辑与选区

命令的 `ctx` 是**只读快照 + 编辑队列**：

```js
ctx.path                  // string | null，文件路径
ctx.text                  // string，全文
ctx.cursor                // { row, col }，主光标位置（0-based）
ctx.selection             // { anchor: {row,col}, head: {row,col} }
ctx.doc                   // 文档对象（含编辑方法，见下）
ctx.doc.insert(row, col, text)              // 插入
ctx.doc.replace(sr, sc, er, ec, text)       // 替换区间
ctx.doc.delete(sr, sc, er, ec)              // 删除区间
```

- 坐标为 0-based 行列，基于命令开始时的**原始快照**（多次编辑互不偏移）。
- 越界自动 clamp；一次命令的所有编辑 = 一个事务 = 一次撤销。
- 编辑后游标被自动重映射（在插入处插入后，游标落在插入文本之后）。

#### `helix.begin_edit()` / `helix.end_edit()`(批量编辑事务)

```js
helix.begin_edit();
await something();          // async 命令跨 await:泵循环每帧取编辑会被拆事务
ctx.doc.insert(0, 0, "a");
helix.end_edit();           // 期间所有编辑合并为一个事务 = 一次撤销
```

- 可嵌套(深度计数)；`end_edit` 深度归零时才放行编辑应用。
- **未配对 begin**(begin 后无 end):下个命令/事件入口复位深度并丢弃积压编辑(不崩)。
- 同步命令本身已是一个事务,本 API 主要用于 async 跨 await 场景。

**优缺点**：优点：async 命令跨 await 保持一次撤销。局限：必须成对调用；未配对会丢弃编辑。

#### `helix.by_path(path)`(跨 buffer 访问)

按路径查**已打开**的 buffer,返回与 `ctx.doc` 同构的只读快照对象(路径已规范化,**相对路径基于当前 cwd**,`:cd` 后跟着变):

```js
const other = helix.by_path("src/main.rs");
// → { path: "/abs/src/main.rs", text: "...", cursor: { row: 0, col: 0 } }
//   + insert(row, col, str) / replace(sr, sc, er, ec, str) / delete(sr, sc, er, ec)
// 未打开 → null(不会自动打开文件)
```

- 编辑方法与 `ctx.doc` 一致,但作用于目标 buffer;一个命令改多个 buffer 时每个 buffer 一次撤销
- `cursor` 恒为 {row: 0, col: 0}(后台 buffer 无视图光标)
- 快照是命令开始时的文本;坐标基于该快照,跨 await 的过期坐标风险与 `ctx.doc` 相同
- scratch(无路径)buffer 不可查
- 目标 buffer 在命令期间被关闭 → 编辑应用时报错入状态栏(不崩)
- 同一命令内同时用 `ctx.doc` 与 `by_path(当前文件路径)` 改同一 buffer → **一次撤销**（两条路由在 history 里合成一步；回归 `plugin_edit_same_doc_two_routes_one_undo`）

**优缺点**：优点：跨 buffer 批量编辑(重构类插件)。局限：只查已打开 buffer(不自动打开)；快照坐标跨 await 会过期。

#### `helix.set_virtual_text(path, row, col, text, style)` / `helix.set_highlight(path, sr, sc, er, ec, style)`(装饰/标记)

给已打开 buffer 加装饰(不修改文本;命令/事件期间累积,应用时**整体替换**该 buffer 的插件装饰):

```js
helix.set_virtual_text("src/main.rs", 1, 4, " // TODO", "ui.help");
helix.set_highlight("src/main.rs", 0, 0, 5, 0, "ui.selection");   // [start, end) 半开区间
helix.set_virtual_text("src/main.rs");                            // 清除该 buffer 全部装饰
```

- `style`: 主题 scope 字符串或 null(解析失败/省略 = 不渲染)
- 路径规则与 `by_path` 一致(规范化匹配,未打开静默忽略);坐标在命令结束时按当时文本换算,不随文档变更重映射——监听 `doc-change` 重推
- 装饰按 buffer 存储,所有窗口共享;buffer 关闭或脚本重载时清空

**优缺点**：优点：不污染文本的标记层;整体替换 + 热重载清理。局限：坐标不随文本变更重映射(需 doc-change 重推);只读层。

#### `helix.set_cursor(row, col)` / `helix.set_selection(ar, ac, hr, hc)` / `helix.set_selection([...])`

```js
helix.set_cursor(3, 10);                          // 移动主光标
helix.set_selection(1, 0, 3, 5);                  // 设置单选区
helix.set_selection([                             // 多选区(数组形态)
  { anchor: { row: 0, col: 0 }, head: { row: 0, col: 2 } },
  { anchor: { row: 2, col: 1 }, head: { row: 2, col: 4 } },
]);
```

- 多选区按 range 起点排序,主光标 = 排序后末位(与 helix 原生多光标一致)；空数组/元素缺字段报错。
- 写操作队列化,命令返回后应用；光标请求在编辑事务之前应用。

```js
helix.register_command("upper", (ctx) => {
  const a = ctx.selection.anchor, h = ctx.selection.head;
  if (a.row !== h.row) { helix.echo("single-line only"); return; }
  const line = ctx.text.split("\n")[a.row];
  const lo = Math.min(a.col, h.col), hi = Math.max(a.col, h.col);
  ctx.doc.replace(a.row, lo, a.row, hi, line.slice(lo, hi).toUpperCase());
});
```

**优缺点**：优点：多选区数组形态,与原生多光标一致。局限：无多光标**编辑**能力(多选区可设,但没有逐光标各自的编辑,见 plugin-api §5 已知限制)。

---

### 4.5 内容协议与文档内容

Phase A 建立了 `Displayable` / `ContentKind` 影子协议；Phase B 把它变成真正的
`pane -> ContentId -> ContentEntry` 内容表：

- `LayoutTree` 不再持有 `components: HashMap<u64, Box<dyn Component>>`，
  内容本体与元数据都在 `ContentRegistry`，pane 只保存 `ContentId`。
- 内容可以没有 pane 指向（隐藏）；终端/面板都可以隐藏，`space B` 统一管理。
- buffer 仍是 `BufferLeaf` 显示的一个 `View`，不是 `Document`；`Document` 的生死由
  `:bc` / `:bc!` 管理。

#### Pane 内容键

| 键 | 作用 |
|---|---|
| `C-w b` | 把当前 buffer 放进活动 pane（替换内容；旧 buffer 只关 View） |
| `C-w q` | 关闭 pane：buffer 关 View，终端/面板销毁 |
| `C-w o` | 最小化其它 pane（仅保留当前；`z` 还原） |
| `space B` | ibuffer：buffer + 可见/隐藏内容；Enter 打开/恢复，`k` 关闭/销毁 |
| `space p` | provider 菜单：列出插件注册的可打开内容，Enter 执行其命令 |
| `C-w x` | 隐藏活动 pane 的终端/面板（buffer 拒绝；组件与 pty 保留） |
| `C-w X` | 销毁非 buffer 内容；buffer 拒绝并提示 `:bc` |

`:pane-close` 等价于 `C-w q`（关闭），`:content-hide` 等价于 `C-w x`（隐藏任意非 buffer 内容），
`:content-close` 等价于 `C-w X`（销毁）。
buffer 的关闭用 `C-w q`：Document 仍在 bufferline 和 buffer picker 里，可用
`C-w b` 放回新 pane。

#### ibuffer（`space B`）

| 键 | 作用 |
|---|---|
| `n` / `p`、`↓` / `↑`、`Tab` / `S-Tab` | 移动 |
| `Enter` | buffer 切换；隐藏内容恢复；可见内容聚焦 |
| `C-s` / `C-v` | buffer 分屏打开 |
| `k` / `K` | 关闭当前 buffer（修改时拒绝）/ 强制关闭；内容行销毁 |
| `d` / `m` / `u` / `t` / `U` | 标记 / 取消 / 反转 / 全清 |
| `x` / `X` | 执行标记（修改 buffer 跳过）/ 强制执行 |
| `% m` / `% n` / `% u` | 标记当前组 / 正则标记 / 正则取消 |
| `s n` / `s r` / `s k` / `s s` | 名称 / 最近 / 类型 / 大小排序 |
| `T` | 折叠/展开当前组 |
| `/` | 过滤输入（Enter 保留，Esc 清空） |
| `g` | 刷新 |
| `q` / `Esc` | 关闭 |

`space b` 保留原生 buffer picker（nucleo 模糊匹配 + 预览）。

#### ContentProvider

核心**不硬编码** `C-w g` / `C-w t`。terminal、filetree 等插件自己注册 provider：

```js
helix.content.register_provider({
  id: "filetree",
  title: "文件树",
  kind: "panel",       // terminal | panel | custom
  default_key: "g",    // 可选，单字符；不能占用核心 Pane 键
  command: "filetree", // 已注册的 JS 命令
});
```

- 只有插件加载后才存在对应默认键和 `space p` 菜单项；未加载 => 键不绑定、菜单不出现。
- `id` 重复、`default_key` 与其它 provider 冲突、占用核心 Pane 键都会 throw。
- `helix.content.unregister_provider(id)` 注销自己的 provider。
- `helix.content.providers()` 返回当前 provider 列表。
- 插件卸载按 owner 自动回收 provider；已打开的内容按内容 owner 清理。
- `space p` 原本是 `paste_clipboard_after`：有 provider 时打开 provider 菜单，
  没有 provider 时回退为剪贴板粘贴；`space P` 仍是 `paste_clipboard_before`。

#### JS 查询/切换（Phase C）

```js
const paneId = helix.pane.list().find((p) => p.focused)?.id;
const current = helix.pane.content(paneId);
// { content_id, content_kind, title, caps, provider, owner, hidden:false } | null

const all = helix.content.list();                    // 默认排除 buffer/editor
const withBuffers = helix.content.list({ includeBuffers: true });
const one = helix.content.get(current.content_id);    // 不存在 → null
const info = helix.content.describe(current.content_id); // 不存在 → throw

// 把隐藏内容挂回 pane（v1 一个 content 只能挂一个 pane）
helix.pane.set_content(paneId, { id: hiddenId });

// 销毁非 buffer 内容；buffer/editor 会 throw
helix.content.close({ id: hiddenId });
```

写操作只入队 `UiRequest::ContentOp`，由主线程应用；JS 不直接改 `LayoutTree`。

#### 同一 buffer 显示在多个 pane（`pane.set_buffer`）

`helix.pane.set_buffer(paneId, bufferRef)` 把指定的 **Document** 放进目标 pane：
pane 里新建一个 `BufferLeaf` / `View`，而两个 pane 的 View 指向**同一个 Document**。
这等价于 Emacs 的“同一 buffer 出现在多个窗口”，编辑、undo、光标位置的文档内状态
天然互通；`Document` 的生死仍由 `:bc` / `:bc!` 管理。

```js
// 先把当前 buffer 的稳定引用存下来（gen 会随关闭/复用变化）
const refA = helix.buffer.current_ref();

// 假设第二个 pane 当前显示 B；把它换成 A 的第二个 View
const target = helix.pane.list().find((p) => p.focused && p.id !== 0)?.id;
helix.pane.set_buffer(target, refA);
// 现在 pane0 与 target 都显示 A，但仍是两个独立 View / ContentId
```

语义与限制：

- `paneId` 不能是 `0`（主编辑器）、`rail` 或 `fixed` pane；目标 pane 的
  `editor` 内容不能替换。
- 若该 buffer 已在目标 pane 显示，只聚焦该 pane 并返回 `true`（no-op，不重建 View）。
- 旧内容处理与 `C-w b` 一致：旧 buffer 只关闭它的 View（Document 留在 bufferline）；
  旧终端/面板隐藏（可用 `space B` 恢复/销毁）；旧 buffer 只关 View。
- 目标 pane 不存在 / buffer 引用过期（`gen` 不匹配）或不是 `kind:"buffer"` 时：
  JS 参数层直接 throw；主线程应用阶段失败则写状态栏错误。
- **不共享 `ContentId`**：每个 pane 仍拥有自己的内容对象，只是多个 View 指向同一
  Document。内容协议仍禁止一个 `ContentId` 跨 pane 挂载。
- 写操作只入队 `UiRequest::SetPaneBuffer`，JS 不直接持有 `Document` / `View`。
  成功后发 `content-open` / `pane-content-change`，并同步布局与 buffer 快照。

#### 内容事件

`content-open` / `content-close` / `content-focus` / `content-blur` /
`pane-content-change`。焦点事件由主循环在**活动内容 id 变化**时统一触发：
旧内容一次 `content-blur`，新内容一次 `content-focus`；同一内容不变时不重复。
最后一个参数是具名 payload：

```js
helix.on("content-open", (doc, ev) => {
  // ev.content_id / ev.kind / ev.pane_id / ev.title
});
```

#### 焦点/pane 快照

`helix.pane.list()` 在原有 `kind`（Rust 组件类型名）之外增加稳定字段：

- `content_id` / `content_kind`：`editor` / `buffer` / `terminal` / `panel` / `picker` / `custom`
- `title`
- `caps`：能力位
- `provider`：内容 owner（插件名）

旧 `kind` 保留，避免破坏现有插件；新代码应使用 `content_kind`。

#### 生命周期

| 操作 | 结果 |
|---|---|
| `:bc` / `:bc!` | 关闭 Document；所有显示它的 View/pane 内容清理；bufferline 移除 |
| `C-w x` | 隐藏活动 pane 的终端/面板（buffer 拒绝） |
| `C-w X` | 销毁活动 pane 的非 buffer 内容；buffer 拒绝 |
| provider 插件卸载 | 回收 provider；对应内容按 owner 销毁 |

隐藏内容在 `space B` ibuffer 里显示为 `◌` 行：`Enter` 挂回活动 pane（活动 pane 是主编辑器时先新开分屏），`k`/`x` 销毁。

#### 隐藏内容的生命周期

隐藏内容只在**当前会话**有效：

- `C-w x` / `:content-hide` 把内容从布局摘下来，组件与 pty 保留；
- `space B` 列出当前存活的隐藏内容，`Enter` 挂回、`k` 销毁；
- 重启后隐藏内容不恢复：不写描述符、不读旧状态，终端 pty 也不会回来。
- 旧版本留下的 `<data_dir>/hidden-content.json` 会在启动时改名为
  `hidden-content.json.bak`，不再参与任何逻辑。

#### 限制

- 内容不能跨 pane 共享；一个 `ContentId` 同一时间只挂一个 pane。
  需要“同一个 buffer 出现在多个 pane”时用 `helix.pane.set_buffer`：它建**独立
  View**，不是共享 `ContentId`。
- 隐藏内容只在当前会话有效，重启后不恢复。
- `content` 已可通过统一对象模型取得稳定引用。
- 终端网格、编辑器文本区仍未暴露给 JS 绘制。


#### Buffer 身份（Phase D v1）

`BufferLeaf` 实现最小 `BufferLike`：内容快照里的 `view_id` 指向它显示的
`View`。terminal / panel 没有文本视图，因此为 `null`。可以直接用
`helix.content.buffer(ref)` 拿到统一的 buffer 引用；它内部通过 window 快照把
`view_id` 映射为 `buffer_id`：

```js
const c = helix.content.list({ includeBuffers: true }).find(x => x.view_id);
const b = helix.content.buffer(c.id);
// b 是 { kind:"buffer", id, gen }，可直接传给 helix.buffer.describe(b)
// terminal / panel 内容返回 null
```

这一层只提供身份，不把 `Document` / `Rope` / 局部 keymap 暴露给 JS；
文本读写仍走已有 buffer API 和 `UiRequest`。

#### 统一对象引用

`helix.objects.list("content")` / `get("content", id)` 返回统一的
`{ kind:"content", id, gen }` 引用，可用于生命周期检测；`describe()` 保留内容
种类在 `content_kind`。读取、切换、关闭仍使用 `helix.pane.content` /
`helix.content.*` / `helix.pane.set_content`。

这个引用也可以作为 `helix.var.*` 的作用域，保存内容自己的局部变量：

```js
const ref = helix.objects.get("content", 10);
helix.var.set("cwd", "/tmp", ref);
helix.var.get("cwd", ref);
// scope = "content:10"；内容从 pane 快照消失后变量被 prune
```

详见 §4.11。

---

### 4.6 插件配置

#### 0. init.js 的声明式入口（Phase 1 + 2 + 2b + 3）

`~/.config/helix/init.js` 可以在顶层写 `helix.setup({...})`，在编辑器创建前应用：

```js
helix.setup({
  editor: { scrolloff: 9, "line-number": "relative" },
  keys: { normal: { "C-s": ":write" } },
  theme: "onedark",
  plugins: { "which-key": { delay: 300 } },
  logging: { level: "info" },
  languages: {
    rust: {
      "file-types": ["rs"],
      "language-servers": ["rust-analyzer"],
    },
  },
  "language-servers": {
    "rust-analyzer": {
      command: "rust-analyzer",
    },
  },
  // 简写：git/path/rev/subpath 会自动包进 source
  grammars: {
    rust: { git: "https://github.com/tree-sitter/tree-sitter-rust", rev: "abc123" },
  },
  "use-grammars": { only: ["rust"] },
});
```

- 支持的顶层键：`editor` / `keys` / `theme` / `icons` / `plugins` / `logging` / `languages` / `language-servers` / `grammars` / `use-grammars`；其它键直接报错。
- **`init.js` 一旦存在，它就是唯一配置入口**：只使用内置默认 + `helix.setup`，
  不再读取 `config.toml` 或 workspace `.helix/config.toml`。
- 没有 `init.js` 时才保留 legacy 兼容路径：
  内置默认 < `config.toml` < 受信任 workspace 的 `.helix/config.toml`。
- 语言配置仍叠加在 `languages.toml`（含受信任 workspace）之上，`init.js` 优先。
- 迁移：在还没有 `init.js` 时执行 `:config-migrate write`；写入后旧 `config.toml`
  会保留在磁盘上但不再参与加载，可自行备份/删除。
- `helix.setup` 只接受可 JSON 序列化的数据（函数 / 循环引用会报错）；多次调用按“对象递归合并、数组整体替换、后者胜”。
- `start` / `helix.load` 在 bootstrap 阶段是空操作；**`start` 目前只有 bootstrap 占位，没有运行期实现，不要依赖它**。动态逻辑直接写在 `init.js` 顶层（真实 JS 宿主会再次完整执行它），或放进 `helix.load(...)` 加载的插件。
- `helix.setup` 必须放在顶层；bootstrap 只识别字面量 `helix.setup`，`helix["setup"]` 不会触发。
- 同一份 `init.js` 之后还会被完整 JS 宿主再执行一次；运行时的 `helix.setup` 是兼容空操作，不会重复应用。
- `languages` 是对象式：键就是语言名，值是该语言的字段；不要再在值里写 `name`。
  数组字段（如 `file-types`、`language-servers`）按 `languages.toml` 的语义整体替换。
- `language-servers` 是服务器名到定义的映射，对应 `languages.toml` 的 `[language-server]`。
- `grammars` 是语法名到定义的映射，对应 `languages.toml` 的 `[[grammar]]`。
  可以写完整 `{ source: { git, rev, subpath } }`，也可以直接写
  `{ git, rev, subpath }` 或 `{ path }` 简写；对象键就是语法名，不要再写 `name`。
  它按 `name` 与内置/用户 `languages.toml` 合并，`init.js` 优先。
- `use-grammars` 对应 `languages.toml` 顶层的选择器，必须是
  `{ only: [...] }` 或 `{ except: [...] }` 之一；它是整体替换，不会和内置选择器合并。
- 启动时会对 `init.js` **显式声明**的 grammar 做后台缺失安装：
  `setup.grammars` 的键，以及 `setup.languages` 对应 grammar（`language.grammar`
  或语言同名）。只编译缺少库文件的项，不会因为内置语法缺失就无差别拉取整套语法；
  完成后需要重启才能加载。失败只写日志（`:log-open`），不阻塞启动。
- `hx -g fetch` / `hx -g build` 仍会先读取用户级 `init.js` 的 setup，再处理 grammar；
  需要强制全量更新/严格失败时用它们。编译期 `build.rs` 仍只读 `languages.toml`。
- 目前只读用户级 `init.js`，不读 workspace `init.js`。

##### 0.1 诊断与迁移命令（Phase 3+）

| 命令 | 作用 |
|---|---|
| `:config-check` | 重新加载当前入口（`init.js`，或没有它时的 legacy `config.toml`）+ 语言 loader，只报告结果，不替换运行中的配置 |
| `:config-explain <路径>` | 显示最终值与来源，例如 `:config-explain editor.scrolloff`、`:config-explain theme` |
| `:config-migrate` | 预览当前生效配置对应的 `helix.setup({...})`；`write` 子命令写入 `init.js` 并自动备份 |
| `:config-migrate write` | 写入 `~/.config/helix/init.js`；已存在时先备份为 `init.js.bak.<时间戳>` |

- `:config-explain` 支持 `editor` / `keys` / `theme` / `icons` / `plugins` / `logging`。
  `init.js` 模式下来源为 `init.js` / `内置默认`；legacy 模式下才可能显示
  受信任 workspace `.helix/config.toml` 或全局 `config.toml`。
  `logging` 与 `editor.workspace-trust` 只认用户级配置；legacy workspace `[plugins]` 会整段替换全局。
  `languages` / `language-servers` / `grammars` / `use-grammars` 由独立 loader 合并，暂不支持逐项解释。
- 同时存在 `config.toml` 与 `init.js` 时，`:config-check` 会明确提示
  `config.toml` 已被忽略。
- `:config-migrate` 默认只预览、不写文件；`:config-migrate write` 才会写入
  `~/.config/helix/init.js`。已有 `init.js` 会先复制成 `init.js.bak.<时间戳>`，但原文件里的
  `helix.load(...)` / `helix.map(...)` 等命令式代码需要从备份手动合并回来。
  导出的是“当前最终值”（已经包含已生效的 init.js），但只覆盖
  `editor` / `keys` / `theme` / `icons` / `plugins` / `logging`；`languages` / `grammars`
  不会自动导出，仍需保留在 `languages.toml` 或手写进 setup。
- `:config-check` 失败时只写状态栏错误，不改变当前配置；适合改完 `init.js` 后先验证再 `:config-reload`。

##### 0.2 `:config-reload` / `:config-reload all` / `:plugin-reload`

| 命令 | 重读 `helix.setup` | 重跑 `init.js` 顶层 | 重载插件脚本 |
|---|---:|---:|---:|
| `:config-reload` | ✅ | ❌ | ❌ |
| `:config-reload all` | ✅ | ✅ | ✅ |
| `:plugin-reload` | ❌ | ✅ | ✅ |

- 只改 `helix.setup({...})`：用 `:config-reload`（轻量，不重置插件状态）
- 改 `helix.load` / `helix.map` / `register_command` / `define_config`：用 `:plugin-reload`
- 两者都改：用 `:config-reload all`，或先 `:config-reload` 再 `:plugin-reload`

`init.js` 顶层代码在真实 JS 宿主中执行；`:config-reload` 不会再次执行它，所以只有 `safe_load(...)` 的 `init.js` 对轻量 reload 不可见。

> `safe_load(...)` 只包住 `init.js` 里的那次 `helix.load(...)`。重载时 `init.js` 会先重跑，
> 它加载链里的插件仍受 `safe_load` 保护；但记录中不在 `init.js` 加载链里的脚本由核心
> 直接 eval，不经过这层包装，顶层错误会出现在状态栏并写入 `:js-log`。插件自己的
> `try/catch` 只对能被解析的脚本主体有效，语法错误仍由核心报出。

`:config-open` 打开 `init.js`；只有 legacy `config.toml` 时打开 `config.toml` 并提示 `:config-migrate write`；两者都不存在时创建最小 `init.js` 模板。

##### 0.3 `editor` 字段的类型补全

`plugins/` 下的 editor 类型声明（`*.editor.d.ts`）由核心的 `helix_view::editor::Config` 自动生成，提供 `helix.setup({ editor: ... })` 的字段/嵌套补全。改了 Rust 的 editor 配置字段后运行：

```text
cargo xtask gen-editor-types
```

检查是否过期：

```text
cargo xtask gen-editor-types --check
```

`editor.lsp` 的 `signature-help-timeout`（毫秒，默认 `0`）控制函数签名弹层在最后一次刷新后多久自动关闭；`0` = 不自动关闭。

```js
helix.setup({
  editor: {
    lsp: {
      "signature-help-timeout": 5000,
    },
  },
});
```

插件在加载时**声明**自己的配置项,用户在 `init.js` 的 `setup.plugins.<name>` **覆盖**
(legacy `config.toml` 的 `[plugins.<name>]`);默认值的注入、类型校验、以及
"插件(重)加载后重建合并结果"都由核心负责。

#### 1. 声明(插件侧,加载时一次)

```js
helix.define_config("filetree", {
  show_hidden: { type: "boolean", default: false, doc: "默认显示隐藏文件" },
  refresh_ms:  { type: "number",  default: 1000,  doc: "自动刷新间隔(ms;0 = 关闭)" },
  position:    { type: "enum",    default: "left", options: ["left", "right"], doc: "面板贴哪边" },
  width:       { type: "string",  default: "30%",  doc: "面板宽度" },
});
```

- `name`:必填非空字符串,即 `setup.plugins.<name>` 的键名(legacy TOML 里是
  `[plugins.<name>]` 的段名;须是合法 TOML 键:字母/数字/`_`/`-`)。
- 每个字段:`type`(必填,`boolean` / `number` / `string` / `enum` / `array`)、`default`、`doc`;
  `enum` 需要额外的 `options` 数组;`array` 可带 `items: "boolean"|"number"|"string"` 逐元素校验
  (不写 `items` = 只要求"是数组";错误串会点到**第几项**)。
- **不支持嵌套对象**、带点号的多级段;数组可以(元素只能是标量)。
- 同名重复声明 = 后声明覆盖(热重载时正常重注册)。
- `name` 与 `helix.plugin(name)` 里的名字**没有绑定关系**,它只是段名;两者取一致才便于用户理解。

#### 2. 用户侧(init.js `setup.plugins`；legacy 可用 `config.toml`)

```js
helix.setup({
  plugins: {
    filetree: { show_hidden: true, refresh_ms: 200 },
    "which-key": {
      position: "center",
      language: "en", // 默认英文；改成 "zh-CN" 切中文（含平级模式/面板作用域）
      avoid_panels: true, // 自动躲开 dapui/filetree 等插件面板(见下)
      mode: "popup", // popup=浮层+分页 / box=旧 autoinfo 浮层 / line / status
      popup_position: "bottom", // bottom=贴底居中(默认) / center=屏幕正中
      popup_width: 98, // 最大总宽度(含边框；默认保持旧行为)
      popup_height: 18, // 最大总高度(含边框；默认保持旧行为)
      popup_width_pct: 0, // >0: 再按屏宽百分比限制(与 popup_width 取更小值)
      popup_height_pct: 0, // >0: 再按屏高百分比限制(与 popup_height 取更小值)
      max_lines: 18, // box 模式的行数上限(0=不限);popup 模式不截断
    },
  },
});
```

`language` 默认 `"en"`；运行时也可用 `:which-key-language [zh-CN|en]` 临时切换（不写盘，
省略参数 = 在两种语言间切换）。平级模式表、插件作用域和调试 HUD 都跟随这个语言。
**没有 which-key 时**，核心内置 Info 的平级模式提示固定英文；`:keys` / picker 仍用中文表。

没有 `init.js` 时，旧 `config.toml` 的 `[plugins.<name>]` 仍按下面的字段/表语义读取。

四种形态：

| `mode` | 浮层 | 状态栏 | 适用 |
|---|---|---|---|
| `popup`（默认） | LazyVim 风格浮层；内容超出高度时分页，`C-f`/`C-b`（`PageDown`/`PageUp` 别名）翻页，`Esc` 关闭；`popup_position` 选 `bottom`（默认贴底）或 `center` | — | 想要完整键位表又不挡编辑区 |
| `box` | 完整键位表（`max_lines` 收口 + 避让面板） | — | 旧行为；想要"看一眼全部键" |
| `line`（推荐） | **1 行，只列键名**（`f F e . b j …`） | 一行带说明的摘要（`Space ▸ f 文件选择器 · …`） | 常用：不挡内容，且**不会被别的消息吞掉** |
| `status` | 不画（核心 `{ hide: true }`） | 一行带说明的摘要 | 极致干净，但状态栏是共享消息位，可能被 dap/LSP 的消息盖掉 |

`line` 为什么还要留一行浮层：状态栏是**共享**的，调试时 dap 的 `set_status` 一多，
纯状态栏提示会一闪就没（实测）；1 行浮层的宽度只有几十列、高度 1，配合 `avoid_panels`
几乎总能找到空位，而且在按键期间是持久的。

`avoid_panels`(默认开):提示框按 `helix.pane.list()` 里各 **PluginPanel** 的 `area` 挑一个
不重叠的角(首选仍是 `position`,其次另外三个角,全重叠时取重叠面积最小的)。
不开就是老行为 —— 固定 `position`,在 dapui 面板开着时会被糊住。

- `setup.plugins`（legacy `[plugins]`）的**顶层键**是全局插件设置(如 `plugin_dir`),不是某个插件的配置。
- 类型 / 枚举写错:该键报错并回退默认值,其余键照常生效 ——
  `filetree.refresh_ms: 期望 number，得到 string（用默认值）`。
- **拼错的键**会明确报出来:`filetree.show_hiden: 未在 define_config 中声明（已忽略）`。
  即"写了没生效"不会静默发生。
- 拼错的**段名**不报错:那个插件可能只是还没加载(懒加载),报了全是噪音。
- 显示位置:启动 / `:config-reload` 走**错误**级;插件加载后触发的那次重建走状态栏消息。
  多条错误时只有一条留在状态栏(后写的覆盖前面的)。

#### 3. 读取(插件侧)

```js
const cfg = helix.get_config("filetree") || {};  // 默认值 + 用户覆盖;未声明 → null
cfg.show_hidden;                                  // false

const sourced = helix.get_config("filetree", { withSource: true });
// { show_hidden: { value: false, source: "default" | "setup" | "runtime" } }
// setup = setup.plugins / legacy config.toml；runtime = :plugin-set / :plugin-toggle
const docs = helix.get_config_docs("filetree");   // [{key,type,default,doc,startup}] | null
```

- 每次调用返回**新对象**:改它不影响缓存,也不影响别的插件。
- **脚本顶层读也有值**(2026-10-23):`define_config` 之后紧接着 `const CFG = helix.get_config(..)`
  时缓存还没重建(重建发生在整段脚本跑完之后),`get_config` 会**就地按 schema + 用户覆盖算一次**
  ⇒ 拿到的是默认值 + 覆盖,不是 `null`。
- 没有声明过 `define_config` 的名字 → `null`(所以插件里习惯 `|| {}` 兜底)。
- **只读**:没有写入 API;改配置走编辑 `init.js`（legacy 为 `config.toml`）+ `:config-reload`。
- `get_config_docs` 是给**自建设置面板/帮助**用的原料(键名 + 类型 + 默认值 + 说明 + `startup` 标记),不是现成的设置 UI。
- `helix.settings()` 返回 `editor.*` 与 `plugins.<scope>.<key>` 的统一注册表数组；每项含 `path`、`kind`、`scope`、`key`、`value`、`source`、`startup` 与 `schema`（`type`/`default`/`options`/`items`/`doc`/`startup`）。`source` 与 `get_option`/`get_config` 的 `withSource` 一致。

#### 4. 什么时候重建(装了/换了插件不会读到 null)

schema 是在**插件脚本执行时**才注册的,所以"合并结果"必须在脚本跑完后重算。核心在下列时机重建:

| 时机 | 带上用户 `init.js setup.plugins`（legacy `config.toml`）覆盖 |
|---|---|
| 启动(init.js 全部脚本跑完) | 是 |
| `:config-reload` | 是(重读文件) |
| `:plugin-load` / `helix.load` / `helix.lazy` 首次触发 | 是 |
| `:plugin-reload` / `helix.reload_plugins()` | 是 |

#### 5. 什么时候**读**到新值,取决于插件自己

- **每次现取**(`helix.get_config` 写在 render / 命令回调里):`:config-reload` 后**立即生效**。
  现状:which-key、statusline、dashboard、picker、terminal(每次开终端时取)。
- **加载时缓存一份**(模块顶层 `const CFG = helix.get_config(...)`):改完配置要 `:plugin-reload`
  脚本才会重取。现状:filetree(以及示例 `examples/tabbar`)。
- 特例:`icons` 走 `helix.setup({ icons: { theme, glyph_set } })`，核心直接应用，`:config-reload` 后生效；
  旧的 `setup.plugins.icons.nerd_font` 仅作兼容映射（`false` → `glyph_set = "ascii"`）。

> 写新插件时优先"现取":用户改完 `init.js`（legacy 为 `config.toml`）+ `:config-reload` 就该看到效果。

运行期临时覆盖插件配置：

```vim
:plugin-set dapui.inline_values true
:plugin-set dapui.panel_size 50
:plugin-toggle dapui.inline_values
```

- 参数补全来自 `define_config` 的 schema：`<plugin>.<key>`；`plugin-toggle` 只列 boolean。
- 校验类型/enum，立即 `refresh_plugin_configs` 生效。
- **不写盘**：重启或 `:config-reload` 后回落 `setup.plugins` / `config.toml` 的值。
- 值里可以有空格：第二个参数按 raw 处理。

#### 6. 内置插件声明的键

> 下表沿用 TOML 段名表示作用域；`init.js` 对应 `setup.plugins.<plugin>`。

| 段 | 键 |
|---|---|
| `[plugins.dashboard]` | `enabled` / `logo` / `width` / `height` |
| `[plugins.filetree]` | `show_hidden` / `filter` / `git_status` / `persist` / `max_panels` / `close_on_esc`（详见 [`superpowers/specs/2026-11-02-filetree-search-design.md`](superpowers/specs/2026-11-02-filetree-search-design.md) §12） |
| `[plugins.statusline]` | `left` / `center` / `right`(段名数组)· `zones`(比例数组) |
| `[plugins.terminal]` | `shell` / `float_size` / `vterm_size` / `hterm_size` |
| `[plugins.which-key]` | `position` / `language`（默认 `en`，可切 `zh-CN`；运行时 `:which-key-language`） / `show_docs` / `avoid_panels` / `mode` / `popup_position` / `max_lines` / `popup_width` / `popup_height` / `popup_width_pct` / `popup_height_pct` / `show_scope_keys` / `min_entries` / `sort_by_frecency` / `keys_help_command` / `on_debug_hint`（默认 `off`） / `debug_workspace_mode`（默认 `off`，可选 `status`/`hintline`/`popup`…） |

##### 6.1 `setup.plugins.statusline`（legacy `[plugins.statusline]`）—— 内容、位置

三个区各一个**段名数组**(顺序即显示顺序),段间由核心插 1 空格 gap:

```js
helix.setup({
  plugins: {
    statusline: {
      // 默认 = LazyVim / lualine 风格：
      left: ["mode", "layers", "git", "file", "modified"],
      center: [],
      right: ["diagnostics", "filetype", "position", "percent"],
      zones: [1, 3, 2], // 放不下时的压缩权重(**注册时读一次** ⇒ 改后需 :plugin-reload)
    },
  },
});
```

legacy `config.toml` 同名字段写在 `[plugins.statusline]`。

statusline 固定**平直**，没有 `╭ ╮` / powerline 端帽（`corners` 字段已删除）。

可用段名:`layers` `mode` `file` `git` `diagnostics` `position` `percent` `modified`
`selections` `readonly` `encoding` `line-ending` `register` `chars` `indent` `filetype`
`cwd` `code-action` `workspace-diag` `spinner` `lines` `cpu` `mem`。

- 不写数组 = 上面的 LazyVim 默认布局;**拼错的段名会在状态栏里显示成红字 `!名字`**。
- 段不适用的那一帧返回空 ⇒ 自动隐藏(不会留双空格)。
- `layers` = **“我在哪几层”的唯一显示口**：输入层栈徽标，栈序 `│` 分隔 ——
  `TERM`(终端直通) · `DEBUG`(dap 停住) · `PANE`/`LOCKED`(平级模式)；
  一条都没有 ⇒ 整段隐藏。**旧 `window` 段（叶子类型图标）已删**：它读的 `ctx.window_mode`
  就是 `pane_mode != Normal`，而 pane 模式早有徽标 ⇒ 两格报的是同一件事；老配置里还写着
  `window` 不会报错（也不是红字 `!window`），只打一次日志提醒删掉。
- `cpu` / `mem` = **本进程(helix 自己)**的 CPU 与常驻内存,不是整机(默认布局不再显示;需要时把它们加进 `right`);
  字形取自核心图标表 `helix.icons.sys("cpu"|"mem")`(**只取 FA4 段 f000–f2ff 的字形**,
  其它区段在没带那套字形的 nerd font 上会显示成豆腐块);**有图标就只显示图标+值**(` 3%`),
  拿不到图标才带名字退回纯文字(`cpu 3%`):
  数据源是核心 API **`helix.proc_stats()`(跨平台)**:Linux 读 `/proc`、macOS 走
  `getrusage`+`task_info`、Windows 走 `GetProcessTimes`+`GetProcessMemoryInfo`;
  两条都按 1s 节流采样(状态栏是每帧钩子),首帧无基线 ⇒ `cpu` 不显示(多线程可 > 100%)。
  只有核心也拿不到(极旧二进制 + 非 Linux)时才隐藏。
- **弹性布局(2026-11)**:三个区先量内容宽度 —— 都放得下时**左贴左、右贴右、中居中于两者之间**,
  `zones` 完全不参与(以前按比例硬分宽 ⇒ 中区空着时那段宽度白扔,左边稍长就被截断);
  只有真放不下时才按 `zones` 压缩左右(中区让位)。
- `mode` 段显示 `NORMAL` / `INSERT` / `SELECT` 文本（LazyVim 风格），配色仍走
  `ui.statusline.<mode>`。
- **外部段**:其他插件可用 `helix.register_statusline_segment(name, fn)` 注册段，把 `name` 写进上面
  任一列表即生效；**内置段名优先**(同名时内置实现生效)，未注册的名字显示红字 `!名字`。

##### 6.2 `setup.plugins.<插件名>.keys`（legacy `[plugins.<插件名>.keys]`）—— 插件面板/弹窗的键位

键位写在**插件自己的配置表里**（不是 `keys`，那个命名空间归核心模式）。`init.js` 写法：

```js
helix.setup({
  plugins: {
    filetree: {
      show_hidden: false,          // 普通配置键，照旧
      keys: {                      // 主作用域：scope 名 = 插件名
        q: ":filetree-toggle",
        "C-s": ":filetree-focus-editor",
        help: { esc: ":filetree-help-close" }, // 辅助作用域：`filetree.help`
      },
    },
  },
});
```

legacy `config.toml`（仅在不存在 `init.js` 时读取）等价写法：

```toml
[plugins.filetree]
show_hidden = false            # 普通配置键，照旧

[plugins.filetree.keys]        # 主作用域：scope 名 = 插件名
"q"     = ":filetree-toggle"
"C-s"   = ":filetree-focus-editor"

[plugins.filetree.keys.help]   # 辅助作用域：scope 名 = `filetree.help`
"esc"   = ":filetree-help-close"
```

- 值写 `":命令"`（或裸命令名，或用宏 `"@:命令<ret>"`），**覆盖优先于插件声明**；`:config-reload` 即生效。
  命令**在插件加载之后**才解析（配置解析期只校验键名）⇒ 直接写插件自己的命令是合法的；
  真没有这个命令（插件没启用 / 拼错）会在启动后提示一次。
- 键名用**核心的键位写法**（`esc`、`C-s`、`S-Tab`、`j`）—— 与 `setup.keys.normal`（legacy `[keys.normal]`）同一套解析。
- 只支持**单键**（多键序列会警告并跳过）。
- 解析期不校验"有没有这个插件"（插件在 config 之后才加载）⇒ `[plugins.ghost.keys]` 会在启动后提示一次；
  已注册的作用域名见 `:keys` 的插件作用域分组（或 `:keys-buffer` 末尾的「插件作用域」段）。
- 一个插件可以有**多个作用域**：`setup.plugins.<名>.keys.<子名>`
  （legacy `[plugins.<名>.keys.<子名>]`）⇒ scope 名 `<名>.<子名>`
  （filetree 的 `?` 帮助就是这么声明"Esc=关闭"而不是 blur 的）。
- `keys.<任何名字>`（legacy `[keys.<任何名字>]`）现在只认 `normal`/`insert`/`select`/`debug`，
  其余在**解析期**就警告。

#### 7. 已知限制

- **`zones` 是注册态**(且现在只当"放不下时的压缩权重"):`setup.plugins.statusline.zones`（legacy `[plugins.statusline]`）只在
  `set_statusline` 注册时读一次 ⇒ 改比例要
  `:plugin-reload`;同段的 `left/center/right` 是每帧读,`:config-reload` 即时生效。
- **声明了却没人读的键已清零(2026-10-23)**:`filetree.show_hidden` 与 `examples/tabbar.max_labels` 已接线;
  另两个键**从 schema 删除**了,因为当前拿不到实现它们的数据 —— `filetree.refresh_ms`(boa 没有
  定时器)与 `examples/tabbar.show_dirty`(布局快照 `leafs` 里没有逐叶子的 buffer id)。写了会报
  `未在 define_config 中声明（已忽略）`,不会静默生效。
- 校验/告警一次只显示一条(见 §2)。
- `setup.plugins`（legacy `[plugins]`）顶层键目前只被捕获、没有读取入口(不存在 `get_config("")` 这种用法)。
- 不支持带点号的段(`[plugins.a.b]` 不是 `a` 的嵌套配置,`a` 只有 schema 时 `b` 会被当未知段忽略)。

#### 8. 实现位置

| 层 | 位置 |
|---|---|
| JS API(`define_config` / `get_config` / `get_config_docs` + 合并/校验) | `helix-js/src/config.rs` |
| schema 注册表 / 用户覆盖 / 合并缓存(**按宿主**,`HostState` 字段) | `helix-js/src/host.rs`、`helix-js/src/state.rs` |
| `[plugins]` TOML → JSON、启动与 `:config-reload` 时重建 | `helix-term/src/commands/typed.rs`(`build_plugin_configs`) |
| 插件 load/reload 后重建 | `helix-term/src/commands/typed.rs`(`refresh_plugin_configs`)、`helix-js/src/commands.rs`(`refresh_configs_after_load`) |
| 设计文档 | [`docs/superpowers/specs/2026-08-15-plugin-config-design.md`](superpowers/specs/2026-08-15-plugin-config-design.md) |

> 内置插件有两份副本:`plugins/`(源)与 `runtime/plugins/`(随软件分发)。
> 改完源要跑 `contrib/install-plugins.sh`;`cargo xtask api-check` 会校验两份逐文件一致。

---

##### 运行时选项：`helix.get_option` / `helix.set_option`

```js
helix.get_option("line-number");            // "absolute"
helix.get_option("line-number", { withSource: true }); // { value: "absolute", source: "defaults" | "config.toml" | "init.js setup" | "runtime" }
helix.set_option("line-number", "relative"); // 全局；下一帧生效
helix.set_option("soft-wrap.enable", true);  // 嵌套字段用 .
```

- 只支持 `editor.*`（`theme` / `keys` 有各自入口）；`get_option` 读宿主里的 `EditorConfig` JSON 快照。
- `get_option(path, { withSource: true })` 返回 `{ value, source }`，source 为 `defaults` / `config.toml` / `init.js setup` / `runtime`（`helix.set_option` 写入后标记 runtime）。`:config-explain` 保留更细的 `全局 config.toml` / `受信任 workspace .helix/config.toml` 说明；JS 视图把两者统一为 `config.toml`。
- `helix.settings()` 的 `editor.*` 条目与 `get_option` 共享值/来源/schema 缓存；`plugins.*` 条目与 `get_config` 共享合并缓存。`startup: true` 表示 schema 声明该设置需在启动期（首帧前/插件注册时）求值，例如 `editor.workspace-trust.*` 与 `statusline.zones`。
- `set_option` 是**入队**：Application 在命令边界反序列化进 `EditorConfig`（`deny_unknown_fields` 会拒绝拼错/类型不符），然后刷新 editor/terminal。
- 仅全局，没有 buffer-local 选项；需要按文件类型切换时用局部键位或显式 API（如 `set_readonly`）。
- `setup.editor` 是启动初值；运行期 `set_option` 覆盖它，重启后回到 setup。

### 4.7 事件

#### `helix.on(event, fn)`

| 事件 | 触发时机 | 回调签名 |
|------|---------|---------|
| `save` | 保存**前**(编辑先应用再保存 → format-on-save) | `(doc)` |
| `mode-change` | 模式切换后 | `(mode, doc)`，mode: `"normal"\|"insert"\|"select"` |
| `cwd-change` | 工作目录**真的**变了(`:cd` / `:lcd` / `:pop-directory`，发在 chdir **之后**) | `(doc, payload)`，见下方「cwd-change」 |
| `buffer-open` | `:open` 打开文件后 | `(doc)` |
| `buffer-close` | 关闭(quit/force_quit 路径)前 | `(doc)` |
| `doc-change` | 文档文本变化,编辑停顿 250ms 后(idle 防抖);**逐文档**派发(后台 buffer 的变更也发) | `(doc)` |
| `theme-change` | 主题变化后 | `(doc)`(同 buffer-open 签名) |
| `lsp-diagnostics` | 诊断更新 | `(docId, diags)` |
| `cursor-move` | 光标移动(帧级节流) | `(docId, {row, col, mode})` |
| `selection-change` | 选区变化(帧级节流) | `(docId, {count, primary})` |
| `component-event` | 组件鼠标事件 | `(id, {kind, x, y})`：`kind` = `click` / `hover` / `drag`，坐标是 surface 本地坐标；返回 `true` 消费（`click` 会先于节点 `onPress` 派发，可截获） |
| `term-open/term-activity/term-mode-change/term-exit/term-close/term-resize/term-title/term-key` | 终端系 | `(ptyId, ...)`；`term-activity` 传 view_id（嵌入面板隐藏终端有输出）(term-key 返回 normal/pass/consume/minimize/close) |
| `content-open` / `content-close` / `content-focus` / `content-blur` | 内容协议：内容打开/关闭/焦点变化 | `(doc, ev)`，`ev.content_id` / `ev.kind` / `ev.pane_id` / `ev.title` |
| `pane-content-change` | pane 的内容被替换 | `(doc, ev)`，字段同上 |
| `pane-mode-change` | 平级 pane 模式切换（Pane / Locked，含 `C-w r` / `C-w y` 子前缀标题） | `(mode, payload)`，`payload.mode` 同第一个参数 |
| `layout-change` | 布局变更后(分屏/关闭/浮窗/堆叠/raise/pin/embed;唯一汇聚点是 `Compositor::sync_layout_cache`) | `(kind, doc)`,`kind` 缺省时为 **`null`**(形状**恒定**,见文末) |
| `workspace-change` | user/debug 工作区切换（创建/切换/销毁调试工作区） | `{ active: "user" \| "debug", debug_exists: boolean }` |
| `startup` | 初始文件处理之后(启动完成) | `(doc, payload)`,见下方「startup 的 payload」 |

##### `cwd-change`：别在加载时缓存 cwd

```js
helix.on("cwd-change", (doc, ev) => {
  // ev.cwd      新目录（绝对路径）
  // ev.prev_cwd 旧目录；未知时为 null
  // 想跟随的用户态在这里重取：
  tree_root = ev.cwd;          // 别用加载时缓存的 helix.cwd()
});
```

- 事件发在 **chdir 之后** ⇒ 处理器里 `helix.cwd()` 已经返回新目录，两者应当相等。
- 只在**真的换成功**时发；`:cd` 到不存在的目录 → 报错、不发事件。
- 面板没开时也可以监听：这是插件刷新"自己缓存的 cwd"的唯一时机（核心里 cwd 一直是现读的）。

##### `startup` 的 payload

```js
helix.on("startup", (doc, ev) => {
  // ev.open_paths = 命令行让打开的东西数量(文件/目录参数 + --tutor + 管道 stdin)
  if (doc.path) return;        // 打开了文件
  if (ev.open_paths > 0) return;  // 指向目录(会弹选择器)/ --tutor / 管道内容
  open_welcome_screen();       // 只有这里才是真正的"空启动"
});
```

**为什么不用 `doc.path` 一处判断**(两次实测 bug 的结论):下面三种情况当前 buffer **没有路径**,
但用户**已经指定了要打开什么** —— 只看 `doc.path` 会误判成空启动:

| 启动方式 | 当前 buffer | `open_paths` |
|---|---|---|
| `hx`(无参) | 无名空 buffer | **0** |
| `hx note.txt` | 有路径 | 1 |
| `hx <目录>` | 无名空 buffer + **文件选择器浮层** | 1 |
| `hx --tutor` | tutor 内容(刻意 `set_path(None)`) | 1 |
| `cat x \| hx` | 管道内容(无路径) | 1 |

`doc-change` 的 `doc` 额外带 `changes`(防抖窗口内变更的**合并范围**,无变更时 `[]`)：

```js
helix.on("doc-change", (doc) => {
  doc.type     // "doc-change"
  doc.path     // 被改的文档（后台 buffer 也在内）
  doc.doc_id   // 逐文档派发时靠它分辨（同一轮 idle 可能来多条）
  doc.changes  // [{ oldRange: {start:{row,col}, end:{row,col}},
                //    newRange: {start:{row,col}, end:{row,col}} }]
});
```

**逐文档**：所有有变更的已打开文档各发一条（当前文档**最后**发）。后台文档的 `doc` 是它自己的
快照（`path`/`text`/`changes` 都是它的），但**没有光标** ⇒ `cursor` 恒为 `{row:0,col:0}`、
`selection` 为零长。想据此刷新缓存的监听方只该看 `path`/`doc_id`/`changes`。

**首次见到某文档不发事件**（只登记 revision）：否则启动后第一轮 idle 会给每个打开的文件发一条。

- 合并语义:窗口内多次变更合并为包围范围(old = 各 old 起点最小..终点最大,new 同理);单次变更即其本身。
- 坐标是各变更发生时刻的坐标(非当前文本),窗口语义由插件自行处理。
- `doc` 与命令的 `ctx.doc` 同构(含 cursor 与编辑方法)。
- 同事件可注册多个处理器,按注册顺序调用;处理器抛错 → 状态栏报错,不阻断主流程。
- `save` 处理器编辑 = 保存前变更(一次撤销)。

```js
// format-on-save：保存时清理行尾空白
helix.on("save", (doc) => {
  const lines = doc.text.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const t = lines[i].replace(/[ \t]+$/, "");
    if (t !== lines[i]) doc.replace(i, t.length, i, lines[i].length, "");
  }
});
```

**优缺点**
- 优点：事件丰富(文档/模式/终端/光标/诊断);多处理器按序;抛错不阻断;doc-change 带合并范围(自动格式化/补全联动基础)。
- 局限：除 `doc-change` 外的事件只带**当前**文档(其他分屏不触发);doc 是只读快照 + 编辑队列;`save` 前触发语义需注意(编辑在保存前应用);doc-change 250ms 防抖(快速连续输入会合并)。

##### `layout-change`:形状**恒定** `(kind, doc)`

`kind` 是种类字符串,或本次变更没有种类时的 **`null`**;`doc` **恒在第二参**。

```js
helix.on("layout-change", (kind, doc) => {
  helix.echo(`layout: ${kind ?? "(无种类)"}`);
});
```

- **种类取值**(`helix-term/src/commands/typed.rs` 里 10 处 `set_layout_change_kind`):
  `split` / `close` / `float` / `embed` / `raise` / `pin` / `stack-create` / `stack-activate` / `stack-remove`。
- **`kind === null` 是常见情形,不是 bug**:`sync_layout_cache()` 有 37 处调用点,设种类的只有 10 处（实测 `grep`）
  ⇒ 多数路径不带种类。
- **历史坑(2026-10-13 已修)**:此前缺种类时只传 `[doc]`(没有占位参数)⇒ 写 `(kind) => …` 的插件会
  **静默**把事件 doc 对象当成 kind;而 `(doc) => …` 又会在带种类的路径上把 kind 当 doc。现在两条
  路径形状一致 ⇒ 判 `kind === null` 即可。回归测试:`helix-js/src/lib.rs` 的
  `layout_change_args_are_kind_or_null_then_doc`。
- **触发时机**:唯一汇聚点是 `Compositor::sync_layout_cache`,布局真的变了才发。
- **排障**:该事件的处理器抛错只见 `log::warn`(`compositor.rs`),**不**走状态栏;用 `:log-open` 看日志。

---

### 4.8 UI、面板与鼠标

#### 弹窗

##### `helix.open_popup({ render, onKey?, onClose?, width?, height?, position?, layer? })`

JS 渲染的覆盖层弹窗(模态层;同 `layer` 重复 `open_popup` 替换同层,不同 layer 叠层并存)。返回弹窗 id。

```js
helix.open_popup({
  width: 40, height: 10,                     // 可选:尺寸上限(clamp)
  position: { row: 5, col: 10 },             // 可选:屏幕锚点
  render: (focus, ctx) => [                  // focus = 焦点节点 id 或 null(见组件树)
    { text: "Error: ", style: "error" },     // 样式行:style = 主题 scope 名
    "普通行",                                // 或纯字符串
  ],
  onKey: (key, doc) => {                     // key 见下;doc 可编辑
    if (key.name === "Enter") { doc.insert(doc.cursor.row, doc.cursor.col, "x"); return "close"; }
    if (key.name === "Down") return "handled";
    return "ignore";                         // 事件穿透
  },
  onClose: () => { /* 弹窗关闭时 */ },
});
```

- **render 返回两种形式**:字符串/`{text, style}` 数组(行 API),或 `helix.el` 组件树(见下)。
- **尺寸**:`width`/`height` 支持数字(px;锚点模式 = 尺寸上限 clamp)或 `"NN%"` 字符串(0<NN≤100 = 视口百分比,center/bottom 模式且须两轴成对)。
- **layer**:可选字符串,缺省 `"plugin-popup"`(旧调用零破坏)。同 layer 再 open 替换同层;不同 layer 叠层并存。
- **keep_pane_mode**:可选布尔(默认 `false`)。`true` 时打开该层**不退出 `Pane` 平级模式**,用于 which-key 这类非模态提示层;普通弹窗不要设(它们需要退出平级模式才能收到键)。
- **delegate_unhandled**:可选布尔。`true` 时外层**不做 Esc 自关 / PageUp/Down 滚动兜底**——onKey 返回 `"ignore"` 的键直接透传给编辑器。缺省按位置取默认：`"bottom"` 为 `true`（历史行为），`"center"` / 锚点为 `false`。which-key 的 `bottom`/`center` 分页浮层都显式传 `true`。
- **position**:缺省 → 锚点式(参照光标/内容自适应);`{ row, col }` → 屏幕锚点(均现状);`"center"` → 居中浮层;`"bottom"` → 贴底浮层(缺省整宽，预留 statusline 一行，不进入 LayoutTree)。百分比 → 视口比例;px → 固定尺寸,超视口钳满屏;center 无尺寸约定 80%×80%。内容区 = 矩形去边框,溢出由 JS 侧 `el("scroll")` 自理。`bottom` 的未消费按键会**直接透传**给编辑器（外层不吞 Esc/PageUp/PageDown），关闭由 `onKey` 自己负责。
- **onKey 返回值**:`"close"`(关闭并触发 onClose) | `"handled"`(消费) | `"ignore"`(穿透)。未识别 → `"handled"`。
- 未提供 `onKey` 时:Esc 关闭,其余穿透。
- `key` 对象:`{ name, shift, ctrl, alt }`;name:字符键/Enter/Esc/Tab/Backspace/Delete/Insert/方向键/Home/End/PageUp/PageDown/F1..F12。
- onKey 的 `doc` 同命令 ctx.doc(编辑 = 一次按键一个事务)。

**优缺点**：优点：模态清晰、onKey 三态返回;同层替换、异层并存(主窗 + 叠层菜单/信息);center/bottom 浮层比例尺寸。局限：不传 layer 时同层 open 替换前一个(无多弹窗);百分比仅 center/bottom 且须成对;Shift-Tab 不可表示。

#### 绘制原语(`helix.draw`)

组件树负责**流式布局**(col/row/flex),但"在 (10,10) 画一个 20×5 的框"这种**绝对坐标**
画法它做不了。`helix.draw.*` 补这层:一次 render 里按顺序发几条 op,最后
`return helix.draw.done()` 交给宿主。

```js
helix.open_popup({
  width: 40, height: 12,
  render: () => {
    helix.draw.rect(0, 0, 20, 5, { border: "round", title: "日志", style: "ui.popup" });
    helix.draw.text(2, 1, "hi 中文");
    helix.draw.fill(2, 3, 16, 1, { style: "ui.selection" });   // 铺底色
    helix.draw.hline(0, 5, 20);                                // 分隔线
    helix.draw.vline(21, 0, 6);                                // 竖分隔
    return helix.draw.done();
  },
});
```

| API | 说明 |
|---|---|
| `rect(x, y, w, h, opts?)` | 矩形。`opts.border`: `plain`(缺省)/`round`/`double`/`thick`/`none`;`opts.title`: 画在上边框;`opts.fill`: `true`(用 `style` 填)或 scope 名;`opts.style`: 边框/整块的 scope |
| `fill(x, y, w, h, opts?)` | 无边框填充块。缺省铺带 `opts.style` 的**空格**(TUI 里"上底色"的手段);`opts.ch` 给单字符纹理 |
| `hline(x, y, len, opts?)` / `vline(...)` | 单字符重复线(缺省 `─` / `│`,可用 `opts.ch` 换) |
| `text(x, y, s \| [{text,style}], opts?)` | 按坐标写文字,`opts.maxWidth` 限宽(列) |
| `braille(pts, opts?)` | **半像素点阵**:`pts` = `[[dx,dy], …]`(1 列 = 2 点、1 行 = 4 点),同格的点 OR 成一个盲文字符;适合曲线/散点/细粒度进度 |
| `push_clip(x,y,w,h)` / `pop()` | **显式裁剪区**:区间内产生的 op 只在矩形内可见(坐标仍绝对);忘记 pop 时 `done()` 兜底闭合 |
| `push_scroll(x,y,w,h,{dx,dy})` / `pop()` | **滚动容器**:矩形同时是裁剪区,内部坐标减去 `(dx,dy)` 后显示(**内容坐标系**)⇒ 长列表画一次、滚动只改 `dy` |
| `done()` | **必须 `return`**;它把本帧 op 交给宿主 |

> **完整样板**(两个真实插件,照着抄):
> - `plugins/picker/plugin.js` —— **内置 picker 渲染器**:圆角外框 + 标题、查询行、列表、底栏
>   分隔、`fill` 打选中行底色、`push_scroll` 装列表(滚动只改 `dy`)、`vline` 画滚动条、状态行;
> - `plugins/filetree/plugin.js` —— **侧边面板骨架**:头(根名 + 开关标记)+ 分隔线 +
>   `push_scroll` 装的滚动树(缩进/图标/选中底色/当前文件标记),窗口与滚动位置由两个
>   纯函数 `window_rows` / `scroll_top` 算(node 单测钉住)。

约定(定死,别猜):

- `(0,0)` = 组件(弹窗/面板)可视区左上角;**越界自动裁剪**,不报错。
- 样式 = 主题 scope 名(与 `el`/状态栏同一语义);自定义颜色先 `set_theme({scope: …})` 注册。
  `set_theme` 是**合并**语义(不清掉别人的 scope),`{}` = 清空,详见 §4.10。
- 宽字符(CJK/全角)占 **2 列**;后续写格落在它的第二列时,该字会被清成空格(不会出现半个汉字)。
- **画布不参与交互**:Tab 焦点/点击仍由 `el("button")` / `el("input")` 承担。要"框里有按钮",
  用 `el("box")`(下面)或在画布旁放节点树。
- 同一次 render 里"画了但返回行数组" ⇒ 按**返回的值**渲染,op 丢弃(既有契约不变);
  手写 `{type:"draw"}` 而没调 `done()` ⇒ 明确报错。

##### 滚动容器(内容坐标系 + 偏移)

长列表/长文档的常见需求:"内容按自己的坐标画一次,滚动只改偏移"。`push_scroll` 就是这个:

```js
let top = 0;                                  // 已滚过的行数
render: () => {
  helix.draw.push_scroll(0, 0, 30, 6, { dy: top });
    for (let i = 0; i < 200; i++) {           // 200 行只按内容坐标画
      helix.draw.text(2, i, `第 ${i} 行`);      // "屏幕第 0 行" = 内容第 top 行
    }
  helix.draw.pop();                           // 矩形之外的内容自动被裁掉
  return helix.draw.done();
}
```

- **语义**:屏幕位置 = 内容坐标 − `(dx, dy)`;`dy = 10` = "已滚过 10 行",内容第 10 行顶到容器上沿。
- **容器位置不平移坐标系**(与 clip 同一条纪律):容器在 `(2,1)` 时内容也要写 `(2,1)` 起。
- 嵌套:`push_scroll` 套 `push_clip`/`push_scroll` 都行,偏移**相加**、裁剪取**交集**;
  `pop()` 只闭**最内层**(所以混用不会错配)。
- 宽字符跨容器边界 ⇒ 整字丢弃(不会出现半个汉字)。
- 与组件树里的 `el("scroll")` 不同:后者是**布局期**"只保留最后 N 行",这里是**绘制期**的
  裁剪 + 平移,能配合绝对坐标与 braille。

##### 半像素(braille)与裁剪区

```js
render: (focus, { width, height }) => {
  // 裁剪区:右半边画波形,左半边画文字 —— 两边互不越界
  helix.draw.push_clip(0, 0, 10, 4);
    helix.draw.text(0, 0, "left only, clipped at col 10");
  helix.draw.pop();

  // braille:1 列 = 2 点、1 行 = 4 点 ⇒ 8 倍分辨率
  const pts = [];
  for (let dx = 20; dx < 60; dx++) {
    const dy = 2 * 4 + Math.round(2 * Math.sin(dx / 4));   // 点坐标
    pts.push([dx, dy]);
  }
  helix.draw.braille(pts, { style: "ui.text" });
  return helix.draw.done();
}
```

- 点坐标是**绝对**的(`x` 以**点**为单位:列 `c` 的左边 = `2c`),不是相对裁剪区。
- 同一格的多条 braille op:**后画的覆盖**先画的(格子只能放一个字符 + 一份样式)。
  要叠加多个系列,就在 JS 里先把点合并成一个数组再调一次。

#### 显示宽度工具(`helix.text`)

与渲染器**同一张宽度表**,替代各插件自己写的 `dw()`/`cut()`:

```js
helix.text.width("中文")            // 4(CJK 占 2 列)
helix.text.truncate("中文字", 3)     // "中"(不会切出半个宽字符)
helix.text.pad("ab", 6, { align: "right" })   // "    ab";align: left(缺省)|right|center
```

#### 组件树(el)

`render` 可返回嵌套组件树(旧行数组仍兼容)。节点由 `helix.el(type, arg, opts)` 构造:

```js
// text:单行文本。arg 为字符串或富文本段数组(一行多色)
helix.el("text", "hello", { style: "error", width: 20 })
helix.el("text", [ { text: "标题 ", style: "error" }, { text: "尾注", style: "comment" } ])

// row / col:水平并排 / 垂直堆叠(gap = 间距)
helix.el("row", [child, child], { gap: 1 })
helix.el("col", [child, child], { gap: 0 })

// box:带边框的容器。框是绘制原语,children 在**框内**按 col 布局;
// width/height 是**外框**尺寸(含边框)。里面的 button/input 照旧可聚焦。
helix.el("box", [child, ...], { border: "round", title: "标题", width: 30, height: 8, style: "ui.popup" })

// scroll:高度裁剪容器(保留最后 height 行)
helix.el("scroll", [child, ...], { height: 10 })

// button:可聚焦按钮,渲染为 [ label ],Enter/Space 触发 onPress
helix.el("button", "run", { id: "btn1", onPress: () => helix.echo("pressed") })

// input:可聚焦输入框。value 由引擎权威维护(JS 传值仅初始化),渲染带光标 "|";
// 编辑键自动改值触发 onChange;导航键走 onKey;multiline: true → 多行输入(Enter 换行/Up-Down 行间)
{ type: "input", id: "q", value: "abc", width: 20, multiline: false,
  onChange: (v) => { }, onKey: (k) => { } }
```

##### 焦点系统

- `button`/`input`(有 `id`)自动成为可聚焦节点;`render(focus, ctx)` 的 `focus` = 当前焦点节点 id。
- **Tab** 在可聚焦节点间循环(无 Shift-Tab);button 上 Enter/Space → onPress。
- **鼠标**：点击命中带 `id` 的节点 ⇒ 设焦点 + 触发 `onPress`；同时先派发一次
  `component-event`（`kind: "click"`，坐标为 surface 本地坐标，处理器返回 `true` 可截获）。
  `Moved` / `Drag` 分别派发 `"hover"` / `"drag"`（不消费，正文仍能处理鼠标）。
  命中几何由 `comp_layout::hit_test` 计算：`Col`/`Row`/`Box`/`Button`/`Input`/`Text` 精确；
  `flex` 与超长换行是近似值。
- input 上:字符/Backspace/Delete 编辑触发 onChange;Left/Right/Home/End 移光标不触发;Up/Down/Enter 走 onKey(单行)/行间移动(多行)。
- 强制改值:`helix.set_input_value(popup_id, node_id, value)`;弹窗关闭自动清理 input 状态。
- 面板节点焦点**需显式开启**：`open_panel({focusable: true})` 后面板 render 才收到 `focus`，并启用 Tab 循环 / Esc 取消 / 节点按键直达；未开启时面板 render 收到 `focus = null`（见 plugin-api §5 已知限制）。

##### 布局与性能

- `text.width` 是截断上限;row/col 拼接堆叠;scroll O(内容) 而非 O(视口)。
- 多 span 行不坍缩(一行多色);渲染走脏格 diff(只写变化的格)。

**可复用构造器**：`helix.load("widgets")` 返回 `list` / `table` / `form` / `tabs` / `button` / `row` / `col` / `box`
（`plugins/widgets/plugin.js`），基于上面的 `el` 树，点击/Enter 自动走 `onPress`。

**优缺点**：优点：声明式树 + 引擎权威 input(onChange 自动)+ 焦点系统 + 鼠标命中 + 脏格 diff。局限：scroll 全量布局(大列表卡);`flex`/换行后的命中是近似值;面板节点焦点需显式开启;Shift-Tab 无。

#### 侧边面板

##### `helix.open_panel({ side, size, render, onKey?, onClose?, focusable? })`

返回面板 id。面板是**布局树叶子**:真实收缩编辑器布局(切分活动叶子,推挤而非覆盖)。

```js
const id = helix.open_panel({
  side: "right", size: 30,
  render: (focus) => [ "面板内容" ],
  onKey: (key, doc) => { /* 同 open_popup 语义 */ },
  onClose: () => { /* 面板关闭时 */ },
});
```

- 关闭:`helix.close_panel(id)` 或 onKey 返回 "close";`move_panel(id, side)` 换边。
- `focusable: true` → **面板内** `button`/`input` 节点的 Tab 焦点路由(批次 7 能力)。
  ⚠️ 它**不是**"面板能不能接收按键"的开关:面板打开后本身就是布局的活动叶子,
  `onKey` 直接收键(`tests/test/window_rail.rs` 有断言)。
- `rail: true` → **侧栏轨道**:贴 root 边缘、固定全高、不参与窗口分割,注册即聚焦;
  rail 上 `Esc`/裸 `l` 回主区。**全局只能有一条 rail** —— 注册新的会取掉旧的,
  所以两个侧栏插件都用 rail 会互相驱逐(需要并存就别用 rail)。

**优缺点**：优点：真实布局收缩(非覆盖),可换边;focusable 焦点路由。局限：render 无节点焦点(focus=null);内容需自维护命中。

#### 界面定制

##### `helix.set_statusline(fn, opts?)`

```js
// ① 纯文本（与内置状态栏共存）
helix.set_statusline(({ mode, path }) => " N " + path);

// ② 富文本：每段自带主题色 + 分区，整行接管
helix.set_statusline(
  () => [
    { text: " N ", style: "ui.statusline.insert" },
    { text: "main.rs" },
    { text: " 2 errors ", style: "error", zone: "right" },
  ],
  { replace: true, zones: [1, 0, 1] },
);

// 返回 null → 隐藏状态栏；未注册 → 内置状态栏
```

`fn(ctx)` 的 `ctx` 是完整的 `StatuslineCtx`（`path`/`mode`/`cursor`/`total_lines`/`modified`/`diagnostics_*`/`window_mode`/`active_leaf_type`/`read_only`/`encoding`/`line_ending`/`register`/`file_type`/`cwd`/`workspace_diagnostics_*`/`spinner` …，字段与 `helix-js/src/types.rs::StatuslineCtx` 一一对应；完整签名见 `plugins/helix.d.ts`）。

- 返回数组 = **富文本**：`{ text, style?, zone? }`，`style` 是主题 scope 名（解析失败/省略 = 跟随状态栏基样式）。
- 段间**自动插 1 空格** gap（首段前不插）；`zone` 缺省 `"left"`（`replace: true` 时才分区）。分区是**弹性**的：内容放得下就左/右/居中（`zones` 不参与），真放不下才按 `zones` 压缩。
- `replace: true` 时内置组件（模式/文件名/位置…）不渲染，整行归插件。

**优缺点**：优点：整行接管 + 逐段真主题色（不是 ANSI 拼接），分区比例可调；`null` 隐藏。局限：纯文本形态无富文本段；钩子**每帧**都调（实测 `statusline` 是最热的 JS 入口），里面不要跑重活。

> 回归锁：`plugin_statusline_parts_have_per_part_style`（断言每段 fg 各自等于 `theme.get(scope).fg`）。

##### `helix.set_buffer_icon(fn)`

`fn(path) -> string | null`:bufferline/文件树图标(核心默认用 `helix.icons.file(path)`,一般不必覆盖)。**优缺点**：优点：load 即注册;null 无图标。局限：只返回字符,无样式。

##### `helix.set_completion_icon(fn)` / `helix.set_completion_render(fn)`

kind 列图标钩子 + 候选行渲染钩子(详见 plugin-api §2「弹窗 / 组件树 / 面板 / 界面定制」):

```js
helix.set_completion_icon((k) => helix.icons.completion(String(k)));  // 轻量,每行一个字符
helix.set_completion_render((ctx) => [                             // 整行 JS 画
  { type: "text", text: `${ctx.label}  ${ctx.kind}`, style: "ui.completion" },
]);
```

- 行钩子注册时整行由 JS 画(图标钩子被绕过);行钩子回退原生两列时图标钩子生效。
- `ctx = { label, kind, kindNum, provider, detail, deprecated, matchIndices }`。
- ⚠️ 行钩子每帧每候选行调用——不要跑重逻辑(实测 ~275µs/行,20 行/帧 ≈ 5.5ms)。

**优缺点**：优点：补全 UI 全可定制(图标/列/source 标签);未注册/抛错回退原生。局限：行钩子性能有上限;图标不能带样式;行钩子内容拼进第一列(多列破坏对齐)。

##### `helix.set_diagnostic_icons({ error?, warning?, info?, hint? })`

诊断标记列图标(未设置用默认 ●)。**优缺点**：优点：任意字符串(nerd font)。局限：整体替换;非字符串忽略。

##### `helix.set_component_render(id, fn)` / `helix.get_component_state(id)` / `helix.set_keymap_hint(fn)`

**`{ pure: true }`:跳过整次 JS 调用。** 声明"我的渲染**只依赖宿主传入的输入**"(focus + ctx 尺寸 +
调用前宿主喂给这个组件的快照),宿主才会按输入签名缓存 —— 命中时**连回调都不调**(每帧渲染的组件
如 picker 受益最大)。声明了却实际读了主题/缓冲区等外部状态 ⇒ UI 不会更新;不声明则永远是安全的
逐帧真渲染。

**脏渲染**:`fn` 返回**显式 `null`** 表示"自上次以来无变化",宿主会**复用上次内容**并跳过
本次解析(省一次转换/分配);何时脏由插件决定,因此不会出现"宿主以为没变其实变了"的陈旧 UI。
注意**首次**调用必须真的返回内容(首次返回 `null` 会报错,因为无内容可复用);而 `undefined`
(例如忘了 `return`)仍按原来的"返回值非法"报错 —— 这是有意的:忘返回是真 bug,不该被静默成陈旧 UI。

组件外观 JS 绘制 + 组件状态读取 + which-key 提示:

```js
helix.set_component_render(tid, (ctx) => [{ type: "text", text: " " + (helix.get_component_state(tid).title || "term") }]);
helix.set_keymap_hint((ctx) => ({
  text: ctx.entries.map(e =>
    e.keys + " " + e.doc + (e.owner ? `  ← ${e.owner}` : "")
  ).join("\n"),
  position: "bottom-right",
}));
```

`ctx` 形状：

```ts
{
  title: string;
  mode: "normal" | "insert" | "select" | null;
  prefix: string | null;   // 空白分隔，例如 "g" / "C-w" / "space w" / "space G b"
  entries: {
    keys: string;
    doc: string;           // 无 doc 时回退命令名；空前缀回退 [prefix]
    command: string | null;
    owner: string | null;  // 插件绑定来源；核心绑定为 null
    kind: "command" | "macro" | "sequence" | "node";
  }[];
}
```

**优缺点**：优点：组件外观全定制(标题条/标签条);提示位置可配;null 隐藏;所有
`helix.map` 绑定自动出现，不需要 which-key 逐插件配置。局限：网格渲染留 Rust(JS
只能画行级内容);提示回调只在前缀 pending 时调用，不是每帧。

##### `helix.set_picker_render(fn)`

内置 picker 的**整块**外观由 JS 绘制；核心仍负责匹配、分页、预览、模态键和数据源。回调收到：

```ts
{
  width: number; height: number;
  title: string;
  query: string;
  prompt_cursor: number;
  matched: number; total: number;
  cursor: number; offset: number;
  running: boolean;
  preview: boolean;
  rows: string[][];
}
```

返回 `helix.draw.done()` 或 `RenderLine[]`。未注册 / 抛错 / 返回空 ⇒ 回退 Rust 原生 picker。
`helix.set_picker_render(null)` 清空；插件卸载时按属主自动清空。优先级：旧的
`set_component_render(id)` / 默认 `set_component_render(0)` 优先于整块 picker 渲染器。
详见 §4.10。

##### `helix.set_prompt_render(fn)`

`:` 命令行的**整块**外观由 JS 绘制；核心仍负责输入编辑、补全、历史、doc 与按键。
只对命令模式启用（`/` 搜索等走原生）。回调收到：

```ts
{
  width: number; height: number;
  prefix: string;              // ":" / "/" …
  line: string;                // 不含前缀的输入
  cursor: number;              // 光标前的显示列宽
  suggestion: string | null;   // 空行时的历史建议
  doc: string | null;          // 当前输入的首行 doc
  completions: { text: string; style: string | null; doc: string | null }[];
  selected: number | null;
}
```

返回 `helix.draw.done()` 或 `RenderLine[]`。未注册 / 抛错 / 返回空 ⇒ 回退原生
`Prompt`。`helix.set_prompt_render(null)` 清空；插件卸载时按属主自动清空。
渲染器采用透明合成：只写带 style 的格子，未绘制的区域保留编辑器内容。

`plugins/commandline` 的配置写在 `init.js`：

```js
helix.setup({
  plugins: { commandline: { max_rows: 8, show_docs: true } },
});
```

---

##### widgets 组件库（`plugins/widgets/plugin.js`）

`const w = helix.load("widgets")` 返回一组基于 `helix.el` 的**纯构造器**（不自动开面板，也不注册命令）。
它们只负责拼树；焦点、Enter/Space、鼠标点击全部由核心的 `button`/`input` 路由到 `onPress`。

| 构造器 | 参数 | 说明 |
|---|---|---|
| `w.list(items, opts)` | `label(item,i)` · `idOf(item,i)` · `onSelect(item,i)` · `prefix`/`suffix` · `gap` | 竖排列表，每项一个 button |
| `w.table(rows, columns, opts)` | `columns: string[]` · `separator` · `headerStyle` · `cellStyle` · `width`/`height` · `onSelect(row,i)` | 表头 + 整行可点（每行一个 button） |
| `w.form(fields, opts)` | `fields: [{id,label,value?,width?}]` · `onChange(id,value)` · `onSubmit(values)` · `submitLabel` | input 行 + 提交按钮 |
| `w.tabs(items, active, opts)` | `label(item,i)` · `idOf(item,i)` · `onSelect(item,i)` · `active` 是索引 | 一行 tab button；`active` 用选中样式 |
| `w.text(value, style)` / `w.button(id,label,onPress,opts)` | — | 底层 `el` 封装 |
| `w.row/col/box(children, opts)` | `gap` / `flex` / `border` / `title` / `width` / `height` | 布局容器 |

```js
const w = helix.load("widgets");
helix.open_panel({
  side: "left", size: 40,
  render: () => w.list(items, {
    label: (it) => it.name,
    idOf: (it) => "item-" + it.id,
    onSelect: (it) => helix.echo("pick " + it.name),
  }),
});
```

局限：`list`/`table` 是普通 `col`（不是虚拟滚动）；大列表请自行配合 `scroll` 的 `offset`，
或者按行数分页。`flex`/超长换行的命中几何仍是近似值。

### 4.9 统一对象模型

>
> **状态**：Phase 2 提供身份 + buffer/window 快照 + 受控写入 + 关系查询；
> Phase 3/4/5 分别把 command、keymap、var 接入同一套 `{kind,id,gen}` 引用。
> 终端网格与通用视图仍未接；不要把这个命名空间当成“所有 Rust 内部对象已动态化”。

#### 目标

Emacs 的自由来自“编辑器主体和扩展代码共用一套对象模型”。这个 fork 不能把 Rust 内部
全部动态化，但可以先给 JS 一层**稳定引用**：

```text
{ kind, id, gen }
```

- `kind`：`buffer` / `window` / `pane` / `content` / `command` / `keymap` / `var`
- `id`：buffer/window/pane/content 是数字；command/keymap/var 以后可以是字符串
- `gen`：宿主分配的代次。对象关闭后旧引用的 `gen` 不再匹配，`describe()` 会明确报错，
  `alive()` 返回 `false`

这样插件可以安全地缓存引用，而不会在对象被关闭、槽位被复用后悄悄操作到“另一个对象”。

#### 通用 API

```js
helix.objects.kinds()
// → ["buffer","window","pane","content","command","keymap","var"]

helix.objects.list("buffer")
// → [{ kind:"buffer", id:1, gen:3 }, ...]

helix.objects.get("window", 100)
// → { kind:"window", id:100, gen:1 } | null

helix.objects.current("buffer")
// → 当前文档引用 | null
helix.objects.current("window")
// → 焦点窗口引用 | null
helix.objects.current("pane")
// → focused=true 的布局叶子 | null

helix.objects.describe(ref)
// → 快照字段 + { kind, id, gen, alive:true }
// 过期/未知引用：throw Error（错误信息带当前 gen）

helix.objects.alive(ref)
// → true / false（过期不 throw）

helix.objects.relations(ref)
// → { buffer_ids:[], window_ids:[], pane_ids:[] }
```

##### `describe` 返回什么

`describe` 是“对象快照 + 身份”的合并结果。例如 buffer：

```js
const ref = helix.buffer.current_ref();
const info = helix.buffer.describe(ref);
// {
//   id: 1, path: "/tmp/a.txt", name: "a.txt", dirty: false, readonly: false,
//   language: "rust", kind: "buffer", gen: 3, alive: true
// }
```

window 的快照字段：

```js
const w = helix.window.current();
const info = helix.window.describe(w);
// {
//   id: 4294967297, buffer_id: 1, pane_id: 5,
//   focused: true, area: { x:0, y:0, w:80, h:24 },
//   selection: {
//     anchor: { row:0, col:1 }, head: { row:0, col:4 },
//     ranges: [ { anchor:{row:0,col:1}, head:{row:0,col:4} } ],
//     primary: 0
//   },
//   scroll: { anchor:0, horizontal:0, vertical:0 },
//   kind:"window", gen:1, alive:true
// }
```

`pane` 有 `id/kind/place/focused/fixed/pinned/stack/area`，`BufferLeaf` 还会有
`view_id`。没有全文、终端 grid；这些是后续 Phase。

#### Buffer 便捷 API

```js
const b = helix.buffer.current_ref(); // 当前 buffer 引用，拿不到为 null
const byId = helix.buffer.ref(1);     // 按数字 id 取引用，不存在为 null
const info = helix.buffer.describe(b); // 等价于 objects.describe，但要求 kind=buffer

helix.buffer.list(); // 原有快照；每项有 readonly（doc.readonly || doc.readonly_forced）
```

##### Buffer 写操作

所有写操作先入队为 `UiRequest::ObjectOp`，再由主线程 `apply_ui_requests` 应用；
JS 不直接持有 `Document` / `Rope`。

```js
// 单选区；行/列都是 0-based，列按字符计
helix.buffer.set_selection(b, {
  anchor: { row: 0, col: 1 },
  head: { row: 0, col: 4 },
});

// 多选区：数组形态，Rust 侧按位置排序，primary = 排序后末位
helix.buffer.set_selection(b, [
  { anchor: { row: 0, col: 2 }, head: { row: 0, col: 4 } },
  { anchor: { row: 2, col: 1 }, head: { row: 2, col: 3 } },
]);

// 切换强制只读（编辑闸门，不是文件权限位）
helix.buffer.set_readonly(b, true);

// 保存：直接走 Editor::save 的异步保存队列
helix.buffer.save(b);

// 异步读取文本；默认整篇，也可以给 0-based 行列范围（列按字符计）
const all = await helix.buffer.text(b);
const part = await helix.buffer.text(b, {
  start: { row: 1, col: 0 },
  end: { row: 3, col: 0 },
});
```

`buffer.text` 在主线程取 Rope 快照后兑现 Promise，不把 `Rope` 暴露给 JS。
行/列越界或 `start > end` 会被 reject；范围是半开区间。

`buffer.set_selection` 应用到**第一个正在显示该 buffer 的 window**；要精确写某个窗口，
用 `helix.window.set_selection`。

#### Window 便捷 API（Phase 2）

`window` 对应 Rust 的 `View`（编辑视口），不是 `LayoutTree` 的叶子。一个窗口可以被
`BufferLeaf` 承载，也可以由主 `EditorView` 渲染（未认领视图）；后者 `pane_id` 为 `null`。

```js
const wins = helix.window.list();      // 全部窗口引用
const w = helix.window.current();      // 焦点窗口 | null
const byId = helix.window.ref(100);    // 按数字 id 取引用
const same = helix.window.get(100);    // ref 的别名
const info = helix.window.describe(w); // 快照（见上）

const sel = helix.window.selection(w); // 主选区 + ranges | null

helix.window.focus(w);                 // 聚焦该窗口
helix.window.set_buffer(w, b);         // 把该窗口切到 b（也可传数字 id）
helix.window.set_selection(w, {
  anchor: { row: 0, col: 2 },
  head: { row: 0, col: 5 },
});
```

`window.set_buffer` 复用 `Editor::focus + Editor::switch(Action::Replace)` 的既有语义，
会正常处理历史、`ensure_view_init` 和滚动位置。`window.set_selection` 按 `ViewId`
精确落到那个窗口，不会像 `buffer.set_selection` 那样只找第一个显示者。

#### Pane 便捷 API（Phase 2 补齐引用）

```js
const p = helix.pane.ref(5);        // 叶子/组 id → 引用 | null
const info = helix.pane.describe(p); // 快照；过期引用 throw
```

原有的 `helix.pane.list()` / `pane.info(id)` 和所有布局动作保持不变。

#### 关系查询

`relations()` 用快照字段做 join，当前覆盖 buffer/window/pane：

```js
const b = helix.buffer.current_ref();
helix.objects.relations(b);
// → { buffer_ids:[1], window_ids:[100,101], pane_ids:[5,7] }

const w = helix.window.current();
helix.objects.relations(w);
// → { buffer_ids:[1], window_ids:[100], pane_ids:[5] }

const p = helix.pane.ref(5);
helix.objects.relations(p);
// → { buffer_ids:[1], window_ids:[100], pane_ids:[5] }
```

- `pane.view_id` 只有 `BufferLeaf` 有值；终端/panel/picker/EditorView 为 `null`。
- `window.pane_id` 对未认领窗口为 `null`；此时仍能通过 `buffer_id` 找到 buffer。
- 组（`kind:"group"`）的 `relations().pane_ids` 包含自身和 `leaves` 里的成员。
- command/keymap/var 的关系暂为空数组。

#### 生命周期与代次

对象注册表不逐帧解析 JSON。它只在 **JS 调用** 时检查一个快照 epoch：

1. helix-term 写 `cache_buffers` / `cache_windows` / `cache_panes` 时递增 epoch；
2. 插件第一次调用 `helix.objects.*` / `helix.*.ref*` 时，注册表按 epoch 对账；
3. 同一 epoch 内后续调用直接读注册表。

对象消失时标记为 dead；同一 id 重新出现时分配**新的 `gen`**。所以：

```js
const ref = helix.objects.get("buffer", 1);
// ... 用户关闭了 buffer 1，又重新打开同一路径 ...
helix.objects.alive(ref);       // false
helix.objects.describe(ref);    // throw: buffer handle is stale
helix.objects.get("buffer", 1); // 新引用，gen 更大
```

#### 映射关系（Phase 2 的边界）

| JS 对象 | Rust 侧 | 当前状态 |
|---|---|---|
| `buffer` | `Document` / `DocumentId` | 引用 + 快照 + selection/save/readonly 写入 |
| `window` | `View` / `ViewId` | 引用 + 快照 + selection/focus/set_buffer 写入 |
| `pane` | `LayoutTree` 叶子/组 id | 引用 + 只读快照（含浮窗/组/最小化） |
| `content` | `ContentRegistry` / `ContentId` | 引用 + 只读快照；查询/切换用 `helix.content.*` |
| `command` | `MappableCommand` + JS registry | 已接；见 §4.2 |
| `keymap` | `Keymaps` | 已接只读视图；见 §4.3 |
| `var` | 宿主侧 `VarStore` | 已接 global/buffer/window/pane/content；见 §4.11 |

`pane` 和 `window` **不是** 1:1：

- `BufferLeaf` 持有 `view_id`，最接近 Emacs 的 window；
- 主 `EditorView` 是 leaf 0，可以渲染多个未被 `claimed_views` 认领的 `View`；
- 终端 / panel / picker 是 `Component`，不是 `Document`；
- 所以 `window.pane_id` 允许是 `null`，`pane.view_id` 也只对 `BufferLeaf` 有值。

##### content 对象

`helix.objects.list("content")` 读取 `sync_panes_cache` 里的 `contents` 数组。
`describe()` 会把快照自己的内容种类保留在 `content_kind`：

```js
const ref = helix.objects.list("content")[0];
const info = helix.objects.describe(ref);
// { kind:"content", id:10, gen:1, content_kind:"terminal",
//   title:"term", pane_id:3, hidden:false, alive:true }
```

`relations(ref)` 目前从 `pane_id` 反推 `pane_ids`。读取/切换/关闭内容仍用
§4.5 的专用 API；对象层只负责稳定引用和生命周期检测。

#### 快照时机

- buffers：helix-term **每帧**写 `serialize_buffers`（保证 JS 同步读不空）。
- windows：helix-term **每帧**写 `serialize_windows`（只含元数据，不复制文本）。
- panes：布局树 `rects_dirty` 后写（现有 `sync_panes_cache`）。
- 对象注册表：**不**在每帧路径上；只在 JS 读时按 epoch 对账。

因此刚 split 出来、还没渲染过的窗口/pane 可能暂时没有准确 `area`；这与现有
`helix.pane.list()` 的行为一致。

#### 示例：安全地跟踪当前窗口

```js
let tracked = null;

function refresh() {
  const ref = helix.window.current();
  if (!ref) return;
  if (tracked && tracked.id === ref.id && tracked.gen === ref.gen) return;
  tracked = ref;
  const info = helix.window.describe(ref);
  helix.echo("window " + info.id + " → buffer " + info.buffer_id);
}

helix.on("buffer-open", refresh);
helix.on("buffer-close", refresh);
```

#### 限制（Phase 5 后仍不在对象层）

- `command` / `keymap` / `var` 的实体分别走 `helix.command.*`、
  `helix.keymap.*`、`helix.var.*`；`content` 的读写走 `helix.content.*` /
  `helix.pane.set_content`；`objects.*` 只负责统一引用和查看。
- 没有全文读取；需要全文请用现有命令 `ctx.text` / `helix.by_path`。
- `window.set_buffer` 只切视图，不创建新窗口；创建/切分布局仍用 `helix.split` /
  `helix.pane.*`。
- 没有通用 `register_view`，也没有终端 `term.cells`；终端网格仍由 Rust 绘制。
- 不把 Rust 的 `Document` / `Rope` / `KeyTrie` 暴露给 JS；所有写操作仍走 `UiRequest`。

#### 自查

```bash
cargo test -p helix-js
cargo test -p helix-term --features integration --test integration objects
cargo xtask api-check
tsc --noEmit -p plugins/jsconfig.json
```

---

### 4.10 Picker 与主题

#### 内置 picker 的 JS 渲染层(`helix.set_picker_render`)

内置 picker 默认由 `plugins/picker` 插件绘制外观；核心仍负责 nucleo 匹配、分页、预览、模态键和数据源。

```js
helix.set_picker_render((ctx) => {
  // ctx = {
  //   width, height,
  //   title, query, prompt_cursor,
  //   matched, total, cursor, offset,
  //   running, preview,
  //   rows: [["cell1", "cell2"], ...],
  // }
  return helix.draw.done();   // 或返回 RenderLine[]
});
```

- 回调拿到的是**当前可见窗口**；`cursor - offset` 是选中行下标。
- `preview` 只表示该 picker 支持预览；是否打开由核心控制，插件底栏据此显示 `C-t`。
- 插件抛错 / 返回空 / 未注册 ⇒ 核心回退 Rust 原生 picker。
- `helix.set_picker_render(null)` 清空；`:plugin-unload <owner>` 也会按属主自动清空。
- 预览内容仍由核心渲染（语法高亮/大文件缓存保留），插件只画 picker 本身。
- 优先级：`set_component_render(id)` / 默认 `set_component_render(0)` 的旧式列表渲染器
  优先于 `set_picker_render`；都没有时才回退 Rust。

#### Picker 选择器(helix.picker)

插件定义数据源,调起**原生 Picker**(nucleo fzf 模糊匹配/滚动/预览/键位全核心,与 `:files`/`:grep` 同款 UI)。

```js
helix.picker.define("files", {
  columns: ["name", "path"],                  // 列名(第一列参与过滤)
  // cells = 看的,payload = preview/action 收的(数组时二者相同)
  items: () => [
    { cells: ["main.rs", "src/main.rs"], payload: [helix.cwd() + "/src/main.rs"] },
  ],
  preview: (row) => ({ path: row[0], line: 0 }),  // 可选;文件预览(FileLocation)
  action: (row) => helix.open_file(row[0]),       // 可选;Enter 回调
});
helix.picker.run("files");
```

- **行格式**:数组 `[c1, c2]`(cells = payload)或 `{ cells: [...], payload: [...] }`(cells 展示,payload 传给 preview/action——如 buffers 源藏 buffer id)。
- **路径 payload 一律存绝对路径**:`read_tree(".")` / `rg` 给的是相对路径,直接当 payload 存
  就等于把 cwd 钉进条目里 —— `:cd` 之后 `preview`/`action` 会指错文件。用
  `helix.cwd() + "/" + p` 现拼(见 `plugins/picker/plugin.js` 的 `to_abs`);
  想显示成短的就把相对形式放 `cells`、绝对路径放 `payload`(见上面 files 源)。
- `items` 支持 Promise:`helix.read_tree(".")` / `helix.run_async("rg ...")` 直接返回。
- 回退语义:源未定义/行宽不匹配 → 状态栏报错;items 空 → 打开空列表;action/preview 抛错 → 忽略;preview null → 无预览。
- 常用源(files/grep/buffers/symbols/changes)是**JS 侧**用 `helix.picker.define` 定义的,实现在 `plugins/picker/plugin.js`;
  核心(`helix-js/src/picker.rs`)只提供**源注册表 + 分发**(`define`/`run`/`invoke_action`/`invoke_preview`),不含任何数据源。

```js
// grep 源(排除 target/.git;无匹配 exit 1 → 空列表)
helix.picker.define("grep", {
  columns: ["file:line", "text"],
  items: () =>
    helix.run_async("rg -n --no-heading -g '!target' -g '!.git' .")
      .then((out) => out.split("\n").filter(Boolean).map((line) => {
        const [p, ln, ...rest] = line.split(":");
        return {
          cells: [p.replace(/^\.\//, "") + ":" + ln, rest.join(":")],
          payload: [p.startsWith("/") ? p : helix.cwd() + "/" + p.replace(/^\.\//, ""), String(Number(ln) - 1)],
        };
      }))
      .catch((e) => { if (e && /^exit 1/.test(e.message)) return []; throw e; }),
  preview: (row) => ({ path: row[0], line: Number(row[1]) }),
  action: (row) => helix.open_file(row[0], { row: Number(row[1]) }),
});
```

**优缺点**
- 优点：性能原生(nucleo/滚动/预览全 Rust);插件可定义任意源;行格式数组/对象分离;空列表/无匹配正常展示。
- 局限：候选一次性返回(非流式,万级目录启动延迟);无 builder 旋钮透传(历史/默认动作核心默认);预览仅文件(无任意文本预览);grep 不做"按输入重跑"(一次性加载 + nucleo 过滤)。

##### 源的可选键位钩子:`onKey`

```js
helix.picker.define("my-src", {
  columns: ["name"],
  items: () => [["one"]],
  onKey: (e) => {                       // 可选:核心不认识的键会先问它
    // e = { key, ctrl, alt, shift, query, selected }
    if (e.ctrl && e.key === "y") { helix.echo("y"); return "handled"; }
    return undefined;                   // 不认领 => 交回核心 / 查询框
  },
});
```

**契约**

- 只有**返回字符串 `"handled"`** 才算消费该键;返回其它 / 抛错 / 不返回 => **未处理**(不上抛、不静默改状态)
- 只收到**事实**(只读):`key`(字符,或键名如 `"Escape"`/`"Up"`)、`ctrl`/`alt`/`shift`、`query`、`selected`
- **可选**:不声明 => 零行为变化

**边界(重要)**

- 只有**核心不认识的键**会问插件。`Esc` / `Enter` / `Tab` / `Shift-Tab` / `Up` / `Down` /
  `C-n` / `C-p` / `C-d` / `C-u` / `PageUp` / `PageDown` / `Home` / `End` / `C-c` / `C-s` /
  `C-v` / `C-t` 都是**核心先处理** => 插件**无法**覆盖它们,也就**无法**破坏
  「Esc 能关 / Enter 能接受 / 翻页」这些不变量
- **纯字符输入永不交给插件**(无 Ctrl/Alt 的字符键)=> 从契约上杜绝「插件吞掉打字」
- 只在**按键那一刻**调用 => **不在每帧路径**上(与渲染委托不同,这个没有每帧代价)

**典型用途**:给 picker 加自有快捷键(复制路径、跳转、切排序、打标记…)

#### 主题

##### `helix.set_theme({ scope: color | { fg?, bg?, modifiers? } })`

实时覆盖任意主题 scope。scope 可用 `ui.*` 或任意语法 scope(如 `keyword`、`string`)。

**合并语义**(2026-10-25 起):只改动本次给出的 scope,**不清掉**别的插件/别的调用注册的覆盖;
传 **空对象 `{}`** 仍表示"清空所有覆盖"(历史用法)。此前是"整体替换" —— 任何插件调一次
`set_theme` 都会抹掉其它插件的覆盖,历史事故是状态栏按模式懒注册 `statusline.cap.<mode>`,
切模式时把前一个模式的 cap scope 连同别人的一起抹掉。要清空请用 `reset_theme()`,
要改单条就只传那一条。

```js
helix.set_theme({ "ui.popup": "#ff79c6", "error": "red" });            // 字符串 = fg
helix.set_theme({
  "ui.selection": { fg: "#111111", bg: "#ff0000", modifiers: ["italic"] },
  "warning": { fg: "#f1fa8c", modifiers: ["bold", "underline"] },
});
```

- 颜色支持 palette 颜色名或 `#rrggbb`(不支持引用另一 scope);非法条目忽略。
- modifiers:`bold` `dim` `italic` `underline` `strikethrough` `reversed`。
- 覆盖即时生效(重建主题并替换);支持继承主题(inherits);语法 scope 覆盖同样生效。

##### `helix.reset_theme()`

清空全部覆盖,恢复当前基础主题。

##### `helix.get_style(scope) -> { fg, bg, modifiers } | null`

读取当前合并后样式(hex;未定义/未知 scope → null)。状态栏取色、自定义组件配色用。

```js
const s = helix.get_style("ui.selection");
```

##### `helix.theme_info() -> { name, themes }` / `helix.set_theme_name(name)` / `helix.on("theme-change", fn)`

当前主题名 + 可用列表(切换器用);切换基础主题(异步应用:加载 + 应用 + 清空覆盖;失败状态栏报错);主题变化事件(set_theme/reset_theme/set_theme_name/`:theme` 后触发)。

**优缺点**
- 优点：实时覆盖即时生效;scope 级(含语法高亮);get_style 读合并后样式;继承主题正确。
- 局限：颜色不支持引用另一 scope;覆盖集整体替换(非增量 merge);set_theme_name 异步(调用后立即 get_style 可能还是旧主题)。

---

### 4.11 变量

>
> **状态**：Phase 5 提供 JS 脚本层的 `global` / `buffer` / `window` / `pane` /
> `content` 五层变量存储。它不是 Rust `Config`，也不是 Emacs 的 buffer-local
> variable；核心代码不会读取这些变量来改变行为。

#### 目标

给插件一个统一的、可引用、可清理的键值存储：

```js
helix.var.set("theme-name", "my-theme");          // global
helix.var.set("folded", true, bufferRef);         // buffer scope
helix.var.set("scroll-lock", true, windowRef);    // window scope
helix.var.set("collapsed", true, paneRef);        // pane scope
helix.var.set("cwd", "/tmp", contentRef);         // content scope
```

变量名是字符串；值必须能转换成 JSON。函数、循环引用会被拒绝。

#### 作用域

| 作用域 | 第二个参数 | 说明 |
|---|---|---|
| `global` | 省略 | 进程内全局，插件卸载时按 owner 清理 |
| `buffer` | buffer ref | 跟随 `Document` 生命周期 |
| `window` | window ref | 跟随 `View` 生命周期 |
| `pane` | pane ref | 跟随布局 leaf/group 生命周期 |
| `content` | content ref | 跟随 `ContentId` 生命周期（隐藏内容保留，关闭后清理） |

`content` ref 来自 `helix.objects.get("content", id)` / `helix.objects.list("content")`。
它是可显示内容（terminal / panel / picker / buffer 视图等）的稳定引用，
适合保存某个内容自己的局部状态，不会随它挂到哪个 pane 而改变。写入前会用
对象注册表校验 ref 的 id 与 generation；内容 id 单调递增，但旧 generation
的 ref 仍会被拒绝。

对象作用域的变量不会立即删除；在对象关闭后第一次 JS 访问时惰性
prune。这样不需要在每帧或关闭路径里跑 JS。

#### 读取与写入

```js
helix.var.get("theme-name")
// → "my-theme" | undefined

helix.var.get("folded", bufferRef)
// → true | undefined

const ref = helix.var.set("count", 1);
// → { kind: "var", id: "global/count", gen: 1 }

helix.var.unset("count");
// → true

helix.var.ref("count");
// → HelixObjectRef | null
```

- `var.get` 不存在时返回 `undefined`；
- `var.set` 返回稳定的 var ref；覆盖已有变量时 generation 不变；
- `unset` 后重新设置会分配新的 generation；
- 对象 ref 失效时读写都会抛出带 generation 的错误。

#### 列出与描述

```js
helix.var.list()
// → [{ name, scope, value, owner }, ...]   // global

helix.var.list(bufferRef)
// → [{ name, scope: "buffer:7", value, owner }, ...]

helix.var.set("cwd", "/tmp", contentRef);
helix.var.list(contentRef)
// → [{ name: "cwd", scope: "content:10", value: "/tmp", owner }, ...]
```

变量也接入统一对象模型：

```js
const ref = helix.var.ref("folded", bufferRef);
helix.objects.describe(ref);
// → { kind: "var", id: "buffer:7/folded", gen, alive: true,
//     name: "folded", scope: "buffer:7", value: true, owner: "my-plugin" }

helix.objects.list("var");
helix.objects.get("var", "buffer:7/folded");
helix.objects.alive(ref);
```

`objects.relations(varRef)` 返回空的
`{ buffer_ids: [], window_ids: [], pane_ids: [] }`；变量不参与对象图关系。

#### 生命周期与 owner

- `owner` 是设置变量时的当前插件；顶层脚本、命令回调、事件回调里的
  当前 owner 由现有权限系统提供。
- `:plugin-unload <name>` 会删除该插件拥有的变量，并在卸载报告里显示
  `var(s)` 数量。
- buffer / window / pane / content 关闭后，对应变量在下一次 JS 访问时被 prune。
  content 从 pane 快照的 `contents` 数组消失即视为关闭。
- global 变量不会因为对象关闭而被 prune，只会在 owner 卸载时清理。

#### 限制

- 只支持 JSON 值：字符串、数字、布尔、null、数组、普通对象；
  不支持函数、Symbol、循环引用。
- 不支持把变量变成核心行为（例如不能通过 `helix.var` 改 `Config`）。
- 没有 `object-change` 事件；需要监听对象变化时使用现有的
  `buffer-open` / `buffer-close` / `layout-change` 等事件。
- `var.list()` 只列 global；要列某个对象作用域，必须传对应 ref。

#### 示例：按 buffer 记住折叠状态

```js
helix.on("buffer-open", (ev) => {
  const ref = helix.buffer.ref(ev.id);
  const folded = helix.var.get("folded", ref);
  if (folded) helix.fold.close_all();
});

helix.register_command("my-toggle-fold", () => {
  const ref = helix.buffer.current_ref();
  const next = !helix.var.get("folded", ref);
  helix.var.set("folded", next, ref);
  next ? helix.fold.close_all() : helix.fold.open_all();
});
```

#### 验收

- `var.set/get/unset/list/ref` 在五层作用域可用；
- 覆盖保留 generation，unset 后重建递增；
- stale 对象 ref 被拒绝；
- `objects.describe/list/get/alive` 支持 var ref；
- buffer/window/pane/content 关闭后变量被 prune；
- 插件卸载删除其 owner 变量；
- `cargo test -p helix-js var`、`cargo xtask api-check`、
  `tsc --noEmit -p plugins/jsconfig.json` 通过。

---

### 4.12 进程与文件系统

#### 工作目录

##### `helix.cwd()` — 当前工作目录（绝对路径，每次现取）

```js
const cwd = helix.cwd();   // 不缓存：:cd 之后立即变
```

- **不要**用 `helix.run("pwd")` 取 cwd：那需要 `process` 能力，而且旧习惯把它在加载时缓存一次 ⇒ `:cd` 之后永远陈旧。
- 需要**跟随**变更时监听 `cwd-change`（见 §4.7）。
- 不要求任何能力（纯元信息，与 `helix.plugins_dir()` 同级）。
- 要**家目录**用 `helix.home_dir()`（跨平台：Unix `$HOME` / Windows `USERPROFILE`，定位不到返回 `null`）——
  **不要**写 `helix.run('printf %s "$HOME"')`：那只有 Unix 成立，Windows 上既没有 `printf` 也没有 `$HOME`。
- 相对路径（`read_dir(".")` / `read_tree(".")` / `run("rg …")` / `open_file("a.txt")`）一律基于**当前** cwd。

#### 进程执行

##### `helix.run(cmd)` — 同步（慎用）

同步执行并返回 stdout。**阻塞编辑器主线程**——只用于短命令。

**两种形态**，选错形是跨平台翻车的头号原因：

```js
// ① argv 形态：[可执行名, ...参数]，**不经 shell**。跨平台插件只用这种。
const out = helix.run(["git", "status", "--short"]);

// ② 字符串形态：过平台 shell（Unix `sh -c` / Windows `cmd /C`）
const out2 = helix.run("git status --short | head -5");
```

| 形态 | 行为 | 什么时候用 |
|---|---|---|
| `string[]` | `Command::new(argv[0]).args(argv[1..])`；**参数不拆词、不转义**；`argv[0]` 走 `PATH`（Windows 自动 PATHEXT） | **默认选它**，尤其要传含空格/引号/`%`/`$` 的字符串时 |
| `string` | Unix `sh -c <str>` / Windows `cmd /C <str>`。**语法随平台变**（`$VAR` vs `%VAR%`、引号/管道/重定向转义规则全不同） | 只在**确实需要 shell 语法**且**只在单个平台**跑时 |

- 空数组 `[]` → throw（不静默成功）；数组里有非字符串 → throw，消息点名 `argv[i]`。
- 非 0 退出码 → throw（消息含 exit code；被信号杀死时为 `signal`）。

**优缺点**：优点：结果即用，argv 形态跨平台安全。局限：**阻塞主线程**，重命令卡 UI；stdout 截断 65536 **字符**（不是字节）。

##### `helix.run_async(cmd)` — 异步（返回 Promise）

worker 线程执行,不阻塞;Promise 恢复(`.then`/`.catch`/`await`)回到主线程事件循环。

```js
const out = await helix.run_async("git status --short");
helix.echo(out.trim());
```

- 成功 resolve stdout(字符串);非 0 退出码 reject `Error`(`e.message` 含 exit code)。

**优缺点**：优点：不阻塞;await 语法自然。局限：无流式输出(等命令结束);子进程无超时(挂死命令一直占 worker)。

参数与 `helix.run` **同一套**语义与校验（`string | string[]`；空数组抛错；argv 不经 shell）：

```js
const out = await helix.run_async(["git", "status", "--short"]);
```

`cmd` 与 `helix.run` 同一套形态：字符串（过平台 shell）或字符串数组（argv，不经 shell）。
跨平台插件应优先用 argv。

##### `helix.spawn({ cmd, pty?, onChunk, onExit })` — 流式进程

逐块输出(可 pty);返回进程 id,`helix.term_kill(id)` 可杀。
`onChunk`/`onExit` 执行时会恢复注册时的插件 owner ⇒ 回调里可继续调用受保护 API。

```js
const id = helix.spawn({
  cmd: ["tail", "-f", "/var/log/syslog"],
  pty: true,
  onChunk: (chunk) => { /* 增量显示 */ },
  onExit: (code) => { /* 清理 */ },
});
```

**优缺点**：优点：流式/pty;长跑命令友好。局限：需自己拼块;无超时;Unix-only。

#### 异步文件系统

worker 线程执行,不阻塞编辑器。均返回 Promise:成功 resolve 值,失败 reject `Error`(`e.message` 可取消息)。

```js
helix.read_dir(path)                              // 同步!返回 [{name, is_dir, path}](不递归,按名排序)
                                                  // **传文件 → []**(没有子项);非法路径才 throw
helix.read_file_async(path)                       // Promise → 文件内容(UTF-8 lossy)
helix.write_file_async(path, content)             // Promise → undefined
helix.copy_plugin_file(src, rel)                  // 同步:字节级复制到插件根内(限域;fs_read+fs_write)
helix.stat_async(path)                            // Promise → {is_dir, size, mtime}(mtime 为 Unix 秒)
helix.glob_async(pattern)                         // Promise → paths[](* / ** / ?,相对 CWD;** 跨目录)
helix.read_tree(path, { depth? })                 // Promise → [{name, is_dir, path}](递归;目录先行同级按名排序;depth 限深度,默认全递归)
helix.mkdir_async(path)                           // Promise → undefined(递归建目录;已存在不算错)
```

##### 路径工具（跨平台插件必须用）

```js
helix.path_join("C:\\a", "b", "c.txt")   // 用**平台分隔符**拼;C:\\a\\b\\c.txt
helix.path_parent(path)                // 上一级;到根 → null
helix.path_name(path)                  // 最后一段(带扩展名);根 → null
```

**别自己拼路径**：`dir + "/" + name` 在 Windows 上得到 `C:\\a/b`，而 `p.split("/")` 这种"路径数学"
在 Windows 上直接错 —— `C:\\Users\\x` 只有一个分量，于是 `basename` 变成整条路径、`reveal` 的
`startsWith` 永远不成立（`plugins/filetree` 栽的就是这个坑）。

```js
helix.read_dir("/tmp").forEach(e => {
  helix.echo((e.is_dir ? "[d] " : "    ") + e.name);
});
```

**优缺点**
- 优点：全部异步不阻塞;read_tree 递归 + 排序 + 深度限制(files 源基础);glob 支持 `**` 跨目录。
- 局限：`read_dir` 是同步的(不递归,列表短时可用);`read_file_async` UTF-8 lossy;glob 相对 CWD;read_tree 一次性返回(万级目录有延迟)。

#### 能力声明（fail-closed）

本页所有碰文件系统/进程的 API 都受 `permissions` 门控（见
`plugin-api.md` §3）：

| 能力 | 本页覆盖的 API |
|---|---|
| `process` | `helix.run` / `run_async` / `spawn` / `open_terminal` / `server.*` |
| `fs_read` | `read_file` / `read_file_async` / `read_dir` / `stat_async` / `glob_async` / `read_tree` / `watch` / `copy_plugin_file` |
| `fs_write` | `write_file` / `write_file_async` / `write_plugin_file` / `copy_plugin_file` / `remove_plugin_file` |

```js
helix.plugin("my-plugin", {
  deps: [],
  // 只声明真正用到的：没写 permissions = 空能力集 = **拒绝**
  permissions: { process: true, fs_read: true },
});
```

- **没写 `permissions` 不再是"放行"**（2026-10-21 起的 fail-closed）：调用会报错并进入
  `:js-permission list` 的待授权项，用户 `allow` 一次后即可用。
- 17 个内置插件全部显式声明（不用能力的写 `permissions: {}`）。
- 没有属主的调用（不属于任何脚本/回调）一律拒绝。

---

### 4.13 终端与布局

#### 终端

##### `helix.open_terminal({ cmd, side, size, at?, embed?, top?, cwd?, env?, onExit? })`

原生 pty 终端面板(布局树叶子)。返回 view_id。`cmd` 可以是字符串（过平台 shell）
或字符串数组（argv，不经 shell，跨平台）；`cwd`/`env` 会传给子进程；
`onSpawn(pid)` 在 pty 子进程起来后回调（`runInTerminal` 回 `processId` 用）。

`at` 决定切分目标：缺省 = 在**当前窗口**上切；`"root"` = 整窗切一刀（新终端跨满
整个区域的宽/高，即"地板上的 term"）；数字 = 在那个组（容器节点）的区域上切。

`embed` 把终端嵌进已有 `open_panel` 面板（dapui 底栏 Terminal 页用），不再 split
新叶子；`top` 是顶部留给 JS 面板头部的行数（dapui 的 tab 条通常为 2）。嵌入后用
`helix.term_show(view_id, false)` 隐藏但保留 pty，切回时 `true` 即可。

```js
const id = helix.open_terminal({ cmd: "bash", side: "right", size: 40 });
// argv 形态 + 工作目录/环境（runInTerminal 内部用）
const dbg = helix.open_terminal({
  cmd: ["/bin/sh", "-c", "./a.out"], cwd: "/project",
  env: { TERM: "xterm-256color", OLD_VAR: null },
  side: "bottom", size: 10,
  onSpawn: (pid) => helix.echo(`debuggee pid ${pid}`),
});
// 横跨整宽的底部终端（上面 ed1|ed2 不受影响）
const t = helix.open_terminal({ cmd: "htop", side: "bottom", size: 8, at: "root" });
helix.term_write(id, "ls\n");        // 写入
helix.term_kill(id);                 // 杀进程
helix.term_resize(id, 30, 100);      // pty TIOCSWINSZ(Unix)
helix.term_clear(id);                // 清屏
helix.set_terminal_mode(id, "floating");  // dock|fullscreen|floating|minimized

// dapui 式：终端填进现有面板正文，顶部 2 行仍由插件画 tab 条
const term = helix.open_terminal({
  cmd: "${SHELL:-bash}", side: "bottom", size: 12,
  embed: panelId, top: 2,
});
helix.term_show(term, false);        // 切走：隐藏，pty 继续跑
helix.term_show(term, true);         // 切回
```

##### 可配置项（`init.js` 的 `setup.plugins.terminal`；legacy 为 `config.toml` 的 `[plugins.terminal]`）

需要内置 `terminal` 插件被加载；改完 `:config-reload` 即可（不必重启）。

| 键 | 类型 | 默认 | 说明 |
|---|---|---|---|
| `shell` | string | `""` | 终端用的 shell 可执行名；**留空** ⇒ 读 `$SHELL`，再回退 `bash`。注意与核心 `[editor] shell`（`:sh`/管道的**数组**）不是一回事 |
| `float_size` | number | `10` | `:term` 浮动终端的初始高度（行） |
| `vterm_size` | number | `40` | `:vterm` 右侧分屏宽度（列） |
| `hterm_size` | number | `15` | `:hterm` 底部分屏高度（行） |

- 尺寸是**绝对行/列数**，核心按视口换算成比例再 `clamp(0.1, 0.9)`（所以窗口太小时会偏）。
- `0` / 负数 / 非数字 ⇒ 回落默认（不会有 0 行的终端）。
- 自查某插件认哪些键：`helix.get_config_docs("terminal")`。

##### 四种显示模式

| 模式 | 行为 |
|------|------|
| `dock`(默认) | 停靠推挤(布局树叶子) |
| `fullscreen` | 占满整个编辑区 |
| `floating` | **居中悬浮窗(带边框,60%×70% 视口),不占 split 布局,渲染在最上层** |
| `minimized` | 底部 1 行细条;按键穿透编辑器、进程保活 |

##### 终端能力与钩子

- vte 解析:光标/SGR 颜色/粗体/清屏/滚回/alt screen(vim、htop 可显示)。
- **C-\ 模式切换**(lazyvim 语义):insert → 终端 normal(滚动缓冲 j/k/gg/G/PageUp/PageDown);normal 再 C-\ → 回 helix;normal 内 i/a/Esc 回 insert、q 关闭。
- 滚动缓冲可查看;宽字符(CJK)支持;按键直通 pty(raw mode)。
- 钩子:`term-key`(返回 normal/pass/consume/minimize/close)、`term-open/exit/close/title/resize/mode-change`、`term_state(ptyId, key, value?)` 跨会话持久化。

**优缺点**
- 优点：原生 pty 面板(非模拟器套壳);四种显示模式;滚动缓冲;状态持久化;键位钩子可编程管理。
- 局限：**OSC 4/10/11 颜色查询**与 **OSC52 读剪贴板**没有答复（`ColorRequest`/`ClipboardLoad` 事件被忽略 ⇒ 先问终端再决定的 TUI 会等不到回包）；无 DECKPAM 应用小键盘、无 Kitty 键盘协议；滚回上限 1000 行；PTY 仅 Unix；spawn 无超时。
- 已支持（此前文档写"不支持"，已过时）：**鼠标上报**（SGR + X10，拖拽/滚轮）、**组合字符**（零宽字符跟随基字符写格）、**可视区复制**（终端 Normal 模式下复制到 `"`/`+` 寄存器）、OSC52 **写**剪贴板。
- **本地鼠标选择/复制**（不依赖应用）：应用没有开鼠标上报时直接拖选，Up 即复制到 `"`/`+`（只改底色高亮，不动光标/内容）；应用开了上报（vim/htop 的 `?1000h`）时**按住 Shift** 拖选抢回本地 —— 与 tmux/zellij/xterm 同约定。选区按**绝对行**存，滚回/回底不漂移。

#### 布局树

弹窗之外,面板/终端/编辑器都挂在**布局树**上:编辑器是 id=0 的叶子,面板和终端通过切分活动叶子挂载。JS 直接操作:

```js
const leafId = helix.split("right", { terminal: { cmd: "htop", size: 40 } });
const leafId2 = helix.split("bottom", {
  panel: { render: () => helix.el("col", [helix.el("text", "hi")]), onKey: (k) => "handled" },
});

helix.pane.close(id);              // 移除叶子(终端进程被杀、面板回调清掉)
helix.pane.zoom(id);                    // 缩放指定叶子到全屏
helix.pane.unzoom();                    // 恢复
helix.pane.resize(id, 0.3);        // 调整分界比例(0~1)
helix.pane.focus(id);                   // 聚焦叶子
helix.pane.move_into(id, { at: "root", dir: "bottom", size: 8 }); // 搬到整窗底边（事后修形）
```

##### `helix.pane.list()` 的几何字段

```js
const p = helix.pane.list().find((x) => x.focused);
const local = ev.y - p.area.y;   // 组件级鼠标坐标 → 面板内第几行
```

| 字段 | 含义 |
|---|---|
| `id` / `kind` | 叶子 id；组件类型名末段（`EditorView` / `PluginPanel` / `PluginTerminal` …） |
| `place` | `"tiled"` / `"float"` / `"rail"` |
| `focused` / `fixed` / `pinned` | 焦点 / 固定 / 浮窗置顶 |
| `z` | 浮窗层序 |
| `rect` | **浮窗**的**比例**几何（`0..1`，用于 `float`/移动定位）；平铺叶没有 |
| `area` | **绝对单元格**矩形（视口坐标）；**与鼠标事件同一坐标系**，用于行命中 |
| `stack` | 所在堆叠组的成员 id 数组（不在组里 → `[]`） |

`rect` 与 `area` 是**两个不同问题**的答案：`rect` 是「我想摆在哪」（比例，缩放窗口不变形），`area` 是「它现在在哪」（绝对格，可直接与鼠标坐标相减）。两者不互相替代。

> 回归锁：`pane_list_tiled_has_absolute_area`（字段存在且非零）与 `pane_area_shares_mouse_coordinate_space`（用 `area` 中心点反查 `leaf_id_at` 必须命中自己——多算/少算一个状态栏高度这条就红）。

窗口管理走 compositor 层的 **zellij 式平级模式**(任意叶子焦点可用,详见
[`../arsenal.md`](arsenal.md) 同级的 `docs/` 下的模式说明):
`C-g` Locked / `C-w` Pane。

Pane 内用前缀继续操作：`r` 进入 resize 前缀（`hjkl` 放大、`HJKL` 缩小、`=`/`+`/`-` 调整），
`y` 进入 scroll 前缀（`j/k` 3 行、`d/u` 半页、`f/b`/`PgUp`/`PgDn` 整页）。
`a` 打开 avy 式标签聚焦：每个可见、可聚焦的 pane 左上角显示一个字母，
按字母直接跳过去；当前 pane 也带标签，浮动窗参与，固定 rail / 最小化节点不参与。
`Esc` 或其它未绑定键取消，单 pane 时只给提示、不进入标签态。
旧的 `C-n`/`C-y` 顶层入口已删除；resize/scroll 只从 Pane 内按 `r`/`y` 进入。
`C-h` 是旧 Move，现在只做进/出 Pane 的兼容键。
前缀里按 `Esc` 回到 Pane，再按一次退出。

Scroll 滚的是**活动叶子的视口**：终端叶子 → 回看缓冲；编辑器叶子 / `BufferLeaf`
→ 只搬 `view_offset`、**不动光标**（`commands::scroll_view`）。
normal 模式的 `C-w` 是 compositor Pane 模式前缀（`C-p` 保留为兼容别名）；`space w` 仍打开 Window 菜单，但其焦点/交换/关闭命令已改为走 compositor 布局树。`layout_fix(id, true)` 固定叶子(免疫交换/关闭/最小化)。

##### 组（容器节点）：整宽/整高切分与组级操作

布局树的 `Split` 节点带 **id**（与叶子共用一张查找表，但号段从 `1<<40` 起，绝不与叶子撞），
于是"组"可以当**切分/操作目标**用：

```js
// ed1|ed2 之上再开一个整宽的 term（zellij/ tmux 里要 split -f 才有这个形状）
helix.split("bottom", { terminal: { cmd: "htop", size: 8 }, at: "root" });

// 在某个组上切：区域 = 那个组的包围盒
const g = helix.pane.list().find((p) => p.kind === "group");
helix.split("right", { panel: { render, size: 30 }, at: g.id });

helix.pane.equalize(g.id);      // 组内**所有**分界等分（传叶子则仍是"最内层那一层"）
helix.pane.minimize(g.id, true); // 整组折成底部一条横条，兄弟占满；false 展开
```

- `pane.list()` 里组条目的 `kind` 是 `"group"`、`place` 是 `"group"`，带 `children`（直接子节点）
  与 `leaves`（组内全部叶子）以及 `area`（包围盒，与鼠标坐标同一坐标系）。
- 键盘：Pane 模式里 `d`/`v` 切**当前窗口**（水平/垂直），`D`/`R` 在**整个区域**上切（新窗贴底边/右边）。
- 内容：`b` 把当前 buffer 放进活动 pane，`c` 打开隐藏内容菜单，`x` 关闭 pane（buffer 只关
  View，持久终端/面板隐藏），`X` 销毁非 buffer 内容（buffer 拒绝并提示 `:bc`）。
  核心不硬编码 `g`/`t`；filetree/terminal 插件通过 `helix.content.register_provider`
  声明默认键和 `space p` 菜单项，未加载时对应键不存在。
- 现成命令（内置 terminal 插件）：`:hterm-root` = 底部**整宽**终端，`:vterm-root` = 右侧**整高**终端
  （都是 `open_terminal({..., at:"root"})`）。想一键化在 `plugins/init.js` 里加一行
  `helix.map("normal", "space-t", "hterm-root")`。
- 组 zoom：`helix.pane.zoom(组 id)` 把整组放大到全区（组内仍按原分割铺开），
  `pane.unzoom()` 还原；Pane 模式 `f` 在组 zoom 时同样是"再按一次取消"。
- 面板也认 `at`：`helix.open_panel({ side:"bottom", rail:false, at:"root", render })`。
- 组 resize：`helix.pane.resize(组 id, 0.3)` 只调**该组自己那条分界**（这一排占 30%），
  不动祖先；传叶子时仍是老行为（路径上所有祖先一起改）。
- 搬**整组**：`helix.pane.move_into(组 id, { at:"root", dir:"bottom" })` —— 组内结构原样
  保留，只换它占的区域。含 rail/dock 的组不许搬（贴边不变量）；搬移会让"兄弟"关系失效，
  所以涉及被搬子树的堆叠组会被解散（不留悬空条目）。
- **焦点作用域开关**（`[editor] focus-scope`）：
  - `geometry`（默认）= 纯几何，`h/j/k/l` 按屏幕位置找最近的方向邻居，可以跨组、也能走进贴边叶；
  - `group` = **组是导航的最小单位**：只在最近的组内部移动，走到组边界就停住并给提示，
    跨组用 `p`/`P`/`Tab` 环切。根级叶子没有更小的组 ⇒ 退化成几何。
  ```toml
  [editor]
  focus-scope = "group"
  ```
  `helix.pane.focus_dir(id, dir)` 也遵守这个开关。
- 堆叠的成员可以是**组**：`0 | (b/c)` 里把 0 与"那一排"叠成一个 tab（Pane 模式 `s`，
  `p`/`P` 轮转）；轮转后组占**同一块区域**（零映射不变），焦点落到组内第一个叶子。
- `C-w T`：请 terminal 插件在整窗底边开终端（内部派发 `hterm-root`）。插件没加载时
  状态栏直接说去哪儿开，不会静默失败。
- `get_layout()`/`layout.restore()` 的树节点带 `id`；老 dump 没有 `id` 时 restore 会重新分配，
  并把 `next_group` 抬到最大已用 id 之上（不会撞）。

**鼠标点击 = 换布局焦点**(保持当前模式;`focused` 字段与聚焦边框都跟着走)。两个例外:
点击落在浮窗上(归浮窗,z 序路由)与 zoom 期间(`leaf_rects` 还是 zoom 前的旧几何)
一律不换焦点 —— 见 `LayoutTree::focus_target_at`。

##### 布局序列化

```js
const layout = helix.layout.get();  // { tree, active, zoomed, minimized, floats, leafs, dock?, workspace } | null
helix.layout.restore(layout);       // 真重建:按 dump 重塑布局树 + 浮窗槽位
```

`tree` 为嵌套 JSON:`{ "type": "leaf", "id": N }` 或
`{ "type": "split", "dir": "h"|"v", "ratio": 0.5, "first": ..., "second": ... }`;
`floats` 为浮窗槽位(比例几何 + z + pinned);`leafs` 为叶子扁平表(id/fixed/rail)。

**重建复用已有组件(按 id),不重建终端/面板** —— 终端要 pty、面板要插件,本来也造不出来;
组件一直都在 `components` 里。已不存在的叶子连同它占的分支一起收敛;一个存活叶子都没有则报错
(不把树搞空);`active`/`zoomed`/`minimized`/浮窗槽位只接受仍存活的 id。

**优缺点**
- 优点：zellij 式平级模式(任意叶子焦点);split 可挂终端/面板;layout_fix 免疫操作;
  布局可读可还原(`get_layout`/`restore_layout` 已接线);浮窗也在 dump 里。
- 局限：无拖拽调整分界比例（只能 `pane.resize(id, ratio)`）。
- ~~堆叠组未进 dump~~ **已支持**：`stacks` 在 `layout.get()` 里，`restore` 按锚重建（回归 `restore_roundtrip_keeps_stacks`）。命名会话命令 `:layout save|load|list|delete` 由**核心命令**提供（无需加载插件），数据 API 仍是 `helix.layout.*`。

---

### 4.14 LSP

插件可主动向当前 buffer 的语言服务器发请求。八个方法都挂在 `helix.lsp` 命名空间下,全部返回 Promise;响应为 LSP 协议原始 JSON(字段名与 LSP 协议一致)。请求在**调用时**快照当前光标位置,之后移动光标不影响已发出的请求。

```js
const hover = await helix.lsp.hover();            // → Hover | null
const items = await helix.lsp.completion();       // → CompletionItem[] | {isIncomplete, items} | null
const locs  = await helix.lsp.goto_definition();  // → Location | Location[] | LocationLink[] | null
const syms  = await helix.lsp.document_symbols(); // → DocumentSymbol[] | null

// 位置覆盖(可选):字符坐标 (row, col);缺省 = 当前光标快照;row/col 须同传
await helix.lsp.hover({ row: 5, col: 3 });
```

| 方法 | LSP 请求 | 返回 |
|------|----------|------|
| `helix.lsp.hover()` | `textDocument/hover` | `Hover \| null` |
| `helix.lsp.completion()` | `textDocument/completion` | `CompletionItem[] \| {isIncomplete, items} \| null` |
| `helix.lsp.goto_definition()` | `textDocument/definition` | `Location \| Location[] \| LocationLink[] \| null` |
| `helix.lsp.document_symbols()` | `textDocument/documentSymbol` | `DocumentSymbol[] \| null` |

**唯一便利字段**:`goto_definition` 返回的每项附 `path`(由 `uri`/`targetUri` 解析,剥 `file://` + 百分号解码)。跳转直接用 `path`。

**标量形态**:LSP server 可返回**单条** `Location`(非数组),JS 收到裸对象——遍历前先 `Array.isArray` 归一。

##### LSP 编辑操作

```js
await helix.lsp.format();                        // → { applied: true } 或 null
await helix.lsp.rename("newName");               // → { applied: true, files: n } 或 null
const actions = await helix.lsp.code_actions();  // → [{ title, kind, ...完整 LSP action }] 或 null
await helix.lsp.execute_code_action(actions[0]); // → { applied: true } 或 null
```

- 自动应用编辑(一次撤销/文件);rename 可跨 buffer(自动打开未打开文件);code_actions 两阶段无状态。
- code_actions 列表项带内部字段 `_serverId`(execute 按它路由);手动构造无此字段 → 用当前 buffer 第一个 CodeAction server。
- 无 server/能力不支持/请求失败/协议错误 → resolve null;超时 = 语言服务器 `timeout` 配置(默认 20s)到时 reject `Error`——promise 不悬挂。
- format 不校验文档版本(插件用 await 时序控制);rename 校验版本(过期 → null);format 仅全文档。

##### 任意 LSP 请求（逃生通道）

```js
const hints = await helix.lsp.request("textDocument/inlayHint", {
  textDocument: { uri },
  range,
});
```

- 第一个参是 method 字符串（原样发给 server）；第二个是原始 params（JSON 可序列化）。
- 不走 capabilities / `LanguageServerFeature` 白名单；没有已初始化的 server → `null`。
- 响应是 LSP 协议原始 JSON；超时/连接错误 → `reject(Error)`。
- 用于还没封装成固定方法的特性（inlay hint、code lens、自定义扩展）。

##### 运行时注册语言服务器

```js
helix.lsp.register_server({
  name: "my-ls",
  command: "my-ls",
  args: ["--stdio"],
  filetypes: ["foo"],          // 或 language: "foo"
  root_markers: [".foo-root"],
  environment: { FOO: "1" },   // 可选
  timeout: 20,                  // 可选（秒）
  config: { /* server 自定义配置 */ },
});

helix.lsp.unregister_server("my-ls");
```

- 只能给**已存在**的语言挂 server（tree-sitter grammar 不能运行时新增）。
- `language` 缺省时按 `filetypes` 的扩展名反查；找不到语言 ⇒ 报错。
- 注册后：合并进 `syntax::Loader`，打开的文档重新检测语言并尝试启动新 server。
- 运行时注册是持久的：`:config-reload` 重建 loader 后会自动重放。
- `unregister_server` 会移除配置、让相关文档 `didClose`，并停掉进程（不再挂到编辑器退出）。
- 需要 `editor` 能力（`:js-permission`）。

##### 空/错语义

| 情形 | 行为 |
|------|------|
| 无 LSP server / 不支持该功能 | `resolve(null)` |
| server 返回 LSP 协议 error / 连接断开 | `reject(Error(message))` |
| 请求挂起不返回 | 超时(默认 20s,per-server 可配)→ `reject(Error("Timeout..."))` |

“没结果”是插件常态,只 resolve `null` 不抛错;只有真正出错的调用才 reject。

##### 示例:hover 弹窗 + 跳转定义

完整 demo 见 `plugins/examples/lsp-hover.js`(示例,不随内置 init.js 加载):

```js
helix.register_command("lsp-hover", async () => {
  const hover = await helix.lsp.hover();
  if (!hover) return helix.echo("no hover");
  const content = hover.contents;
  // contents 可能是字符串 / {value} / {kind,value} / 数组
  const text = Array.isArray(content)
    ? content.map((c) => (typeof c === "string" ? c : c.value ?? "")).join("\n")
    : (typeof content === "string" ? content : content.value ?? "");
  helix.open_popup({ width: 60, height: 10, render: () => text.split("\n") });
});
```

**优缺点**
- 优点：查询/编辑全链路(hover/completion/定义/符号/format/rename/code_actions);自动应用编辑;失败 resolve null 不悬挂;超时拒绝防悬挂;`path` 便利字段免 URI 解析。
- 局限：execute_code_action 的 block_on 冻结主线程(与内置菜单同款);format 不校验文档版本(需插件自行控制时序);code_actions 多 server 路由依赖 `_serverId`(手动构造的 action 可能发到默认 server)。

---

### 4.15 DAP

> **会用** → [`docs/dap-usage.md`](dap-usage.md)（上手/键位/任务食谱/排错）
> 总览见 `docs/plugin-api.md`;设计见
> [`docs/superpowers/specs/2026-10-25-dap-api-p1.md`](superpowers/specs/2026-10-25-dap-api-p1.md)。

三条入口:**同步快照**(`sessions`/`configs`/`list_breakpoints`,零 IO)、
**Promise**(其余 37 个,失败即 reject)、**事件**(15 个 `dap-*`)。

- `row`/`line` 一律 **0 起始**(与 `helix.lsp.*` / `set_virtual_text` 一致);DAP 协议的 1 起始换算在内核里。
- `id` 省略 = **当前活动会话**;没有会话时**reject**,不静默返回 null。
- `launch`/`attach` 声明了 `process` 能力 ⇒ 插件 manifest 里要写 `permissions: { process: true }`。

```js
// 最小用法:状态栏显示会话 + 命中时列变量
helix.register_statusline_segment("dap", () => {
  const s = (helix.dap.sessions() || [])[0];
  return s ? { text: `#${s.id} ${s.state}` } : null;
});

helix.on("dap-stopped", async (e) => {
  const frames = await helix.dap.stack_frames(e.thread_id);
  const scopes = await helix.dap.scopes(frames[0].id);
  const vars = await helix.dap.variables(scopes[0].variablesReference);
  helix.echo(vars.map((v) => `${v.name}=${v.value}`).join(" "));
});
```

#### 成员

| 成员 | 说明 |
|---|---|
| `sessions()` | 会话快照 `[{id,name,language,state,active,thread?,frame?,filters}]`(同步;`language` 来自 launch 配置或当前文档) |
| `configs()` | 可用调试配置 `[{name,request,language?,source,adapter}]`(P1 只有 `source:"lang"`) |
| `list_breakpoints(path?)` | 断点快照 `[{path,line,column?,condition?,hit?,log?,verified,message?,id?}]`,顺序稳定 |
| `launch(name?, args?, id?)` / `attach(...)` | 起会话;`name` 是 `languages.toml` 的模板名(省略 = 第一个) |
| `terminate(id?)` / `restart(id?)` | 结束 / 重启 |
| `switch_session(id)` | 把某个**已存在**的会话设为 active(纯本地状态,`id` 必填) |
| `switch_frame(frame)` | 把活动线程的 active frame 切到指定栈帧(纯本地状态；dapui 树里 Enter 帧节点用) |
| `reply_run_in_terminal(id, seq, result)` | 回复 adapter 的 `runInTerminal` 反向请求。dapui 收到 `dap-run-in-terminal` 后用内嵌 pty 启动，再回 `{process_id?,shell_process_id?}` 或 `{error}` |
| `continue(id?)` / `pause(thread?, id?)` / `step_in` / `step_out` / `next` | 执行控制(线程省略 = 当前停止线程) |
| `threads(id?)` / `stack_frames(thread,id?)` / `scopes(frame,id?)` / `variables(ref,id?)` | 查询 |
| `eval(expr, frame?, id?)` | 表达式求值 → `{result,type?,variablesReference}` |
| `modules(start?, count?, id?)` | 模块列表(`modules`)；路径已按 `pathMappings` 映射 |
| `loaded_sources(id?)` | 已加载源码(`loadedSources`) |
| `set_variable(reference, name, value, id?)` | 设置变量值(`setVariable`) |
| `completions(text, column, frame?, id?)` | 表达式补全(`completions`) → `[{label,text?,sortText?,detail?}]` |
| `exception_info(thread, id?)` | 异常详情(`exceptionInfo`) → `{exceptionId,description?,breakMode?,details?}` |
| `disassemble(memoryReference, count, offset?, instructionOffset?, id?)` | 反汇编(`disassemble`) → `[{address,instruction,symbol?,location?,line?,column?}]`；`instructionOffset` 可为负 |
| `read_memory(memoryReference, count, offset?, id?)` | 读内存(`readMemory`) → `{address,data,unreadableBytes?}`；`data` 为 base64 |
| `write_memory(memoryReference, data, offset?, allowPartial?, id?)` | 写内存(`writeMemory`) → `{bytesWritten?,offset?}`；`data` 为 base64 |
| `data_breakpoint_info(reference, name, frame?, id?)` | 数据断点信息(`dataBreakpointInfo`) → `{dataId?,description,accessTypes?,canPersist?}` |
| `set_data_breakpoints(breakpoints, id?)` | 设置数据断点(`setDataBreakpoints`)，整表替换；元素 `{dataId,accessType?,condition?,hitCondition?}` |
| `set_function_breakpoints(breakpoints, id?)` | 设置函数断点(`setFunctionBreakpoints`)，整表替换；元素 `{name,condition?,hitCondition?}` |
| `set_instruction_breakpoints(breakpoints, id?)` | 设置指令断点(`setInstructionBreakpoints`)，整表替换；元素 `{instructionReference,offset?,condition?,hitCondition?}` |
| `breakpoint_locations(path, row, opts?)` | 查询某行所有断点位置（`breakpointLocations`）→ `[{line,column?,end_line?,end_column?}]`；`row` 0 起始、`column` 1 起始 |
| `set_expression(expr, value, frame?, id?)` | 给表达式赋值(`setExpression`) → `{value,type?,variablesReference}`；监视表达式/`obj.field` 等没有 `variablesReference` 的 lvalue 用它 |
| `reverse_continue(id?)` | 反向继续(`reverseContinue`，需 `supportsStepBack`) |
| `terminate_threads(ids, id?)` | 结束一个/多个线程(`terminateThreads`)；`ids` 是数字或数字数组 |
| `set_breakpoint(path,row,opts?)` / `remove_breakpoint(path,row)` / `clear_breakpoints(path?)` | 断点(同步改本地断点表,adapter 回填 `verified`)。`opts = {condition,hit,log,enabled,column}`（`column` 为 DAP 1 起始列号）；`enabled:false` 只从发给 adapter 的列表里移除，条件/命中/日志仍保留。**不需要活动会话**:无会话时只改本地表并成功兑现,启动后由 `initialized` 事件全量重放 |
| `set_exception_breakpoints(filters)` | 异常断点 |
| `request(name, args?, id?)` | **进阶逃生口**:任意 DAP 请求,响应 body 原样返回 |

#### 事件

| 事件 | payload |
|---|---|
| `dap-session` | `{id, kind:"created"\|"removed", name?, language?, state?}` |
| `dap-stopped` | `{id, reason?, thread_id?, text?, description?, all_threads_stopped?}`（**当前线程**栈帧已拉完才发；其它线程按需拉） |
| `dap-continued` | `{id, thread_id?}` |
| `dap-exited` / `dap-terminated` | `{id, exit_code?}` / `{id, restart?}` |
| `dap-output` | `{id, category?, output}` |
| `dap-thread` | `{id, reason, thread_id}` |
| `dap-breakpoint` | `{id, path, line, verified, message?, removed?}` |
| `dap-progress` | `{id, kind:"start"\|"update"\|"end", text?, percentage?}` |
| `dap-invalidated` | `{id, areas: string[], thread_id?, stack_frame_id?}`（adapter 声明引用失效；dapui 据此重建变量树） |
| `dap-process` | `{id, name, system_process_id?, is_local_process?, start_method?}` |
| `dap-module` | `{id, reason:"new"\|"changed"\|"removed", module}`（dapui 用它增量维护模块列表） |
| `dap-loaded-source` | `{id, reason:"new"\|"changed"\|"removed", source}`（已加载源码列表） |
| `dap-run-in-terminal` | `{id, seq, cwd, args, env?, title?, kind?, args_can_be_interpreted_by_shell?}`（adapter 要求启动终端里的 debuggee；dapui 据此打开 Terminal 并回复） |

#### 启动配置从哪来（三级合并）

| 优先级 | 来源 | 说明 |
|---|---|---|
| 高 | `<workspace>/.helix/launch.toml` | 自有格式，可带注释；同名时**逐字段覆盖**下一级 |
| 中 | `<workspace>/.vscode/launch.json` | VS Code 子集（JSONC：允许注释）；`type` 当 adapter 名 |
| 低 | `languages.toml [language.debugger].templates` | 兜底，永远可用（`source: "lang"`） |

```toml
# .helix/launch.toml
[[config]]
name = "run"
language = "rust"            # 省略 = 不按语言过滤
request = "launch"           # launch | attach
program = "${workspaceFolder}/target/debug/app"
cwd = "${workspaceFolder}"
args = ["--flag"]
env = { RUST_BACKTRACE = "1" }
```

支持的变量（**未知变量报错，不静默留字面量**）：
`${workspaceFolder}` `${file}` `${fileBasename}` `${fileDirname}` `${fileBasenameNoExtension}`
`${cwd}` `${env:VAR}`。

**明确不支持**（遇到就报错，不静默忽略）：`preLaunchTask` / `compounds` / `inputs`。
`launch.json` 的 `type`（adapter 名）会被解析成对应语言的 `[language.debugger]`。

远程/容器调试可用 `pathMappings` / `substitutePath` 把 adapter 路径映射到本地
（DAP `startDebugging` 子会话默认继承父会话映射；子会话显式配置优先）；
完整示例与边界见 `docs/dap-usage.md` §4.3。映射字段启动前会从 adapter 参数里移除。

`:debug-start`（或 `<space>G l`）的 Picker 里能看到合并结果，`来源` 列即 `toml`/`json`/`lang`。

#### 同名 `:` 命令（键位之外的入口）

DAP 动作原先**只有键位**（`<space>G b` 之类），`:` 补全里一个都看不到。现在都接成了 typed 命令：

| 命令 | 别名 | 作用 |
|---|---|---|
| `:debug-start [--release] [模板] [参数…]` | `:dbg` | 起会话。**参数可省略**：能检测到产物就直接用；产物不存在且认出构建方式 ⇒ 先构建再启动；`.helix/launch.toml` / `.vscode/launch.json` 里**写了 `build` 则每次启动前都跑**。`--release` 影响语言模板/项目检测那条路（`cargo build --release`、`target/release/…`）|
| `:debug-build [--release]` | `:dbgb` | 只构建、不起会话（输出进 dapui 的 Output tab） |
| `:debug-toggle-breakpoint` | `:dbgb` | 当前行断点开关 |
| `:debug-continue` / `:debug-next` / `:debug-step-in` / `:debug-step-out` | `:dbgc/:dbgn/:dbgi/:dbgo` | 执行控制 |
| `:debug-eval <expr>` | — | 在当前帧求值（结果显示在状态栏） |
| `:debug-step-granularity [line\|statement\|instruction\|default]` | `:debug-granularity` | 设置单步粒度（adapter 支持 `steppingGranularity` 时） |
| `:debug-step-in-targets` | — | 选择 `stepInTargets` 目标（adapter 支持时） |
| `:debug-goto-targets` | — | 选择当前帧位置的 `gotoTargets`（adapter 支持时） |
| `:debug-breakpoint-locations` | — | 查询当前行所有断点位置（`breakpointLocations`，adapter 支持时） |
| `:debug-source` | — | 打开 adapter 提供的源码（DAP `source`） |
| `:debug-variables` | `:dbgv` | 弹层列作用域/变量（Picker） |
| `:debug-terminate` / `:debug-restart` | `:dbgq` | 结束 / 重启 |
| `:debug-sessions` | — | 多会话切换 |

`helix.dap.*` 与这些命令**共用同一份实现**（内部都走 `DapIntent` → `helix.dap.*` 的派发路径）。

#### 状态栏 / 面板

- 状态栏:段名 **`dap`** 由内置插件 `dapui` 注册(`helix.register_statusline_segment`),
  把它写进 `setup.plugins.statusline.left/center/right`（legacy `[plugins.statusline]`）即显示。
- 面板:内置插件 `dapui` —— **右侧**面板是变量树(`:dapui`,面板内 `t` 切线程 / `f` 切栈帧);
  **底部**面板是 `REPL / Output / Breakpoints` 三 tab(`:dapui-repl` / `:dapui-output` /
  `:dapui-breakpoints`,面板内 `Tab` 循环、`1/2/3` 直达)。
  断点页键位:`d` 删 · `c` 条件 · `l` 日志消息 · `e` 异常断点 · `Enter` 跳转。
  未验证的断点会把 adapter 给的原因一起显示（`◯ !no executable` 这种）。
  变量树键位（**面板聚焦时**）：`jk/l/h` 移动展开 · `t/f` 线程/帧 · `s` 会话 ·
  **`n/i/o` 单步(跳过/进入/跳出)** · `c` 继续 · `p` 暂停 · **`b` 在编辑器光标行切花断点** ·
  **`w` 加监视 · `W` 清空监视** · `R` 重取 · `Esc` 回编辑器 · `q` 关。
- 帧分组：**有源码的**帧平铺（`max_frames` 个），`__libc_start_main` 这类无源码的折成
  「… N 个系统帧（无源码）」一行；当前帧永远排第一。
- 监视：`w` 输入表达式（单行有选中文本时用它预填），每命中/切帧用 `eval(expr, frame)` 重算，
  显示在树顶「⌚ Watches」；失败显示为红字节点。
- **调试键（gdb 式：一套键、无模式）**：会话**暂停且焦点在 dapui 面板**（tree/bottom）时，
  下面这些键直接生效；焦点回到编辑器后它们**全部还原成 Helix 语义**
  （`n` = 下一个匹配、`c` = change、`p` = paste、`r` = replace）：

  | 键 | 动作 | 键 | 动作 |
  |---|---|---|---|
  | `n` | 单步跳过 | `s` | 单步进入 |
  | `o` | 单步跳出 | `c` | 继续 |
  | `p` | 暂停 | `T` | 结束会话 |
  | `r` | 重启（**会先重建**：会话记住了起它时的构建命令） | `b` | 切换断点 |
  | `t` | 切线程 | `f` | 切栈帧 |
  | `S` | 切会话 | `v` | 变量弹层 |
  | `R` | 跑到光标 | `K` | 光标下求值 |
  | `C-c` / `C-l` | 条件 / 日志断点 | `e` / `E` | 启用 / 禁用异常 |
  | `?` | 键位速查（`:keys` picker） | | |

  **编辑器聚焦时 100% Helix**（`i` 插入、`d` 删除、`c/p/r` 原义）；全局 F 键和 `<space>G`
  不受影响。`<space>G` 是**会话级菜单**（`l` 启动 / `w` 工作区 / `b` 断点 /
  `C-c`/`C-l` 条件/日志 / `e`/`E` 异常 / `p` 暂停 / `r` 重启 / `t`/`f` 线程/帧 /
  `v` 变量 / `K`/`R` 求值/跑到光标 / `S` 会话 / `T` 结束 / `D` 断开 / `?` 完整表）；
  条件/日志/异常过滤器在启动前/运行中也能用，所以留在菜单。
- **命中后的三件事**（gdb 里"你看得见自己在哪"）：
  1. 状态栏：`add  —  Thread 1  /path/hello.c:4`（函数 + 线程 + 位置）；
  2. 光标与视口**跟到停止行并居中**（只在你当前 buffer 就是它时移动，不抢 buffer）；
  3. 右侧树头部一行 Locals 摘要：`#1 ⏸ t1  │ a=2 b=3 s=5`。
- **多会话**：树里每个会话一个节点（`▾ #2 ⏸ t1 (当前)` / `▸ #1 ⏸ t5`），当前会话展开、
  其余折叠；选中别的会话按 **`Enter`** 直接切过去（不必记 `S` 弹层），展开它也能看栈帧。
  `setup.plugins.dapui show_all_sessions = false` 或只有单会话时保持老样子（帧直接铺在顶层）。
- **dapui 面板**只在**有会话**时出现（`open_on`），命中即开；正常退出（exit 0）自动全部收起，**异常退出**则保留底部并切到 `Output`（崩溃信息在那儿）；
  面板里保留"导航 + 调试单键"：`j k h l g G` 导航/展开、`Tab` 切 section、`Enter` 跳转、
  `/` 过滤、`V` 多选、`n/s/o/c/p/r/...` 调试单键（仅面板聚焦时生效）、
  `a` 动作菜单（监视/设值/模块/反汇编/断点批量…）、`?` 速查、`q` 关、`Esc` 回编辑器。
  （`inline_values` 仍是实验项、默认关；现在优先写在当前行行尾，不再右移代码。Locals 也走树头部摘要。）
- **真只读**：`:read-only`（当前 buffer）/ `:read-only all`（全部打开的 buffer）切换**强制只读**；
  闸门在 `Document::apply`（命令编辑 / 插件 `doc.insert` / LSP code action 全覆盖）+ `:write`。
  调试联动：`setup.plugins.dapui readonly_on_stop = "off"|"doc"|"all"`（继续/结束时自动解除，
  只撤销自己置的那次，不会解开你手动的只读）。JS 侧对应 `helix.set_readonly(on, all?)`。
- **调试工作区（核心，双布局树）**：调试会话使用独立的 debug 布局树，原 user 布局树**保留**；
  `:debug-workspace`（或 `space G w`）在两者间切换，各自记住主编辑器文档/光标/滚动。
  停止时若人在 user 布局，会先切回 debug 再跳源码；最后一个会话结束后收掉 debug 树，
  回到 user（分屏、终端、面板、文档都原样恢复）。旧 dapui 的 stop 级 `perspective` 已删除。
  dapui 通过 `helix.layout.get().workspace`（`"user"|"debug"`）判断当前工作区，并用
  `workspace-change` 事件跟进切换。
##### 自定义调试键：`setup.keys.debug`（legacy `[keys.debug]`）

调试键表（暂停且聚焦 dapui 时生效的那一张）现在**可以用配置覆盖**——语法与 `setup.keys.normal`
（legacy `[keys.normal]`）完全一致，写在引擎内置表**之上**合并（只写你要改/加的键）：

```js
helix.setup({
  keys: {
    debug: {
      "A-1": "@:dapui-focus tree<ret>",   // 暂停时一键跳进变量树
      "A-2": "@:dapui-focus bottom<ret>", // 暂停时一键跳到底部面板
      i: "dap_step_in",                   // 例：把 i 也变成单步进入（代价：dapui 聚焦时按 i 不能进插入）
    },
  },
});
```

legacy `config.toml`（仅在不存在 `init.js` 时读取）：

```toml
[keys.debug]
"A-1" = "@:dapui-focus tree<ret>"
"A-2" = "@:dapui-focus bottom<ret>"
"i"   = "dap_step_in"
```

- 生效范围：**只影响"暂停且焦点在 dapui 面板时的接管"**；编辑器聚焦或未暂停时 `normal` 那套照旧。
- 覆盖关系：`debug` 里的同名键**替换**内置（如 `"s" = "dap_next"`），新键**追加**。
- 提示自动跟随：把 `on_debug_hint` 设为 `status`/`full` 后，which-key 的 `Debug ▸ …`（聚焦 dapui 时）会显示你加的键；默认关闭，键位在 dapui footer。
- `:config-reload` 即刻生效（表在 `Config::load` 时重建）。

> 注：`keys.debug`（legacy `[keys.debug]`）是**唯一**的非 `Mode` 段名。写错其它名字
> （如 `keys.nromal`）会被**警告并忽略那一段**，其余配置照常生效
> （以前会让整份 config 报 `Invalid mode`）。

##### `setup.plugins.dapui` 全部配置

| 键 | 默认 | 作用 |
|---|---|---|
| `layout` | `"full"` | 调试工作区布局：`full`=右栏+底部 / `compact`=只有右栏 / `console`=只有底部 |
| `open_on` | `"first_stop"` | 展开时机：`first_stop` / `start` / `off` |
| `bottom_page` | `"output"` | 底部默认页：`output` / `repl` / `breakpoints` |
| `focus_on_auto_open` | `false` | 自动开面板时**抢焦点**（默认不抢，你继续按调试键） |
| `persist_layout` | `true` | 把 `:dapui-layout` 的 preset、树宽、底部高与底部页存到工作区 `.helix/dapui-layout.json` |
| `panel_size` | `40` | 变量树宽度（列） |
| `tree_side` | `"right"` | 变量树位置：`right` / `left` |
| `max_frames` | `20` | 树里最多列几个"有源码"的栈帧（无源码折成一行） |
| `max_depth` | `2` | 停止时自动展开到第几层（0=全折叠） |
| `max_nodes` | `2000` | 树节点上限（超出截断） |
| `sort_variables` | `"none"` | 变量排序：`none` / `name` / `value`（数值优先）/ `type`；运行时 `:dapui-sort-variables` |
| `inline_values` | `false` | （实验）Locals 写成当前行行尾虚拟文本；运行时 `:dapui-inline-values [on\|off\|toggle]` |
| `show_all_sessions` | `true` | 多会话并排（当前展开、其余折叠，`Enter` 切换） |
| `breakpoint_marks` | `false` | 断点行首画 `●`/`◯`（默认关：核心 gutter 已画） |
| `inline_values` | `false` | （实验）Locals 写成当前行行尾虚拟文本 |
| `inline_count` | `8` | 行尾内联值最多显示几个 Locals |
| `output_lines` | `500` | Output 缓冲区保留的最大行数 |
| `output_timestamps` | `false` | Output 每行前显示时间戳 |
| `var_page` | `200` | 变量分页每页条数 |
| `var_max_pages` | `20` | 变量分页最多翻多少页 |
| `highlight_current_line` | `true` | 高亮当前执行行 |
| `current_line_scope` | `"dap.current-line"` | 用哪个主题 scope 画当前行 |
| `readonly_on_stop` | `"off"` | 命中时强制只读：`off`/`doc`/`all` |

> 旧配置 `auto_open` / `auto_open_bottom` / `auto_open_repl` / `perspective` 已删除；
> 关闭自动展开用 `open_on = "off"`，底部页用 `bottom_page`。

- **零配置配方**：C/C++/Rust/Go 走 `dap_build` 自动检测+构建（`:debug-start` 不带参数即可）。
  脚本语言（`.py/.js/.ts`）会被当成 "program = 当前文件"，但**适配器命令要自己配**：
  ```toml
  # ~/.config/helix/languages.toml
  [[language]]
  name = "javascript"
  scope = "source.js"
  file-types = ["js", "mjs", "cjs"]
  [language.debugger]
  name = "js-debug-dap"
  transport = "tcp"
  port-arg = "{} 127.0.0.1"
  command = "node"
  args = ["/path/to/js-debug/src/dapDebugServer.js"]   # 不配 → 报错会直接告诉你缺什么
  [[language.debugger.templates]]
  name = "source"
  request = "launch"
  completion = [ { name = "main", completion = "filename" } ]
  args = { program = "{0}", skipFiles = [ "<node_internals>/**" ] }
  ```
  **js-debug 探测**：`js-debug-dap` 的模板不带 `command`，编辑器会在
  `~/.vscode{,-server,-insiders}/extensions/ms-vscode.js-debug-*/src/dapDebugServer.js`
  与 `~/vscode-js-debug/src/dapDebugServer.js` 里找（多版本取最近修改），找到就自动
  `node <server>`；找不到仍给"怎么配"的报错。
  **python 零配置已可用**：`pip install debugpy` 之后，在 `.py` 上 `:debug-start` 直接跑当前文件
  （内置模板见 `languages.toml` 的 `[language.debugger] name = "debugpy"`）。
  两个坑都修了：① debugpy 的 `launch` 要等 `configurationDone` ⇒ launch 必须在客户端进注册表
  之后再发（`DapIntent::StartRequest`）；② debugpy 会把被调试进程设成 tty 前台进程组、把编辑器
  变成后台组 ⇒ 读 tty 拿 EIO、按键全死 ⇒ spawn adapter 时 `setsid()` 隔离。

- **REPL（底部第 1 页）**：`Enter` 求值（当前帧上下文）· **`Tab`/`Shift-Tab` 补全并循环** ·
  `↑/↓` 历史 · **`C-l` 清屏** ·
  **未配平括号自动续行**（`foo({` 回车后提示 `... `，补齐再回车才求值）·
  历史持久化到 `~/.cache/helix/dapui-repl-history`（最多 200 条，多行表达式按 `\n` 转义存一行）。
  多行草稿按真实换行画（最多 4 行 / 面板一半高），转录区自动收缩。
  注意 `q` 在 REPL 页是**普通字符**（要能输入），关面板用 `:dapui-close`。
  补全走 DAP 的 `completions` 请求（lldb-dap 支持），候选条画在提示行上一行 `[2/7] …`；
  lldb 会把文档塞进 `label`（`s -- int &`）并塞一个空候选，两者都已处理。
- **断点可见**：断点行首会画标记 —— `●` 已验证 / `◯` 未验证（`setup.plugins.dapui breakpoint_marks = false` 可关；
  实现只能插在列 0，所以该行文字会右移约 2 格）。
- **REPL**：`Esc` 在**有输入时先清输入**（gdb 里 `C-c` 的手感），清空后再按才回编辑器。
- **复制帧位置**：树里选中栈帧按 `y` = 复制 `file:line`（贴 issue/聊天用）；变量上 `y` 仍复制值。
- **数据断点**：树里选中变量按 `B`：`dataBreakpointInfo` 拿到 `dataId` 后，按 `accessTypes` 写入
  （多个类型时弹选择）；再按一次删除。`setDataBreakpoints` 每次推整表，状态按会话 id 隔离；
  会话重启/结束时清空。adapter 未声明 `supportsDataBreakpoints` 时直接提示不支持。
  数据断点会以 `◆` 行出现在底部 Breakpoints 页，可在那里按 `d` 删除、按 `c` 修改
  `accessType`（`read` / `write` / `readWrite`）。持久化保存的是
  `adapter + 变量路径 + accessType`（如 `["Local","self","field"]`）；每次停止后按路径
  逐层 `variables` 重新解析，再用最后一段调 `dataBreakpointInfo` 取 `dataId`，嵌套变量
  也能恢复。路径/作用域/变量不存在时在 Output 显示 `[data-breakpoint] 跳过 …`，不影响
  停止流程；旧格式 `scope + name` 仍可读取。
- **反汇编 / 指令断点 / 内存**：adapter 声明 `supportsDisassembleRequest` 时，
  `:dapui-disassemble [address]` 打开反汇编弹层（无地址用当前帧的 `instructionPointerReference`）；
  `j/k` 移动、`Enter` 加/删该地址的指令断点、`o` 打开指令源码、`r` 刷新。
  `:dapui-disassembly` 打开底部 **Disassembly tab**（`n/p` 翻页、`i` 跟随 IP、`r` 刷新、`Enter` 指令断点）；
  adapter 声明 `supportsInstructionBreakpoints` 时，指令断点以 `⌖` 出现在 Breakpoints 页，
  可用 `d` 删除；持久化为 `adapter + address`，每次停止后通过 `setInstructionBreakpoints` 重推。
  adapter 声明 `supportsReadMemoryRequest` 时，`:dapui-memory [address] [count]` 打开十六进制视图
  （`j/k` 滚动、`a` 换地址、`r` 刷新）；声明 `supportsWriteMemoryRequest` 时按 `w` 输入
  `0x地址 十六进制字节`（省略地址则写当前地址）走 `writeMemory`。
- **模块 / 已加载源码**：adapter 声明 `supportsModulesRequest` / `supportsLoadedSourcesRequest` 时，
  树里按 `M` / `L`（或 `:dapui-modules` / `:dapui-loaded-sources`）打开原生 Picker；
  `modules` 显示名称/路径/版本，`loadedSources` 显示名称/路径，Enter 打开有本地路径的条目。
  这两类 raw 响应里的路径也会经过 `pathMappings` 映射，容器/远程场景可直接打开本地文件。
- **多会话断点/监视状态**：函数断点与监视表达式按 adapter 名隔离（同名 adapter 的多个会话共享），
  切会话时恢复对应表并重推函数断点；异常过滤器勾选按会话 id 记住，切走再回来仍是上次选择。
  监视持久化文件仍是工作区级，只保存最近一次落盘的列表。
  旧版 `.helix/breakpoints.json` 里没有 `adapter` 的函数断点会归第一个建立的会话。
- **异常过滤器条件**：Breakpoints 页按 `E` 打开编辑器：`j/k` 移动、`Space` 启用/禁用、
  `c` 编辑当前行条件（`supportsCondition` 为 false 时只提示）、`Enter` 应用、`Esc` 取消。
  也可用 `:dapui-exception-condition uncaught "err.code == 1"` 设置；发送时转成
  `setExceptionBreakpoints.filterOptions`，空条件清除。勾选与条件按 **adapter 名**持久化到
  `.helix/breakpoints.json`（`kind:"exception"`），新会话创建时自动恢复为初始状态。
- **构建输出是流式的**：`:debug-start` 触发的构建（`dap_build` 检测 + `make`/`cargo`/`cmake`）
  逐行推 `dap-output` 事件 ⇒ 底部面板**第一行到达就自动打开并切到 Output**，`cargo build` 期间
  不再是一片空白。实现是进程级小队列（`helix-term/src/dap_output.rs`，4096 行上限，
  worker 线程 push + `request_redraw` 唤醒，主线程在 `pump_term_events` 里 drain 成事件）。
- **协议流水**：`:debug-log [N|clear]` 把最近 N 条 DAP 收发放进临时 buffer
  （环形缓冲保留 500 条，不需要 `-vv`、不用翻 `helm.log`）。
- 默认显示哪些面板：`setup.plugins.dapui layout = "full"|"compact"|"console"`，底部页由
  `bottom_page = "output"|"repl"|"breakpoints"|"memory"|"terminal"` 决定；`:dapui-layout` 可在本次运行内切换。
  adapter 的 `runInTerminal` 会通过 `dap-run-in-terminal` 事件交给 dapui：dapui 按需打开
  Terminal 页、用 argv/cwd/env 启动内嵌 pty，并通过 `reply_run_in_terminal` 回复。
  (为什么不是 Picker:核心合同规定纯字符键永不交给 picker 的 `onKey`,那三键在 picker 里收不到。)
  配置见 `setup.plugins.dapui`(`layout` / `open_on` / `bottom_page` / `terminal_shell` / `terminal_top` /
  `panel_size` / `bottom_size` / `terminal_auto_focus` / `terminal_auto_switch` / `persist_layout` / `inline_values` / `inline_count` / `output_lines` / `var_page` /
  `var_max_pages` / `highlight_current_line` / `current_line_scope` / `max_depth` / `max_nodes`)。
- 语义 scope:`dap.stopped` / `dap.running` / `dap.breakpoint.disabled` / `dap.current-line`；
  主题没定义时分别回退到 `error` / `ui.virtual` / `ui.virtual` / cursorline 派生的底色。
- 编辑器内:命中时**高亮当前执行行**(默认开,scope `dap.current-line`,主题没定义时按
  `ui.cursorline.primary` 的底色派生)+ 行尾内联值(默认关)。

#### 不用手填二进制（项目检测）

`:debug-start` / `space G l` 的 Picker 会按项目**自动推导** `(build, program)`，规则：

| 项目信号 | 构建命令 | 产物 |
|---|---|---|
| `Cargo.toml` | `cargo build [--release]` | `target/{debug,release}/<[[bin]] 或 package name>` |
| `CMakeLists.txt` | `cmake --build <build 目录>` | 构建目录下最新的可执行文件 |
| `Makefile` | `make` | 顶层/`bin/` 下最新的可执行文件 |
| 单文件 `*.c` / `*.cpp` | `cc -g -gdwarf-4 -O0 -o <stem> <file>` | 同目录 `<stem>` |
| `go.mod` | `go build -o <dir> .` | 同目录 `<dir>` |
| `*.py` / `*.js` | 不需要构建 | 当前文件 |

覆盖方式：`.helix/launch.toml` 的 `build = "…"` / `program = "…"`（新增变量
`${cargoBin}` `${cargoProfile}` `${program}`）。

产物不存在时**先构建再启动**（输出在 `:dapui-output`）；构建失败/产物缺失都会明确报错且**不启动**会话。

##### 显式 `build` 每次启动前都跑（= preLaunchTask）

`.helix/launch.toml` / `.vscode/launch.json` 里写了 `build` ⇒ **每次** `l`/`:debug-start`
前都执行它（cargo 增量，通常 <0.3s）。检测/模板猜出来的 `build` 仍只在"产物不存在"时跑。

为什么：检测路只有"产物缺失才构建"，于是改了源码再按 `l` 跑的还是旧二进制，而旧 DWARF
行号表会让断点/单步落在旧行号上（看起来像"跳错文件/跳错行"）。写在配置里的 `build` 是
用户自己的意图，按 preLaunchTask 语义每次都跑才是对的。

##### 首次构建自动生成 `.helix/launch.toml`

第一次自动构建（能检测出 `program` + `build` 时）会往项目里写一份 `.helix/launch.toml`：

```toml
[[config]]
name = "temp"
request = "launch"
language = "rust"
program = "/abs/path/target/debug/temp"
cwd = "/abs/path"
build = "cargo build"
```

规则：**文件已存在就一个字都不动**（那是用户写的）；写入成功时状态栏提示一次
（`已生成 .helix/launch.toml（build 将随每次启动执行）`）。

#### `r`（重启）在 lldb-dap 上也能用

- adapter 支持 DAP `restart` ⇒ 直接发（快，进程不换）；
- 不支持（**lldb-dap 实测 `supportsRestartRequest: false`**）⇒ **客户端重启**：用记住的
  `(adapter, launch/attach, 参数, socket)` 开新会话，旧会话随后断开。断点表自动重放，
  dapui 面板不重建；`dapui` 的事件已按会话 id 过滤，旧会话的收尾事件不会清掉新会话的装饰。

adapter 能力见会话快照的 `caps`（例如 `conditionBreakpoints` / `restart` / `modules` / `memoryReferences`）。
**回到面板**（`Esc` 出来之后）：

| 想去 | 命令 | 说明 |
|---|---|---|
| 右侧变量树 | `:dapui-focus tree` | 没开就开，已开只聚焦 |
| 底部面板 | `:dapui-focus bottom` | 没开就按上次的页打开（REPL/Output/Breakpoints） |
| 底部指定页 | `:dapui-breakpoints` / `:dapui-repl` / `:dapui-output` | 已开 = 切页 + 聚焦 |
| 焦点循环 | `:dapui-focus`（不带参数）/ `F6` | 编辑器 → 树 → 底 → 编辑器；面板没开时按需补开 |
| 一次性动作菜单 | `:dapui-hydra` / `<space>G h` | Emacs hydra 风格：弹出后单键 `n/s/o/c/...`，执行一个动作或 Esc 关闭 |
| 任意叶子 | `C-w` + `h/j/k/l` | 窗口模式（与其它 pane 一致） |

也可以自己绑一个键，例如 `init.js`：

```js
helix.setup({
  keys: {
    normal: {
      "A-1": ":dapui-focus tree<ret>",
      "A-2": ":dapui-focus bottom<ret>",
    },
  },
});
```

legacy `config.toml`（仅在不存在 `init.js` 时读取）用 `[keys.normal]` 表。

#### 调试不通时先看这两条

1. **断点没拦住**:先看 adapter 的 `setBreakpoints` 回包。用 `hx -vv` 起编辑器,
   `~/.cache/helix/helix.log` 里会看到
   `dap -> setBreakpoints (...) {"breakpoints":[{"line":N}]}` 与 `dap <- setBreakpoints ok {"breakpoints":[]}`。
   回**空数组** = adapter 认不出这行,不是 helix 没发。
   最常见原因:**adapter 的 lldb 太老,读不了编译器的新 DWARF**。例如
   `lldb 10` + `gcc 11`(默认 DWARF 5)会在 lldb 里报
   `unsupported DW_FORM value: 0x1f` / `Breakpoint: no locations (pending)`,
   用 `-gdwarf-4` 重编就能命中:
   ```sh
   cc -g -gdwarf-4 -O0 -o app main.c
   ```
   验证一条命令:`lldb --batch -o "break set -f main.c -l 2" -o run -- ./app`,
   打出 `Breakpoint 1: where = ...` 才算 adapter 能解析。
2. **`:dapui-*` 没反应** / 报 `面板 N 状态丢失`:插件没加载成功,先 `:plugin-reload dapui`
   看状态栏;装的是旧二进制时 `dapui` 会因 `helix.on('dap-stopped')` 未知而整插件加载失败
   (见 `plugin-reload` 提示),重新 `cargo build --release --bin hx` 安装即可。

---

### 4.16 server 管理

> **一个引擎，两个前端**（不是两套东西）：
>
> | 入口 | 是什么 |
> |---|---|
> | **`:server`**（无参）/ `:server panel` / `:server ui` / **`:arsenal`** | **同一个市场窗**（arsenal 插件；插件没加载时回退到核心原生 picker）|
> | `:server <op> [args]` | **命令行**（`install/update/remove/status/doctor/log/sync/lint/…`），适合脚本与精确操作 |
>
> 数据完全共用：同一份 registry 配方、同一个 `managed/` 目录、同一份运行时挂接。
> 换句话说：**menu = arsenal，命令 = `:server <op>`** —— 名字不同是因为一个是 UI、一个是命令面。

> 装、卸、升级、**自检**、按项目对齐。用户入口只有
> `~/.config/helix/server-manager-recipes.toml`：`[server-manager]`（`mirror` /
> `attach-local`）+ `[server-manager.registry.*]`。内置配方在
> `runtime/server-manager-builtin.toml`，recipes 同名条目覆盖。
> 受管目录：data dir 下的 `helix/managed/`（`bin/<name>` 软链）。方案 B 起不再生成
> `managed/languages.toml`：受管工具由 `attach::desired()` 在启动/安装/卸载后**运行时**
> 叠加进语言配置；用户的 `languages.toml` 始终是手写配置，永远优先。

#### 命令

| 命令 | 说明 |
|---|---|
| `:server list` | 已装 / 本机已有 / 可装 |
| `:server search <kw>` | 按名字/语言过滤配方 |
| `:server install <name> [version]` | 安装（zip/tar.* + sha256 校验），装完**立即运行时挂接** |
| `:server update [name]` | 升级受管项（省略 = 全部） |
| `:server remove <name>` | 卸载受管项（并停掉对应 client） |
| `:server unmanage <name>` | 本机已有、不再自动挂接（不卸载） |
| `:server status` | 计数 / 受管目录 / 运行时挂接数量；**有失败记录时开 buffer** 显示"上次失败" |
| **`:server doctor [name]`** | 自检：可执行 / 可执行位 / **有没有被某个语言引用** |
| **`:server log [name] [n]`** | 把 `helix.log` 里该 server 相关的尾部开成 buffer（默认 300 行） |
| **`:server update check`** | 问**上游**有没有新版本（`latest` 源，缓存 24h）；之后 arsenal / `:server panel` 的 `▲` 才准 |
| **`:server sync [check] [prune]`** | 按 `.helix/servers.toml` 对齐：装缺的、刷新挂接；`check` 只看差异，`prune` 额外卸掉多余的 |
| **`:server registry update [src]`** | 把 Mason registry 的 LSP 转成本地生成配方（显式联网；`src` 可本地 json/zip） |
| **`:server registry check/status/clear`** | 只报告 / 看生成元数据 / 删除生成文件 |
| `:server` / `:server panel` / `:server ui` | 打开**市场窗**（= `:arsenal`；无插件时回退原生 picker） |
| **`:lint [name]`** | 跑**已装的 linter 配方**（当前文件语言），把输出变成编辑器诊断 |

#### 装完会不会自动生效？

| kind | 行为（全部**立即生效，无需重启**） |
|---|---|
| `lsp` | 运行时插入 `[language-server.<name>]`，并**追加**到目标语言的 `language-servers`（不替换） ✅ |
| `dap` | 目标语言没有 `debugger` 时补上 ✅ |
| `formatter` | 目标语言没有 `formatter` 时补上（args 来自配方的 `format-args`）✅ |
| `linter` | 不挂接；用 **`:lint`** 手动跑（见下）。`:server doctor` 会说明接线方式 |

> 用户已显式配置（同名 server 的绝对路径 command / 已有 debugger / 已有 formatter）⇒ **不覆盖**，
> 只记 skipped；用户手写配置永远优先。

#### 项目级"期望状态"：`.helix/servers.toml`

```toml
# 这个项目要哪些 server（团队可以提交进仓库）
server = ["rust-analyzer", "clangd"]

# 钉版本（配方没固定版本时必填；`install` 也认它）
[version]
rust-analyzer = "2025-07-01"
```

然后：

```vim
:server sync check   " 只报告差异，不动磁盘
:server sync         " 装缺的 + 刷新运行时挂接
:server sync prune   " 额外卸掉"装了但清单里没有"的受管 server
```

#### 失败与并发

- **失败留存**：`install/update` 失败会写 `managed/last-error.json`，`:server status` / `doctor` 直接显示（不再只在状态栏闪一下）。
- **跨进程锁**：`managed/install.lock`（flock）。两个 hx 同时装/卸 ⇒ 后一个明确报"另一个 hx 正在安装"。
- **立即生效**：安装/卸载/`unmanage` 后由 application 的 reconcile 刷新语言配置并起停 client。
- **本地工具默认不挂接**：`[server-manager] attach-local = true` 才会把 PATH 里已有的配方也接上。

#### 配方字段（`[server-manager.registry.<name>]`）

```toml
kind = "lsp" | "dap" | "linter" | "formatter"
languages = ["rust"]
bin-name = "rust-analyzer"     # 可选，默认 = 名字
version = "1.2.3"              # 固定版本（url 里可用 {version}）
url = "https://…"              # 或逐平台 asset[]（Mason 形状）
sha256 = "…"                   # 有 url 时应给
strip = 1
cmd = "…"                      # 或 Tool 安装（走包管理器）
format-args = ["-q", "-"]      # 仅 formatter：写进运行时 formatter.args
lint-cmd = "ruff check --output-format=concise %{file_path_absolute}"   # 仅 linter：`:lint` 跑它
dap-cmd = ["python3", "-m", "debugpy.adapter"]  # 仅 dap：显式启动命令（首元素=command）
latest = "github:owner/repo"   # 可选：上游最新版来源（GitHub releases/latest 的 tag，
                               # 或一个返回**纯文本版本号**的 URL；没有就查不了新版本）
```

`format-args` 支持编辑器变量展开（如 `%{buffer_name}`）；**约定是 stdin → stdout**
（helix 的 formatter 协议）。


#### "有没有新版本"是怎么判断的

| 情况 | 判据 |
|---|---|
| 配方**钉了** `version` | 已装（`installed.json` 记录 → `--version` 探测）≠ 钉子 ⇒ 可升级 |
| 配方**没钉**（动态版本，如 rust-analyzer） | `:server update check` 查到的上游最新（`latest.json`，24h 有效）≠ 已装 ⇒ 可升级 |
| 没查过上游 / 配方没 `latest` 源 | **不知道**（不谎报 ▲） |

文件（都在受管目录下）：

```
managed/installed.json   {"rust-analyzer": {"version": "2025-01-01", "at": …}}   # 我装的是哪个版本
managed/latest.json      {"rust-analyzer": {"version": "2026-10-26", "at": …}}   # 上游最新（update check 写）
managed/last-error.json  {"clangd": {"msg": "sha256 mismatch…", "at": …}}        # 上次失败原因
```

#### 和 arsenal（`:arsenal`）的关系

`arsenal` 是同一套 `helix.server.*` 的**市场窗 UI**：分类页签（all/lsp/dap/linter/formatter/
installed/local）、`/` 搜索、`Enter` 动作菜单、`t` 批量标记、`x` 卸/unmanage、`u` 升级、`i` 信息。
它显示的状态列就是上面的 `upgradable`（`▲` = 有新版本，靠 `:server update check` 的结果）。
所以：**装工具用 arsenal 或 `:server install` 都行，是同一份数据。**


#### `:lint`（linter 通道）

```vim
:lint          " 跑当前文件语言的全部已装 linter
:lint ruff     " 只跑某一个
```

- 用**受管的** linter：会自动把 `managed/bin` 加进子进程 `PATH`；
- 输出按 **gcc / parsable 家族**解析：`path:line:col: [severity:] message`
  （ruff `--output-format=concise`、flake8、shellcheck `-f gcc`、yamllint `-f parsable`、
  markdownlint-cli2、golangci-lint `--out-format=line-number` 都是这一族）；
- 诊断用独立的 `DiagnosticProvider::Linter` ⇒ **不会**把 LSP 的诊断清掉；
- 只挂到**已打开**的文件；命令没找到时会明说（不会假装"0 条问题"）。

> 想保存即跑：在 `setup.keys.normal`（legacy `[keys.normal]`）里绑一条 `":lint<ret>"`，或等后续 `lint-on-save`。

#### 内置配方覆盖面（约 50 条）

| 类 | 能装（pip/npm/cargo/go/官方 release） | 占位（随系统/工具链） |
|---|---|---|
| LSP | rust-analyzer · gopls · pyright · typescript-language-server · vscode-langservers(json/css/html) · yaml-language-server · bashls · lua-language-server · taplo · cmake-language-server · sqls · intelephense | clangd · marksman · zls · jdtls · csharp-ls · solargraph · dart · kotlin-language-server |
| DAP | delve（dlv dap） | lldb-dap · debugpy（`dap-cmd` 指向 `python3 -m debugpy.adapter`） |
| Formatter | ruff-format · black · prettier · stylua · taplo-fmt · goimports · yamlfmt · sqlfluff · cmake-format | rustfmt · gofmt · shfmt · clang-format · rubocop · php-cs-fixer · ktlint · dart · zig |
| Linter | ruff · eslint · yamllint · markdownlint · golangci-lint · typos | shellcheck（系统包）· hadolint |

**占位条目不是死的**：本机已有可执行文件时会识别为 `local`；设置
`[server-manager] attach-local = true` 后运行时挂接会把它接上（否则只用于
`languages.toml` 里已经引用的裸命令）。占位只是"不替你下载"。

---

### 4.17 模糊匹配

nucleo（与核心 picker 同一套）在**进程内**打分。**会话式**：条目只搬一次，之后每次查询只传 `query`。

```js
const views = all.map((it) => String(it));   // items 必须全是字符串
const sid = helix.fuzzy.session(views);      // 条目集变化时才重建

// 每次按键：
const hits = helix.fuzzy.run(sid, query, { limit: 200 });
const shown = hits.map((h) => all[h.index]); // index 指回 session 的下标

helix.fuzzy.drop(sid);                       // 弹窗关闭 / 换数据源
```

| API | 说明 |
|---|---|
| `session(items)` | 建快照，返回 `id`。非字符串项**报错**（不静默跳过） |
| `run(id, query, opts?)` | 返回 `[{index, score}]`，按 score 降序；同分按下标升序（稳定、可复现）。`query` 为空 ⇒ `[]`；未知 `id` ⇒ 抛错 |
| `drop(id)` | 释放快照；未知 id 是 no-op |

`opts.limit`：排序**之后**截断（默认 200，`0` = 不限）。`opts.case`：`"smart"`（默认）/ `"insensitive"` / `"sensitive"`。

#### 为什么是会话式（实测，不是设计偏好）

| 形状 | 5000 条 / 次 | 说明 |
|---|---|---|
| 手写 JS 打分（旧 picker-ui 路径） | 7.1 ms | 每次按键都跑 |
| `filter(query, items)` 一次性 | **11.0 ms** | 5000 个字符串逐项过边界，**比打分本身还贵** |
| `session` + `run` | **2.0 ms** | 条目只搬一次；其中 nucleo 打分约 1.4ms |

教训：把工作搬进核心时，**跨越边界的数据量**才是主成本。会话句柄把"每次按键搬 5000 条"变成"每次按键搬 1 条 query"。

#### 什么时候该用

| 条目数 | 建议 |
|---|---|
| < ~1000 | 手写打分够用（排序手感也更接近插件自己的规则） |
| ≥ ~1000 | 用本 API（旧 `picker-ui` 的 `core_match_min` 默认 1000） |

#### 局限

- 排序规则是 **nucleo 的**，与"手写子序列 + 词首奖励"不完全相同（换档时排名会变）。
- 不读文件、不缓存结果：每次 `run` 都从头打分（会话里只缓存**条目**）。
- 不返回匹配位置（高亮要位置的话目前仍需自己算）。

---

### 4.18 插件生命周期

#### 实现位置(先看这个,否则会找错文件)

| 部分 | 在哪 |
|---|---|
| `:plugin <op>` 的**全部 9 个操作** | **JS 侧**:内置插件 [`plugins/plugin-manager/plugin.js`](../plugins/plugin-manager/plugin.js) |
| `:plugin-load <path>` / `:plugin-reload` | Rust(两个**独立**命令,不是 `:plugin` 的子命令)|
| 文件/目录读写能力(限域) | 核心:`helix.read_file` · `write_file` · `write_plugin_file` · `copy_plugin_file` · `remove_plugin_file` · `plugins_dir` · `loaded_plugins` |

> ⚠️ **`docs/superpowers/` 与旧文档里的 `features/<name>`、`vendor/<name>`、入口 `index.js` 都已不存在。**
> 早先这些操作在 Rust 里实现(装进 `plugins/features/`),JS 侧接管后一并删除;
> 现在插件默认是 `<插件根>/<name>/plugin.js`；复杂插件可用同目录 `plugin.json` 的 `main` 指向构建产物
> (约定见 [`plugin-layout.md`](plugin-layout.md) §3)。

因为 `:plugin` 是**插件注册的命令**,所以它需要内置插件 `plugin-manager` 被加载才存在 —— 内置 `init.js` 已包含它。
若你的 `init.js` 覆盖后没加载 `plugin-manager`,`:plugin` 就没有了(但 `:plugin-load` / `:plugin-reload` 仍在)。

#### 命令面(`:plugin <op>`,9 个操作)

| op | 行为 |
|---|---|
| `install <git-url>` | `git clone --depth 1 <url> <插件根>/<name>`(名字取 URL 末段去 `.git`),写 manifest。**装完不加载**,提示 `:plugin-reload` |
| `install <本地路径>` | **文件** → `<插件根>/<stem>/plugin.js`；**目录** → **递归**整棵树到 `<插件根>/<dirname>/`。写到一半失败会**回滚**（删掉已写入的文件，不留孤儿），manifest 不记 |
| `update [name\|all]` | 只对 `kind == "git"` 且**未 pinned** 的做 `git fetch` + `git merge --ff-only FETCH_HEAD`;成功后把 `git rev-parse HEAD` 记进 manifest 的 `commit`;失败保留旧版 |
| `pin <name>` / `unpin <name>` | 锁定/解锁(`update` 会跳过);**仅 git 源**,且必须已安装 |
| `remove <name>` | 按 manifest 的 `files` 逐个删(限域、尽力而为),再删条目;**不在 manifest 里 → 报错**(不认"孤儿"安装)|
| `list` | 第一行 = **已加载**的脚本(与核心 `loaded_scripts()` 同源);附加一行 = manifest 里**已安装**的;再附加一行 = 静态 manifest(`manifests(N)`，显示 `lazy` / `loaded` / `main`) |
| `status` | `"{N} plugins loaded from {dir}, {M} installed ({G} git, {P} pinned)"`(集成测试按此文案断言,勿轻易改)|
| `reload` | ✅ 调 `helix.reload_plugins()`（**入队**，命令边界重跑全部脚本；与 `:plugin-reload` 同一实现）|
| `doctor` | 跨插件冲突诊断：manifest 之间重复的命令/键位、manifest 与 native/已注册命令的冲突；只读，输出到状态栏 |

另有三个独立命令:

```
:plugin-load <path>     # 手动加载任意 .js 文件(开发用;不写 manifest)
:plugin-reload          # 热重载:重读磁盘 + 重置插件状态(Rust 侧实现,真正生效的是它)
:plugin-unload <name>   # 卸载**单个**插件:按属主回收它注册的一切(见下节)
```

#### 卸载一个插件(`:plugin-unload <name>`)

2026-10-23 起支持**单插件**回收 —— 在这之前只有"全部重载"(`:plugin-reload` 会把所有插件
一起重新 eval,丢掉它们的运行时状态)。

```js
// 插件侧:卸载前想自己收资源(pty/watch/定时器)就在这里做
helix.plugin("filetree", {
  onUnload: () => { /* 关掉自己起的进程 / 退订 watch */ },
});
```

也可以从 JS 里触发(**入队**,命令边界执行;因为 `onUnload` 要再进引擎):

```js
helix.plugin.unload("filetree");   // 与 :plugin-unload 同一实现
```

`:plugin-unload <name>` 跑完状态栏报告计数
(`unloaded filetree: 6 commands / 2 handlers / 1 hooks / 2 keys / 0 key-scopes / 1 themes / 0 vars / 0 providers / 1 advice / 0 popups / 0 panels`)。

**按属主回收的产物**(属主 = 注册期绑定的插件名,与权限同一套判据):

| 产物 | 怎么收 |
|---|---|
| 命令(含 `helix.map` 生成的 `__mapped_N`) | 从注册表/命令说明里删 |
| 事件处理器 | 按**下标**双侧同步删(`handler_owners` 与处理器列表,绝不单边 retain) |
| 单例钩子(状态栏/图标/补全/键位提示) | 属主是该插件 ⇒ 清槽(状态栏还要复位 replace) |
| 弹窗 / 面板 | 入队 `ClosePopup` / `ClosePanel`,并从 `popups` 表摘掉 |
| 键位(`helix.map`，含 `filetype`/`buffer` 局部层) | 每条入队 `MapKey{unbind}` → 核心按 scope 摘叶 |
| 命令 advice / `override_native` | 从 advice registry 按 owner 删（before/after/override） |
| 主题覆盖(`helix.set_theme`) | 摘掉该插件的 scope + 置脏(下次 drain 还原基准主题) |
| 运行时 LSP server | 从 `runtime_servers` 按 owner 删 + 置 dirty；下次 drain 从 loader 摘掉并停 client |
| picker 源 / 节点回调 / watch | 从对应表删 / 入队 `Unwatch` |
| `helix.var` 变量 / content provider | 按 owner 清理 / 注销 |
| 导出与加载清单 | 从 `script_exports` / `loaded_scripts` 摘掉 |

**做不到的**(不假装做到):

- **JS 全局变量与闭包**:同一 boa Realm 里无法回收(顶层的 `const`/`let` 仍在)。
  卸载后重新加载同名插件时,新脚本有独立的 IIFE 作用域,但**它看到的全局仍带着旧值**。
- **插件自己起的 pty / 外部资源**:不做猜测性清理 ⇒ 请在 `onUnload` 里自己关。
- **异步 promise / LSP 请求的后续回调**:只摘属主;晚到的回调会按"无属主"fail-closed
  (报"未声明能力"),不会静默跑到别的插件名下。

**与 `:plugin-reload` 的差别**:

| | `:plugin-unload <name>` | `:plugin-reload [name]` |
|---|---|---|
| 范围 | 单个插件 | 无参 = 全部；`<name>` = 单个 |
| 其它插件的运行时状态 | **保留** | 无参丢失(全部重新 eval)；`<name>` 只重建目标插件 |
| `onUnload` | 跑 | 跑(全量时每个属主都跑一遍) |
| 之后重新加载 | 不会(用 `:plugin-load` / `:plugin-reload`) | 会(重读磁盘；`<name>` 不重载依赖) |

实现:**一份**清理逻辑 —— `unload_plugin` 按属主回收;`reload_all` 是
「`unload_all`(对每个已知属主调 `unload_plugin`,所以 `onUnload` 在重载时也会跑)
→ `unload_orphans`(回收**没有属主**的注册,即 `lib/*.js` 里注册却没声明 manifest 的那类)
→ 清加载期瞬态(编辑/装饰队列、加载栈)」。没有第二套"整表清空"。

#### 存储与来源追踪

- **manifest**:`<插件根>/manifest.json`,即 `helix.plugins_dir()` —— **最后一个插件根 = 用户层**
  (`~/.config/helix/plugins/manifest.json`)
- 条目形状:
  ```json
  { "<name>": { "source": "...", "kind": "local|git", "installed_at": "2026-…",
                "pinned": false, "files": ["<name>/plugin.js", "…"], "commit": "…" } }
  ```
  - `commit` **只在 `update` 时写入**;`install` 不写
  - `files` 是**相对插件根的路径**列表 —— `remove` 就按它逐个删,所以它同时是**卸载清单**
- 读写都走**同步** API(`helix.read_file` / `helix.write_file`)
- **坏 JSON / 缺文件 → 视为空表,不崩**(JS 侧 `readManifest()` 与 Rust 侧同语义)

#### 依赖:两种,别混

| 类型 | 声明处 | 现状 |
|---|---|---|
| **加载期依赖** | 脚本内 `helix.plugin("<name>", { deps: ["other-plugin"] })` | ✅ **有效**:`deps` 用**插件名**(文件 key 也仍接受);`helix.load` 拓扑加载 + **按 key 缓存** + **循环依赖报错**(给出完整链 `a -> b -> a`)|
| **安装期依赖** | git 仓库根 `plugin.json` 的 `deps` | ❌ **判定不做**(不是"还没做")。理由见 `plugin-api.md` §5:git 源只有一个可装版本,求解器代价 >> 收益。第三方插件的依赖请在 README 里让用户手动装 |

⚠️ 加载期依赖有一个**反直觉的时序**(代码注释里专门纠正过):
**依赖是在本脚本 `eval` 之后才加载的** ⇒ 脚本顶层代码不能假定依赖已经执行过,
要用依赖就必须延迟到回调 / 命令里(否则拿到的是 `undefined`,而且**不报错**)。

#### JS API

```js
// ① 核心提供:声明加载期依赖(deps 用插件名;拓扑加载 + 循环检测)+ 卸载钩子
helix.plugin("my-plugin", {
  deps: ["other-plugin"],
  version: "1.0",
  onUnload: () => { /* :plugin-unload / :plugin-reload 前跑一次;不能阻止卸载 */ },
});

// ② 核心原生(挂在可调用对象上):卸载单个插件 —— 与 :plugin-unload 同一实现
helix.plugin.unload("filetree");   // **入队**:命令边界回收(onUnload 要再进引擎)

// ③ 内置插件 `plugin-manager` 提供(兼容层):与 :plugin install|update|remove 是同一实现
helix.plugin.install("<git-url>");
helix.plugin.update();          // 不传 = 全部;可传单个 name
helix.plugin.remove("name");    // 必须已在 manifest 里
```

- `helix.plugin` **本身**由核心注册(可调用对象);`.install` / `.update` / `.remove` 是
  `plugins/plugin-manager/plugin.js` **挂上去的**(带 `__hx_shim` 标记,供测试判别"走的确实是 JS 层")
  ⇒ 这三个入口需要内置 `plugin-manager` 插件被加载
- 结果**经状态栏**显示(fire-and-forget,**无 Promise**);缺参数 → echo `usage: …`(不抛错);
  真正的失败(如 `remove` 一个没装的)才抛错

> **本地安装曾长期不可用**(2026-10-19 修):`helix.read_dir` 对**文件**返回 ENOTDIR ⇒ 单文件装不了;
> 目录分支只拷一层、遇到子目录 `read_file` 抛错且**已写入的文件留在盘上**。
> 现在 `read_dir(文件) → []`(见 §4.12),JS 侧据此区分"文件/目录/非法路径",
> 目录递归拷贝、失败回滚。回归:`plugin_install_single_file_local` /
> `plugin_install_dir_recursive` / `plugin_install_failure_leaves_no_orphan`。

#### 优缺点

**优点**
- **来源追踪**:manifest 记录 source / kind / installed_at / pinned / commit / files
- **卸载闭环**:`files` 即卸载清单,`remove` 按它逐个删(单个失败不中断,尽力而为)
- **命令行与 JS API 同一实现**,不会两边漂移
- **限域**:写/删只接受**相对路径**、拒 `..`、`canonicalize` 后必须落在插件根内(双保险)
  ⇒ 即使 manifest 被改坏,也删不到插件根之外
- 坏/缺 manifest 不崩

**局限**
- **git 操作同步阻塞**:`helix.run("git clone …")` 在主线程跑 ⇒ 大仓库 clone 期间界面冻结
- 无 Promise 返回值,结果只能看状态栏
- **装完不自动加载**,必须再 `:plugin-reload`
- 本地安装**不建空子目录**(没有文件要写);入口固定是 `plugin.js`,不影响加载
- `./x.git` 这类本地路径会被**误判成 git 源**(`arg.endsWith(".git")`)
- `pin` 只做"锁定不更新",**不记录期望版本**
- 同名安装直接**覆盖** manifest 条目与文件(不做"先 remove 再装");git 源若目标目录已存在,
  `git clone` 会直接失败
- **manifest 里没有就不认**:不兼容"无 manifest 的历史安装 / 孤儿目录"

#### 相关

- [`docs/plugin-layout.md`](plugin-layout.md) —— 目录约定、两层覆盖、分发
- [`plugins/README.md`](../plugins/README.md) —— 内置插件清单与开发工具
- §4.12 —— 进程执行与**异步**文件系统(`read_file_async` 等)、同步 `read_dir` 的语义
- 注:**同步** `helix.read_file` / `write_file`(本页的安装/卸载所依赖的)目前只在
  [`plugins/helix.d.ts`](../plugins/helix.d.ts) 里有签名，详见 §4.12。

---

## 5. 已知限制

| 限制 | 说明 |
|------|------|
| **无异步语言特性** | boa 无 `setTimeout`/网络/事件循环;异步只来自 `run_async`/`spawn`/`*_async` 的 Promise(await/.then)。需要延迟时用 `helix.defer(fn, ms)`(每帧由 `pump_jobs` 执行) |
| **同步阻塞** | `helix.run` 阻塞主线程;`spawn` 无超时(挂死命令一直占着 worker) |
| **终端视图非完整仿真器** | 引擎已给 reflow/鼠标上报/括号粘贴/CJK/组合字符;**仍缺**:OSC 4/10/11 查颜色、OSC52 读剪贴板、DECKPAM 应用小键盘、Kitty 键盘协议 |
| **Shift-Tab 的表示** | `Shift-Tab` 在 JS 侧**不是**独立键名:键码层无 `BackTab`(`input.rs` 把 termina 的它归一化成 `Tab+SHIFT`)⇒ 插件看到的是 `{name:"Tab", shift:true}`。焦点环已支持反向(`S-tab`),但**判断方向必须看 `shift`**,别找 `"BackTab"` |
| **面板节点焦点需显式开启** | 缺省 `focusable: false` ⇒ 面板 render 收到 `focus = null`;`open_panel({focusable: true})` 后启用节点焦点路由:Tab 移动焦点、Esc 取消、焦点在节点时按键直达(实测 2026-10-10) |
| **`move_panel` 只支持 rail** | 面板住在布局树里(`open_panel` → rail 叶子或普通叶子);`move_panel` 走树后已可用,但**只有 rail 面板**能换边(普通叶分裂换边会牵动布局树结构),非 rail 会明确拒绝 |
| **行级命中是近似的** | 带 `id` 的节点支持鼠标点击/悬停（`comp_layout::hit_test`）；`Col`/`Row`/`Box`/`Button`/`Input`/`Text` 精确，`flex` 与超长换行按近似尺寸算。表格/列表建议用 `plugins/widgets/plugin.js` 的 `table`/`list` |
| ~~堆叠未持久化~~ **（已支持）** | `layout.get()` 已含 `stacks`（`LayoutDump.stacks`），`restore` 按锚重建；堆叠组也有 header 行（`▶类型名` 标记当前显示的那个）。回归：`restore_roundtrip_keeps_stacks`（`helix-term/src/ui/layout.rs`） |
| **picker 键位只可「加」不可「改」** | 源可选的 `onKey` 只能认领**核心不认识的键**(`Esc`/`Enter`/`Tab`/翻页等核心先处理,插件拿不到)=> 无法重绑核心键;纯字符输入也永不交给插件(防吞打字)。详见 §4.10 |
| **Scroll 全量布局** | scroll 是 O(内容) 而非 O(视口),几千行内容每帧全量布局 |
| **事件 ctx 范围** | 事件只带当前文档(其他分屏文档不触发) |
| **`layout-change` 的 `kind` 常为 `null`** | 形状**恒定** `(kind, doc)`(2026-10-13 统一;此前缺种类时只传 `(doc)` ⇒ `(kind) => …` 静默拿到事件对象)。`sync_layout_cache()` 37 处调用点仅 10 处设种类（实测 `grep`） ⇒ 判 `kind === null` 即可 |
| **无多光标编辑** | `helix.set_selection` **支持多选区数组形态**(`[{anchor, head}, …]`;按 range 起点排序,主光标 = 排序后末位,与原生多光标一致)。缺的是**逐光标各自的编辑** —— 编辑队列只有一份快照坐标(实测 2026-10-10) |
| **Unix-only** | `helix.run`/`spawn`/PTY 依赖 `sh` 与 libc openpty(Windows 不可用) |
| **键位不持久** | `helix.map` 绑定重启失效(插件启动时重新注册) |
| **卸载不回收 JS 全局变量** | `:plugin-unload <name>` 按属主回收命令/事件/钩子/键位/主题/弹窗,并先跑 manifest 的 `onUnload`;但**同一 Realm 里的全局变量与闭包回收不了**(顶层 `const`/`let` 仍在),插件自己起的 pty/外部资源要在 `onUnload` 里自己关。详见 §4.18 |
| **插件间无共享状态** | 每个插件独立 IIFE 作用域;共享需通过 `helix.*` API 或外部文件 |
| **嵌套 load 污染风险(已修复)** | boa 0.21 的嵌套 eval 破坏外层闭包绑定(`typeof` 变 object、函数不可调用,实测 2026-08-26;DefInitVar 越界 panic)。**boa 0.22 升级后验证修复**(2026-08-31 复现测试通过);防御(icons.js 工具函数 `|| {}` 兜底)保留作双保险。旧建议(依赖用 `helix.plugin` deps 声明、回调不放嵌套 load 后)仍是最佳实践 |

### 判定为「不做」（不是待办）

这两条曾经以"缺 API"的形式挂在限制表里，读者无法区分"没人做"与"决定不做"。判定本身就是交付物。

| 项 | 判定 | 理由 |
|---|---|---|
| **安装期依赖**（git 仓库根 `plugin.json` 的 `deps`） | ❌ 不做 | 加载期 `deps` 已覆盖真实需求（拓扑加载 + 按 key 缓存 + 循环依赖报错）。安装期求解需要版本约束求解器，而 git 源实际只有一个可装版本（HEAD）⇒ 代价远大于收益。第三方插件的依赖请在它的 README 里让用户手动装。 |
| **插件间共享状态**（新增一个全局 `shared` 命名空间之类） | ❌ 不做 | 跨插件共享会让"谁能改谁的状态"变成隐式耦合，且无法在插件重载后定义清理时机。现有两条出路——`helix.*` API（核心承担生命周期）与插件根下的文件（用户可见）——都显式、可测。真需要共享就建一个被 `deps` 依赖的中间插件。 |


---

## 6. API 速查索引

### 全局对象

```
helix.echo(text)
helix.log([level,] msg)                         // 插件日志 → :js-log / helix.log
helix.register_command(name, fn, doc?)
helix.run_command(name, ctx?)
helix.run(cmd)                                  // 同步,抛错,64KB 截断
helix.run_async(cmd)                          // Promise:await → stdout;失败 reject Error
helix.spawn({ cmd, pty?, onChunk, onExit }) -> id   // cmd: string(过 shell) | string[](argv,跨平台)
helix.term_write(id, text)
helix.term_kill(id)
helix.term_list()                        // [{view_id, cmd}] 当前终端
helix.term_close(view_id)                // 按 id 关闭终端
helix.term_resize(id, rows, cols)               // pty TIOCSWINSZ,Unix
helix.on(event, fn)                             // 41 个事件见下方"命名空间与事件索引"
helix.map(mode, key, commandOrFn)                // options: { doc?, unbind?, filetype?, buffer? }
helix.cmd(name, args?)                          // 执行 native 命令（入队，命令边界执行）
helix.key(name)                                 // 只执行 static 命令
helix.command.advise(name, { before?, after? }) -> id
helix.command.unadvise(name, id) -> boolean
helix.command.override_native(name, fn)         // fn(ctx, runOriginal)
helix.command.advice_list()                     // [{command, phase, owner}]
helix.get_option(path)                          // editor.* 运行时配置
helix.set_option(path, value)                   // 入队，下一帧生效
helix.set_cursor(row, col)
helix.set_selection(ar, ac, hr, hc)
helix.set_input_value(popup_id, node_id, value)   // 强制改 input 值(光标置末尾)
helix.open_popup({ render, onKey?, onClose?, width?, height?, position? }) -> id
helix.popup_exists(id) -> boolean / helix.close_popup(id)   // 自查 + 主动关闭(等价于 onKey 返回 "close")
helix.open_panel({ side, size, render, onKey?, onClose?, focusable? }) -> id
helix.close_panel(id)
helix.move_panel(id, side)
helix.open_file(path, { row?, col? })
helix.picker.define(name, { columns, items, preview?, action? })
helix.picker.run(name)
helix.lsp.hover([{ row, col }]) -> Promise       // → Hover | null
helix.lsp.completion([{ row, col }]) -> Promise  // → CompletionItem[] | {isIncomplete, items} | null
helix.lsp.goto_definition([{ row, col }]) -> Promise // → Location | Location[] | LocationLink[] | null(含 path)
helix.lsp.document_symbols() -> Promise          // → DocumentSymbol[] | null
helix.lsp.format() -> Promise                    // → {applied:true} | null(自动应用)
helix.lsp.rename(newName) -> Promise             // → {applied:true,files:n} | null(自动应用)
helix.lsp.code_actions([{ row, col }]) -> Promise // → CodeAction[] | null
helix.lsp.execute_code_action(action) -> Promise // → {applied:true} | null(自动应用)
helix.lsp.request(method, params?) -> Promise     // → 任意 LSP 请求的原始 JSON | null
helix.lsp.register_server({ name, command, args?, language?, filetypes?, root_markers? }) -> name
helix.lsp.unregister_server(name) -> boolean
helix.el(type, arg, opts)                       // text|row|col|scroll|button|input
helix.open_terminal({ cmd, side, size, at?, embed?, top?, cwd?, env?, onExit? }) -> view_id
helix.term_show(view_id, visible)               // 嵌入面板时隐藏/显示，不杀 pty
helix.set_terminal_mode(view_id, "dock"|"fullscreen"|"floating"|"minimized")
helix.term_clear(view_id)
helix.resize_term(view_id, size)
helix.split(dir, { terminal:{cmd,size?} } | { panel:{render,onKey?,size?} }) -> leaf_id
helix.pane.close(id)
helix.pane.zoom(id) / helix.pane.unzoom()
helix.pane.resize(id, ratio)
helix.set_readonly(on, all?)                    // 强制只读(编辑闸门;`all`=所有 buffer)
helix.set_register(text, register?)             // 写寄存器(默认 `"`,同时写系统剪贴板)
helix.input_badges()                            // 输入层徽标串(栈序,如 "DEBUG│PANE")
helix.key_frecency()                            // 按键频率统计 {"space g b": 12}（which-key 排序用）
helix.pane.focus(id)                             // 布局叶子 id
helix.pane.move_into(id, {at?, dir?, size?})     // 事后修形:把 pane/整组搬到整窗或某个组的边缘
                                                 // at: "root"(缺省)/"active"/组 id;dir: bottom(缺省)/top/left/right
                                                 // size: **绝对单元格数**(缺省 10);拒绝搬 rail/dock/根组
helix.pane.focus_panel(id)                      // **面板实例 id**(open_panel 的返回值)
helix.pane.set_debug_keys(id, enabled)         // 面板级全局调试键开关（dapui 用）
                                                 // 面板在 inactive 的 debug 工作区时，自动切过去再聚焦
helix.layout.get()                              // {tree, active, zoomed, workspace: "user"|"debug"} | null
helix.layout.restore(layoutObj)                 // 仅写缓存
// ── 文档/构建期常见但此前漏记的(本次对账补上)──
helix.viewport()                                // [宽, 高] 列数/行数(居中/铺满用)
helix.revision()                                // {session, buffers, windows, folds, layout_folds, diagnostics, panes} 只读修订号
helix.picker_state()                            // picker 状态摘要(query/命中/总数)
helix.command_args()                            // 当前键入命令的参数数组(`:layout save dev` → ["save","dev"])
helix.loaded_plugins()                          // **已加载**插件名数组(与 `:plugin list` 同源)
helix.plugin.manifests()                        // 静态 manifest 快照(plugin.json;含错误,不抛错)
helix.plugins_dir()                             // 插件目录绝对路径(未推入 → null)
helix.config_dir()                              // 用户配置目录绝对路径(未推入 → null)
helix.cwd()                                     // **当前**工作目录绝对路径(每次现取;跟随:`helix.on("cwd-change", …)`)
helix.home_dir()                                // 家目录(跨平台:Unix `$HOME`/Windows `USERPROFILE`;定位不到 → null)
helix.defer(fn, ms)                             // 单线程定时器:ms 后执行 fn,返回 id(JS 无 setTimeout)
helix.cancel_defer(id)                          // 取消 defer;返回是否真的删掉了一个任务
helix.draw.rect(x,y,w,h,{border,title,fill,style}) // 立即模式绘制:边框盒子/填充(最后必须 `return helix.draw.done()`)
helix.draw.fill(x,y,w,h,{style,ch})             // 无边框填充块(缺省铺带样式的空格)
helix.draw.hline(x,y,len,{ch,style})            // 水平线(缺省 ─)
helix.draw.vline(x,y,len,{ch,style})            // 垂直线(缺省 │)
helix.draw.text(x,y,"字"|[{text,style}],{style,maxWidth}) // 按坐标写文字(宽字符占 2 列)
helix.draw.braille([[dx,dy],…],{style})         // **半像素**点阵(1 列 = 2 点、1 行 = 4 点)
helix.draw.push_clip(x,y,w,h) / pop()           // 显式裁剪区(坐标仍绝对;done 兜底闭合)
helix.draw.push_scroll(x,y,w,h,{dx,dy}) / pop() // 滚动容器(内容坐标 - 偏移;矩形即裁剪区)
helix.text.width(s) / truncate(s,w) / pad(s,w,{align}) // 显示宽度口径(与渲染器同表;替代插件里的 dw()/cut())
helix.runtime_path(name)                        // 自带 runtime 内的绝对路径(找不到 → null;内置内容型插件用)
helix.remove_plugin_file(rel)                   // 删**插件根内**的文件/目录(限域;true=删了,false=本来没有)
helix.define_config(name, schema)               // 声明配置 schema({key: {type, default, doc}})
helix.get_config(name)                          // 合并后的配置值(含默认值;未声明 → null)
helix.get_config_docs(name)                     // [{key, type, default, doc, startup}]
helix.settings()                                // 统一设置注册表：editor.* + plugins.* ({path, kind, scope, key, value, source, startup, schema})
helix.watch(path, cb) -> id                     // 文件监听(回调收 [{kind, path}])
helix.unwatch(id)                               // 停止监听
helix.diagnostics()                             // [{line, message, severity, code, source}] | null(只读快照)
helix.quit()                                    // 关当前视图(最后一个则退出);`run_command("quit")` 现在也能回退到 typed 命令
helix.reload_plugins()                          // 热重载全部插件(入队,命令边界执行;同 `:plugin-reload`)
helix.term_feed(view_id, chunk)                 // 把 PTY 输出喂进该终端视图的网格
helix.term_save(view_id, path?)                 // 导出 scrollback+屏幕(省略 path → ~/.cache/helix/term-<id>.log)
helix.term_state(ptyId, key[, value])           // 终端任意状态持久化(读/写,跨会话)
helix.buffer_open(path)                         // 在新的布局叶里打开 buffer(与 open_file 的叶级版本)
helix.layout_resize(id, ratio)                   // [`pane.resize` 的扁平别名,历史兼容]
helix.layout_swap(id1, id2)                      // [`pane.swap`… 的扁平别名;新代码用命名空间形式]
helix.read_dir(path)                            // 同步 -> [{name, is_dir, path}]
helix.read_file_async(path)                     // Promise → 内容(UTF-8 lossy)
helix.write_file_async(path, content)           // Promise
helix.stat_async(path)                          // Promise → {is_dir, size, mtime}
helix.glob_async(pattern)                       // Promise → paths[]
helix.read_tree(path, { depth? })               // Promise → [{name, is_dir, path}](递归)
helix.mkdir_async(path)                         // Promise(递归建目录,等价 `mkdir -p`;已存在不算错)
helix.path_join(a, b, …)                        // **平台分隔符**拼接(插件不要自己拼 `/`)
helix.path_parent(path)                         // 上一级;到根 → null
helix.path_name(path)                           // 最后一段(带扩展名);根 → null
helix.dap.*（调试，见下「DAP」段）
helix.set_statusline(fn, opts?)                 // fn(ctx) -> string | StatuslinePart[] | null
                                               // opts = { replace?: true, zones?: [左,中,右] }
helix.register_statusline_segment(name, fn|null) // 外部状态栏段(段名写进 statusline 的 left/center/right 列表即生效)
helix.statusline_segment(name, ctx)             // 渲染方取外部段;未注册 ⇒ 抛错,段函数抛错 ⇒ null
helix.set_buffer_icon(fn)                       // fn(path) -> string|null
helix.set_completion_icon(fn)                   // fn(kindNum) -> 图标字符(kind 列)
helix.set_completion_render(fn)                 // fn(ctx) -> 行内容数组|组件树(补全菜单行钩子)
helix.set_diagnostic_icons({...})               // 诊断标记列图标(gutter)
helix.set_component_render(id, fn)              // 组件外观 JS 绘制
helix.set_picker_render(fn)                     // 整块 picker 外观 JS 绘制(null = 回退)
helix.set_prompt_render(fn)                     // 整块 `:` 命令行外观 JS 绘制(null = 回退)
helix.get_component_state(id)                   // 组件状态读取
helix.set_keymap_hint(fn)                       // which-key 提示
helix.set_theme({ scope: color | {fg,bg,modifiers} })
helix.reset_theme()
helix.get_style(scope)
helix.theme_info()
helix.set_theme_name(name)
helix.load(name) -> exports
helix.export(obj)
helix.lazy(name, ...commands)
helix.plugin(name, { deps, version?, schema_version?, min_editor?, permissions?, contributes? })
                                                // 声明加载依赖 + **能力清单**(见下)
helix.api_version                               // 边界协议版本(= 事件 payload 里的 api_version)
helix.permissions()                             // 本插件**现在**能做什么(能力清单查询面)
helix.plugin.install(arg) / update(name?) / remove(name)   // 管理(结果走状态栏)
helix.plugin.unload(name)                       // 卸载**单个**插件(入队,命令边界回收;先跑 onUnload)
// 实现位置:`plugins/plugin-manager/plugin.js`(管理器本身是**内置插件**)。
// 命令 `:plugin …` 与上面三个 API 共用同一份实现;该 API 的**错误语义**与旧核心一致
// (例如"未安装"时 remove 抛 `failed to remove '<name>': not installed`)。
```

### 命名空间与事件索引(机械对账,勿手改)

> 下面这块与 `helix.d.ts` / Rust 注册表**逐名一致**(生成方式见本节末尾)。

```
helix.pane.*   close, content, describe, embed, equalize, fix, float, focus, focus_dir, focus_panel, info, list, minimize, move, move_into, open, pin, raise, ref, resize, set_buffer, set_content, set_debug_keys, unzoom, zoom
helix.layout.*   delete, get, list, load, restore, save
helix.stack.*   activate, create, list, remove
helix.buffer.*   current, current_ref, describe, focus, list, move, ref, save, set_readonly, set_selection, text
helix.window.*   current, describe, focus, get, list, ref, selection, set_buffer, set_selection
helix.command.*  define, get, list, override, run
helix.objects.*   alive, current, describe, get, kinds, list, relations
helix.fold.*   close, close_all, list, open, open_all, toggle
helix.pane_mode.*   current, keymap
helix.icons.*   completion, diagnostic, dir, enabled, file, git, mode, sys
helix.proc_stats()  → {cpu_ms, rss_kb} | null   // 本进程自省(跨平台,不消耗能力)
helix.keymap.*   active_scope, hints, layers, list, lookup, resolve, scope, scope_entries, unregister
helix.var.*   get, list, ref, set, unset
                //   global / buffer / window / pane / content 五层 JS 变量
helix.content.*   buffer, close, describe, get, list, providers, register_provider, unregister_provider
                //   terminal/filetree 等 provider 动态声明 C-w 默认键
helix.dialog.*   confirm, panel, prompt, select   // 核心弹窗(确认 / 文本输入 / 列表 / 面板)
                //   scope / resolve / hints / unregister 四个成员
helix.fuzzy.*   drop, run, session
helix.picker.*   define, run
helix.lsp.*   code_actions, completion, document_symbols, execute_code_action, format, goto_definition, hover, rename
helix.dap.*   attach, breakpoint_locations, clear_breakpoints, completions, configs, continue, data_breakpoint_info, disassemble, eval, exception_info, launch, list_breakpoints, loaded_sources, modules, next, pause, read_memory, remove_breakpoint, reply_run_in_terminal, request, restart, reverse_continue, scopes, sessions, set_breakpoint, set_data_breakpoints, set_exception_breakpoints, set_expression, set_function_breakpoints, set_instruction_breakpoints, set_variable, stack_frames, step_in, step_out, switch_frame, switch_session, terminate, terminate_threads, threads, variables, write_memory
helix.server.*   doctor, install, list, log, remove, rows, search, status, task, update
helix.draw.*   braille, done, fill, hline, pop, push_clip, push_scroll, rect, text, vline
helix.text.*   pad, truncate, width

事件(41 个):
  buffer-close, buffer-open, component-event, cursor-move, cwd-change
  content-blur, content-close, content-focus, content-open, doc-change,
  layout-change, workspace-change, lsp-diagnostics, mode-change, pane-content-change,
  pane-mode-change, save, selection-change, startup
  dap-breakpoint, dap-breakpoints, dap-continued, dap-exited, dap-output, dap-progress, dap-invalidated, dap-process
  dap-module, dap-loaded-source, dap-run-in-terminal
  dap-session, dap-stopped, dap-terminated, dap-thread
  term-activity, term-close, term-exit, term-key, term-mode-change
  term-open, term-resize, term-title, theme-change
```

### 加一个新的 `helix.*` API（给改本仓的人）

唯一声明处是 **`helix-js/src/api.rs` 的 `API` 表**（一行 = 命名空间、名字、arity、实现函数、
能力、实现函数标识符）。注册、`describe()`、能力门控都从这张表来。

1. 表里加一行（照抄邻行的形状）；碰 fs/进程的必须写 `caps`（如
   `&[crate::permissions::CAP_FS_READ]`）——**不写就是没有能力要求**，而派发点按它检查；
2. `plugins/helix.d.ts` 补类型（手写：TS 类型是有价值的手工资产）；
3. 在本文对应域补条目、`docs/plugin-api.md` 的索引块补名字；
4. `cargo xtask api-check`（它会先跑 `api-describe` 把表导成 JSON，再对账 d.ts / 文档 / 能力）。

> 历史：这三份对账脚本曾经**各自正则解析 Rust 源码**（`register/*.rs` 的 `.function(...)` 样板）。
> 那张表存在之后，解析源码就是第二份真相 —— 现在它们只读 `target/api-surface.json`。
> 能力检查也从"每个实现里手写 `check_js(...)`"改成**派发点统一执行**：忘记加检查这个失败模式
> 已经不存在了（忘的是在表里写 `caps`，而那由哨兵段兜）。

**这份文档有门禁**:`cargo xtask api-check`(CI 的 "Check plugin API surface" 步骤)现在
跑**三半** —— `plugins/helix.d.ts ↔ 注册表`、**本文件 ↔ 注册表**
(`plugins/tools/check_doc_surface.mjs`)、以及**能力检查点 ↔ 注册的 JS API**
(`plugins/tools/check_capability_surface.mjs`:上面那张"能力 ↔ API"表的**机械版本**,
漏检查/换错能力都会红)。本文件这一半的三个判据:
① 本文件里出现的 `helix.X` / `helix.ns.X` 都必须在注册表(或**插件补的名字**白名单)里;
② 注册表 154 个成员每个都要有条目(全名或出现在上面的命名空间索引块里);
③ 36 个事件都要出现。漂移 ⇒ 退出码 1 ⇒ CI 红。

所以**改 API 时请顺手跑一次 `cargo xtask api-check`**;新增"插件补的名字"时,把它加进
`check_doc_surface.mjs` 的 `PLUGIN_PROVIDED` 白名单(那是文档有权提到、注册表里没有的
唯一来源)。

### manifest 与能力清单(permissions)—— 插件作者手册

> 一句话:**把你的插件要做的事写进 manifest**,用户就能看见、能拒绝;不写也能跑(存量兼容),
> 但你放弃了"被审计"这个能力。

#### 1. 我该写什么(照抄改这一块)

```js
helix.plugin("my-plugin", {
  deps: [],                            // 加载期依赖(拓扑加载;见 plugin-layout.md §3.4)
  version: "1.0",                      // 元数据
  schema_version: 1,                   // 声明面版本;高于编辑器支持的版本 ⇒ **加载即失败**
  min_editor: "25.7",                  // 最低编辑器版本;高于当前版本 ⇒ **状态栏警告并继续加载**
  permissions: { process: true, fs_read: true, fs_write: false },
  contributes: ["cmd:my-cmd"],         // 贡献点(记录用,`:js-permission list` 可见)
});
```

只写**你真正用到的**能力。三项全 `false` 也合法 —— 含义是"我什么都不要"(于是任何能力
第一次使用时都会被询问)。

#### 2. 能力 ↔ API 对照表(同一能力覆盖同族 API)

| 能力 | 覆盖的 API | 典型用途 |
|---|---|---|
| `process` | `helix.run` / `helix.run_async` / `helix.spawn` / **`helix.open_terminal`** / **`helix.server.*`**(list/search/install/update/remove/status/doctor/log/task/rows) | 调 git / rg / 起 shell 终端;**安装/升级/卸载工具**(下载 + 写盘 + 改写 `languages.toml`,rows 还会探测版本起子进程) |
| `fs_read` | `helix.read_file` / `helix.read_file_async` / `helix.read_dir` / **`helix.stat_async` / `helix.glob_async` / `helix.read_tree` / `helix.watch`** | 读配置、列目录、读项目文件;监听文件变化 |
| `fs_write` | `helix.write_file` / `helix.write_file_async` / `helix.write_plugin_file` / **`helix.copy_plugin_file`** / **`helix.remove_plugin_file`** | 写缓存/状态文件、插件自更新、安装带二进制资源的插件 |
| `editor` | `helix.command.run`(native) / `helix.cmd` / `helix.key` / `helix.command.advise` / `unadvise` / `override_native` / `helix.set_option` / `helix.lsp.register_server` / `unregister_server` | 调核心命令、给命令加前后逻辑、在指定条件下拦截命令、运行时改 `editor.*`、注册运行时 LSP server |

`helix.write_plugin_file` 是**限域**写作(只能写自己插件目录下的相对路径),但仍属 `fs_write`。
`helix.copy_plugin_file(src, rel)` 是同一限域下的**字节级**复制（需要 `fs_read` + `fs_write`），
用于图标/图片等非 UTF-8 资源；文本写入仍优先用 `write_plugin_file`。
打开 buffer、读 `doc.text`、`helix.by_path` 读**已打开**的文档都**不需要**声明(不是文件系统访问)。

> **`helix.server.*` 为什么也归 `process`**(2026-10 补):这些 API 会**下载二进制并安装到受管目录**、
> 改写 `languages.toml`;`rows` 会为探测版本起子进程(`<bin> --version`)。之前它们**完全在能力模型之外**
> —— 任意插件零声明就能让 helix 装东西。现在与 `helix.run` 同一能力。

#### 3. 三种情形,行为不同

| 情形 | 第一次用未声明的能力时 | 说明 |
|---|---|---|
| **没写 `permissions`**(= 空能力集) | 该次调用**报错** + 记入待授权 | **fail-closed**(2026-10-21):不写 manifest 不再等于放行 |
| **写了 `permissions`** | 同上 | 用户答一次即记住(见 §4) |
| **内置插件**(随软件分发的 runtime) | 永不询问 | 用户目录里同名覆盖的那份按第三方对待;`:plugin-load /abs/x.js` 同样按第三方(没有"提供根") |
| **没有属主的调用** | 直接拒绝 | 编辑器内部/不属于任何脚本的代码;受保护 API 只在插件回调、命令、加载期脚本里可用 |

#### 4. 被询问之后,用户怎么处理

```
:js-permission list                     // 声明 / 待授权 / 已记住的决定(已允许·已拒绝)
:js-permission allow <plugin> <cap>     // 记住"允许"(cap ∈ process / fs_read / fs_write / editor)
:js-permission deny  <plugin> <cap>     // 记住"拒绝"
```

- 回答一次即记住(等价于 zellij 的 `request_permission`);**重新回答会覆盖**旧决定,
  且会把该条从"待授权"里移出。
- `deny` 之后**不会**再问 —— 调用一直失败,错误消息写明"已被拒绝"与改法。
- 决定是按 **(插件名, 能力)** 记的,"哪个插件在调"由**注册期绑定**决定:
  `helix.register_command` / `helix.on` / 弹窗与面板的 render·onPress / picker 的
  items·preview·action / Promise 续体 / `helix.watch` …… 都在**注册那一刻**记下属主。
  加载期顶层代码归属**脚本名**(`<name>/plugin.js` ⇒ `name`,绝对路径 ⇒ 文件名),
  脚本里 `helix.plugin("x")` 一旦执行就升级为 `x`。

#### 5. 写"能降级"的插件(推荐姿势)

不要假设能力一定可用 —— 先查再决定,失败会**只发生一次**但你至少能给用户一个体面的回退:

```js
// 老编辑器没有这个 API ⇒ 按"可用"处理(try/catch 是兼容层,不是兜底逻辑)
function hasProcess() {
  try { return !!(helix.permissions && helix.permissions().process); } catch (e) { return true; }
}

async function refreshGit(path) {
  if (!hasProcess()) { gitBranch = ""; return; }        // 降级:不显示分支,而不是弹一次失败
  gitBranch = (await helix.run_async("git -C " + shq(dirname(path)) + " branch --show-current")).trim();
}
```

`helix.permissions()` 返回 `{ process, fs_read, fs_write, editor }`,语义 = "**不问就放行吗**":
内置插件三项都是 `true`;其余看 `permissions` 声明或**已记住的决定**
(未声明 / 未决定 ⇒ `false`,因为那次调用会被问一次;无属主 ⇒ 全 `false`)。

内置插件里已有两处按这个形状写:`statusline`(git 分支前查 `process`)、`plugin-manager`
(`install`/`update` 前查 `process`,没有就明确报错并跳过)。

#### 6. 两个版本字段:别混用

| 字段 | 不满足时的行为 | 什么时候用 |
|---|---|---|
| `schema_version` | **拒载**(`helix.plugin` 抛错) | 声明面/字段语义变了,旧编辑器**可能误读你的 manifest** |
| `min_editor` | **警告并继续加载**(状态栏一条提示) | 你只是用到某些新 API,代码本身仍可能正常工作 |

`min_editor` 与真实版本的比较是**宽松**的:`"25.7" == "25.7.0"`,`"25.07.1 (c4831272)"` 取
`[25,7,1]`;写成非版本号(`"latest"`)会被当成错误配置**警告**出来。
编辑器版本未知(库/单测场景)时**跳过**检查。

#### 7. 排错清单

| 现象 | 看什么 |
|---|---|
| 某次调用突然报"未声明能力 'x'" | `:js-permission list`:你的 manifest 声明了什么、`x` 是否在待授权里 |
| 答过 allow 却还报错 | 是不是**另一个**插件名在调(属主按注册期绑定);`list` 里核对"已允许"的插件名 |
| 内置插件不起作用了 | 你是不是把它复制到 `~/.config/helix/plugins/` 后**没带** `permissions` 声明 —— 用户目录那份按第三方对待 |
| 想确认权限模型没说谎 | `helix.permissions()`:JS 侧看到的"能做什么"与 `list` 的"已允许/已拒绝"应对得上 |

检查点实现见 `helix-js/src/permissions.rs` 的模块文档(能力判定表、问一次的逻辑、归属规则)。

### 数据形状

```
命令 ctx:{ path, text, cursor: {row,col}, selection: {anchor, head}, doc }
doc:{ path, text, cursor, insert(sr,sc,text), replace(sr,sc,er,ec,text), delete(sr,sc,er,ec) }
按键对象:{ name, shift, ctrl, alt }     // name: 字符 | Enter|Esc|Tab|Backspace|Delete|Insert|方向键|Home|End|PageUp|PageDown|F1..F12
onKey 返回值:"close" | "handled" | "ignore"
render 返回值:数组(string|{text,style})或 el 组件树;签名 render(focus, {width, height})
组件树节点:text|row|col|box|scroll|button|input（见 §4.8）
picker 行:数组 [c1, c2, ...] 或 { cells: [...], payload: [...] };preview/action 收到 payload 数组（见 §4.10）
终端模式:dock | fullscreen | floating | minimized
面板方向:right | left | bottom
split 方向:right | left | top | bottom
事件:save | mode-change | cwd-change | buffer-open | buffer-close | doc-change | theme-change | lsp-diagnostics | cursor-move | selection-change | term-* | component-event
事件 payload(每个事件**位置参数之后**追加一个具名对象):
  { api_version, type, ...具名字段 }   // 形状见 helix.d.ts 的 EventPayload;doc 对象上也带 api_version/type
layout-change 的投递时机有两种模式(`[editor] js-layout-change-batch`,默认 `false`):
  · **逐点**(默认):每个变更点当场发一条,处理器看到的是**该变更点当时**的布局
    (快照同步更新,`layout.get()`/`pane.list()` 读到的就是那一刻);
  · **批量**:同一投递窗口(一次回调/一帧)内的多次变更**合并成一条**,`kind` 取窗口内
    最后一次标注,处理器看到的是**窗口结束时**的布局 —— 少一半 JS 往返(实测一次 split
    逐点 4 条 → 批量 2 条),代价是拿不到中间态。
键位模式:normal | insert | select
```
#### 面板式弹层（`helix.dialog.panel`）

`select` 之上多两行：**头部**（页签/状态）与**脚注**（随模式变化的提示），外加可选 `/` 搜索框。
行渲染、游标、窗口化与 `select` 完全共用，所以迁移一个"带页签和脚注的列表窗"只需要搬数据。

```js
helix.dialog.panel({
  title: "arsenal",
  search: true,                         // `/` 进搜索；Enter 执行当前行，Esc 清查询回全量
  width: 96,                            // 可选：内容区目标宽度（省略=按 items 标签估）
  wrap: true,
  items: (q) => rows.filter((r) => r.name.includes(q)),   // 函数形式：按查询重算
  header: () => [{ text: "[all] ", style: "ui.selection" }, { text: "│ lsp │ dap" }],
  footer: () => "jk · / search · Enter act",
  status: () => "3/3 recipes",          // 没有 header 时显示在头部右侧
  render: ({ label, cursor }) => [
    { text: cursor ? "▸ " : "  ", style: "ui.selection" },
    { text: label.padEnd(16), style: "ui.text" },
  ],
  on_key: (k) => ({ i: () => openInfo(), q: () => "close" })[k]?.(),
  on_pick: (values) => act(values[0]),
});
```

要点：

- **`layer`**：同名层会互相替换。主窗与叠在它上面的菜单/信息窗要分属不同层
  （`layer: "arsenal"` / `"arsenal-menu"`），否则打开菜单会把主窗顶掉；
- **`width`**：可选的目标内容宽度；不传时按 items 的 `label` 长度估（只够放名字，
  有描述/状态列时应显式给宽）。
- 上下文里给 **`width`**（内容区列宽）：`render` / `header` / `footer` / `status` 都拿到它，
  多列排版与右对齐靠它；
- **`on_key(key, ctx)`**：第一个参数是键名字符串；`ctx` 是
  `{index, label, value, query, searching, width, shift, ctrl, alt}` ——
  "对当前行做动作"不需要自己维护游标；修饰键也在这里（不要在字符串 `key` 上读 `.shift`）。
- `items` 传**函数**时，核心每次渲染用它 + 当前查询重算列表 ⇒ 不需要重开弹窗；
- 面板里**所有**未消费的键都进 `on_key`（`i`/`x`/`u`/`v`… 这些动作键不用改核心）；
- `search` 打开时，未进搜索的字符键同样会进 `on_key`（不会误吞）。
- **`on_pick` 与 `select` 不同**：panel 的 `on_pick` 执行动作后**保留当前层**
  （安装进度/动作菜单仍叠在主窗上）；`select` 的 `on_pick` 仍会关闭选择层。
- 搜索态 **Enter** 提交当前行（等同主窗 Enter）；**Esc** 清空 query 并回到全量列表；
  非搜索态 query 未清时 Esc 也先清 query，再按一次才关窗；非搜索态 `q` 直接关窗。
