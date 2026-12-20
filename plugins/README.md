# plugins/ —— 内置 JS 插件(源目录)

> **这个目录是「随软件分发的内置插件」的源。** 运行时用的是副本,有两层:
>
> | 层 | 位置 | 说明 |
> |---|---|---|
> | 内置层 | `<runtime>/plugins/` | 由 `contrib/install-plugins.sh` 从本目录装入 |
> | 用户层 | `~/.config/helix/plugins/` | **同名目录整体覆盖内置层**(不是逐文件覆盖)|
>
> 插件 **API 手册**在 [`docs/plugin-api.md`](../docs/plugin-api.md)(单文件:总览 + 分域详细);
> 本文件只讲**这个目录本身**:约定 / 清单 / 工具 / 坑。

## 1. 目录约定

```
plugins/
├── init.js            # 入口:只做"点名"(裸名 → <name>/plugin.js)
├── <name>/plugin.js   # 一个插件 = 一个目录 + 默认入口 plugin.js
├── <name>/plugin.json # 可选静态 manifest；main 可指定复杂插件的入口
├── <name>/tests/      # 该插件自己的 node 测试(可跑,不参与加载)
├── examples/          # 示例 / 模板 —— **不参与加载**
├── tools/             # 开发脚本(不随软件分发)
├── helix.d.ts         # 类型定义(编辑器补全;tsc 校验)
└── jsconfig.json      # `tsc --noEmit -p plugins/jsconfig.json` 用
```

五条可判定的规则:

1. 目录名 = 插件名 = manifest / `definePlugin({ name })` 的 name(kebab-case,发布后不改)
2. 入口文件**默认 `plugin.js`**（不再 `index.js` / `<name>.js`）；复杂插件可在
   `plugin.json` 写 `"main": "src/main.js"`，但入口必须落在插件目录内。
   想**按命令/事件/键位懒加载**：同一份 manifest 写 `activationEvents`
   （`onCommand:<cmd>` / `onEvent:<event>`）和 `contributes`
   （`commands` / `keymaps`），启动时只注册桩，首次执行/按键/触发才加载脚本
3. `deps` 写**插件名**(如 `["other-plugin"]`),不写文件路径
4. 用户层覆盖是**目录级**:有就是全有,没有就全用内置 —— 避免"用户的 plugin.js + 内置的 lib/"这种混合体
5. **面板/弹窗的键位写成声明表**:有 ≥3 个固定动作键就 `helix.keymap.scope(name, { keys })`,
   并把 `scope` 传给 `open_panel` / `open_popup`(徽标、`Esc` 兜底、`?`/`:keys`/`:which-key` 都靠它);
   用户改键走 `[plugins.<name>.keys]`。**纯文本输入不声明**(搜索框/重命名框里字符是内容,不是绑定)

细则与理由见 [`docs/plugin-layout.md`](../docs/plugin-layout.md) §3–§5。

## 2. 内置插件一览(10 个)

| 插件 | 提供 | 自带 `init.js` 自动加载? |
|---|---|---|
| `tutor` | `:tutor`(教程;打开随软件分发的内容,不绑定路径) | ✅ |
| `plugin-manager` | `:plugin`（插件管理器的 JS 侧实现：list/status/install/remove/update/pin/unpin/reload/doctor） | ✅ |
| `dashboard` | `:dashboard` `:dashboard-close` `:dashboard-diag`(LazyVim 风格启动屏) | ✅ |
| `picker` | 内置 picker 的数据源与命令(`:pick` `:pick-files` `:pick-buffers` `:pick-grep` `:pick-symbols` `:pick-changes` `:pick-diag`)；默认通过 `setPickerRender` 提供统一插件外观（核心原生 picker 保留为 `[plugins.picker] renderer = "core"`/卸载/失败回退） | ✅ |
| `statusline` | 状态栏三段分栏:`mode`/`layers`/`dap`/`git`/`file`/`modified` + 诊断 · 文件类型 · 位置 · 百分比;`cpu`/`mem` 等段按需启用；默认 `setStatusline({replace:true})`（核心默认状态栏保留为 `renderer = "core"` 回退） | ✅ |
| `commandline` | `:` 命令行的内置插件渲染层（共享 `plugin.ui.box` 圆角浮层、补全与文档）；默认 `setPromptRender`（核心原生 `Prompt` 保留为 `renderer = "core"` 回退） | ✅ |
| `filetree` | `:filetree` `:filetree-open` `:filetree-reveal` `:filetree-find` `:filetree-search`（侧边文件树面板（**普通分屏，非 rail**）；`/` 按名搜索（Tab 切全库）· `G` 内容搜索树 · `>` 过滤表达式（glob / git 谓词）· `?` 键位 · `:filetree-find` 原生 picker · `:filetree-search <词>` 直接内容搜；配置 `show_hidden`/`filter`/`git_status`/`persist`/`max_panels`/`close_on_esc`；键位可在 **`[plugins.filetree.keys]`** 改；支持**两个面板**（`:filetree-open`）） | ✅ |
| `which-key` | 按键提示(`set_keymap_hint` 接管原生 Info,含中文说明)；默认 `popup` 弹层与 `:which-key` 作用域弹层统一 `plugin.ui.box` 外观与 scope（`box`/`line` 文本形态保留为核心 Info 回退）；`:which-key` 与任何前缀键提示都会带上**当前插件作用域**的键位；核心 Info 提示保留为 `renderer = "core"` 回退 | ✅ |
| `arsenal` | `:arsenal`(工具市场窗,server 管理前端) | ❌ 需自己加一行 |
| `widgets` | 库插件：`helix.load("widgets")` 返回 `list` / `table` / `form` / `tabs` / `button` / `row` / `col` / `box`（基于 `helix.el` 的组件树构造器） | ❌ 按需 `helix.load` |

每个插件的细节(键位、设计取舍、已知天花板)写在**该插件 `plugin.js` 的文件头注释**里 —— 就近维护,不在本文件重复。

全部内置插件都带 `plugin.json` 静态 manifest：显式 `runtime: "inprocess"`（保持同进程零开销路径），并声明与 `definePlugin(...)` 一致的 `schema_version`/`deps`/`permissions`，与第三方插件共享同一 manifest/协议描述和 `helix.d.ts` 类型面。`plugin.json` 与运行时声明的 `name`/`schema_version`/`deps`/`permissions`/`contributes` 漂移会拒载。

激活声明：`arsenal` / `plugin-manager` / `tutor` 只声明 `onCommand:*`（激活前只注册命令桩和文档，顶层不执行，首次使用才启动协议运行时）；`statusline` / `dashboard` / `picker` / `filetree` / `which-key` / `commandline` 因启动期钩子/全局注册保持 `onStartup`；`widgets` 是 `"library": true` 插件。 四个 UI override 插件（`picker` / `commandline` / `statusline` / `which-key`）统一 `settings.renderer`（默认 `plugin` / `core` 回退核心默认），在加载时读取 ⇒ 修改后需 `:plugin-reload`；核心默认渲染器始终保留为未加载、卸载或失败时的 fallback。`statusline` 不声明任何能力（`permissions: {}`），git 分支/输入徽标/进程统计/配置与主题版本均由 `StatuslineCtx` 只读快照提供。

## 3. 启动时加载什么

`init.js` 的查找顺序(**用户优先**):

```
~/.config/helix/init.js  →  ~/.config/helix/plugins/init.js  →  <runtime>/plugins/init.js
```

内置 `init.js` 用 `safe_load` 把每次加载**逐个包住**:单个插件抛错只 `helix.echo` 一条状态栏消息,然后继续。

> `safe_load` 覆盖**启动时** `init.js` 里的 `helix.load`；`:plugin-reload` 会先重跑
> `init.js`，所以它加载链里的插件仍受保护。不在该加载链里的已记录脚本由核心直接
> eval，不经过这层包装，顶层错误会进状态栏和 `:js-log`。想让插件在重载时自己降级，
> 把 `try/catch` 写进插件脚本顶层（语法错误仍会由核心报出）。

> 由来(实测事故):某条 `load` 抛错会让 `init.js` 整体失败 ⇒ 下面所有插件都不加载,
> 一次版本错配就变成"插件全灭"。Neovim 也不会因一个插件报错就让其余全不加载。

改完插件:

```
:plugin-reload          # 重读磁盘 + 重置插件状态(命令 = 一次撤销的边界)
:plugin-unload <name>   # 只卸这一个:它的命令/键位/钩子/主题覆盖全回收,别的插件不受影响
```

## 4. 装 / 覆盖 / 分发

| 目的 | 做法 |
|---|---|
| 把本目录装成**内置层** | **`cargo xtask install-plugins [<runtime>] [--dry-run]`**（跨平台）· 旧路径 `sh contrib/install-plugins.sh` 仍可用（薄封装） |
| 同步到**用户层** | **`cargo xtask sync-runtime`**（跨平台）· 旧路径 `plugins/tools/sync_runtime.sh` 仍可用。只更新**已有**文件,不新建 —— 首次安装用上面那条；同时会清理**内置层** `<runtime>/plugins/` 里源已不存在的顶层插件目录（用户层不删；`--dry-run` 只报告） |
| 让某个插件**开机加载** | 在自己的 `~/.config/helix/init.js` 里加一行 `safe_load("<name>")` |
| 装**第三方**插件 | `:plugin install <path\|git-url>`(管理链/来源追踪见 [`docs/plugin-api.md`](../docs/plugin-api.md#418-插件生命周期)) |
| 用户**覆盖**某个内置插件 | 在 `~/.config/helix/plugins/<name>/` 放自己的版本(整目录覆盖) |

## 5. 写一个插件(最小骨架)

目录 `<name>/` 下放 `plugin.json`（`schema_version: 2`）与 `plugin.js`，入口用契约 v2 的 `definePlugin(spec)`：

```js
definePlugin({
  name: "demo",
  commands: {
    "demo.run": {
      doc: "Run demo",
      run(state, ctx, plugin) {
        return [{ type: "echo", text: "hello" }];
      },
    },
  },
});
```

- manifest 字段、settings、surfaces、effects 与 `plugin.*` 助手见 [`docs/plugin-migration-v2.md`](../docs/plugin-migration-v2.md) 与 [`docs/plugin-api.md`](../docs/plugin-api.md)
- 依赖用**插件名**（manifest `deps` / `definePlugin({ deps: [...] })`）。
  ⚠️ **依赖在本脚本 `eval` 之后才加载** ⇒ 顶层代码不能假定依赖已执行(要放到回调/命令里用)
- 类型:`plugins/helix.d.ts`。改完跑 `tsc --noEmit -p plugins/jsconfig.json`(见 §6)

## 6. 自检工具(`plugins/tools/`)

| 脚本 | 查什么 | 用法 |
|---|---|---|
| `check_api_surface.mjs` | **注册表 ↔ `helix.d.ts` 对账**(少写的 API / 不存在的名字 / 位置过时的旧名 / 由插件补的名字)+ `runtime/plugins` 与源**逐文件**一致（含 `<plugin>/lib/**`）；显式 `--runtime <dir>`（或 `HELIX_RUNTIME`）时目录缺失也会失败，不跳过 | **`cargo xtask api-check [--runtime <dir>]`**(门禁入口)/`node plugins/tools/check_api_surface.mjs [--runtime <dir>]` 等价 |
| `check_signatures.mjs` | 插件 JS 语法（`node --check` 等价） | `node plugins/tools/check_signatures.mjs` |
| `text.js` | 共享显示宽度/截断/pad/tailFit/ellipsis 纯函数（node 测试与 SDK 同口径） | `require("../../tools/text.js")` |
| `test_host.js` | 共享 node 测试宿主：`definePlugin` 桩、text/keymap scope/UI 构造器 | `require("../../tools/test_host.js")` |
| `sync-runtime`（Rust）/ `sync_runtime.sh`（薄封装） | 把源的**已有副本**更新到最新:根级脚本/`.d.ts`、`<plugin>/*.js|json|md`、`<plugin>/tests/*.js`、`<plugin>/lib/**`(**只更新,不新建**)；并从**内置层** `<runtime>/plugins/` 删除源已不存在的顶层插件目录（跳过点目录/`node_modules`；用户层不删；`--dry-run` 只报告） | `cargo xtask sync-runtime [--runtime <dir>]` |

### 插件报错看哪里

插件**失败**（命令抛异常、事件处理器失败、picker 报错、`onUnload` 失败…）与插件自己写的
`helix.log([level,] msg)` 都进同一个环形缓冲（最近 500 条），并转发给 `log` crate 落进
`helix.log`：

| 命令 | 作用 |
|---|---|
| `:js-log [level]` | 在 scratch buffer 里看日志；`level` = `error\|warn\|info\|debug`，语义是"**至少**这么严重"（`:js-log warn` = warn + error），省略 = 全部。**核心命令**，插件坏了也能用 |
| `:js-log-clear` | 清空缓冲（状态栏回报清了几条） |
| `:log-open` | 打开完整 `helix.log`（落盘那份，含 `js/<插件名>` 条目；大小上限见 `[logging] max-size`） |

> 为什么要有这两个 `check_*`:它们都是**一次事故**固化下来的 —— 前者因为 `helix.d.ts` 是手工维护且曾**说谎**
> (声明了核心没注册的名字),后者因为一次机械替换改坏了函数参数名而事后没人能复跑。

## 7. 测试

| 层 | 命令 | 注意 |
|---|---|---|
| 纯逻辑(node) | `node --test plugins/<name>/tests/*.test.js` | **node ≥ 24 不接受目录参数**,必须指到文件或 glob |
| 集成(真编辑器) | `cargo test -p helix-term --features integration --test integration plugin` | **必须带 `--features integration`**,否则 `running 0 tests` 假绿 |
| 类型 | `tsc --noEmit -p plugins/jsconfig.json` | 与 cargo 无关,秒级 |

纯逻辑测试的做法:插件把纯函数拆到 `<plugin>/lib/*.js` 或入口底部 `module.exports`(engine 加载时 `module` 未定义会自动跳过；私有模块用 `helix.export(...)` 给引擎、`module.exports` 给 node)，node 侧注入最小 `global.helix` 桩（`definePlugin`/text/UI 可复用 `plugins/tools/test_host.js`）即可直接 require —— 例子见 `plugins/arsenal/tests/arsenal.test.js`。大型内置插件（`filetree` / `arsenal` / `which-key`）的入口通过 `helix.load("./lib/...")` 加载私有模块；协议运行时按入口文件路径解析相对模块。

## 8. 改这个目录时的五个坑(都踩过)

1. **镜像漂移**:`plugins/` 是源,`<runtime>/plugins` 与 `~/.config/helix/plugins` 是**副本** ⇒
   改了源没同步 = "改了却不生效"。真实事故:`picker` 的一处改动就是这么一直没生效的。
   → 用 `sync_runtime.sh` 同步,或让 `cargo xtask api-check` 替你查(它会逐文件比;脚本本体在
     `plugins/tools/check_api_surface.mjs`,xtask 只是它的门禁入口,CI 也跑这一条)。
   显式目录用 `cargo xtask api-check --runtime <runtime-dir>`（或 `HELIX_RUNTIME=<runtime-dir>`）：
   即使该目录尚未安装镜像也会严格比对并报缺失/漂移。
2. **`deps` 的时序反直觉**:依赖在本脚本 `eval` **之后**才加载(见 §5)。
3. **每帧路径别引 JS**:实测 **release** JS 自绘 picker ≈ **0.125 ms/帧/个可见 picker** = 60fps 预算的 **0.75%**
   (旧的 debug 3.2ms 数字已作废)。内置 `picker` 插件默认经 `setPickerRender` 提供统一外观并支付该成本；
   核心原生 picker 仍保留，设置 `[plugins.picker] renderer = "core"` 可完全回退核心原生渲染；编辑路径始终不付。
   判定清单见 [`docs/plugin-vs-core.md`](../docs/plugin-vs-core.md)。
4. **改了 API 忘了改 `helix.d.ts`**:d.ts 是**手工维护**的 ⇒ 加/改/删 API 后跑 §6 的对账脚本。
5. **在加载时缓存 cwd**:cwd 是**可变**的(`:cd` / `:lcd` / `:pop-directory` 会真 chdir),
   而插件的模块状态活到进程结束。旧写法 `helix.run("pwd")` 只能在加载时问一次 —— 之后
   永远陈旧;它还需要 `process` 能力,只读插件根本拿不到自己的 cwd。
   → 用 `helix.cwd()`(**每次现取**,不收能力),需要**跟随**变更时监听 `cwd-change`
   (`ev.cwd` / `ev.prev_cwd`,发在 chdir **之后**)。
   真实事故:`filetree` 的 `S.root` 在 `:cd` 后永远停在启动目录(2026-10 `ed636875e` 修)。
   同理:任何**基于相对路径算好的值**(展开状态、监听目标、列表缓存)在加载时钉住都会慢慢说谎。

## 9. 已知不一致(待收)

- (已收) `plugin-manager` 的目录名、manifest 名与属主现在一致；注册的命令仍是 `:plugin`。
  如果用户配置里还写着 `safe_load("plugin")`，需要改成 `safe_load("plugin-manager")`
  —— 这里**不保留**旧目录兼容 shim。
- 内置 `init.js` 加载 8 个插件(`tutor` / `plugin-manager` / `dashboard` / `picker` /
  `commandline` / `statusline` / `which-key` / `filetree`),**未加载 `arsenal` / `widgets`**;
  需要时自己在 `init.js` 加 `safe_load("<name>")`(见 §4)。

## 10. 相关文档

| 文档 | 内容 |
|---|---|
| [`docs/plugin-api.md`](../docs/plugin-api.md) | 单文件 API 参考（架构/加载/命令/键位/配置/事件/UI/对象/进程/终端/LSP/DAP/server/变量/限制/速查） |
| [`docs/plugin-layout.md`](../docs/plugin-layout.md) | 本目录的约定与分发 |
| [`docs/plugin-isolation.md`](../docs/plugin-isolation.md) | 契约 v2 双传输、能力边界与隔离 |
| [`docs/plugin-migration-v2.md`](../docs/plugin-migration-v2.md) | v1 → v2 迁移指南 |
| [`docs/plugin-vs-core.md`](../docs/plugin-vs-core.md) | 什么该插件化、什么该留核心(三闸门 + 四条红线) |
| [`docs/design/`](../docs/design/) | 当前设计记录 |