# API:插件配置(声明 → 合并 → 读取)

> 详细参考。总览见 [`docs/plugin-api.md`](../plugin-api.md)。

## 0. init.js 的声明式入口（Phase 1 + 2 + 2b + 3）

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
- `helix.start` / `helix.load` 在 bootstrap 阶段是空操作；**`helix.start` 目前只有 bootstrap 占位，没有运行期实现，不要依赖它**。动态逻辑直接写在 `init.js` 顶层（真实 JS 宿主会再次完整执行它），或放进 `helix.load(...)` 加载的插件。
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

### 0.1 诊断与迁移命令（Phase 3+）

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

### 0.2 `:config-reload` / `:config-reload all` / `:plugin-reload`

| 命令 | 重读 `helix.setup` | 重跑 `init.js` 顶层 | 重载插件脚本 |
|---|---:|---:|---:|
| `:config-reload` | ✅ | ❌ | ❌ |
| `:config-reload all` | ✅ | ✅ | ✅ |
| `:plugin-reload` | ❌ | ✅ | ✅ |

- 只改 `helix.setup({...})`：用 `:config-reload`（轻量，不重置插件状态）
- 改 `helix.load` / `helix.map` / `register_command` / `define_config`：用 `:plugin-reload`
- 两者都改：用 `:config-reload all`，或先 `:config-reload` 再 `:plugin-reload`

`init.js` 顶层代码在真实 JS 宿主中执行；`:config-reload` 不会再次执行它，所以只有 `safe_load(...)` 的 `init.js` 对轻量 reload 不可见。

`:config-open` 打开 `init.js`；只有 legacy `config.toml` 时打开 `config.toml` 并提示 `:config-migrate write`；两者都不存在时创建最小 `init.js` 模板。

### 0.3 `editor` 字段的类型补全

`plugins/helix.editor.d.ts` 由核心的 `helix_view::editor::Config` 自动生成，提供 `helix.setup({ editor: ... })` 的字段/嵌套补全。改了 Rust 的 editor 配置字段后运行：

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

## 1. 声明(插件侧,加载时一次)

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

## 2. 用户侧(init.js `setup.plugins`；legacy 可用 `config.toml`)

```js
helix.setup({
  plugins: {
    filetree: { show_hidden: true, refresh_ms: 200 },
    "which-key": {
      position: "center",
      language: "zh-CN", // 或 "en"(用引擎原始英文说明)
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

## 3. 读取(插件侧)

```js
const cfg = helix.get_config("filetree") || {};  // 默认值 + 用户覆盖;未声明 → null
cfg.show_hidden;                                  // false

const docs = helix.get_config_docs("filetree");   // [{key,type,default,doc}] | null
```

- 每次调用返回**新对象**:改它不影响缓存,也不影响别的插件。
- **脚本顶层读也有值**(2026-10-23):`define_config` 之后紧接着 `const CFG = helix.get_config(..)`
  时缓存还没重建(重建发生在整段脚本跑完之后),`get_config` 会**就地按 schema + 用户覆盖算一次**
  ⇒ 拿到的是默认值 + 覆盖,不是 `null`。
- 没有声明过 `define_config` 的名字 → `null`(所以插件里习惯 `|| {}` 兜底)。
- **只读**:没有写入 API;改配置走编辑 `init.js`（legacy 为 `config.toml`）+ `:config-reload`。
- `get_config_docs` 是给**自建设置面板/帮助**用的原料(键名 + 类型 + 默认值 + 说明),不是现成的设置 UI。

## 4. 什么时候重建(装了/换了插件不会读到 null)

schema 是在**插件脚本执行时**才注册的,所以"合并结果"必须在脚本跑完后重算。核心在下列时机重建:

| 时机 | 带上用户 `init.js setup.plugins`（legacy `config.toml`）覆盖 |
|---|---|
| 启动(init.js 全部脚本跑完) | 是 |
| `:config-reload` | 是(重读文件) |
| `:plugin-load` / `helix.load` / `helix.lazy` 首次触发 | 是 |
| `:plugin-reload` / `helix.reload_plugins()` | 是 |

## 5. 什么时候**读**到新值,取决于插件自己

- **每次现取**(`helix.get_config` 写在 render / 命令回调里):`:config-reload` 后**立即生效**。
  现状:which-key、statusline、dashboard、picker、terminal(每次开终端时取)。
- **加载时缓存一份**(模块顶层 `const CFG = helix.get_config(...)`):改完配置要 `:plugin-reload`
  脚本才会重取。现状:filetree(以及示例 `examples/tabbar`)。
- 特例:`icons` 走 `helix.setup({ icons: { theme, glyph_set } })`，核心直接应用，`:config-reload` 后生效；
  旧的 `setup.plugins.icons.nerd_font` 仅作兼容映射（`false` → `glyph_set = "ascii"`）。

> 写新插件时优先"现取":用户改完 `init.js`（legacy 为 `config.toml`）+ `:config-reload` 就该看到效果。

## 6. 内置插件声明的键

> 下表沿用 TOML 段名表示作用域；`init.js` 对应 `setup.plugins.<plugin>`。

| 段 | 键 |
|---|---|
| `[plugins.dashboard]` | `enabled` / `logo` / `width` / `height` |
| `[plugins.filetree]` | `show_hidden` / `filter` / `git_status` / `persist` / `max_panels` / `close_on_esc`（详见 [`superpowers/specs/2026-11-02-filetree-search-design.md`](../superpowers/specs/2026-11-02-filetree-search-design.md) §12） |
| `[plugins.statusline]` | `left` / `center` / `right`(段名数组)· `zones`(比例数组) |
| `[plugins.terminal]` | `shell` / `float_size` / `vterm_size` / `hterm_size` |
| `[plugins.which-key]` | `position` / `language` / `show_docs` / `avoid_panels` / `mode` / `popup_position` / `max_lines` / `popup_width` / `popup_height` / `popup_width_pct` / `popup_height_pct` / `show_scope_keys` / `min_entries` / `sort_by_frecency` / `keys_help_command` / `on_debug_hint` |

### 6.1 `setup.plugins.statusline`（legacy `[plugins.statusline]`）—— 内容、位置

三个区各一个**段名数组**(顺序即显示顺序),段间由核心插 1 空格 gap:

```js
helix.setup({
  plugins: {
    statusline: {
      // 默认 = LazyVim / lualine 风格：
      left: ["layers", "mode", "git", "file", "modified"],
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

### 6.2 `setup.plugins.<插件名>.keys`（legacy `[plugins.<插件名>.keys]`）—— 插件面板/弹窗的键位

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
  已注册的作用域名见 `:keys` 末尾的「插件作用域」段。
- 一个插件可以有**多个作用域**：`setup.plugins.<名>.keys.<子名>`
  （legacy `[plugins.<名>.keys.<子名>]`）⇒ scope 名 `<名>.<子名>`
  （filetree 的 `?` 帮助就是这么声明"Esc=关闭"而不是 blur 的）。
- `keys.<任何名字>`（legacy `[keys.<任何名字>]`）现在只认 `normal`/`insert`/`select`/`debug`，
  其余在**解析期**就警告。

## 7. 已知限制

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

## 8. 实现位置

| 层 | 位置 |
|---|---|
| JS API(`define_config` / `get_config` / `get_config_docs` + 合并/校验) | `helix-js/src/config.rs` |
| schema 注册表 / 用户覆盖 / 合并缓存(**按宿主**,`HostState` 字段) | `helix-js/src/host.rs`、`helix-js/src/state.rs` |
| `[plugins]` TOML → JSON、启动与 `:config-reload` 时重建 | `helix-term/src/commands/typed.rs`(`build_plugin_configs`) |
| 插件 load/reload 后重建 | `helix-term/src/commands/typed.rs`(`refresh_plugin_configs`)、`helix-js/src/commands.rs`(`refresh_configs_after_load`) |
| 设计文档 | [`docs/superpowers/specs/2026-08-15-plugin-config-design.md`](../superpowers/specs/2026-08-15-plugin-config-design.md) |

> 内置插件有两份副本:`plugins/`(源)与 `runtime/plugins/`(随软件分发)。
> 改完源要跑 `contrib/install-plugins.sh`;`cargo xtask api-check` 会校验两份逐文件一致。
