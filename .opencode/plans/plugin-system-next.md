# 插件系统下一阶段 Plan：静态 manifest + 激活事件 + 类型化贡献点

> 基线：`a1602c0ef`（`fix(which-key,pane): 修复子前缀提示并改为多列弹层`），工作区干净。
>
> 目标不是重写插件系统，而是在现有“三层根 + 一目录一 `plugin.js`”的基础上，补上主流编辑器最值钱的两层：
>
> 1. **启动时不全量 eval**：按命令/事件激活
> 2. **贡献点从自由字符串变成可校验的数据**
>
> 沙箱/Extension Host 不在本轮范围。

---

## 1. 现状与缺口

### 1.1 已经有的

| 能力 | 位置 |
|---|---|
| 多根 + 用户目录覆盖 | `helix-term/src/application.rs::plugin_roots_for`、`helix-js/src/state.rs::resolve_in` |
| 裸名 → `<name>/plugin.js` | `helix-js/src/state.rs::entry_keys` |
| 目录级覆盖 | `resolve_in_with_root` / `resolve_in_pref` |
| 加载期依赖 + 循环检测 | `helix-js/src/commands.rs::load_script_checked` |
| 运行时 manifest | `helix.plugin(name, { deps, schema_version, min_editor, contributes, permissions })` |
| 命令级懒加载桩 | `helix.lazy(name, ...commands)` |
| 权限 fail-closed | `helix-js/src/permissions.rs` |
| 安装/更新/pin/卸载 | `plugins/plugin/plugin.js` + `<user>/manifest.json` |

### 1.2 缺口

| 缺口 | 现状 | 后果 |
|---|---|---|
| 没有静态 manifest | `contributes` 只在 `plugin.js` 执行后才拿到 | 宿主无法在启动前知道“这个插件提供什么” |
| 没有 activation events | 所有插件靠 `init.js` 的 `safe_load` 立即 eval | 启动时间随插件数量线性增长 |
| `contributes` 只是 `Vec<String>` | 只记录，不驱动任何行为 | 无法做命令/事件/键位索引 |
| 懒加载只覆盖命令 | `helix.lazy(name, cmds)` | 事件、键位、状态栏等仍要全量加载 |
| 扩展点无类型 | 事件名/命令名是字符串 | 拼错不报错，冲突不可见 |
| 无真正的隔离 | Boa 同进程，权限是协作式检查 | 第三方插件仍可执行任意 JS |

---

## 2. 设计原则

1. **静态声明、动态执行分离**  
   `plugin.json` 只放“能零执行读到的数据”；`plugin.js` 仍是唯一执行入口。
2. **默认兼容**  
   没有 `plugin.json` 的插件继续走当前 `init.js` 立即加载，不破坏任何现有插件。
3. **目录级覆盖不变**  
   `plugin.json` 和 `plugin.js` 必须来自同一个提供根；用户层有同名目录时整体覆盖。
4. **失败不拖垮 init**  
   单个 manifest 非法/单个插件加载失败只记日志 + 状态栏，不中断其余插件。
5. **权限仍然是“信任边界”而不是沙箱**  
   静态 manifest 的 `permissions` 只用于加载前校验/展示；真正隔离留到后续 Worker/WASM 方案。

---

## 3. 新增：`plugin.json` 静态 manifest

### 3.1 位置与优先级

```text
<plugin-root>/<name>/plugin.json     # 新增，可选
<plugin-root>/<name>/plugin.js       # 已有，默认入口
```

- 与 `plugin.js` 同目录；**不**使用 `<user>/manifest.json`（那个是安装管理器用的）。
- 多个根时按现有规则从后往前找；用户层同名目录整体覆盖。
- `plugin.json` 不存在 ⇒ 该插件保持“立即加载”语义。

### 3.1.1 入口：`plugin.js` 是默认值，`main` 是逃生门

`plugin.js` 保留为**零配置默认入口**，不全局改名。复杂插件（TypeScript 构建产物、
多文件拆分、产物在 `dist/`）可以在同目录的 `plugin.json` 里声明 `main`：

```json
{
  "name": "filetree",
  "main": "src/main.js"
}
```

解析顺序：

```text
1. plugin.json 存在且声明 main → <plugin-root>/<name>/<main>
2. 否则                        → <plugin-root>/<name>/plugin.js
3. 都没有                      → <plugin-root>/<name>.js（旧兼容）
```

约束：

- `main` 必须是相对路径，不能是绝对路径；
- 不能含 `..`；
- `canonicalize` 后必须落在 `<plugin-root>/<name>/` 之内；
- 声明了 `main` 但文件不存在 ⇒ **报错**，不静默回退 `plugin.js`（避免跑错入口）；
- `plugin.json` 与入口必须来自**同一个提供根**，避免“用户的 manifest + 内置的入口”混合体；
- `helix.load("filetree")`、`deps: ["filetree"]` 都走同一套解析，因此 `main` 对二者同时生效；
- 显式 `helix.load("filetree/plugin.js")` / 绝对路径仍按文件路径加载，不受 `main` 影响。

为什么不是换名字：`index.js`/`main.js` 同样有争议，而 `plugin.js` 已经把“这是插件入口”
说清楚了；真正需要的是让复杂插件有地方把入口指向构建产物，而不是再改一次全员约定。

### 3.2 Schema

```json
{
  "name": "filetree",
  "version": "1.0.0",
  "schema_version": 1,
  "min_editor": "0.1.0",
  "main": "src/main.js",
  "deps": ["icons"],
  "permissions": {
    "process": false,
    "fs_read": true,
    "fs_write": true
  },
  "activationEvents": [
    "onCommand:filetree",
    "onCommand:filetree-open",
    "onEvent:save"
  ],
  "contributes": {
    "commands": [
      { "name": "filetree", "doc": "打开文件树" },
      { "name": "filetree-open", "doc": "打开文件树（指定位置）" }
    ],
    "events": ["save"],
    "keymaps": [
      { "mode": "normal", "key": "space e", "command": "filetree" }
    ]
  }
}
```

本轮只消费：

- `name` / `version` / `schema_version` / `min_editor`
- `main`（可选入口，见 3.1.1）
- `deps`
- `permissions`
- `activationEvents`
- `contributes.commands`
- `contributes.events`

`contributes.keymaps` 只解析 + 记录；真正绑定放 Phase 3。

### 3.3 校验规则

- `name` 必须等于目录名；不一致 ⇒ 整个 manifest 视为非法。
- `schema_version` 高于编辑器支持 ⇒ 拒绝该插件（与 `helix.plugin` 同语义）。
- `activationEvents` 只接受白名单前缀：`onCommand:`、`onEvent:`、`onStartup`。
- `contributes.commands` 里的每个命令必须出现在 `activationEvents` 的 `onCommand:` 中，或显式标 `startup`。
- 重复命令/事件名在**同一插件内**报错；跨插件冲突在 Phase 4 做诊断，不阻断加载。
- 非法 manifest：内置插件 `warn + skip lazy`，用户插件 `error + skip lazy`；都不影响 init 继续。

---

## 4. 激活模型

### 4.1 激活键

```rust
enum ActivationEvent {
    Startup,
    Command(String),
    Event(String),
    Keymap { mode: String, key: String }, // Phase 3
}
```

### 4.2 加载决策

```text
plugin.json 存在?
├─ 否  → 旧路径：init.js 里 helix.load(name) 立即 eval
└─ 是
   ├─ activationEvents 含 onStartup → 立即 eval（等价于旧行为）
   └─ 否则 → 只注册激活器；plugin.js 等到命令/事件触发再 eval
```

### 4.3 命令激活

- 读取 `contributes.commands`，为每个命令注册一个**桩**。
- 桩的行为：
  1. 若插件未加载：`helix.load(name)`；
  2. 加载成功后调用真实命令；
  3. 加载失败：记录错误 + 状态栏，命令不再重试直到 `:plugin-reload`。
- 桩的 doc 用 manifest 的 `doc`，保证 `:commands`/which-key 在未加载时也能看到说明。
- 与现有 `helix.lazy` 的关系：
  - `helix.lazy` 保留（显式、老 API）；
  - 新增内部 `register_activation_stubs`；
  - 二者都走同一个“加载后转执行”函数，避免两套语义。

### 4.4 事件激活

- 在事件分发入口（`helix-js` 的 `helix.on` 分发路径）之前查激活索引：
  - `Event("save")` → 找到所有声明 `onEvent:save` 且未加载的插件；
  - 依次加载，再继续原有事件分发。
- 加载失败的插件从本次事件跳过，记日志；不阻塞其他监听者。
- 需要防重入：加载过程中若再次触发同一事件，用“正在加载”集合直接跳过。

### 4.5 键位激活（Phase 3）

- `contributes.keymaps` 先生成命令桩，再用现有 `helix.map(mode, key, command)` 绑定。
- 注意：键位必须在插件加载前就存在；因此这一步必须建立在“命令桩”已可靠工作的基础上。
- 若 `command` 不在 `contributes.commands` 中，manifest 非法。

### 4.6 启动/重载/卸载

- `:plugin-reload`：
  1. 清空激活索引与命令桩；
  2. 重新扫描所有根的 `plugin.json`；
  3. 重新执行 `init.js`（旧语义）；
  4. 已加载的 lazy 插件按新 manifest 重新注册。
- `:plugin-unload <name>`：
  - 回收该插件的命令桩、事件激活项、键位激活项；
  - 不误删其他插件的同名命令（冲突在 Phase 4 统一处理）。
- `:plugin list/status`：
  - 增加 `lazy` 状态：`loaded` / `lazy` / `installed-not-loaded`。

---

## 5. 实施阶段

### Phase 0：静态 manifest 基础设施（不改行为）

**目标**：能读、能校验、能展示；**入口 `main` 先落地**，其余激活行为仍按旧路径加载。

改动：

- `helix-js/src/types.rs`
  - 新增 `PluginStaticManifest`（含 `main`）
  - 新增 `PluginContributions` / `CommandContribution` / `KeymapContribution`
  - 保留 `PluginManifest` 作为“运行时声明”
- `helix-js/src/state.rs`
  - 新增 `static_manifest_in` / `static_entry_key`：读取 + 校验 `plugin.json`，解析 `main`
  - 新增 `static_manifest` 缓存（按插件名 + 提供根；`plugin-reload` 时清空）
  - `scan_static_manifests(roots)` 纯函数：遍历 `<root>/*/plugin.json`
- `helix-js/src/commands.rs`
  - `load_script_checked` 对裸名/`deps` 先查 `static_entry_key`；`main` 存在时走该入口
  - `js_plugin` 里把运行时声明与静态 manifest 做一致性校验（name/deps/schema_version）
  - 属主推导覆盖 `main` 入口（`<name>/src/main.js` 仍归 `name`）
- `helix-term/src/application.rs`
  - 设置 plugin roots 后调用扫描；只记录，不激活
- `plugins/plugin/plugin.js`
  - `:plugin list` 显示 manifest 状态
- 测试：
  - 合法/非法 JSON
  - name 与目录名不一致
  - `main` 越界 / 含 `..` / 文件不存在
  - `main` 入口的用户层覆盖
  - 无 `plugin.json` 时行为完全不变

**验收**：现有测试全绿；带 `main` 的插件可被 `helix.load` / `deps` 正确加载；`:plugin list` 能看到静态 manifest 元数据。

> **进度（2026-12-06）**：Phase 0 已完成 ——
> - `fbc78422e`：静态 manifest 读取/校验 + `main` 入口（`PluginStaticManifest`、
>   `static_manifest_in`、`static_entry_in`、属主回收、单测 + 集成测试）。
> - 后续提交：`scan_static_manifests` + 宿主编缓存（`plugin-reload` / 根变更时失效）、
>   运行时/静态声明一致性告警、`helix.plugin.manifests()`、`:plugin list` 的
>   `manifests(N)` 行、激活事件/贡献点的校验。
>
> 下一阶段：Phase 1 的 `onCommand:` 激活。

### Phase 1：命令激活 + 真正懒加载

**目标**：声明 `onCommand:` 的插件不再在启动时 eval。

改动：

- `helix-js/src/activation.rs`（新文件）
  - `ActivationIndex`：`HashMap<ActivationEvent, Vec<PluginName>>`
  - `register_plugin(manifest, providing_root)`
  - `ensure_loaded_for_command(name, ctx)`
  - `ensure_loaded_for_event(event, ctx)`
- `helix-js/src/commands.rs`
  - 命令注册表支持“桩 → 真实命令”替换
  - `load_script_checked` 成功后标记 `loaded`
- `helix-js/src/api.rs`
  - 新增 `helix.lazy_plugin(name)`（显式注册静态 manifest；可选）
  - 保留 `helix.lazy` 兼容
- `helix-term/src/application.rs`
  - 启动时扫描 manifest + 注册激活器；`init.js` 继续负责非 lazy 插件
- `plugins/init.js`
  - 可以逐步把 `safe_load("filetree")` 换成 `helix.lazy_plugin("filetree")`
  - 第一版只改 1–2 个插件做验证，不一次性全迁
- 测试：
  - 命令首次调用前 `loaded_scripts` 不含插件
  - 调用后加载且命令执行
  - 加载失败不无限重试
  - `:plugin-reload` 后仍保持 lazy
  - 用户层同名 lazy 插件覆盖内置

**验收**：至少 `filetree` 或 `which-key` 改为 lazy 后，启动时不再 eval 它的 `plugin.js`，但 `:filetree` / 前缀提示仍正常。

> **进度（2026-12-06）**：Phase 1 已完成（未单独建 `activation.rs`，逻辑集中在
> `load_script_checked` + `register_lazy_commands`）：
> - 只含 `onCommand:` 的 manifest ⇒ `helix.load(name)` 只注册命令桩，不 eval
> - 首次执行命令 ⇒ 加载 → 真实命令；失败后不再重试，直到 `:plugin-reload`
> - 命令桩复用 `helix.lazy` 的同一套工厂，带 manifest doc，绑定插件属主
> - `:plugin list` 的 `manifests(N)` 行显示 `lazy` / `loaded`
> - 试点插件：`tutor`、`layout`（无全局键位、无启动副作用）
> - `filetree` / `which-key` 暂不 lazy：它们有 scope/键位提示等启动期副作用，
>   等 Phase 3 的键位贡献落地后再迁

### Phase 2：事件激活

**目标**：`onEvent:save` 等不再需要启动时加载。

改动：

- `helix-js/src/events.rs` / 现有事件分发入口
  - 分发前调用 `ActivationIndex::ensure_loaded_for_event`
  - 防重入集合
- `helix-js/src/activation.rs`
  - 事件名白名单/校验
- `plugins/plugin/plugin.js`
  - `:plugin list` 显示“等待事件”
- 测试：
  - 未触发事件前插件未加载
  - 第一次 save 后加载并收到事件
  - 加载失败不阻塞其他监听者
  - 事件重入不重复加载

**验收**：状态栏/装饰类插件可声明 `onEvent:` 并在事件发生时按需加载。

> **进度（2026-12-06）**：Phase 2 已完成（未单独建 `activation.rs`，事件索引在宿主状态
> `lazy_events`，分发前由 `ensure_event_plugins_loaded` 激活）：
> - `onEvent:save` 等 manifest 启动时只登记；第一次事件先加载插件、再取处理器
> - 单个插件加载失败被吞掉并进日志/状态栏，不影响同事件的其他监听者
> - 失败后不再重试，直到 `:plugin-reload`；`load_stack` 命中时防重入
> - `onEvent:X` 必须在 `EVENT_WHITELIST` 内，否则 manifest 非法
> - `onCommand` + `onEvent` 混合 manifest 同时支持命令桩与事件激活

### Phase 3：键位贡献 + 类型化贡献点

**目标**：把 `contributes` 从自由字符串升级为可校验结构。

改动：

- `helix-js/src/types.rs`
  - `PluginContributions { commands, events, keymaps, statusline, panels }`
  - 旧的 `Vec<String>` 解析为兼容形态（`command:xxx` / `event:xxx`）
- `helix-js/src/activation.rs`
  - `contributes.keymaps` → 命令桩 + `helix.map`
- `helix-js/src/commands.rs::js_plugin`
  - 运行时 `contributes` 接受对象或旧字符串数组
- `plugins/helix.d.ts`
  - 增加 `PluginStaticManifest`、`ActivationEvent`、`PluginContributions` 类型
- `plugins/tools/check_api_surface.mjs`
  - 校验静态 manifest schema
- 测试：
  - 键位在插件未加载时已存在
  - 首次按键加载插件并执行命令
  - 非法 keymap 贡献被拒绝
  - 旧字符串 `contributes` 不回归

**验收**：`filetree` 的 `space e` 等键位可由 manifest 声明，插件在第一次按键时才加载。

> **进度（2026-12-06）**：Phase 3 已完成 ——
> - 静态 manifest 的 `contributes.keymaps` 在未加载时绑到命令桩，走与 `helix.map`
>   相同的 `UiRequest::MapKey`（属主/文档/`:keys`/`:plugin-unload`/config-reload 重放都一致）
> - 插件代码已绑同一个键 ⇒ 以代码为准，manifest 不覆盖
> - 运行时 `helix.plugin(...{contributes})` 接受旧字符串数组与
>   `{commands, events, keymaps}` 对象
> - `plugins/helix.d.ts` 补 `PluginStaticManifest` / `PluginContributions` /
>   `PluginKeymapContribution` / `PluginActivationEvent`
> - `cargo xtask api-check` 增加离线 manifest 校验
> - keymap 的 mode/key/命令引用在 Rust 与脚本两侧都会校验
>
> 未做：`statusline` / `panels` 等更多贡献点（当前只覆盖命令/事件/键位）。

### Phase 4：冲突诊断 + 文档 + 可选隔离设计

**目标**：让生态可维护，不急着做沙箱。

- 命令/事件/键位跨插件冲突诊断（`:plugin doctor` 或 `:plugin list --conflicts`）。
- `docs/plugin-layout.md`：补 `plugin.json` 章节。
- `docs/api/plugin.md`：补 activationEvents / contributes。
- `plugins/README.md`：补“懒加载插件怎么写”。
- 设计文档（不实现）：第三方插件 Worker/WASM 隔离方案、消息协议、权限映射。
- 非目标：完整 Extension Host、依赖求解器、JVM 式 ClassLoader。

> **进度（2026-12-06）**：Phase 4 已完成 ——
> - `:plugin doctor`：manifest 之间重复的命令/键位、manifest 与 native/已注册命令的冲突
> - 文档：`docs/plugin-layout.md` / `docs/api/plugin.md` / `plugins/README.md` 已补
>   `plugin.json` / 懒加载 / contributes
> - 隔离设计稿：`docs/plugin-isolation.md`（子进程宿主 + JSON-RPC + 能力代理，未实现）
>
> **review 收尾（2026-12-06）**：
> - `plugin` → `plugin-manager` 目录改名（无兼容 shim；文档/注释写清）
> - `unload_all` 纳入未激活 lazy 插件，修 `:plugin-reload` 残留命令桩/键位
> - manifest keymap 只在命令确属本插件时绑定（冲突/漏注册时跳过并告警）
> - 静态 `permissions` 作为运行时兜底；静态 `deps` 真正参与加载
> - 插件根变更时清 lazy 状态；lazy 激活成功后从索引移除（避免每次事件重解析）
> - `api-check` 的 API 版本改为从 `types.rs` 读取

---

## 6. 文件清单

| 文件 | 改动 |
|---|---|
| `helix-js/src/types.rs` | `PluginStaticManifest`、`PluginContributions`、`ActivationEvent` |
| `helix-js/src/state.rs` | 静态 manifest 扫描/缓存 |
| `helix-js/src/commands.rs` | `js_plugin` 一致性校验、命令桩、`helix.lazy_plugin` |
| `helix-js/src/activation.rs`（新） | 激活索引、命令/事件加载 |
| `helix-js/src/events.rs` 或事件分发入口 | 事件激活钩子 |
| `helix-js/src/permissions.rs` | 静态 manifest 的 permissions 展示/校验 |
| `helix-js/src/api.rs` | 新 API 注册 |
| `helix-term/src/application.rs` | 启动时扫描 + 注册激活器 |
| `plugins/init.js` | 逐步把部分 `safe_load` 换成 `lazy_plugin` |
| `plugins/plugin/plugin.js` | `:plugin list/status` 显示 lazy 状态 |
| `plugins/helix.d.ts` | 新类型 |
| `plugins/tools/check_api_surface.mjs` | manifest/schema 对账 |
| `docs/plugin-layout.md` | `plugin.json` 约定 |
| `docs/api/plugin.md` | activationEvents / contributes |
| `plugins/README.md` | 懒加载写法与迁移示例 |

---

## 7. 测试计划

### 单元（helix-js）

```sh
cargo test -p helix-js --lib plugin
cargo test -p helix-js --lib activation
```

覆盖：

- manifest JSON 解析/非法字段
- name/目录不一致
- 多根覆盖
- 命令桩只加载一次
- 事件激活防重入
- 加载失败不重试
- `:plugin-reload` 清理索引
- 旧 `helix.lazy` 兼容

### 集成（helix-term）

```sh
cargo test -p helix-term --features integration --test integration plugin
```

新增临时插件夹具：

```text
tmp/plugins/lazy-demo/
├── plugin.json
└── plugin.js
```

断言：

- 启动后 `loaded_scripts` 不含 `lazy-demo/plugin.js`
- `:lazy-demo-cmd` 后加载并执行
- `:plugin-unload lazy-demo` 后命令消失
- 用户层同名 manifest 覆盖内置

### 前端/类型

```sh
node --test plugins/which-key/tests/which-key.test.js
tsc --noEmit -p plugins/jsconfig.json
cargo xtask api-check
```

---

## 8. 风险与回退

| 风险 | 缓解 |
|---|---|
| 静态 manifest 与运行时 `helix.plugin` 不一致 | Phase 0 只警告；Phase 1 起对 lazy 插件强制一致 |
| 命令桩与已有命令冲突 | 注册时检测；冲突则 skip + 诊断，不覆盖已有命令 |
| 事件激活导致递归/重入 | `loading` 集合 + 一次性标记 |
| 懒加载后插件状态依赖启动时副作用 | 先在 1–2 个无启动副作用的插件试点 |
| 用户层旧插件没有 `plugin.json` | 完全走旧路径，行为不变 |
| `:plugin-reload` 语义变化 | 保持“先 unload_all 再重跑 init.js”，只新增索引清理 |
| 第三方插件权限声明缺失 | 沿用现有 fail-closed/legacy 规则；静态 manifest 只做展示与一致性校验 |

回退策略：

- 所有新行为由 `plugin.json` 是否存在控制；删掉 manifest 即回到当前立即加载。
- 新 API `helix.lazy_plugin` 与旧 `helix.lazy` 并存，可单独回退。
- 激活索引是纯增量，不改变现有 `helix.load` 语义。

---

## 9. 非目标

- 不做完整 VS Code Extension Host。
- 不做 JetBrains 式 ClassLoader/依赖求解器。
- 不做第三方插件市场/签名。
- 不做真正的 JS 沙箱；Worker/WASM 只写设计文档。
- 不重写现有 `plugins/` 目录结构；只新增可选 `plugin.json`。

---

## 10. 推荐落地顺序

1. Phase 0：静态 manifest 读取 + 校验 + `:plugin list` 展示（不改行为）
2. Phase 1：命令激活（已用 `tutor`/`layout` 试点）
3. Phase 2：事件激活
4. Phase 3：键位贡献 + 类型化 contributions
5. Phase 4：冲突诊断 + 文档 + 隔离设计

**一句话**：先把“启动时 eval 所有插件”改成“manifest 索引 + 按命令/事件激活”，再谈类型化和沙箱。
