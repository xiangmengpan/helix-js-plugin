> **前端已删除(2026-09-11)**:`plugins/features/server-manager/index.js` 已移除，
> 功能由浮层市场窗 **arsenal**(`:arsenal`)取代。
> 本文档保留作**后端**说明 —— 注册表(`[server-manager.registry.*]`)、安装/更新/版本
> 求解与运行时语言挂接**仍在使用**,arsenal 复用的就是它。

# Server Manager(`:server`)——LSP/DAP/linter/formatter 统一管理

> 实现计划:docs/superpowers/plans/2026-09-05-server-manager.md
> 设计规格:docs/superpowers/specs/2026-09-05-server-manager-design.md

mason 式工具管理器:统一注册表 + 下载安装/升级/卸载(mirror 支持 + sha256 校验)+
把受管工具（可选含 PATH 里已有的 local）**运行时挂接**进语言配置(方案 B;不再生成 `managed/languages.toml`)。
装完/卸载后当前会话即时生效；用户的 `languages.toml` 始终是手写配置。

## 命令族

```
:server list                    # 全部配方 + 安装状态
:server search <kw>             # 按名称/语言过滤
:server panel                   # 原生 picker 面板(输入即过滤;Enter=install/update)
:server install <name> [version]
:server update [name]           # 无 name = 更新全部已装
:server remove <name>
:server unmanage <name>         # 停用/恢复某"本地已有"工具的自动挂接(toggle)
:server status                  # 受管/本机已有统计/版本/运行时挂接数量
:server registry update [src]   # Mason registry → 本地生成配方（显式联网）
:server registry check [src]    # 只报告，不写文件
:server registry status         # 生成文件/条数/来源/时间
:server registry clear          # 删除生成文件
```

JS API:`helix.server.list/search/install/update/remove/status`(经
`UiRequest::ServerOp`,单向,结果显示在状态栏)+ `helix.server.rows(cb)`——
term→JS 行数据回传(面板渲染用;一次性回调)。行对象含
name/kind/languages/installed/local/version/installable/description/homepage/
upgradable/bin/source/needs_version(完整说明见 arsenal 文档)。

## arsenal 界面(浮层市场窗)

> `:server` 的数据/动作在 [arsenal.md](arsenal.md) 有浮层市场窗实现(搜索/分类/标记批量/
> 版本输入/行与批量进度/信息弹窗),取代 `:server panel` 与 `:server-manager` rail 面板。
> 内置配方 M5 起带中文 description + 官方 homepage,arsenal 行/信息弹窗直接展示。

## 并发写互斥

> managed/ 的**写流共用一把锁**(`server_manager::OP_LOCK`),任意两个
> 不会交错:后台 `helix.server.task` worker 批次(`commands/server_tasks.rs::run_batch` 整批
> 持锁)与主线程 `:server install/update/remove/unmanage` 写臂、`:server panel` Enter
> 分支(各含整 op)。
> 锁防坏但不防等:后台任务下载中(分钟级)主线程同步写命令会阻塞到其结束——**后台任务
> 进行中建议等完成后再用 :server 写命令**。

- 打开:`init.js` 里 `helix.load("features/arsenal/index.js")`,`:arsenal` 切换浮层市场窗。
- 安装/升级/卸载仍走本页命令族底层(`helix.server.task`,worker 串行 + 进度事件);
  版本输入弹窗只在配方下载源含 `{version}` 占位且未固定 version(如内置 rust-analyzer)时出现。
- `description`/`homepage` 亦可用于 config 扩展配方(展示字段,可选):

```toml
[server-manager.registry.my-ls]
url = "…"
description = "我的语言服务器"   # arsenal 行描述列/信息弹窗显示
homepage = "https://example.com"
```

## 本地已装识别(local)

注册表配方按 `bin-name` 在 PATH 中探测(排除受管 bin 目录自身):已存在则标记
**本机已有(local)**,三态显示(✓ 受管 / ⊙ 本机 / - 未装):

- `server install <name>`:本机已有 → 提示"本地已可用",**不下载**;
  受管已装 → 提示用 update;缺失才真正下载安装。
  （内置 `languages.toml` 已引用的裸命令仍可直接用；未被引用的 local 工具是否
  自动挂接取决于 `attach-local`。）
- `server update`:只升级受管安装;local 报"不走 server manager 升级"。
- `server remove`:只卸载受管;local 报错并提示用 `unmanage`。
- 默认**不自动挂接** local 工具（避免 PATH 里恰好有 black/prettier 就静默改变 `:format`）。
  `[server-manager] attach-local = true` 时才会把 PATH 里已有的配方接上（command 用绝对路径）；
  `SM_PATH` 可覆写探测路径列表（空 = 禁用；测试用）。
- `server unmanage <name>`:把该工具（local 或受管）加入停用名单(`<managed>/ignored.txt`),
  reconcile 后不再挂接;再跑一次恢复。`remove` 才是卸载受管项。

## 用户配方文件（唯一入口，50+ 语言）

把仓库 `contrib/server-manager-recipes.toml` 复制到
`~/.config/helix/server-manager-recipes.toml`（测试/开发可用 `SM_SERVER_RECIPES` 覆写）。
文件顶层是 `[server-manager]`：设置写这里，配方写 `[server-manager.registry.<name>]`。
同名覆盖内置与 `config.toml`（legacy），不重复；文件在每次 server 操作前重读，改完即生效。

文件含 44 条配方、连同内置共覆盖 **52 种语言**(ts/js/tsx/jsx/bash/json(c)/css/scss/less/
html/yaml/toml/dockerfile/sql/graphql/vue/svelte/elm/php/astro/prisma/ruby/cmake/fortran/
fsharp/c-sharp/go/rust/python/c/cpp 等 + java/kotlin/swift/scala/dart/zig/haskell/ocaml/
erlang/elixir/lua/r/julia/nim/clojure/latex/powershell/hcl/markdown/perl):

- `cmd = "npm|pip3|gem|dotnet"` + args:包管理器 Tool,一键可装(需对应运行时 node/python/
  ruby/dotnet + 网络/镜像;产物落 `managed/<name>/bin`,下次 reconcile 自动挂接)。
- `url = ""`:说明型占位(需官方安装器/平台资产),列表显示 no source,`description` 给安装引导。

增删配方 = 编辑该文件追加/删除一段,零重编译。

## 目录布局

- 受管根目录：data dir 下的 `helix/managed/`（Linux 默认
  `~/.local/share/helix/managed/`）
  - `<name>/` 安装产物;`bin/<name>` 可执行软链(把 `<managed>/bin` 加入 PATH
    后终端里也能直接用)
  - ~~`languages.toml`~~：方案 B 起**不再生成**；旧文件在启动时改名为
    `languages.toml.bak.<时间戳>`，挂接由注册表 + 已装状态重建。
  - 测试可用环境变量 `SM_MANAGED_DIR` 覆写根目录(勿在生产使用)
- 用户的 `languages.toml`：只存手写内容，安装/卸载**从不改写**。
  旧版本留下的 `# >>> helix-managed` … `# <<< helix-managed` 标记段不再读取；
  用户显式配置永远优先（同名 server 写了绝对路径/自定义 debugger/formatter 就不覆盖）。

## 配置：一个用户文件

server-manager 的用户入口只有 **`~/.config/helix/server-manager-recipes.toml`**：
设置（`mirror` / `attach-local`）与配方都写在这里。**没有 `config.toml` 也能完整使用**。

```toml
# ~/.config/helix/server-manager-recipes.toml

[server-manager]
mirror = ""            # https 下载前缀改写(如 https://ghproxy.com/);file:// 与本地路径原样
attach-local = false   # true = 把 PATH 里已有的工具也自动挂接(默认只挂 managed/)

[server-manager.registry.rust-analyzer]
url = "https://github.com/rust-lang/rust-analyzer/releases/download/{version}/rust-analyzer-x86_64-unknown-linux-gnu.gz"
sha256 = ""       # 空 = 跳过校验(下载仍可用;建议填以保障完整性)
strip = 1         # 解压剥离的顶层目录数
bin = "rust-analyzer"        # 解压后相对可执行路径(相对解压根)
bin-name = "rust-analyzer"   # managed/bin 下的链接名(默认 = 配方名)
version = "2024-09-16"       # install/update 使用的版本
kind = "lsp"      # lsp | dap | linter | formatter(默认 lsp;dap 运行时补 debugger)
languages = ["rust"]   # 挂接的语言(运行时追加到该语言的 language-servers/debugger/formatter)
install-hint = "apt install clang-format"   # 外部安装配方必填(B 层)
```

### 多 formatter / DAP / linter 怎么选

一个语言可以有多条 formatter/DAP/linter 配方：

- **formatter / DAP**：Helix 配置只有单槽。按
  `用户 languages.toml` → `[server-manager.prefer.<lang>]` → 配方 `order` → 名字 选一个。
  显式 prefer 的工具没装时该槽位留空，不会静默换成别的。
- **linter**：`:lint` 默认跑该语言全部已装 linter；`prefer.linters` 可设白名单，
  `:lint <name>` 仍可单跑指定配方。

```toml
[server-manager.prefer.python]
formatter = "ruff-format"
dap = "debugpy"
linters = ["ruff", "mypy"]

[server-manager.prefer.rust]
formatter = "rustfmt"
linters = ["clippy"]
```

`install-hint` 只用于无法由 server-manager 直接下载的 B 层工具（VSIX、jar、系统包）。
`:server install <name>` 会直接显示这条命令，而不是报“下载源未配置”。

### 30 语言覆盖

内置配方以 **30 种主流语言**为验收矩阵（rust/c/cpp/zig、c-sharp、java/kotlin/scala、go、
python、javascript/typescript/tsx、dart/swift、php/ruby/perl、lua、elixir/erlang、haskell、
r/julia、bash、html/css/json/yaml/markdown）：

- 每种语言至少一条 formatter、一条 linter；
- 可执行语言至少一条 DAP 配方；HTML/CSS/JSON/YAML/Markdown 的 DAP 显式为 N/A；
- 不能直接下载的配方必须写 `install-hint`；
- 覆盖矩阵由 `server_manager::tests::covers_30_mainstream_languages` 守护。

`url_template` 支持 `{version}` / `{os}` / `{arch}` / `{triple}`；单文件 `.gz` release
直接解码安装。

优先级（同名覆盖）：**recipes 文件 > `config.toml` > 内置**。
`config.toml [server-manager]` 仍作为 legacy fallback 读取（不推荐；新配置请写 recipes 文件）。

安装/卸载后由 `Application::reconcile_language_overlays` **运行时**刷新语言配置：
新 LSP/DAP/formatter 立即生效，卸载会 `shutdown` 对应 client，不需要重启。
已装再 `install` 会报错提示改走 `update`；`remove` 只卸载受管项（`unmanage` 是停用挂接）。

内置注册表（`runtime/server-manager-builtin.toml`，编译进二进制；条目:
rust-analyzer/gopls/pyright/clangd/debugpy/black/prettier）：
**rust-analyzer** 已带真实源模板（`{triple}` 自动展开，version 由 recipes version
或 `install <name> <version>` 给；sha256 空 = 跳过校验）；其余为**惰性占位**
（install 报"下载源未配置"）——真实 URL 是 OS 相关数据，经 recipes 文件同名条目提供。
单条覆盖即可，不再支持用 `config_dir/runtime/server-manager-builtin.toml` 整文件覆盖。

## Mason registry（可选，显式更新）

`:server registry update` 把 [mason-registry](https://github.com/mason-org/mason-registry)
的 **LSP** 元数据转换成我们的 `[server-manager.registry.*]`，写到：

```text
~/.local/share/helix/server-manager-mason.toml
```

启动时**不联网**，只读这个生成文件；没有它就等于没有 Mason 配方。

```text
:server registry update            # 默认 GitHub 最新 registry
:server registry update <path>     # 离线：本地 registry.json / zip
:server registry check  [path]     # 只看报告，不写
:server registry status            # 路径 / 条数 / 来源 / sha256 / 生成时间
:server registry clear             # 删除生成文件
```

优先级：

```text
内置 curated < 编译期 Mason 快照 < 数据目录 Mason 更新层
  < config.toml（legacy）< server-manager-recipes.toml（用户）
```

仓库随版本编译了一份 `runtime/server-manager-mason.toml` 快照（当前 93 条 LSP），
新装用户离线也能看到 Mason 的 LSP。`:server registry update` 写到数据目录并覆盖快照；
`:server registry clear` 删除更新层、回退到编译快照。

限制（v1）：

- 只收 **LSP**；Mason 的 DAP/formatter/linter 元数据不全，不自动迁；
- 只收 zip / tar.gz / tar.xz / tar.zst / 单文件 gz / 裸二进制；
  7z、vsix、jar、phar 暂跳过；
- 语言显示名映射不到 Helix id 的跳过；
- 只补内置空缺 + `url = ""` 占位，不覆盖内置已有真实源的配方；
- 能模板化成 `{version}` 的配方支持 `:server update <name> <version>`；
  固定 URL 的配方升级需重新跑 `:server registry update`；
- 生成文件头记录来源、时间、`registry.json` 的 sha256；Mason registry 是 Apache-2.0。

## health 联动

`hx --health` 读取的语言配置同样叠加了 server-manager 的运行时挂接，
因此受管工具会显示 ✓；若语言 server 缺失且注册表有可装配方(未装)，会附一行
`✘ 可经 server manager 安装:server install <name>`。
