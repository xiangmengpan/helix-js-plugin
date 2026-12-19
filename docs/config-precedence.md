# 配置优先级：`init.js setup` ↔ 运行期 JS

> **一句话总则**：**`helix.setup` 管启动期数据，运行期 JS 管策略。**
> 同一件事若两处都能配，一律“**后发生者生效**”（运行期 JS > 启动期 setup）。
> 没有 `init.js` 时才走 legacy `config.toml` 兼容路径（init.js 存在时不再读取它），并在加载时带迁移警告；`config.toml` 的新功能应收敛为仅由 `:config-migrate write` 导入。

## 1. 为什么分两个阶段

| 职责 | 归属 | 理由 |
|---|---|---|
| 首帧**之前**就要生效的选项（`theme`、`editor.lsp.enable`、`idle_timeout`、`shell`） | **`helix.setup`** | 启动期先求值 setup，再创建 Editor/主题 |
| **用户偏好**（要持久、要能分享/同步） | **`helix.setup`** | 插件 reload 会重置 JS 内存态，不能把运行期状态当存储 |
| 行为 / UI / 键位 / 面板 / 插件设置 schema | **运行期 JS** | 需要逻辑；`helix.define_config` 提供默认值 + 类型校验 + 文档 |

## 2. 可配两次的项：谁赢

| 项目 | 启动期入口 | 运行期入口 | 谁赢 | 重启后 |
|---|---|---|---|---|
| **键位** | `setup.keys.<mode>` | `helix.map(mode, key, cmd)` | **运行期 JS**（写入同一个 Keymaps；同序列覆盖，状态栏提示一次，`:keys` 标 `←插件 名字`） | setup 重新求值；插件加载时重新注册 |
| **主题** | `setup.theme` | `helix.set_theme_name()` / `helix.set_theme(scopes)` | **运行期 JS**（后调者覆盖） | 回落 `setup.theme` |
| **`editor.*`** | `setup.editor` | `helix.set_option(path, value)`（运行期，**仅全局**） | **运行期 JS**（下一帧生效；`get_option` 读快照） | 回落 `setup.editor` |
| **插件设置** | `setup.plugins.<name>` | `:plugin-set` / `:plugin-toggle`（**运行期，不写盘**） | setup 是持久来源；运行期命令覆盖当前进程 | 运行期修改丢失，回落 setup |
| **插件面板/弹层键位** | `setup.plugins.<名>.keys`（辅助作用域 `.子名`） | `helix.keymap.scope(name, …)` | **用户 setup**（`resolve()` 先查覆盖，再查声明） | setup 的在；插件声明随插件重载重建 |
| **状态栏 / 图标 / 补全 UI / 面板** | —— | `set_statusline` / `set_*_icon` / `set_completion_render` / `open_panel` | JS | 插件重跑时重新注册 |

## 3. 只有一条路的三个例外

1. **`editor.*`**：`setup.editor` 是**启动初值**；运行期可用 `helix.set_option(path, value)`
   改**全局**值（下一帧生效，未知键/类型不符会报错），`helix.get_option(path)` 读当前快照。
   仍不支持 buffer-local 选项；需要按文件类型/项目切换时，在插件里用 `filetype`/`buffer` 局部键位
   或直接改显式 API（例如 `set_readonly`）。
2. **`setup.plugins.<name>`**：是插件配置的**持久**用户通道。JS 只声明 schema 与默认值。
   `:plugin-set` / `:plugin-toggle` 是**运行期覆盖**（类似 `editor.*` 的 `helix.set_option`）：
   立即生效、不写 config.toml/init.js，`:config-reload` 或重启后回落 setup 值。
3. **`setup.theme` 的初始值**：首帧要用，运行期插件还没跑。

## 4. 什么时候写哪儿

```
需要逻辑（条件 / 循环 / 读环境 / 生成）           → 运行期 JS
需要首帧前生效                                    → helix.setup
需要被 reload 之后仍然存在                        → helix.setup
只是“编辑器行为的一个开关”                         → helix.setup.editor
同一件事两处都能做                                → 只留一处；已存在的靠“后发生者生效”过渡
```

### 配置来源读取

- `helix.get_config(name, { withSource: true })` 返回每个插件配置键的 `{ value, source }`：
  `"default"`（schema 默认值）、`"setup"`（`setup.plugins.<name>` 或 legacy `[plugins]`）、`"runtime"`（当前进程的 `:plugin-set` / `:plugin-toggle` 覆盖，`:config-reload` 后回落 setup）。不带选项时仍返回扁平的 `{ key: value }` 对象。`helix.get_config_docs(name)` 同时给出 `startup` 标记。
- `helix.get_option(path, { withSource: true })` 返回 `editor.*` 选项的 `{ value, source }`：`"defaults"` / `"config.toml"` / `"init.js setup"` / `"runtime"`（`helix.set_option` 后标记为 runtime，`:config-reload` 后回落文件/setup 来源）。`:config-explain` 仍显示更细的全局/受信任 workspace 来源；JS 来源表把两者归一为 `"config.toml"`。
- `helix.settings()` 是统一设置注册表：把 `editor.*` 与 `plugins.<scope>.<key>` 合并为同一数组，每项带 `value`、`source`、`startup` 与 `schema`（type/default/options/items/doc/startup）。`startup: true` 由 schema 标注（插件 `define_config` 可写 `startup: true`；编辑器侧 `editor.workspace-trust.*` 属于启动期门禁），表示该值在首帧前/插件注册时必须就绪。
- 单一解析规则：`init.js` 存在时它是唯一入口（`init.js setup.editor`/`setup.plugins` → 运行期 `set_option`/`:plugin-set` 后发生者生效）；否则 legacy `config.toml` 只作为导入/兼容层进入同一 `Config`/插件配置模型（加载时带迁移警告），不新增解析路径。

## 5. reload 语义

| 命令 | 重读 `helix.setup` | 重跑 `init.js` 顶层 | 重载插件脚本 |
|---|---:|---:|---:|
| `:config-reload` | ✅ | ❌ | ❌ |
| `:config-reload all` | ✅ | ✅ | ✅ |
| `:plugin-reload` / `:plugin-reload <name>` | ❌ | ✅（`<name>` 只重跑目标插件） | ✅（`<name>` 不重载依赖） |

- 只改声明式配置（`editor` / `theme` / `icons` / `plugins.*` / `keys`）⇒ `:config-reload`
- 改 `init.js` 顶层的 `helix.load` / `helix.map` / `register_command` / `define_config` ⇒ `:plugin-reload`
  （只改一个插件用 `:plugin-reload <name>`；它的依赖不会自动重载）
- 两类都改 ⇒ `:config-reload all`
- `:config-reload` 与 `:plugin-reload` / `:plugin-reload <name>` / `helix.reload_plugins()` 共用 `ReloadReport` 诊断模型：收集 messages/warnings/errors，严重级固定为 error > warning > info；全部 warning/error 写入日志，状态栏显示一份摘要（error 不被后续低严重级摘要覆盖）。
- `:config-reload` 摘要含配置来源（`defaults` / `config.toml` / `init.js setup`）、重放的插件绑定数量、warning/error 计数与首条详情。
- `:plugin-reload` 摘要含脚本消息或 config error 计数/首条；插件配置校验失败时以 error 级别显示。
- `:config-reload all` 先应用配置摘要再重载插件；若配置阶段产生 error，插件重载摘要不会覆盖它，最终以 error 级保留配置错误。

## 6. 相关

- [`docs/plugin-api.md` §4.6](plugin-api.md#46-插件配置) —— `helix.setup` / 诊断 / 迁移命令
- [`docs/plugin-api.md`](plugin-api.md) —— `helix.map` / `set_theme` / `define_config` 的签名与局限
- [`docs/superpowers/specs/2026-08-15-plugin-config-design.md`](superpowers/specs/2026-08-15-plugin-config-design.md) —— 插件配置（schema + 合并校验）的设计
- [`docs/plugin-vs-core.md`](plugin-vs-core.md) —— R3「别留两套实现」红线
