# Server Manager(`:server`)——LSP/DAP/linter/formatter 统一管理

受管工具管理：一份配方清单 + 纯解析器 + 计划/原子执行器 + 会话级 `ServerService`。
核心逻辑在 `helix-servers` crate；`helix-term` 负责命令、后台 actor、投影与 health/lint 接线。
安装/卸载只写受管目录，用户的 `languages.toml` 始终手写；运行时挂接由解析结果投影到语言配置。

## 命令族

```
:server list                    # 全部配方 + 安装状态
:server search <kw>             # 按名称/语言过滤
:server install <name> [ver]    # 计划 + 校验 + 原子安装
:server update [name]           # 无 name = 更新全部受管
:server remove <name>           # 只删除归属记录内文件与链接
:server unmanage <name>         # 停用/恢复某工具的自动挂接（ignored.txt）
:server status                  # 受管/本机统计、挂接数量、ignored 名单
:server plan <op> <name>        # 只展示 install/update/remove 计划，不改磁盘
:server doctor [name]           # 自检：可执行、工具链、是否被语言引用
:server log [name] [n]          # 查看日志尾部
:server sync [check] [prune]    # 按项目清单 .helix/servers.toml 对齐
:server trust / :server untrust # 信任/取消信任当前项目清单
```

`:server` 无参打开 `arsenal` 浮层市场窗（插件未加载时返回明确错误，无原生 picker 回退）。
Mason registry 转换不再由核心命令提供；核心不再内嵌 Mason 快照。

JS API:`helix.server.list/search/install/update/remove/status`(经 `UiRequest::ServerOp`,
结果显示在状态栏)与 `helix.server.rows(cb)` / `helix.server.task(items, cb)`。
行对象类型是 `helix_protocol::ui::HelixServersSnapshot`（含 `availability` 状态、
version、source、installed/local/upgradable/needs_version/requires/missing_requires 等）；
JS 行对象新增 `availability`（`managed` / `local` / `missing` / `blocked:<reason>`）。

## 状态与安全门禁

- **未校验配方默认阻断**：Archive 配方有下载源但 `sha256` 为空时标为 `unverified`；
  `plan_install` 标阻断、`apply` 在任何下载/写盘前拒绝，除非配置
  `[server-manager] allow-unverified = true`。
- **归属记录**：每次安装写 `<managed>/.meta/<name>.json`（版本、来源、sha256、
  相对受管根的归属文件列表）。`remove` 只删记录内文件与 `bin/` 链接，不递归删除
  未记录内容；缺记录的受管目录拒绝删除（未归属安装）。
- **原子替换与回滚**：下载到临时归档 → 校验 → 解压到临时目录 → 旧目录改名备份 →
  新目录就位 → 更新链接与归属记录；任一步失败回滚到应用前状态。
- **单一 actor**：写操作经 `ServerService` 后台 actor 串行执行并刷新快照/revision；
  不再有全局 `OP_LOCK`，也不再在主线程同步下载。
- **项目清单信任**：`.helix/servers.toml` 只允许 `server` 数组与 `[version]` 表，
  只引用已有配方名；首次 `:server sync` 前必须 `:server trust`（记录规范化项目路径
  + 清单内容 sha256 到 `<data>/helix/trusted-projects.toml`）。未信任或清单内容变化时
  `sync` 只打印计划并跳过 `apply`（不下载）。`[server-manager]` 的 legacy
  `config.toml` 段与 `SM_*` 环境变量不再作为生产配置入口。

## 并发写互斥

所有写操作（`:server install/update/remove/sync`、`unmanage` 与后台 `helix.server.task`
worker）都经 `ServerService` 的单一后台 actor 串行执行；不再有跨线程共享的全局写锁。

## 本地已装识别(local)

注册表配方按 `bin-name` 在 PATH 中探测（排除受管 `bin/` 目录自身）：已存在则标
**本机已有(local)**，三态显示（✓ 受管 / ⊙ 本机 / - 未装）：

- `server install <name>`:本机已有 → 提示"本地已可用"，不下载；受管已装 → 提示走 update。
- `server update`:只升级受管安装；local 报"不走 server manager 升级"。
- `server remove`:只卸载受管；local 报错并提示用 `unmanage`。
- 默认不自动挂接 local 工具；`[server-manager] attach-local = true` 时才把 PATH 里
  已有的配方接上。
- `server unmanage <name>`:把该工具（local 或受管）加入停用名单（`<managed>/ignored.txt`），
  解析后不再挂接；再跑一次恢复。

## 用户配方文件

用户入口是 `~/.config/helix/server-manager-recipes.toml`（仓库
`contrib/server-manager-recipes.toml` 可复制起步）。文件顶层是 `[server-manager]`：
设置写这里，配方写 `[server-manager.registry.<name>]`。同名覆盖内置；文件在每次
操作前重读，改完即生效。优先级只有 用户 recipes > 内置数据文件。

`contrib/server-manager-recipes.toml` 中 32 条自定义配方有 14 条 archive 条目缺
`sha256`（sourcekit-lsp、metals、haskell-language-server、ocamllsp、erlang_ls、
elixir-ls、languageserver-r、julia-lsp、nimlsp、clojure-lsp、texlab、
powershell-editor-services、terraform-ls、perl-language-server），在默认门禁下
需要补校验值或显式 `allow-unverified = true` 才可安装。

```toml
# ~/.config/helix/server-manager-recipes.toml

[server-manager]
mirror = ""              # https 下载前缀改写；file:// 与本地路径原样
attach-local = false     # true = 把 PATH 里已有的工具也自动挂接
allow-unverified = false # true = 允许安装缺 sha256 的 Archive 配方（显示警告）

[server-manager.registry.rust-analyzer]
url = "https://github.com/rust-lang/rust-analyzer/releases/download/{version}/rust-analyzer-{triple}.gz"
sha256 = ""              # 空 = 未校验（需 allow-unverified 才可安装）
strip = 0
bin = "rust-analyzer"
bin-name = "rust-analyzer"
version = "2024-09-16"
kind = "lsp"             # lsp | dap | linter | formatter(默认 lsp)
languages = ["rust"]     # 挂接的语言
install-hint = "apt install clang-format"   # 无法直接下载时的外部安装提示
```

### 多 formatter / DAP / linter 怎么选

- **formatter / DAP**：按 `[server-manager.prefer.<lang>]` → 配方顺序选一个；
  显式 prefer 的工具没装时该槽位留空，不静默换成别的。
- **linter**：`:lint` 默认跑该语言全部已装 linter；`prefer.linters` 可设白名单，
  `:lint <name>` 仍可单跑指定配方。

```toml
[server-manager.prefer.python]
formatter = "ruff-format"
dap = "debugpy"
linters = ["ruff", "mypy"]
```

## 目录布局

- 受管根目录：data dir 下的 `helix/managed/`（Linux 默认 `~/.local/share/helix/managed/`）
  - `<name>/` 安装产物；`.meta/<name>.json` 归属记录；`bin/<bin_name>` 可执行链接；
    `ignored.txt` 停用挂接名单。
  - 旧版生成的 `managed/languages.toml` 不再读取，启动时改名为 `.bak.<时间戳>`。
- 用户的 `languages.toml` 只存手写内容，安装/卸载从不改写；运行时挂接由
  `helix-servers::resolve` 结果经 `server_projection` 投影进 `Configuration`。

## health / lint 联动

`hx --health` 与 `:lint` 读取同一份 `EffectiveTools`：受管工具显示 ✓；语言 server
缺失且注册表有可装配方时，health 附一行 `✘ 可经 server manager 安装:server install <name>`。
