> **已废弃(2026-09-11)**:`plugins/features/server-manager/index.js` 已**删除**。
> 功能由浮层市场窗 **arsenal**(`:arsenal`)取代。
> 本文档保留作**后端**说明 —— 注册表(`[server-manager.registry.*]`)与安装/更新/版本
> 求解这套后端**仍在使用**,arsenal 复用的就是它(相关测试仍在 `server_manager/mod.rs`)。

# Server Manager(`:server`)——LSP/DAP/linter/formatter 统一管理

> 实现计划:docs/superpowers/plans/2026-09-05-server-manager.md
> 设计规格:docs/superpowers/specs/2026-09-05-server-manager-design.md

mason 式工具管理器:统一注册表 + 下载安装/升级/卸载(mirror 支持 + sha256 校验)+
自动把受管 LSP/DAP 接进 `managed/languages.toml`(生成层),开箱即用。
用户的 `languages.toml` 不再被安装/卸载改写。

## 命令族

```
:server list                    # 全部配方 + 安装状态
:server search <kw>             # 按名称/语言过滤
:server panel                   # 原生 picker 面板(输入即过滤;Enter=install/update)
:server-manager                 # JS rail 面板(:server-manager 插件;j/k Enter x r q)
:server install <name> [version]
:server update [name]           # 无 name = 更新全部已装
:server remove <name>
:server unmanage <name>         # 停用/恢复某"本地已有"工具的自动挂接(toggle)
:server status                  # 受管/本机已有统计/版本/生成语言挂接路径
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

> managed/ 与生成语言挂接的**写流共用一把锁**(`server_manager::OP_LOCK`),任意两个
> 不会交错:后台 `helix.server.task` worker 批次(`commands/server_tasks.rs::run_batch` 整批
> 持锁)与主线程 `:server install/update/remove/unmanage` 写臂、`:server panel` Enter
> 分支(各含整 op 与 rewrite)。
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

- `server install <name>`:本机已有 → 提示"本地已可用",**不下载**直接使用;
  受管已装 → 提示用 update;缺失才真正下载安装。
- `server update`:只升级受管安装;local 报"不走 server manager 升级"。
- `server remove`:只卸载受管;local 报错并提示用 `unmanage`。
- 生成语言挂接重建会把 local server 也挂接(写实际 PATH 绝对路径),
  环境变量 `SM_PATH` 可覆写探测路径列表(空 = 禁用;测试用)。
- `server unmanage <name>`:把该 local 加入停用名单(`<managed>/ignored.txt`),
  重建后不再挂接;再跑一次恢复。用户语言已在标记外自定义时本就跳过挂接。

## 独立配方文件(50+ 语言)

数据与代码解耦:把仓库 `contrib/server-manager-recipes.toml` 复制到
`~/.config/helix/server-manager-recipes.toml`(测试/开发可用 `SM_SERVER_RECIPES` 覆写),
`:server`/arsenal 自动加载其配方(结构同 config.toml 的 `[server-manager.registry.<name>]`,
同名覆盖内置/config,不重复;文件在每次 server 操作前重读,改完即生效)。

文件含 44 条配方、连同内置共覆盖 **52 种语言**(ts/js/tsx/jsx/bash/json(c)/css/scss/less/
html/yaml/toml/dockerfile/sql/graphql/vue/svelte/elm/php/astro/prisma/ruby/cmake/fortran/
fsharp/c-sharp/go/rust/python/c/cpp 等 + java/kotlin/swift/scala/dart/zig/haskell/ocaml/
erlang/elixir/lua/r/julia/nim/clojure/latex/powershell/hcl/markdown/perl):

- `cmd = "npm|pip3|gem|dotnet"` + args:包管理器 Tool,一键可装(需对应运行时 node/python/
  ruby/dotnet + 网络/镜像;产物落 `managed/<name>/bin`,自动更新生成语言挂接)。
- `url = ""`:说明型占位(需官方安装器/平台资产),列表显示 no source,`description` 给安装引导。

增删配方 = 编辑该文件追加/删除一段,零重编译。

## 目录布局

- 受管根目录：data dir 下的 `helix/managed/`（Linux 默认
  `~/.local/share/helix/managed/`）
  - `<name>/` 安装产物;`bin/<name>` 可执行软链(把 `<managed>/bin` 加入 PATH
    后终端里也能直接用)
  - `languages.toml`：server-manager 生成的受管语言挂接，loader 在用户
    `languages.toml` 之后合并
  - 测试可用环境变量 `SM_MANAGED_DIR` 覆写根目录、`SM_LANGS_TOML` 覆写
    用户 languages.toml 路径(勿在生产使用)
- 用户的 `languages.toml`：只存手写内容，安装/卸载**不再改写**。旧版本留下的
  `# >>> helix-managed` … `# <<< helix-managed` 标记段会在下一次 install/update/
  remove 时迁移移除，生成内容转到 `managed/languages.toml`。
  **语言已被你自定义时,管理器不生成该语言条目**(避免覆盖),只提示手动挂接
  `language-servers`/`debugger`。

## 配置(config.toml)

> server-manager 的 `[server-manager]` 段**独立从 `config.toml` 读取**，不受 `init.js` 配置入口接管；
> 也可以改用 `~/.config/helix/server-manager-recipes.toml`。

```toml
[server-manager]
mirror = ""   # https 下载前缀改写(如 https://ghproxy.com/);file:// 与本地路径原样

# url_template 支持占位:{version}(由配方 version/install 参数提供)、{os}/{arch}、
# {triple}(rust 常用 target,见 rust_triple());单文件 .gz release 直接解码安装

# 用户扩展配方(v1:archive 类;url 含 {version} 时必填 version)
[server-manager.registry.rust-analyzer]
url = "https://github.com/rust-lang/rust-analyzer/releases/download/{version}/rust-analyzer-x86_64-unknown-linux-gnu.gz"
sha256 = ""       # 空 = 跳过校验(下载仍可用;建议填以保障完整性)
strip = 1         # 解压剥离的顶层目录数
bin = "rust-analyzer"        # 解压后相对可执行路径(相对解压根)
bin-name = "rust-analyzer"   # managed/bin 下的链接名(默认 = 配方名)
version = "2024-09-16"       # install/update 使用的版本
kind = "lsp"      # lsp | dap | linter | formatter(默认 lsp;dap 生成 [[language]] debugger)
languages = ["rust"]   # 挂接的语言(生成 [[language]] 条目引用)
```

安装/卸载自动重写 `managed/languages.toml` 生成层;**重启编辑器后新 LSP/DAP 生效**
(运行时语言配置在启动时加载)。已装再 `install` 会报错提示改走 `update`;
`remove` 正在使用的 server 只删配置,不杀进程,重启后不再启动。

内置注册表(数据文件 `runtime/server-manager-builtin.toml`,可放
`config_dir/runtime/server-manager-builtin.toml` 整体覆盖;条目:
rust-analyzer/gopls/pyright/clangd/debugpy/black/prettier):
**rust-analyzer** 已带真实源模板(`{triple}` 自动展开,version 由 config version
或 `install <name> <version>` 给;sha256 空 = 跳过校验);其余为**惰性占位**
(install 报"下载源未配置")——真实 URL 是 OS 相关数据,经
`[server-manager.registry.<name>]` 提供(镜像场景本就该配自己的源/校验)。

## health 联动

`hx --health` 的语言行若检测到"语言 server 缺失且注册表有可装配方(未装)",
会附一行 `✘ 可经 server manager 安装:server install <name>`。
