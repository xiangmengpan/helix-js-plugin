# Arsenal(`:arsenal`)——mason 式工具市场(浮层窗)

> 插件:`plugins/arsenal/plugin.js`(`safe_load("arsenal")` 后可用,`:arsenal` 打开)。
> 数据与动作和 [server-manager.md](server-manager.md) 同一套注册表(内置配方 +
> 用户 recipes 文件),后台执行走 `helix.server.task`(见
> [plugin-api.md](plugin-api.md))。

mason 式工具市场:自绘窗框浮层主窗(高度 70%,与 picker 一致,英文界面),页签式分类
(LSP/DAP/Linter/Formatter…)、`/` 模态搜索、标记批量、版本输入、行内/底栏实时
进度;安装/升级/卸载动作直接落到 server-manager 的受管目录，并在下一帧刷新运行时挂接，
`:arsenal` 即点即装。UI 改版规格:docs/superpowers/specs/2026-09-07-arsenal-ui-v2-design.md。

## 用法

```js
// init.js —— 加载插件后 :arsenal 打开市场窗
helix.load("arsenal"); // 裸名 → arsenal/plugin.js
```

- `:arsenal` 打开市场窗(核心 `dialog.panel` 的圆角浮层)。**高度固定为视口的
  70%**(与 picker 非预览态一致);宽度为 `min(110, 终端宽 - 8)`。
- 打开 arsenal 没有默认键位,只有 `:arsenal` 命令。
- 行布局(按**显示列宽**计算,CJK/全角双宽不越界):
  `留白 + 游标(2) + 标记(1) + 空格 + 名称 + 2 + 描述 + 2 + 状态 + 留白`。
  名称亮色,描述用 `ui.virtual` 弱化,状态列固定在右侧、右留白 1 格;所有行严格
  等于内容宽度,不会把状态列挤出框外。
- **默认排序**:`▲可升级 → ✓已安装 → local → 未装可装 → no source`;同一档内
  保持配方原顺序,安装/升级完成后自动落到已安装组。
- 顶框嵌标题与计数,页签条在标题下;窄窗页签自动缩为 `lint/fmt/inst`。
- 底部提示随当前场景变化,只显示 4–5 个高频键 + 右侧 `当前/总数`;完整键位按 `?`。
- 任务进行中 footer 显示进度条;列表为空时仍可切页签、搜索、关闭。

## 键位表

| 键 | NORMAL 态(默认) | SEARCH 态(按 `/` 进入) |
|---|---|---|
| `j`/`k` | 上下移动 | **查询字符** |
| `↑`/`↓` | 上下移动 | 上下移动选中 |
| `g`/`G` | 跳到首行 / 末行 | 查询字符 |
| `/` | **进入搜索**(SEARCH) | 忽略(不输入字面 `/`) |
| 可打印字符 | 忽略(字母是命令) | 进过滤(匹配 名称/命令/语言/描述,大小写不敏感) |
| `Backspace` | – | 删末位过滤字符 |
| `Tab` / `Shift+Tab` | 页签循环:all → lsp → dap → linter → formatter → installed → local | 同左(查询保留) |
| `Enter` | **打开当前行动作菜单**(有标记时菜单顶部含批量项) | 按当前高亮行打开动作菜单 |
| `i` | **install 当前行** | 查询字符 |
| `t` | 标记/取消标记选中行 | 查询字符 |
| `U` | 升级全部可升级项(高级) | 查询字符 |
| `Esc` | 有查询先清查询,否则关窗 | **清查询回 NORMAL**(再按一次才关窗) |
| `?` | 完整键位帮助 | 查询字符 |

> 已移除的键:`u`(升级)、`x`(卸载)、`v`(版本)、`d`(自检)、`L`(日志)、
> `y`(复制)、`C`(清版本记忆)、`r`(刷新)、`l`(语言过滤)、`q`(关闭)。
> 这些动作现在都在 `Enter` 菜单里;`q` 不再关闭任何 arsenal 窗口,关闭统一用 `Esc`。
> 语言过滤直接搜 `/python` 即可(查询匹配 languages 字段)。

## 动作菜单

`Enter` 打开当前行动作菜单(`helix.dialog.select`)。有标记时菜单顶部先出现:

- `batch install/update (N)` —— 对标记行批量安装/升级
- `unmark all` —— 清空标记

当前行动作按状态给出:

- 未安装可装:`install` / `info` / `version…` / `copy name` / `mark`
- 受管已装:`update` / `info` / `version…` / `remove` / `doctor` / `log` / `copy path` / `mark`
- 本机已有:`info` / `doctor` / `log` / `copy path` / `unmanage` / `mark`
- 无下载源:`info` / `copy name` / `mark`(info 含 source/description/homepage 的手动安装引导)

标记后同一菜单顶部会出现批量项;`mark` 在已标记行显示为 `unmark`。

菜单内键位:`j/k`/`↑↓` 移动,`Enter` 执行,`Esc` 关闭。菜单内没有额外字母快捷键。
`i` 是主窗的安装快捷键,**不再打开信息弹窗**;信息在菜单里选 `info`。

## 安装快捷键(`i`)

- 只对**未安装且可安装**的行生效。
- `needs_version` 的行会弹版本输入(见下)。
- 已安装的行只回一行提示,不重复安装;无下载源的行提示使用 `Enter` 看 info。

## 版本输入(needs_version)

需显式版本的前提:配方下载源 url 含 `{version}` 占位**且配方未固定 version**。

- **install** 无该行版本记忆 → 弹窗取版本,Enter 提交并**记忆**(菜单批量可复用)。
- **update 恒弹版本输入**:记忆只在弹窗里预填供参照/修改,**绝不跳过输入直发**。
- 弹窗内键位:字符输入 · `Enter` 提交 · `Backspace` 删 · **`C` 清该行记忆** ·
  `Esc` 取消(空版本 Enter 也视同取消)。
- 主窗不再有 `C` 键;清版本记忆只在版本输入弹窗内做。

## 批量安装/升级

`t` 标记多行,`Enter` 打开菜单,选 `batch install/update (N)` 提交。批量规划规则:

1. 只处理**当前可见**的行(标记跨页签/搜索保留,但隐藏的不会提交);
2. 受管已装行 → `update`;本机已有行跳过;
3. `needs_version` 且没有版本记忆的行跳过并报告,避免逐项失败。

提交后只清已提交行的标记,跳过的保留。进度见下。

## 行字段与状态列

行对象(`helix.server.rows` 回传)除名字/语言外含:
`installed local version installable upgradable needs_version bin source
description homepage missing_requires`。

- **状态列**:受管 `✓ 版本` / 可升级 `▲ 版本` / 本机 `local`(不检测本机版本)/
  未装 `–` / 无下载源 `no source` / 缺工具链 `needs go`;任务运行中显示该行
  `pct%` 或阶段文字。
- 状态颜色:`▲`/`needs` 用 `warning`;`local` 用 `ui.text.inactive`;
  `–`/`no source` 用 `ui.virtual`;受管已装用 `ui.text`;进度用 `ui.text.focus`。
- `bin`(命令路径)与 `source`(下载源)在菜单的 info 弹窗展示。
- `description`/`homepage` 显示在行描述列与 info 弹窗。内置配方
  (`runtime/server-manager-builtin.toml`)与用户 recipes 文件(contrib)均可带
  描述 + 官方主页;描述统一英文、保持短句:

```toml
[server-manager.registry.my-ls]
url = "…"
# …其余字段见 server-manager.md config 段……
description = "My language server"
homepage = "https://example.com/my-ls"
```

## 后台任务与进度

`helix.server.task(items, cb)` 入队即回:worker 串行执行 install/update,事件
(`phase` downloading/writing config、`progress` bytes/total、`done`/`error`)经
JS 泵回 → **行内进度**(受管下载行显示 `pct%`)+ **底栏进度条**
(`▮▮▮▯▯▯▯ 30% (1/2) op name`,含失败名单)。**事件推送即唤醒主循环重绘**,
提交后无需按键,进度/done 自动收敛上屏。主窗关闭不取消进行中的任务(进度不再渲染,
完成/失败的 echo 仍会出现在状态栏)。

**并发写互斥**:后台任务(worker 批次)与 `:server install/update/remove/unmanage`、
`:server panel` Enter 共用一把写锁(`server_manager::OP_LOCK`),任意两个写流不会
交错(整 op);后台下载中主线程写命令会阻塞到其结束——
**后台任务进行中建议不用 `:server` 写命令**(锁只防坏不防等,见 server-manager.md)。

## 与 `:server` / `:server panel` / `:server-manager` 关系

- `:server` 命令族(install/update/remove/unmanage/status):命令行界面,同一套
  注册表与受管目录。
- `:server panel`:原生 picker 面板(输入即过滤,Enter=install/update),无分类/
  标记/批量/版本输入/进度。
- arsenal(本插件):浮层市场窗——页签分类、`/` 搜索、Enter 动作菜单、`i` 快捷安装、
  标记批量、版本输入、行/批量进度、info 弹窗;取代 `:server-manager` rail 面板
  (已 deprecated;旧实现已删除,历史见 git)。

## 配方从哪来(50+ 语言)

arsenal 行 = 内置 registry（编译进 hx，49 条）+ 用户 recipes 文件
`~/.config/helix/server-manager-recipes.toml`（复制自仓库
`contrib/server-manager-recipes.toml`）：
`[server-manager]` 写 `mirror` / `attach-local`，`[server-manager.registry.*]` 写配方。
`config.toml [server-manager]` 仅作 legacy fallback(低优先，不推荐)，
**不需要 `config.toml` 也能完整使用**；同名 recipes 覆盖 config.toml 与内置。
仓库文件覆盖 50+ 语言:包管理器 Tool(npm/pip3/gem/dotnet)一键可装,
`url=""` 占位条目显示 no source 并按 description 引导。改配方文件即生效(每次操作前重读),零重编译。
