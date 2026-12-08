# API:终端与布局树

> 详细参考。总览见 [`docs/plugin-api.md`](../plugin-api.md)。

## 终端

### `helix.open_terminal({ cmd, side, size, at?, onExit? })`

原生 pty 终端面板(布局树叶子)。返回 view_id。

`at` 决定切分目标：缺省 = 在**当前窗口**上切；`"root"` = 整窗切一刀（新终端跨满
整个区域的宽/高，即"地板上的 term"）；数字 = 在那个组（容器节点）的区域上切。

```js
const id = helix.open_terminal({ cmd: "bash", side: "right", size: 40 });
// 横跨整宽的底部终端（上面 ed1|ed2 不受影响）
const t = helix.open_terminal({ cmd: "htop", side: "bottom", size: 8, at: "root" });
helix.term_write(id, "ls\n");        // 写入
helix.term_kill(id);                 // 杀进程
helix.term_resize(id, 30, 100);      // pty TIOCSWINSZ(Unix)
helix.term_clear(id);                // 清屏
helix.set_terminal_mode(id, "floating");  // dock|fullscreen|floating|minimized
```

### 可配置项（`init.js` 的 `setup.plugins.terminal`；legacy 为 `config.toml` 的 `[plugins.terminal]`）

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

### 四种显示模式

| 模式 | 行为 |
|------|------|
| `dock`(默认) | 停靠推挤(布局树叶子) |
| `fullscreen` | 占满整个编辑区 |
| `floating` | **居中悬浮窗(带边框,60%×70% 视口),不占 split 布局,渲染在最上层** |
| `minimized` | 底部 1 行细条;按键穿透编辑器、进程保活 |

### 终端能力与钩子

- vte 解析:光标/SGR 颜色/粗体/清屏/滚回/alt screen(vim、htop 可显示)。
- **C-\ 模式切换**(lazyvim 语义):insert → 终端 normal(滚动缓冲 j/k/gg/G/PageUp/PageDown);normal 再 C-\ → 回 helix;normal 内 i/a/Esc 回 insert、q 关闭。
- 滚动缓冲可查看;宽字符(CJK)支持;按键直通 pty(raw mode)。
- 钩子:`term-key`(返回 normal/pass/consume/minimize/close)、`term-open/exit/close/title/resize/mode-change`、`term_state(ptyId, key, value?)` 跨会话持久化。

**优缺点**
- 优点：原生 pty 面板(非模拟器套壳);四种显示模式;滚动缓冲;状态持久化;键位钩子可编程管理。
- 局限：**OSC 4/10/11 颜色查询**与 **OSC52 读剪贴板**没有答复（`ColorRequest`/`ClipboardLoad` 事件被忽略 ⇒ 先问终端再决定的 TUI 会等不到回包）；无 DECKPAM 应用小键盘、无 Kitty 键盘协议；滚回上限 1000 行；PTY 仅 Unix；spawn 无超时。
- 已支持（此前文档写"不支持"，已过时）：**鼠标上报**（SGR + X10，拖拽/滚轮）、**组合字符**（零宽字符跟随基字符写格）、**可视区复制**（终端 Normal 模式下复制到 `"`/`+` 寄存器）、OSC52 **写**剪贴板。
- **本地鼠标选择/复制**（不依赖应用）：应用没有开鼠标上报时直接拖选，Up 即复制到 `"`/`+`（只改底色高亮，不动光标/内容）；应用开了上报（vim/htop 的 `?1000h`）时**按住 Shift** 拖选抢回本地 —— 与 tmux/zellij/xterm 同约定。选区按**绝对行**存，滚回/回底不漂移。

## 布局树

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

### `helix.pane.list()` 的几何字段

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
[`../arsenal.md`](../arsenal.md) 同级的 `docs/` 下的模式说明):
`C-g` Locked / `C-p` Pane。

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
旧的全局 compositor `C-w` 单模式**已删除**；normal 模式的 `C-w` 仍作为上游 Window 菜单前缀保留（与 `space w` 同树）。`layout_fix(id, true)` 固定叶子(免疫交换/关闭/最小化)。

### 组（容器节点）：整宽/整高切分与组级操作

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
- 内容：`b` 把当前 buffer 放进活动 pane，`c` 打开内容菜单，`x` 关闭 pane（buffer 只关
  View，持久终端/面板隐藏），`X` 销毁非 buffer 内容（buffer 拒绝并提示 `:bc`）。
  核心不硬编码 `g`/`t`；filetree/terminal 插件通过 `helix.content.register_provider`
  声明默认键，未加载时对应键不存在。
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
- `C-p T`：请 terminal 插件在整窗底边开终端（内部派发 `hterm-root`）。插件没加载时
  状态栏直接说去哪儿开，不会静默失败。
- `get_layout()`/`layout.restore()` 的树节点带 `id`；老 dump 没有 `id` 时 restore 会重新分配，
  并把 `next_group` 抬到最大已用 id 之上（不会撞）。

**鼠标点击 = 换布局焦点**(保持当前模式;`focused` 字段与聚焦边框都跟着走)。两个例外:
点击落在浮窗上(归浮窗,z 序路由)与 zoom 期间(`leaf_rects` 还是 zoom 前的旧几何)
一律不换焦点 —— 见 `LayoutTree::focus_target_at`。

### 布局序列化

```js
const layout = helix.layout.get();  // { tree, active, zoomed, minimized, floats, leafs } | null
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
