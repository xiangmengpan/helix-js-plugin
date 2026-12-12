# 插件 Review 修复 Plan（14 个内置插件）

> 基线：`3d60840d1`（`docs: 整理文档索引，拆分 plugin-layout 历史部分`），工作区干净。
> 范围：`plugins/` 下 14 个功能插件 + 必要的核心小改动。
> 结论：**0 个 P0 / 18 个 P1 / 约 55 个 P2**。
>
> 目标不是重写插件，而是先把“会报错、会丢数据、会失效”的路径修好，再处理生命周期与热路径。

---

## 0. 执行原则

1. **一批一个提交**：插件裁剪 → 数据安全 → 功能失效 → 生命周期 → 热路径/架构债。
2. **每条 P1 必须带回归测试**：能 node 测的用 node，必须宿主行为的用 `helix-term` 集成测试。
3. **不改公开 API 形状**，除非该条明确要求；核心改动单独列在 §4，先评审再动。
4. 每批结束跑：
   - `cargo test -p helix-js --lib`
   - 相关 `helix-term` 集成测试
   - 相关 `node --test plugins/<name>/tests/*.test.js`
   - `cargo fmt --check` + `git diff --check`
5. 插件改动后同步运行时副本：
   `cargo xtask install-plugins && plugins/tools/sync_runtime.sh`。

---

## 1. P1 清单（18 条）

| # | 插件 | 位置 | 问题 |
|---|---|---|---|
| 1 | filetree | `plugin.js:1505-1512`（调用 1560-1565 / 1578-1580） | `run_fs` 里的 `panel` 未定义；rename/remove 成功后必抛 `ReferenceError`，树不刷新 |
| 2 | filetree | `plugin.js:2154-2155`、`699-701` | 无面板时 `:filetree-find` 的 `base_dir(null)` 崩溃；`pick_open` 不判空 |
| 3 | filetree | `plugin.js:1517-1535 / 1538-1550 / 1553-1565` | `path_join` 是 `PathBuf::push` 语义；`../x`、绝对路径可越界，`write_file` 会截断已有文件 |
| 4 | plugin-manager | `plugin.js:194-210,248` | git clone 成功后没写 manifest；提示 installed，但 list/status/remove/update 看不到 |
| 5 | plugin-manager | `plugin.js:213-214,228-235,163-173` | `:plugin install .` / `remove .` 可落到插件根，删除时 `remove_dir_all` 整个根 |
| 6 | arsenal | `plugin.js:761-766` | `op:"check"` 后端不认；更新检查从未发生，还连发 error + 反复 `fetch_rows` |
| 7 | arsenal | `plugin.js:390,190-193,684` | 动作不用带 query 的 `ctx.value`，用无 query 的 `visible()` 反查；搜索态错行、批量提交隐藏行 |
| 8 | arsenal | `plugin.js:711-712` | `run_command("server", [...])` 目标不是 JS 命令，参数也不转发；异常被吞 → `d/L` 静默 |
| 9 | picker-ui | `plugin.js:140,144` | `files_sync()` 未定义；兜底 `sync_fallback()` 无人调用 |
| 10 | picker-ui | `plugin.js:134-145,286-293` | `read_tree` 含目录，`normalize` 丢 `is_dir`；文件 picker 会打开目录 |
| 11 | picker-ui | `plugin.js:504-511` | `:pick <源>` 读 `ctx.args/ctx.text`，核心只给 `helix.command_args()` |
| 12 | picker-ui | `plugin.js:488-501` | `close_picker` 先试 `close_panel` 且成功即 return → 留下僵尸弹层 |
| 13 | picker-ui | `plugin.js:79-84,286-293` | `to_abs` 只认 `/`，Windows `C:\...` 被二次拼接 |
| 14 | statusline | `plugin.js:196-220` | git 用 shell 字符串 + POSIX 单引号；Windows 失效，目录名可注入；`dirname` 只按 `/` 切 |
| 15 | terminal | `plugin.js:34-35,55-67,154-158` | 无 `onUnload` / `onExit`；reload/unload 后旧浮窗仍在，`floatId` 丢失 |
| 16 | dashboard | `plugin.js:76-82,117-119`；`init.js:44-47` | `f/r` 用的 picker 源默认未加载；`m` 的 arsenal 也未加载 → 主菜单报错/静默 |
| 17 | dapui | `plugin.js:14-21`；核心 `commands.rs:3380-3419` | 无 `onUnload`；卸载后 `readonly`、perspective、虚拟文本不回滚 |
| 18 | dapui | `plugin.js:466-527,684-687,2482-2499` | `stack_frames().then()` 无代次校验；`continued/terminated` 后仍写 `T.ctx` → 崩溃/旧帧覆盖 |

---

## 2. P2 摘要（按主题）

- **生命周期/资源**：arsenal 无 `onUnload` + 在途 `server.task` 回调累积；picker-ui fuzzy 会话不 drop；filetree 外部关面板不 `drop_flat`/`save_state`；pane-open / plugin-manager 的 monkey-patch 不在属主表；icons 全局开关不回收。
- **异步/状态**：dapui `AUTO`/`B.scroll`/per-session output/装饰清理/REPL 补全竞态；filetree 过滤行与未过滤行混用、首个 `cwd-change` 误重置、git 子目录 key、搜索态输入走命令；statusline git 单例无序号；picker-ui 加载期间 `:cd`、迟到回调。
- **平台/路径/宽度**：tabbar 手算宽度；arsenal 自写宽度正则 + `dialog.panel` 忽略 width；filetree Windows `in_workspace`；dashboard `config_dir()` 不存在；layout `:config-dir` 不存在；plugin-manager 参数按空白切。
- **键位/UI 一致性**：dapui 底部面板无 scope；filetree `filetree-help` vs `filetree.help`；picker-ui 声明 scope 但 popup 没传；arsenal 硬编码动作键 + dialog 字符串丢修饰键。
- **热路径**：which-key 每次提示重复取配置/frecency/scope；filetree 每帧重算行 + 同步递归 `read_dir` + `rg` 无防抖；tabbar 每帧两次组件状态；dapui 断点标记 O(n)。
- **配置/API 漂移/死代码**：which-key `show_scope_keys` 未入 schema；tabbar 顶层缓存 config；arsenal `server.versions` 不存在；plugin-manager `readManifest` 吞错、失败语义与 d.ts 不符；terminal `lastId` 只写不读；dashboard 忽略 `run_command` 失败。
- **测试缺口**：所有插件无 unload/reload 用例；plugin-manager 不校验 manifest；picker-ui 仅路径测试；statusline 无 git 用例；tabbar 无点击命中；pane.open 无测试。

---

## 2.5 插件管理：主流做法与取舍（设计依据）

| 编辑器 | 管理器在哪 | 清单/激活 | 隔离 | 来源 | 版本/锁定 |
|---|---|---|---|---|---|
| **VS Code** | **核心**（ExtensionManagementService） | `package.json`：`main` / `contributes` / `activationEvents` / `engines.vscode` | **独立 Extension Host 进程** | Marketplace（VSCodium 用 Open VSX） | `extensionDependencies`、版本范围、可 pin |
| **JetBrains** | **核心** + Marketplace | `plugin.xml`，依赖与兼容范围 | 同 JVM，classloader 隔离 | Marketplace | 版本范围、可禁用/回滚 |
| **Zed** | **核心** | `extension.toml` | **WASM 沙箱** + 能力限制 | 官方 registry | 版本号 |
| **Obsidian** | **核心**（社区市场） | `manifest.json` + `main.js` | 无（同 Electron renderer） | 社区市场 | 版本号 |
| **Neovim** | **核心只提供加载机制**；管理交给插件 | `runtimepath` / `pack/*/{start,opt}`；0.12 起有很薄的 `vim.pack` | 无（Lua 同进程） | git 为主 | lazy.nvim 有 lockfile；vim.pack 有 lockfile |
| **Sublime** | **Package Control 本身是插件**（bootstrap 安装） | `Packages/`、`.sublime-package` | 无（Python 同进程） | Package Control 频道 | 版本号、可 pin |
| **Emacs** | 核心有 `package.el`；常用 `straight.el`/`elpaca` | autoload、`use-package` | 无（Elisp 同进程） | ELPA/MELPA 或 git | straight 有 lockfile |
| **Helix 上游** | 没有插件系统 | — | — | — | — |
| **本 fork** | 核心只留 load/reload/unload；`:plugin` 9 项在 JS `plugin-manager` | `plugin.json`（静态）+ 运行时 `helix.plugin()` | 无（Boa 同进程；隔离只有设计稿） | git / 本地路径 | `manifest.json` 记 commit，可 pin；无 lockfile |

### 结论

- 商业 IDE（VS Code / JetBrains / Zed / Obsidian）把**管理服务**放核心；Neovim / Sublime 把**管理面**交给插件，但核心保留加载机制。
- 本 fork 属于后者，和 **Sublime Package Control** 最像：核心 `:plugin-load/reload/unload` 是逃生门，9 项管理在 `plugin-manager`。
- 这个方向成立；缺的是**更新检查、lockfile、隔离**，不是把 399 行管理器搬回 Rust。

### 决策

1. **`plugin-manager` 保持为插件**，不搬回核心；核心只保留引导类命令。
2. **`layout` 搬回核心**：它是对核心数据的 CRUD，没有策略，放插件没有收益（详见 Batch 0.0）。
3. **核心加 `:plugin` fallback 提示**（可选）：`plugin-manager` 未加载时提示 `:plugin-load plugin-manager`，而不是“未知命令”。
4. **更新检查改成真实检查**：`git ls-remote` 对比 manifest 的 `commit`，或使用行数据 `upgradable`；不再发后端不认识的 `op:"check"`。
5. **`manifest.json` 补 lockfile 语义**：`source`、`files` 哈希、`installed_at`，保证同一条目重装得到同一版本。
6. **`deps` 明确为加载期依赖**，不做 semver；需要版本约束时另加 `min_editor` / 版本范围。
7. **第三方隔离单独立项**：按 `docs/plugin-isolation.md` 做子进程宿主；管理面再完善也替代不了隔离。

---

## 3. 修复批次

### Batch 0 — 插件裁剪（先做，减少维护面）

目标：在修 bug 前先去掉“没人用 / 只是示例 / 最终该消失”的插件，避免后续白修。

| 项 | 插件 | 证据 | 动作 |
|---|---|---|---|
| 0.0 | `layout`（47 行，默认加载） | 纯 CRUD 外壳：数据内核 `helix.layout.*` 已在 `helix-js`；插件只解析子命令 + echo；历史上就是核心命令（`c6f123299`，约 50 行） | **搬回核心**：`typed.rs` 加 `:layout`，`layout_api.rs` 公开 `layout_save/load/list/delete`；保留 JS API；删插件与 `init.js` 加载；提示改用真实 `config_dir()/layouts` |
| 0.1 | `pane-open`（30 行，默认加载） | `helix.pane.open` 全仓**无调用方**，只出现在 README / d.ts / 自身；核心 `helix.split` 已能做同样的事 | 二选一：<br>A. 把 `pane.open` 收进核心（`layout_api` 薄包装），删除插件与 `init.js` 加载；<br>B. 删除插件 + API + d.ts/README 说明。默认选 A，保留 API 形状 |
| 0.2 | `tabbar`（77 行，未加载） | 文件头自述“示范组件”；未默认加载 | 移到 `plugins/examples/tabbar/`，从“内置插件一览”移除 |
| 0.3 | `icons`（99 行，默认加载） | 文件头自述“终态应删掉本文件”；图标数据已在核心，仅剩 `nerd_font` 配置与 `set_buffer_icon`/`set_completion_icon` | 采用 **B 方案**：默认表数据化到 `runtime/icons/default.toml`，核心加载；保留编译兜底；删除插件。详见 0.3.1 |
| 0.4 | `picker-ui`（656 行，默认加载） | 0.1 原型，与核心 picker 重叠；自身有 5 条 P1 | 决策门：当产品就进 Batch 2 修复；当示例就移到 `examples/`，集成测试改为显式加载 |
| 0.5 | `dashboard`（257 行，默认加载） | 启动屏是主观选择；菜单 `f/r/m` 依赖未加载的源 | 评估是否改为 opt-in；至少修 `try_command` 失败提示 |

#### 0.3.1 icons：目录、格式与加载（选定 B）

目录（三层）：

```text
runtime/icons/                 # 内置（随软件分发）
  default.toml
  README.md
~/.config/helix/runtime/icons/ # 用户层（与 themes 同一套 runtime 目录）
  my-icons.toml
plugins/<name>/icons/*.toml    # 插件自带，加载时注册（owner 回收）
```

- 与 `themes/` 同级：`theme_dirs = <runtime>/themes`，图标用 `<runtime>/icons`。
- 不放 `plugins/icons/`，也不放 `~/.config/helix/icons/`（除非以后显式加搜索路径）。

主题格式（TOML，和 `runtime/themes` 一致）：

```toml
name = "my-icons"
font = "nerd"          # 仅说明；实际字形由下面表决定
glyph_set = "nerd"     # nerd | ascii | none（可选，默认 nerd）

[files]
"" = ""                # 未知扩展名默认
rs = ""
md = ""

[special]
"package.json" = ""

[dirs]
closed = "▸"
open = "▾"

[modes]
normal = "N"
insert = "I"

[git]
modified = "M"

[completion]
"1" = ""

[diagnostic]
error = "E"
warning = "W"
```

加载与覆盖：

1. 编译默认（`icons.rs` 里的表）作为最终 fallback
2. `<runtime>/icons/default.toml`（内置）
3. `<runtime>/icons/<theme>.toml`（用户层，覆盖内置）
4. 插件 `register_theme`（in-memory，后加载优先）

解析顺序（单个图标）：精确文件名 → 扩展名 → 主题 `[files][""]` → 编译默认同键 → ASCII → 空。

配置入口（`config.toml` 已废弃）：

```js
helix.setup({
  icons: {
    theme: "my-icons",   // 默认 "default"
    glyph_set: "nerd",   // nerd | ascii | none
  },
});
```

- `helix.setup` 允许新的顶层键 `icons`
- `:config-reload` 重新读取主题并应用
- `plugins.icons.nerd_font` → `glyph_set = nerd|ascii|none` 兼容映射，标记 deprecated
- `helix.icons.use(name)` 运行期切换（可放 `helix.start`，但首帧前以 setup 为准）

核心改动：

- `helix-js/Cargo.toml` 增加 `toml.workspace = true`
- `icons.rs`：`IconSet`（HashMap）+ `load_theme_file` + `set_icons_dirs` + `set_glyph_set`
- `helix-term/src/application.rs`：`js_host.set_icons_dirs(runtime_dirs + "/icons")`
- `helix-term/src/config.rs`：`apply_init_setup` 接受 `icons`，存 `Config.icons`，启动/`:config-reload` 应用
- `bufferline_icon` / `completion_kind_icon`：无 JS hook 时回退 `icon_file` / `icon_completion`
- 删除 `plugins/icons/` 与 `init.js` 的 `safe_load("icons")`
- `runtime/icons/default.toml` 由当前 `icons.rs` 表生成（脚本一次性导出），并加测试校验两边条目一致

验收：

- 删除 `plugins/icons` 后 bufferline/completion 仍有图标
- `setup.icons.theme` 能切换主题；缺文件/坏 TOML 回退默认并告警
- `:config-reload` 后主题立即变化
- `glyph_set = ascii` 不依赖 Nerd Font；`none` 返回空
- `cargo test -p helix-js --lib` 与相关集成测试全绿

配套改动：
- `plugins/init.js`：移除 `layout`（0.0）、`pane-open`（0.1）、按决策移除 `picker-ui`（0.4）。
- `plugins/README.md`：更新插件数量（当前写“10 个”，实际 11 个）、可选项清单。
- `docs/README.md` / `docs/api/*` / `plugins/helix.d.ts`：同步 `:layout`、`pane.open` 与移除项。
- `cargo xtask api-check`：确认 API 面增减有记录。

验收：
- `cargo xtask api-check` 全绿；
- 即使 `plugins/layout` 未加载，`:layout save/load/list/delete` 仍可用；
- `:pane.open`（若保留）仍可用；
- `plugins/README.md` 的数量与实际 `init.js` 一致；
- 删除的插件不再出现在默认加载列表。

---

### Batch 1 — 数据安全与直接故障（P1 #1–#5）

#### 1.1 plugin-manager 名称与删除边界

文件：`plugins/plugin-manager/plugin.js`、`helix-js/src/state.rs`

- 新增 `is_safe_plugin_name(name)`：非空、不是 `.`/`..`、不含 `/` `\` `\0`。
- 派生名：
  - 文件安装：只去掉**文件**扩展名；
  - 目录安装：保留目录名（`foo.bar/` 不得变成 `foo`）。
- `remove`：
  - `name` 必须通过 `is_safe_plugin_name`；
  - 每个 `files[i]` 必须满足 `rel === name` 或 `rel.startsWith(name + "/")`；
  - 拒绝绝对路径、`.`、`..`；
  - 写 manifest **在删文件之前**（临时文件 + rename），失败不删条目。
- `readManifest`：区分“不存在”和“读/解析失败”；解析失败 `echo` + 拒绝后续写，避免 `{}` 覆盖。
- 核心 `remove_plugin_file_in` / `write_plugin_file_in`：同时拒绝 `Component::CurDir`，要求至少一个 `Normal` 段。

测试：
- `helix-term/tests/test/plugin_manager.rs`：
  - `:plugin install .` 被拒；
  - `:plugin remove .` 不删除插件根；
  - `files` 指向 `victim/plugin.js` 被拒；
  - 临时 git 仓库安装后 manifest 条目存在；
  - 删除一个文件失败时 manifest 条目保留。

#### 1.2 filetree 路径与命令

文件：`plugins/filetree/plugin.js`

- `run_fs(cmd, panel, ok_msg)`：显式传 panel；rename/remove 调用点同步修改。
- `:filetree-find`：`target_panel() || first_panel()` 为空时用 `helix.cwd()`；`pick_open` 判空。
- 新增 `resolve_target(panel, input)`：
  - 拒绝空、绝对路径、盘符、`/`、`\`、`.`、`..`；
  - `path_join(context_dir(panel), input)` 后校验仍在 `context_dir` 内；
  - `new_file` / `new_dir` / `rename` 全走它；
  - rename 目标已存在时弹确认，避免覆盖。
- `write_file` 前再确认目标不是已存在文件（保留 `touch` 语义）。

测试：
- `plugins/filetree/tests/filetree.test.js`：`resolve_target` 的 `..`/绝对路径/分隔符拒绝；`run_fs` 调用后 `reload_tree` 被调用。
- `helix-term/tests/test/filetree.rs`：rename/remove 后树刷新；无面板 `:filetree-find` 不 panic。

---

### Batch 2 — 功能失效（P1 #6–#16）

#### 2.1 picker-ui

文件：`plugins/picker-ui/plugin.js`

- `files_sync()` → `sync_fallback()`，promise 尾部补 `.catch`。
- 文件源 load 时过滤 `is_dir`。
- `pick` 命令改读 `helix.command_args()`；同时注册 `pick-files` / `pick-buffers` 两个薄命令，供 dashboard 调用。
- `close_picker` 只调 `helix.close_popup(id)`；`onUnload` 里 drop fuzzy 会话。
- `to_abs` 改用 `helix.path_join` / 检测盘符。
- `open_popup` 传 `scope: SCOPE`。
- 未命中的 `Ctrl/Alt` 组合键不追加到 query。
- 加载时捕获 cwd + request token，回调比对。

#### 2.2 arsenal

文件：`plugins/arsenal/plugin.js`（+ 可能的 `helix-js` server API）

- 删除 `silent_update_check` 与 `op:"check"`；更新提示改用行数据 `upgradable`。
- `handle_action_key` 全链路以 `ctx.value` 为目标；`visible(query)`、`batch_run` 的可见集合都带 query。
- `d/L`：
  - 首选：核心补 `helix.server.doctor(name)` / `helix.server.log(name, lines)`（见 §4）；
  - 退路：`try/catch` + `echo`，不再静默。
- `begin_task` try/catch 回滚 `S.busy`；完成条件统一 `done+fail+canceled`（并核对协议）。
- 版本列表：补 `server.versions` 或删除死路径；若保留，重开 popup 前先关旧 id。
- 版本输入改用 `helix.dialog.prompt`。
- 宽度改用 `helix.text.width/truncate/pad`。

#### 2.3 statusline

文件：`plugins/statusline/plugin.js`

- git 改 argv：`helix.run_async(["git","-C",dir,"branch","--show-current"])`。
- `dirname` 改 `helix.path_parent`。
- 增加请求 token，丢弃过期结果；监听 `cwd-change`。

#### 2.4 terminal

文件：`plugins/terminal/plugin.js`

- `open_terminal` 传 `onExit` 清 `floatId`。
- 增加 `onUnload`：关闭本插件打开的终端叶子。
- `lastId` 真正用于“最近终端”；`term_list()` 结果稳定排序。
- `shell()` 不再把权限/引擎错误伪装成“没有 shell”。

#### 2.5 dashboard

文件：`plugins/dashboard/plugin.js`

- `try_command` 用 `try/catch` 包住 `helix.run_command`，失败 `echo`。
- `f` → `pick-files`，`r` → `pick-buffers`（picker-ui 提供）。
- `m` → `arsenal`，未加载时提示。
- `c` → 新增 `helix.config_dir()`（§4）或改调存在的命令。

---

### Batch 3 — 生命周期与竞态（P1 #17–#18 + 关键 P2）

#### 3.1 dapui

文件：`plugins/dapui/plugin.js`

- 增加 `onUnload`：
  - `clear_readonly()`；
  - `restore_perspective()`；
  - `clear_decorations()`；
  - 清 `AUTO/SKIP/T.ctx`。
- `T.epoch`：`load_roots` 启动时递增；`continued/terminated` 递增；所有异步回调先校验 `epoch` 与 `session.id`。
- `B.scroll` 初始化 0；滚动计算用 `Number.isFinite` 兜底。
- `AUTO` 在手动关闭/`onClose` 时清除。
- `dap-output` 按 `payload.id` 分会话缓冲（可放 Batch 4，但建议同批做，避免多会话串流）。
- 删除 `process: true`（已无 spawn），同步注释。

测试：
- `plugins/dapui/tests/dapui.test.js`：deferred `stack_frames`，在 `continued` 后 resolve；`onUnload` 调用断言；`B.scroll`。
- `helix-term/tests/test/plugin_dapui.rs`：卸载后只读/布局恢复。

#### 3.2 filetree 面板 dispose

- 抽出 `dispose_panel(panel)`：`drop_flat` + `save_state`；
- `close_panel`、`onClose`、`onUnload` 共用。

#### 3.3 其余资源回收

- `picker-ui`：close/unload 时 `fuzzy.drop`。
- `pane-open` / `plugin-manager`：`onUnload` 恢复被 monkey-patch 的原值（核心若无 owner 机制）。
- `icons`：`:config-reload` / unload 时重新 apply 或恢复默认。
- `arsenal`：`onUnload` 关弹层、清 busy；核心释放 `server.task` 回调（§4）。

---

### Batch 4 — 热路径与架构债（P2，可拆多次）

1. **which-key**：一次 render 只取一次 cfg；frecency 按帧/秒缓存；scope 段缓存；`show_scope_keys` 入 schema。
2. **filetree**：
   - 行缓存按 `{tree_version, mode, query, filter, hidden, git_version}`；
   - `read_dir` 异步/分批 + generation；
   - `rg` 加 150–250ms 防抖；
   - 过滤视图统一 `rows_for_view` 定位；
   - git 用 `rev-parse --show-toplevel`；
   - `HELP_SCOPE` 改名 `filetree.help`；
   - `H` 切换重置 `eager_done`。
3. **tabbar**：每次 render 读 config；`helix.text.width`；每叶子只取一次组件状态。
4. **statusline**：按 path 缓存图标；`helix.icons` 访问统一 try/catch。
5. **dapui**：底部面板加 scope；装饰按 `prev_source` 清理；断点标记按 dirty/批量。
6. **arsenal**：动作键改 `keymap.scope`；`dialog.panel` 宽度/修饰键问题反馈核心。
7. **plugin-manager**：git 操作改 `run_async`；`copy_file` 二进制原语；`doctor` 检查 manifest 与 keymap command。
8. **测试补齐**：每插件至少补 unload/reload、异步迟到、路径越界、配置热重载。

---

## 4. 需要的核心小改动（单独评审）

| 改动 | 用途 | 风险 |
|---|---|---|
| `:layout` typed command + `layout_save/load/list/delete` 公开包装 | Batch 0.0：命令回核心，删插件 | 低；历史实现可复用（`c6f123299`） |
| `pane.open` 收进核心（`layout_api` 薄包装） | Batch 0.1 选 A，删插件但保留 API | 低 |
| `remove_plugin_file_in` / `write_plugin_file_in` 拒绝 `Component::CurDir`、要求 `Normal` 段 | 堵 `.` 删根 | 低；只收紧校验 |
| `helix.config_dir()` | dashboard / layout 不再硬编码 | 低 |
| `helix.has_command(name)`（可选） | dashboard 判断插件是否加载 | 低 |
| `:plugin` fallback 提示（`plugin-manager` 未加载时） | 避免“未知命令” | 低 |
| `helix.server.doctor(name)` / `helix.server.log(name, lines)` | arsenal 的 `d/L` 真正可用；需队列化 typed 命令 | 中；跨 crate 接口 |
| owner 租约：readonly / perspective / 装饰 / fuzzy / `server.task` 回调 / namespace patch | 让 unload 自动回滚，减少每插件手写 `onUnload` | 中高；建议单独设计 |
| 启动扫描 `plugin.json` 并注册 lazy 桩 | 去掉 init 与 manifest 双份声明 | 中 |

> 前 3 批只依赖前两项（`:layout` 回核心、`pane.open` 收核心）与校验收紧、`config_dir`；其余可并行设计。

---

## 5. 测试矩阵

| 层 | 命令 |
|---|---|
| Rust 单元 | `cargo test -p helix-js --lib` |
| 插件管理器 | `cargo test -p helix-term --features integration --test integration plugin_manager` |
| 重载/生命周期 | `cargo test -p helix-term --features integration --test integration plugin_reload` |
| filetree | `cargo test -p helix-term --features integration --test integration filetree` |
| dapui | `cargo test -p helix-term --features integration --test integration plugin_dapui` |
| terminal | `cargo test -p helix-term --features integration --test integration plugin_terminal_hooks` |
| node（按插件） | `node --test plugins/filetree/tests/filetree.test.js` 等（node ≥ 24 必须指到文件） |
| 静态检查 | `cargo fmt --check` · `git diff --check` · `node --check plugins/<name>/plugin.js` |
| API 面 | `cargo xtask api-check`（若新增核心 API） |

---

## 6. 提交策略

| 提交 | 内容 |
|---|---|
| `refactor(layout): :layout 回到核心，删除插件` | Batch 0.0 + 核心包装与测试 |
| `refactor(plugins): 裁剪 pane-open/tabbar，更新插件清单` | Batch 0.1 / 0.2 / 0.5 + 文档与 api-check |
| `refactor(icons): 把 nerd_font 与图标 setter 收进核心，删除薄壳` | Batch 0.3（依赖核心改动，单独提交） |
| `fix(plugin-manager): 拒绝 . 名并保证 git 安装写 manifest` | Batch 1.1 + 核心校验 |
| `fix(filetree): 修复 run_fs 与路径越界` | Batch 1.2 |
| `fix(picker-ui): 修复源加载/参数/关闭` | Batch 2.1 |
| `fix(arsenal): 修复更新检查与查询态动作` | Batch 2.2 |
| `fix(statusline,terminal,dashboard): 跨平台与加载失败` | Batch 2.3–2.5 |
| `fix(dapui): onUnload 与异步代次校验` | Batch 3.1 |
| `fix(plugins): 统一面板资源回收` | Batch 3.2–3.3 |
| `perf(plugins): 热路径缓存与键位作用域` | Batch 4（可拆多个） |

---

## 7. 风险与回滚

- **plugin-manager 删除收紧**可能影响已有用户 manifest：先只拒绝 `.`/越界，不改变合法路径行为；失败时保留 manifest。
- **`layout` 回核心**逆转一次“功能搬进插件”的迁移：只搬命令壳，`helix.layout.*` JS API 不变；风险低，但文档要写清这是有意的例外（纯 CRUD，无策略）。
- **`pane.open` 收核心**保持 API 形状，避免破坏 d.ts/README 的承诺。
- **filetree 路径校验**会拒绝以前能用的 `../x`；这是有意的，文档需说明“文件操作只在面板根内”。
- **dapui onUnload** 的恢复动作可能与用户手动布局冲突：只在“本插件改过”时恢复（现有 `RO.applied/PERSP.saved` 已记录）。
- **核心 owner 租约**是较大改动，放在最后；前 3 批不依赖。
- 每批单独提交，出问题可单独 revert。

---

## 8. 验收清单

- [ ] 18 条 P1 全部有对应回归测试
- [ ] Batch 0：`:layout` / `:pane.open` 在插件删除后仍可用；插件清单与实际 `init.js` 一致
- [ ] `cargo test -p helix-js --lib` 全绿
- [ ] `plugin_manager` / `plugin_reload` / `filetree` / `plugin_dapui` / `plugin_terminal_hooks` 全绿
- [ ] 相关 node 测试全绿
- [ ] `cargo fmt --check`、`git diff --check` 干净
- [ ] 运行时副本已同步（`install-plugins` + `sync_runtime.sh`）
- [ ] 更新 `docs/plugin-api.md` / 相关插件的权限与失败语义说明（仅在有 API 变化时）
