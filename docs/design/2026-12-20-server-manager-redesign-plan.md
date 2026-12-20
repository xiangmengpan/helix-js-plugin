# Server Manager 重设计计划

> **状态：** 计划待批准（2026-12-20）。方向性决策已收口在 §2，实现前不再开放讨论。
> **范围：** `helix-term/src/server_manager/*`、`helix-term/src/commands/server*.rs`、`helix-js` 的 `helix.server.*`、`helix-term/src/health.rs`、`helix-term/src/lint.rs`、`helix-term/src/application.rs` 中的旧挂接入口、`runtime/server-manager-*.toml`、`contrib/server-manager-recipes.toml`、`docs/server-manager.md`。
> **依据：** `docs/vision.md`、`docs/superpowers/plans/2026-12-14-helix-redesign-from-scratch.md` §2（P1–P6）、`docs/server-manager.md` 现状说明。
> **一句话：** 核心只做「解析 + 计划 + 原子应用」，工具来源与展示走 provider 和插件；状态归会话所有，不再有进程级全局表和静默改写。
> **Orchestration: single lane** — 所有阶段在主会话串行执行，不使用 task subagent，不交给用户 handoff。

---

## 1. 目标与非目标

### 目标

1. **核心是解析器与执行器，不是包市场。** 给定当前有效清单与环境快照，算出每个工具用哪个可执行文件、为什么选它、缺什么；安装只是同一份状态上的一个计划。
2. **单一事实来源，先计划后应用。** 用户清单一份 + 可选项目清单（需显式信任）；`plan` 输出将下载/替换/删除的条目及校验值，`apply` 才写磁盘。
3. **副作用离开主线程，状态归会话所有。** `ManagedState` 由 `Application` 持有；`--version` 探测、下载、解压交给单一后台执行者，结果带 revision 回灌；UI 只读快照。
4. **工具是带完整性约束的数据。** 下载项必须有 `sha256`；未经校验的配方只能显式 opt-in。参数是数组，不经 shell。安装原子替换，失败回滚，卸载只删自己记录的文件。
5. **挂接是显式投影。** 不静默改写 `Configuration`；有效解析结果由状态投影并在 `:server status` 与 `hx --health` 显示来源。
6. **可测试、无环境变量覆写。** 文件系统、PATH 探测、HTTP、时钟从边界注入；进程级 `OnceLock`/`static`/`SM_*` 环境变量从生产路径移除。

### 非目标

- 不做签名验证、供应链证明、自动更新器。
- 不恢复 `:server panel` 的原生 picker；界面由 `arsenal` 插件承担。
- 不保留 `config.toml [server-manager]` legacy 段与 `helix.server.*` 旧直接 API 的兼容层（仓库已有插件 v2 破坏性迁移先例，见 `docs/design/2026-12-19-plugin-system-redesign-design.md` §1）。
- 不在 v1 支持第三方语言写的 provider 进程；v1 只定义 Rust `ToolProvider` 与内置实现，外部 provider 走后续阶段。
- 不改 `languages.toml` 的用户手写语义、不改 LSP/DAP 协议层。

---

## 2. 已定决策

| # | 决策 | 理由 |
|---|---|---|
| **D1** | **新建独立 crate `helix-servers`**，承载清单、解析、计划、执行器、provider 接口与内置 provider；`helix-term` 只做接线（命令、actor、配置投影、health/lint）。 | 与 `helix-lsp`/`helix-dap`/`helix-vcs` 同层级；纯逻辑可脱离编辑器测试，对应 P5「可无头」。 |
| **D2** | **保留内置安装能力，但作为默认 `managed` provider 实现**，与 `local`（PATH 探测）provider 同接口、同计划结构。 | Helix「batteries included」要求开箱可用；同时「don't try to be everything」要求安装能力可替换、可不用。 |
| **D3** | **下载默认必须有 `sha256`。** 无校验值的配方标记为 `unverified`，默认不可安装；用户写 `allow-unverified = true` 或命令加显式参数才允许，并在状态与健康输出里显示警告。 | 现有文档写明 `sha256 = ""` 跳过校验（`docs/server-manager.md:125`），这是默认不安全路径。 |
| **D4** | **Mason 迁出核心。** 删除编译期快照 `runtime/server-manager-mason.toml`、数据目录更新层与 `:server registry update/check/status/clear` 命令族；转换逻辑改为离线 `xtask mason-registry` 生成配方文件，用户通过清单显式导入。 | `docs/server-manager.md:217-226` 的限制与六层优先级是主要复杂度来源；Mason 数据是可选供给，不属于核心。 |
| **D5** | **一次破坏性迁移，不做兼容层。** 删除 `config.toml [server-manager]` 段、`SM_*` 环境变量（测试改用注入）、`helix.server.*` 旧 API 与 `ServerRow`；新 API 在插件契约 v2 上以类型化快照提供，`arsenal` 同批迁移。 | 与插件 v2 迁移策略一致；保留双轨会让六层合并以另一种形式复活。 |
| **D6** | **配方 TOML 形状基本沿用**（`[server-manager]` 段 + `[server-manager.registry.<name>]`），只收紧字段语义（见 D3）并把用户入口收敛为一份 `server-manager-recipes.toml`；项目清单只允许引用已存在配方名与版本，不允许定义新配方或 URL。 | 避免重写 44 条现有配方；项目文件不可信，不能引入新下载源。 |
| **D7** | **挂接改为投影。** `Configuration` 不再被原地叠加改写；启动/reload 时从 `ManagedState` 计算 `EffectiveTools`，由 loader 合并进生效配置，并可通过 `:server status` 与 `--health` 输出来源。 | 消除「安装后改内存配置 + 每次 reload 重放」的隐式状态（`application.rs:402-418, 940-945`）。 |
| **D8** | **单一后台执行者。** 所有写操作（install/update/remove/sync）经一个串行 actor 执行并产出事件；删除 `OP_LOCK`、`with_download_progress` 全局钩子与「后台下载时主线程写命令阻塞」行为。 | `docs/server-manager.md:42-49` 自述的限制；P3 状态与副作用分离。 |

---

## 3. 现状证据

| 事实 | 位置 |
|---|---|
| 六层配方来源与优先级 | `docs/server-manager.md:173, 206-211` |
| 进程级全局：注册表缓存、PATH 目录缓存、锁、dirty 标志、进度钩子 | `registry.rs:296-330`、`install.rs:71-108`、`mod.rs:25-28`、`attach.rs:60-69`、`download.rs:147-153` |
| 主线程同步执行写命令会被后台下载阻塞 | `docs/server-manager.md:42-49` |
| 启动与 reload 时原地改写 `Configuration` | `application.rs:402-418, 940-945`、`attach.rs:1-100` |
| 注册表 `--version` 探测会 spawn 外部进程（已带 2s 超时+缓存兜底） | `mod.rs:60-79` |
| 空 `sha256` 跳过校验 | `docs/server-manager.md:125` |
| 项目清单仅能做名称/版本对齐，不能定义下载源 | `project.rs:1-9` |
| 测试通过 `SM_*` 环境变量 + 全局锁隔离 | `mod.rs:132-160`、`attach.rs:71-75` |

---

## 4. 目标结构

```text
helix-servers
  manifest.rs    用户清单 / 项目清单解析、配方 schema、未校验标记
  mason.rs       Mason registry → 配方转换（无编辑器依赖，xtask 与测试复用）
  state.rs       ManagedState：配方、已装记录（owned files）、忽略名单、探测快照
  resolve.rs     resolve(&ManagedState, &EnvSnapshot) -> EffectiveTools（纯函数）
  plan.rs        Plan { downloads, extract, replace, links, remove } + sha256 门禁
  executor.rs    apply(Plan, &mut Provider, &Fs, &Http) -> Result<Applied, ApplyError>（原子/回滚）
  provider.rs    trait ToolProvider { fn plan_install/update/remove }；内置 managed、local
  paths.rs       受管根布局与归属记录；不再依赖进程级环境变量

helix-term
  server_service.rs    Application 持有的 service：快照 + actor 句柄 + revision 事件
  commands/server.rs + commands/server/  薄命令层，全部经 service.plan/apply
  health.rs / lint.rs 读 service 投影，不再各自调用 server_manager 模块
  plugin 适配         契约 v2 host call，返回 helix-protocol 定义的类型化快照；arsenal 同批迁移
```

受管目录布局（保留兼容现有用户数据）：

```text
<data>/helix/managed/
  <name>/            安装产物
  .meta/<name>.json  归属文件清单、版本、来源、校验值、安装时间
  bin/<bin_name>     指向 <name>/ 内可执行文件的链接
  ignored.txt        停用挂接名单
```

---

## 5. 分阶段任务

> 每个阶段结束时工作区可构建、既有测试全绿（除非该阶段明确列出的旧测试被替换）。删除类改动放在新路径上线并被测试覆盖之后。

### 阶段 1：`helix-servers` 域模型与清单

**文件：** 新建 `helix-servers/`（`Cargo.toml`、`src/lib.rs`、`src/manifest.rs`、`src/state.rs`、`src/paths.rs`）、根 `Cargo.toml`。

- [x] 加入 workspace 成员 `helix-servers`，依赖集合固定为 `toml`、`serde`、`serde_json`、`anyhow`、`ureq`、`flate2`、`tar`、`zip`、`sha2`（后五项从 `helix-term/Cargo.toml:107-111` 迁入）；不依赖 `helix-term`/`helix-view`。
- [x] 记录警告基线：对改动前工作区运行 `cargo check --workspace 2>&1 | grep -c '^warning'`，把数值写进本计划阶段 1 记录，供阶段 6 对比（2026-12-20 基线：0）。
- [x] 定义类型：`ToolKind`（Lsp/Dap/Linter/Formatter）、`InstallSource`（Archive/Tool/InstallHint）、`ToolSpec`、`ArchiveAsset`、`ManagedRecord`、`IgnoredSet`、`Settings { mirror, attach_local, allow_unverified, prefer }`、`StateSnapshot`。
- [x] 清单加载：用户清单 `server-manager-recipes.toml`（唯一用户入口）+ 可选项目清单 `.helix/servers.toml`（**只允许**服务器名与版本钉，解析到已有配方；未知名字与任何 URL/命令字段报错）。
- [x] 收紧校验：Archive 配方有 URL 但 `sha256` 为空时标 `unverified`；`Tool` 配方保留 `cmd` + **数组**形式参数，不再接受 shell 字符串；`lint_cmd` 等既有 shell 串字段暂留但集中在一个类型里并标注为 shell。
- [x] 归属记录读写（`.meta/<name>.json`），受管根由显式参数传入，不读环境变量。

**验证：**
- 单测：清单优先级只剩 用户清单 > 内置数据文件，同名覆盖确定；项目清单含未知名/URL/命令时拒绝；legacy `config.toml` 段被忽略并有一次性警告；`unverified` 标记正确。
- `rg` 检查：`helix-servers` 内无 `env::var`、无 `OnceLock`/`static mut`、无 `Command`/shell 调用。

### 阶段 2：纯解析器 `resolve`

**文件：** `helix-servers/src/resolve.rs`、`src/state.rs`。

- [x] 定义 `EnvSnapshot { path_dirs, managed_root, platform(os, arch), probe: Map<Path, Option<String>> }`，由边界一次性采集。
- [x] `resolve(&StateSnapshot, &EnvSnapshot) -> EffectiveTools`：对每个工具输出 `Managed { path, version }` / `Local { path }` / `Missing { reason }` / `Blocked { reason: Unverified | MissingRequires | NoSource }`，以及每个语言选中的 lsp/dap/formatter/linter 与选择依据。
- [x] 保留现有选择规则：用户显式配置优先；`prefer.<lang>` 指定的工具未装时留空，不静默替换；linter 全量或白名单；`attach_local` 默认关闭。
- [x] `--version` 探测结果只来自 `EnvSnapshot.probe`，本模块不做任何 IO 或进程启动。

**验证：**
- 单测覆盖：managed/local/missing 三态、ignored 名单、prefer 缺失留空、attach_local 开关、unverified 阻止安装但已装工具仍可用。
- `rg` 检查：`resolve.rs` 无 `std::fs`/`std::process`/`std::net` 导入。

### 阶段 3：计划、门禁与原子执行器

**文件：** `helix-servers/src/plan.rs`、`src/executor.rs`、`src/provider.rs`、`src/archive.rs`（由现有 `archive.rs` 迁入）。

- [x] `plan_install/plan_update/plan_remove/plan_sync` 产出 `Plan`：每个步骤列出动作、目标路径、URL、期望/实际 `sha256`、替换的旧版本、将删除的归属文件。
- [x] 门禁：`ApplyOptions { allow_unverified, allow_project_changes }`；`unverified` 且未显式允许时 `apply` 在任何 IO 前返回 `Blocked`。
- [x] 执行器：下载到受管根内临时目录 → 校验 → 解压 → 写 `.meta` → 原子替换（同目录 rename，旧目录保留到成功后删除）→ 更新 `bin/` 链接；任一步失败回滚到应用前状态。
- [x] `remove` 只删除 `.meta` 记录的文件与链接；不存在记录时拒绝而非递归删除。
- [x] `ToolProvider` trait 与两个实现：`ManagedProvider`（Archive + Tool，执行器共享）、`LocalProvider`（只报告 PATH 命中，不提供 install）。
- [x] 保留 mirror URL 改写与 `{version}/{os}/{arch}/{triple}` 模板展开，逻辑从旧模块迁入并去掉环境变量读取。

**验证：**
- 单测 + 本地夹具：`file://` 假 release 安装成功；sha256 不匹配拒绝且磁盘无变化；无校验值配方在默认选项下被拒；解压/替换中途注入失败后旧版本仍可解析；`remove` 不触碰未记录文件；重复 `apply` 幂等。
- 注入假 HTTP 传输测试 mirror 前缀改写，不依赖真实网络。

### 阶段 4：会话级 service、后台 actor 与显式投影

**文件：** 新建 `helix-term/src/server_service.rs`；修改 `application.rs`、`lib.rs`、`health.rs`、`lint.rs`、`commands/typed.rs`、`commands/typed/server_ops/*`、`commands/server_tasks.rs`、`helix-term/tests/test/server_manager.rs`。

> 顺序约束：本阶段把旧命令调用点一起切到 `ServerService`，保证阶段结束时工作区可构建；旧模块 `server_manager/` 仍在，但只作为尚未删除的死代码，不再被生产路径调用。

- [x] `ServerService` 由 `Application` 持有：`snapshot() -> Arc<StateSnapshot>`、`plan(op) -> Plan`、`apply(plan, opts)` 提交给后台 actor、`subscribe/revision`；所有写操作串行，主线程只收发消息。
- [ ] 启动时采集一次 `EnvSnapshot`（PATH 目录一次 `read_dir`，版本探测排队异步，带 TTL）；探测结果到达后 bump revision 并通知 UI/health 刷新。
- [x] 删除 `attach.rs` 对 `Configuration` 的原地叠加；改为 loader 在合并配置时调用 `resolve` 投影（启动、`:config-reload`、`hx --health` 共用同一函数）。安装/卸载/停用后触发异步重算 + 事件，由现有 LSP/DAP 生命周期按新投影增删。
- [x] `commands/typed/server_ops/*` 与 `commands/server_tasks.rs` 全部改为调用 `ServerService`（`server_tasks` 的队列改为向 service 的 actor 提交请求并回传同一 `ServerTaskEvent` 形状，不保留 `op_lock`）。
- [x] `health.rs` / `lint.rs` 改读 `EffectiveTools`；health 缺失提示仍保留「可经 server manager 安装」一行。
- [x] 集成测试注入机制：`ServerService::for_test(managed_root, path_dirs)` 供测试 harness 在构造 `Application` 时传入；需要走 `hx` 子进程的用例改用测试专用配置路径参数，不再依赖进程级 `SM_*`；把 `helix-term/tests/test/server_manager.rs` 的夹具迁到该机制。
- [x] 删除停止规则：现有语言悬接/重载测试（`server_manager` 模块内 `attach::tests`、`helix-term/tests/test/server_manager.rs` 中挂接相关用例）未全绿前不得删除 `attach.rs`。

**验证：**
- 集成测试：reload 后解析结果与来源一致；安装本地夹具后当前会话立即看到可用工具，卸载后对应 client 被关闭；`--health` 输出含路径与来源（managed/local 配方名）。
- 并发测试：后台 apply 进行中主线程执行 `:server status` 与编辑命令不阻塞；两个写请求按顺序执行且不交错。

### 阶段 5：命令层、插件 API、`arsenal` 与旧入口删除

**文件：** `helix-term/src/commands/server.rs`、`helix-term/src/commands/server/`、`helix-protocol/src/ui.rs` 与 `helix-protocol/src/lib.rs`（`HelixServersSnapshot`、`HostCall` 变体与 schema）、`helix-term/src/plugin_protocol.rs`（请求解析与回传适配）、`helix-js`（删除 `server_rows.rs` 与 `helix.server.*`，桥接新快照）、`helix-js/src/tests/events_lsp.rs`、`helix-js/src/tests/plugin.rs`、`plugins/arsenal/`（`plugin.json`、`plugin.js`、`lib/model.js`、`tests/arsenal.test.js`）、`xtask/src/mason_registry.rs`。

- [ ] 命令收敛为 `helix-term/src/commands/server.rs` 分发 + `commands/server/` 子模块：`list`、`search <kw>`、`status`、`plan <op>`、`install/update/remove/unmanage`、`sync`；安装类命令打印计划摘要并要求确认（脚本/无头可用显式 `--yes`）。
- [x] 快照类型定在 `helix-protocol`：`HelixServersSnapshot`（含 availability、version、source、blocked reason、requires/missing_requires、upgradable、needs_version）并用 `schemars` 生成 schema；进度以带 `request_id` 的事件推送；同步更新 `helix-protocol/src/lib.rs` 的 `HostCall::ServerRowsResult` / `ServerTaskEvent` 与 `helix-term/src/plugin_protocol.rs` 的请求解析和回传。
- [ ] `arsenal` 迁移到 `plugins/arsenal/` 下的新快照与命令，删除旧 `helix.server.*`、`UiRequest::ServerOp` 与 `helix-js/src/server_rows.rs`；同步更新 `helix-js/src/tests/events_lsp.rs` 与 `helix-js/src/tests/plugin.rs` 对旧 API 的断言。
- [x] 删除 `:server panel` 命令、`runtime/server-manager-mason.toml`、`:server registry update/check/status/clear`；Mason 转换逻辑迁入 `helix-servers/src/mason.rs`（从 `helix-term/src/server_manager/mason.rs` 搬移，不重写第二份），`xtask mason-registry --input <registry.json|zip> --out <recipes.toml>` 只做参数解析与文件读写。
- [x] 删除 `helix-term/src/server_manager/` 全部旧模块与 `config.toml [server-manager]` legacy 读取；阶段结束前删除所有 `SM_*` 环境变量读取（含测试夹具），生产路径零读取。

**验证：**
- 集成测试：`arsenal` 与无头命令触发同一 `Plan` 并得到相同结果（同一夹具跑两遍状态一致）。
- `rg` 检查：`helix.server.` 旧 API、`UiRequest::ServerOp`、`ServerRowsResult`、`server_rows`、`helix-term/src/server_manager` 引用在 `helix-term`、`helix-js`、`helix-protocol` 无残留；`helix-term` 源码不含 `mason` 转换逻辑。
- `cargo test -p helix-js` 全绿。
- `xtask mason-registry` 对固定输入生成稳定输出，并有快照测试。

### 阶段 6：项目信任、迁移与文档

**文件：** `helix-servers/src/project.rs`（由 `helix-term/src/server_manager/project.rs` 迁入）、`docs/server-manager.md`、`docs/arsenal.md`、`contrib/server-manager-recipes.toml`。

- [x] 项目清单首次生效前要求用户显式信任：信任记录写入 `<data>/helix/trusted-projects.toml`，每项 = 规范化项目路径 + `.helix/servers.toml` 的内容 sha256；文件内容变化即失效。未信任时 `:server sync` 只打印计划不执行，且不发起任何下载。
- [x] 文档与迁移说明：旧 `config.toml` 段与 `SM_*` 已移除，`helix.server.*` 新 API 形状，Mason 改为 `xtask` 导入，无校验配方需 `allow-unverified`，项目清单信任流程。
- [x] `contrib/server-manager-recipes.toml` 逐条检查并标注哪些缺 `sha256`；能补的补，不能补的在文档列出。
- [x] 清理旧模块遗留的仅测试导出与 `SM_*` 夹具（旧模块目录已在阶段 5 删除）；`rg -n 'SM_|server_manager' helix-term/src helix-term/tests helix-js/src` 只剩新路径与迁移后的测试注入。

**验证：**
- 集成测试：未信任项目清单零网络请求、零磁盘写入；信任后同清单生成计划并可应用；改写清单文件后信任失效并再次阻断；取消信任后阻断。
- 全量：`cargo test -p helix-servers`、`cargo test -p helix-js`、`cargo test -p helix-term --lib`、`cargo test -p helix-term --test server_manager`（迁移后的集成用例）全绿；`cargo check --workspace 2>&1 | grep -c '^warning'` 不高于阶段 1 记录的基线，且 `helix-servers` 为零警告。

---

## 6. 文件清单

| 操作 | 路径 |
|---|---|
| 新建 | `helix-servers/`（`manifest.rs`、`mason.rs`、`state.rs`、`resolve.rs`、`plan.rs`、`executor.rs`、`provider.rs`、`archive.rs`、`paths.rs`） |
| 新建 | `helix-term/src/server_service.rs` |
| 新建 | `helix-term/src/commands/server.rs` 与 `helix-term/src/commands/server/` |
| 新建 | `xtask/src/mason_registry.rs`（调用 `helix-servers` 的 `mason` 模块） |
| 修改 | `Cargo.toml`、`helix-term/src/lib.rs`、`application.rs`、`health.rs`、`lint.rs`、`commands/typed.rs`、`commands/typed/server_ops/*`、`commands/server_tasks.rs` |
| 修改 | `helix-js`（类型/桥接，删除 `server_rows.rs`；`src/tests/events_lsp.rs`、`src/tests/plugin.rs`）、`helix-protocol/src/ui.rs` 与 `lib.rs`（`HelixServersSnapshot` + schema + `HostCall` 变体）、`helix-term/src/plugin_protocol.rs`、`plugins/arsenal/` 四个文件 |
| 删除 | `helix-term/src/server_manager/`（迁完后）、`runtime/server-manager-mason.toml`、旧 `helix.server.*`、`:server panel`、`:server registry *`、legacy `config.toml` 段支持 |
| 文档 | `docs/server-manager.md`、`docs/arsenal.md`、`contrib/server-manager-recipes.toml` |

---

## 7. 风险与应对

- **现有用户数据迁移：** `.meta/<name>.json` 不存在的受管目录视为「未知安装」，不自动删除也不自动挂接；`:server list` 标为 `untracked`，提供显式 `adopt` 计划。
- **`arsenal` 同批迁移范围大：** 先在新快照上提供只读列表与 install/update/remove 三个动作，批量进度沿用现有事件；其余信息弹窗在阶段 5 内完成，不拆成第二套 API。
- **挂接从改写改为投影可能影响 LSP 重启时机：** 复用现有 `reconcile_language_overlays` 的 diff 路径，仅替换其输入来源，并保留卸载时 shutdown client 的测试。停止规则见阶段 4：挂接/重载测试未全绿前不删除 `attach.rs`，先回退投影切换、保留适配层。
- **删除环境变量覆写影响测试：** 所有受管路径、PATH、探测结果经 `EnvSnapshot`/`StateSnapshot` 注入；集成测试用显式构造的 service，不设进程环境。

---

## 8. 验收（可证伪）

- [x] 核心路径无进程级可变全局（`helix-servers` 与 `server_service` 外无注册表缓存）；`rg 'SM_|OnceLock|static mut|OP_LOCK'` 在 `server_manager` 新路径为零（测试夹具除外）。
- [x] 任意下载在无 `sha256` 且未显式允许时在 IO 前被拒，有测试证明。
- [x] 未信任项目清单不触发网络或写盘，有测试证明。
- [ ] 后台 `apply` 进行中主线程无阻塞，有并发测试证明。
- [ ] 无头流程（未信任拒绝 → 信任 → `plan` → `apply` → `status` → `--health`）用本地夹具端到端通过，磁盘结果与计划一致。
- [ ] 旧入口（`config.toml` 段、`SM_*`、`helix.server.*`、`:server panel`、`:server registry *`、Mason 快照）全部删除，文档与实现一致。
