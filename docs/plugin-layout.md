# 插件布局与命名约定

> 目的:定下**一个插件长什么样**(目录、文件名、入口、依赖、覆盖),让"随软件分发的内置插件"
> 与"用户自己写的插件"是**同一套规则下的两层**,而不是两套东西。
> 参考:Neovim 的 `runtimepath` / `plugin/` / `autoload/` / `after/` / `pack/*/{start,opt}`。

> **阅读口径(2026-12-06 整理)**
> 本文只讲**当前约定 §1–§8**(目录 / 命名 / 入口 / 依赖 / 覆盖 / 分发)—— 有约束力,写插件照此办。
> 本文只保留当前约定；历史施工图、功能搬迁盘点与历史决策已清理。

## 1. 先看 Neovim 怎么做的(它的核心是三条)

| 机制 | 作用 | 对我们的意义 |
|---|---|---|
| `runtimepath`(**有序多根**) | 自带 runtime 在前、用户目录在后,**后者覆盖前者** | ✅ 已实现(`PLUGIN_ROOTS` + `resolve_in`,自带在前用户殿后) |
| `plugin/` 子目录**约定** | 每个根下同名的子目录结构,扫描即可发现 | 我们要的"布局约定"就是这一层 |
| `after/` | 排在所有根之后,专门用来**覆盖**别人 | 我们用"多根顺序"替代,更简单 |
| `pack/*/start` vs `opt` + `:packadd` | 自动加载 vs 按需加载 | 暂不要(见 §7) |
| `autoload/` | 函数体**按名延迟**加载 | 暂不要(需要懒加载语义,见 §7) |

**关键收获**:Neovim 的插件树不是"一个文件",而是"**一个目录 + 固定子结构**"。

## 2. 现状的三个不一致(这是要消掉的东西)

| 不一致 | 实例 |
|---|---|
| 入口名两种 | `features/tabbar.js`(散文件) vs `features/arsenal/index.js`(目录) |
| `init.js` 点名用**文件路径** | `helix.load("features/filetree/index.js")` —— 改目录结构就得改 init |
| 依赖用**文件路径** | `helix.plugin("filetree", { deps: ["lib/icons.js"] })` —— 布局与依赖耦合 |

## 3. 建议约定(直接可执行的规则)

### 3.1 一个插件 = **一个目录**

```
<插件根>/                        # 一个「根」= 一份可覆盖的插件集合
├── init.js                      # 可选:该根的入口(用户优先,自带兜底)
├── <name>/                      # ← 插件单位。目录名 = 插件名,发布后不改
│   ├── plugin.js                #   默认入口(可被 plugin.json 的 main 替换)
│   ├── plugin.json              #   可选静态 manifest(见 §5)
│   ├── lib/                     #   该插件**私有**模块(仅本插件加载)
│   └── tests/                   #   该插件自己的 node 测试
├── lib/                         # 跨插件**共享**库(当前**没有**:图标等已进核心;
│                                #   真需要时只放这里,别塞进某个插件)
└── examples/                    # 示例/模板 —— **不参与加载**
```

### 3.2 命名规则(逐条可判定)

| 对象 | 规则 | 反例(要消除的) |
|---|---|---|
| 插件目录 | **kebab-case 的插件名**:`filetree/` `server-manager/` `which-key/` | `picker.js`(散文件)、`lsp-hover/index.js`(目录名与入口不一) |
| 入口文件 | **默认 `plugin.js`**;复杂插件可用 `plugin.json` 的 `main` 指向构建产物 | `index.js` / `<name>.js` / 无 manifest 的 `main.js` |
| 共享库 | **只在根 `lib/`**,不放进某个插件;能进核心的先进核心(现状:`lib/` 为空) | 每个插件自带一份 icons |
| 示例 | **只在 `examples/`** | 模板混在 `features/` 里(已修) |
| 插件名 | 与 `helix.plugin("<name>")` 的 name **一致**;与目录名一致 | 目录 `filetree` 但 name 叫别的 |

### 3.3 入口语义

```js
// <root>/init.js —— 只做"点名",不再写文件路径
helix.load("filetree");        // 加载 <root>/filetree/plugin.js
helix.load("which-key");
```

- `helix.load("<name>")` —— 名字**不带 `/` 且不带 `.js`** 时,按**插件名**解析 → `<root>/<name>/plugin.js`
- `helix.load("<path>.js")` —— 带 `.js` 时仍按**文件路径**(后门:一次性脚本、调试)
- `helix.load("./lib/x.js")` / `../x.js` —— **相对路径按当前加载脚本目录**解析；
  这是插件私有模块的推荐写法，不受 `:plugin-load /abs/plugin.js` 或 plugin roots 影响。
  协议运行时（`inprocess` / `process` worker）同样以 manifest/加载入口的文件路径为基准
  （`entry`），所以内置插件拆分到 `<plugin>/lib/**` 后可由入口直接加载；私有模块用
  `helix.export(...)` 给引擎、`module.exports` 给 node 测试，并随宿主插件一起回收/重载
- 顺序:**根序(自带 → 用户)→ 根内 `init.js` 用户优先**

#### 可选静态 manifest `plugin.json`

`plugin.js` 是**零配置默认入口**。复杂插件（TypeScript 构建产物、多文件拆分）可以在同目录放
`plugin.json`，用 `main` 指定真正的入口：

```json
{
  "name": "filetree",
  "version": "1.0.0",
  "schema_version": 2,
  "main": "src/main.js",
  "runtime": "inprocess",
  "permissions": { "process": false, "fs_read": true, "fs_write": false }
}
```

解析顺序（`helix.load("<name>")` 与 `deps: ["<name>"]` 共用）：

```text
1. plugin.json 存在且声明 main → <root>/<name>/<main>
2. 否则                        → <root>/<name>/plugin.js
3. 都没有                      → <root>/<name>.js（旧兼容）
```

约束：

- `main` 必须是**相对路径**，不能含 `..`，解析后必须落在 `<root>/<name>/` 内；
- 声明了 `main` 但文件不存在 ⇒ **报错**，不静默回退 `plugin.js`；
- 有 `plugin.json` 时它是入口的**唯一来源**，不会拿内置的 `plugin.js` 顶上（目录级覆盖）；
- 显式 `helix.load("filetree/plugin.js")` / 绝对路径不受 `main` 影响。

`plugin.json` 现在要求 `schema_version: 2`（v1 拒绝并提示迁移），正式字段包括
`name` / `version` / `schema_version` / `min_editor` / `main` / `runtime` / `deps` /
`permissions` / `activationEvents` / `contributes`，以及库插件的 `"library": true`。
内置插件经协议运行时（`inprocess` 传输）加载，第三方缺省 `process`；库插件的同步 `exports`
在调用方 Realm 加载。`activationEvents` 驱动命令级懒加载（见下），
`contributes.commands/events/keymaps` 为声明面；旧 `helix.*` 注册 API 与 v2 SDK 替换表见
[`plugin-migration-v2.md`](plugin-migration-v2.md)。

#### 命令/事件级懒加载（已实现）

manifest 的 `activationEvents` **不含 `onStartup`** 时：

```text
helix.load("<name>")  →  只注册命令桩 / 事件激活项（不 eval plugin.js、不启动协议运行时）
第一次执行命令 / 触发事件 →  摘掉命令桩并启动协议运行时（或主 Realm eval）
                            → 排队派发首次命令 / 事件处理器
```

- 命令桩带 manifest 的 `doc`，所以 `:commands` / which-key 在未加载时也有说明
- 激活失败 ⇒ 记错误，后续命令/事件不再反复重试，直到 `:plugin-reload`
- 协议路由（内置插件与显式/默认 `process` 插件）同样懒加载：激活时摘桩、排入
  协议运行时队列，由 Application 泵起运行时并注入快照后派发首次命令；激活成功后
  `helix.plugin.manifests()` 的 `loaded` 变 `true`、`lazy` 变 `false`
- 含 `onStartup` 或缺省 `activationEvents` ⇒ 立即加载（等价旧行为）
- 内置命令驱动插件 `arsenal` / `plugin-manager` / `tutor` 用 `onCommand:`；
  `statusline` / `dashboard` / `picker` / `filetree` / `which-key` / `commandline`
  因启动期钩子或全局注册保持 `onStartup`；其中 `picker` / `commandline` / `statusline` /
  `which-key` 默认由内置 `init.js` 加载并通过各自 override 钩子提供统一外观（核心默认渲染保留为回退）
- 被别的插件 `deps` 引用时 ⇒ 立即加载（依赖必须是真求值，不能只给桩）
- `contributes.keymaps` 在插件未加载时就绑到命令桩；插件代码自己绑了同一个键 ⇒ 以代码为准
- manifest 声明 `onCommand:X` 时必须同时有 `contributes.commands` 的 X；
  `onEvent:X` 必须在事件白名单里
- 用户层同名目录覆盖仍然生效：解析入口/manifest 时按「自带 → 用户」根序，用户那份的
  `activationEvents` / 入口脚本一起覆盖内置；`:plugin-reload` 会清空 lazy/协议运行时状态后重跑

### 3.4 依赖用**插件名**,不用文件路径

```js
helix.plugin("filetree", { deps: ["other-plugin"] });   // ✅ 名字
// helix.plugin("filetree", { deps: ["lib/icons.js"] });   // ❌ 路径耦合
```

### 3.5 覆盖是**目录级**,不是文件级

用户在 `~/.config/helix/plugins/filetree/` 放了自己的版本 → 加载器**整个忽略**
自带 runtime 里的 `filetree/`。

> **为什么必须目录级**:文件级覆盖会造出"混合体" —— 用户的 `plugin.js` + 自带的 `lib/`,
> 两边版本不匹配,而且用户根本不知道自己"继承"了什么。目录级覆盖语义单一:
> **有就是全有,没有就是全用内置。**

#### ⚠️ 不要把内置插件**镜像**到用户层(2026-10 实测事故)

用户层是给**你自己写的插件**用的,不是内置插件的备份位。常见误区:
`cp -a runtime/plugins/* ~/.config/helix/plugins/` —— 第一次能用,之后**静默变旧**。

实测代价:有人这样镜像后,仓库里修好的 `dashboard` 补丁**完全不生效**
(`hx <目录>` 仍弹启动屏),因为加载的是用户层那份十几天前的副本;
`~/.config/helix/plugins/helix.d.ts` 同步变旧 ⇒ 编辑器里的类型提示也缺字段。
排查成本很高:代码对、二进制对、日志无异常,只是**加载的不是你改的那份**。

判断有没有踩:比较实际生效的那份与仓库的哈希 ——

```bash
md5sum ~/.config/helix/plugins/dashboard/plugin.js <repo>/plugins/dashboard/plugin.js
# 若两者都存在且不同 ⇒ 你正在跑旧副本
```

要改内置插件的行为,正确做法是①改仓库 → ②`sh contrib/install-plugins.sh`
(装到 `<runtime>/plugins`)→ ③**不要**在用户层留同名目录;想临时覆盖某个插件,
就明确只放那**一个**目录(目录级覆盖语义,见上)。

## 4. 加载器需要改的三点(这是本约定的实现代价)

| # | 改动 | 现状 |
|---|---|---|
| 1 | ~~**名字 → 目录**解析~~ | ✅ **已实现**(`state::entry_keys` + `load_script_checked`;`<name>.js` 仍可加载,向后兼容;集成测试 `bare_plugin_name_loads_plugin_entry_file` 端到端验收) |
| 2 | ~~**目录级覆盖**~~ | ✅ **已生效**:`resolve_in_with_root`(拿到提供根)+ `resolve_in_pref`(prefer 语义)+ `LOAD_ROOTS` 栈。**关键是 prefer 的对象必须是「父插件的根」而不是「文件自己的根」** —— 后者只会查回同一个文件,等于没生效(第一版就栽在这)。集成测试 scenario 4 端到端验证(内置入口 + 用户层同名 helper → helper 必须也是内置的) |
| 3 | ~~`deps` 接受**插件名**~~ | ✅ **已确认可用**:依赖走同一个 `load_script_checked` → 同一套 `entry_keys` 解析,所以 `deps: ["other-plugin"]` 直接解析到 `other-plugin/plugin.js`。已补集成测试(自证式:主脚本在被依赖未先加载时抛错)并把 `commands.rs` 里"deps 是文件 key"的过时注释改掉 |

> 另:**分发步骤已落地** —— `contrib/install-plugins.sh` 把 `plugins/` 装进 `<runtime>/plugins`(见 §8)。

改动集中在 `state::resolve_in` 与 `commands::load_script_checked` 两处 —— 都是纯函数/小函数,
且 `resolve_in` 已有 4 种情形的单测可直接扩展。

## 5. 可选:`plugin.json`(静态 manifest)

```json
{ "name": "demo", "version": "1.0",
  "main": "src/main.js",
  "runtime": "inprocess",
  "deps": ["other-plugin"],
  "schema_version": 2,
  "min_editor": "0.1.0",
  "permissions": { "process": false, "fs_read": true, "fs_write": true },
  "activationEvents": ["onCommand:demo"],
  "contributes": {
    "commands": [{ "name": "demo", "doc": "打开示例面板" }],
    "events": ["save"],
    "keymaps": [],
    "settings": {
      "show_hidden": { "type": "boolean", "default": false, "doc": "显示隐藏文件" }
    }
  } }
```

- **只做"能零执行就读到的声明"**:入口 `main`、插件名/版本/依赖/提供哪些命令
- 入口解析:`main` 存在 → `<root>/<name>/<main>`;否则 → `plugin.js`(详见 §3.3)
- **已实现**:读取 + 校验 + 入口解析（`state::static_manifest_in` / `static_entry_in`）+
  `:plugin list` 的 `manifests(N)` 行 + `helix.plugin.manifests()` 快照
- **静态 `deps`**:会真正加载（运行时 `helix.plugin` 的 `deps` 仍优先；两边都有只加载一次）
- **静态 `permissions`**:运行时没声明时作为兜底（更安全，避免落到 legacy = 全部放行）；
  运行时显式声明优先
- **一致性校验**:`plugin.json` 与 `helix.plugin(...)` 的 `name`/`schema_version`/`deps`/`permissions`
  不一致 ⇒ **只警告不拒载**（运行时声明仍是权威）
- **内置插件**：内置插件都带 `plugin.json`（`schema_version: 2`、`runtime: "inprocess"`），经协议运行时同进程传输加载并与第三方共享同一 manifest/协议描述和 `helix.d.ts` 类型面；`widgets` 以 `"library": true` 在调用方 Realm 加载同步 `exports`。
- **已实现（Phase 1/2）**:只声明 `onCommand:` / `onEvent:` 的插件启动时**只注册命令桩
  与事件激活项**，首次执行命令或触发事件才 eval `plugin.js`；清单里显示为 `name→lazy`，
  加载后变 `name→loaded`
- **已实现（Phase 3）**:`contributes.keymaps` 会在插件加载前绑定到命令桩
  （与 `helix.map` 同一条 MapKey 队列；`:plugin-unload` 能解绑，which-key/`:keys` 可见）；
  运行时 `helix.plugin(name, { contributes })` 同时接受旧字符串数组与
  `{commands,events,keymaps}` 对象
- **贡献面**：命令 / 事件 / 键位 / settings schema 已解析校验；宿主预置 schema 并校验 manifest 与运行时 `contributes` 漂移（不一致拒载）；状态栏通过声明式 `setStatusline` / 状态栏 hook 注册，面板通过 `definePlugin({ surfaces })` 声明
- **分发/校验**：`cargo xtask sync-runtime` 同步根级文件、`<plugin>/*.{js,json,md}`、`<plugin>/tests/*.js` 与 `<plugin>/lib/**`；`cargo xtask api-check [--runtime <dir>]`（或 `HELIX_RUNTIME`）逐文件校验源与 `<runtime>/plugins`（含 `lib/**`，跳过 `tools/`、`examples/`）；显式 runtime 目录缺失/漂移直接失败
- 与代码的关系:`helix.plugin(name, {deps})` 保留为**运行时校验** —— manifest 与代码不一致就报错
- `plugin.json` 与 `<user>/manifest.json` 不是同一个东西:后者是 `:plugin` 安装管理器的账本

校验失败（JSON 非法、`name` 与目录不一致、`schema_version` 过高、`main` 越界/不存在）
⇒ 该插件加载报错，不影响 `init.js` 里的其他插件。

> ⚠️ **兼容性**：`plugin.json` 是插件约定的一部分，不是“随便放的元数据文件”。
> 任何 `<name>/plugin.json` 都会按上面的 schema 解析；`name` 不匹配、`main` 不存在
> 都会让该插件**加载失败**。这里**不保留**“无效 manifest 自动回退 `plugin.js`”的兼容路径
> —— 已有第三方插件如果带了旧式 `plugin.json`，需要先改成这份 schema。

> 契约 v2 的 inprocess / process 双传输、能力检查与隔离边界见
> [`plugin-isolation.md`](plugin-isolation.md)。

## 6. 迁移步骤(现有插件 → 本约定)

| 现状 | 迁到 |
|---|---|
| `features/statusline.js` | ✅ **已迁** → `<name>/plugin.js` |
| `features/tabbar.js` | ✅ **已迁** → `examples/tabbar/plugin.js`(示范组件) |
| `features/which-key.js` | ✅ **已迁** → `which-key/plugin.js`,init 改为 `helix.load("which-key")` |
| `features/{arsenal,filetree}/index.js` | ✅ **已迁** → `<name>/plugin.js`(目录整体 `git mv`,含 `tests/`) |
| `examples/tabbar/plugin.js` | 保持(示范组件) |
| `lib/icons.js` | ✅ **已删**（图标表进核心 `helix.icons.*`；主题在 `runtime/icons/`） |
| `init.js` 的 `helix.load("features/x/index.js")` | `helix.load("x")` |

**建议分两步**:① 先加"名字→目录"解析(向后兼容:`features/x.js` 仍可加载);
② 再逐个 \(插件\) 迁目录 + 改 init(每迁一个跑该插件的测试 —— 本会话证明这类机械改动最容易坏)。

## 7. 为什么**不**照搬 Neovim 的全部

| Neovim 机制 | 不做的理由 |
|---|---|
| `pack/*/start` + `opt` + `:packadd` | 需要"启用/禁用"的用户界面与状态持久化;我们现在只有 9 个插件,收益不抵复杂度 |
| `autoload/`(按名延迟) | 需要"函数体延迟加载"与"名字→文件"映射两边同时改;留到有性能/启动时间实测需求时再做 |
| `after/` 目录 | 与"后加的根覆盖先加的"重复;多根顺序已经能表达,少一个概念 |

**一句话**:Neovim 的布局约定(§3)**现在就抄**;它的加载策略(§7)**先不抄**。

## 8. 分发:把 `plugins/` 装进 `<runtime>/plugins`

**这是"内置插件"真正成立的一步。** 此前只有**查找路径**(多根里的 `<runtime>/plugins`)、
**没有分发** —— 所以全新安装的机器上那个目录是空的,内置插件并不存在。

```sh
sh contrib/install-plugins.sh                 # 装到默认 runtime 目录
sh contrib/install-plugins.sh /path/to/rt     # 指定 runtime 目录(内部会加 /plugins)
DRY_RUN=1 sh contrib/install-plugins.sh       # 只打印将要做什么
```

`HELIX_RUNTIME` 未设置时,默认落点是与 helix 一致的 runtime 目录
(`$HOME/.config/helix/runtime`,源码构建的惯例)。

### 实测(两层的分工在真实文件系统上验过)

| 场景 | 解析到 | 含义 |
|---|---|---|
| 用户层有 `which-key/` | **用户层** | 覆盖内置 ✓ |
| 把用户层 `which-key/` 移开 | **内置层** | 内置顶上 ✓ |
| `init.js` | 用户层优先 | 用户写自己的入口即覆盖 ✓ |

### 与"迁移"的关系

插件迁移(§6)把仓库的 `plugins/` 对齐成了**内置层该有的形态**
(`<name>/plugin.js` + `lib/` + `examples/` + `init.js`),
所以现在这份树**可以直接当内置插件分发**,不需要额外转换。

---

## 迁移史

功能搬迁盘点、`:layout` / `:plugin` / 状态栏的施工图、引擎重入与 `layout-change` 的排查记录
属于历史施工记录，已不在当前文档中维护；当前只保留 §1–§8 的约定。
