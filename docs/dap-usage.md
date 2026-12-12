# DAP 调试使用说明

> 面向**使用者**：怎么开始调、怎么调得顺、出了问题怎么查。
> 参考手册在 `docs/plugin-api.md` 的 DAP 一节；实现/设计记录在 `docs/superpowers/specs/2026-10-2{6,7}-dap-*.md`。

---

## 0. 一分钟起步（C 为例）

```bash
hx main.c
```

1. 光标移到想停的那行，按 **`<space>G b`** 打断点（行首出现 `◯`）
2. **`:debug-start`** 回车 —— 自动探测构建方式 → 构建（Output 里流式打印）→ 启动 → 命中
3. 命中后**直接在编辑器里按**（不用进任何"模式"）：

```
n 单步跳过   s 单步进入   o 单步跳出   c 继续   p 暂停   T 结束
```

4. 想改代码？直接 `i` 进插入，改完按 **`r`** 重启（**会先重建**，跑的是新二进制）

---

## 1. 界面长什么样

```
┌──────────────────────────── 编辑器 ────────────────────────────┬──── 右侧：变量树 ────┐
│   3    int s = a + b;                                          │ #1 ⏸ t1  │ a=2 b=3  │
│▶  4    return s;        ← 光标自动跟到停止行                    │ ▾ add  hello.c:4    │
│   5  }                                                        │   ▾ Locals          │
│                                                                │      a = 2 :int     │
├────────────────────────────────────────────────────────────────┤      b = 3 :int     │
│ REPL  ▸Output  Breakpoints   ← 底部三页                        │   ▸ main  hello.c:7 │
│ > █                                                            │   ▸ … 3 个系统帧     │
└────────────────────────────────────────────────────────────────┴─────────────────────┘
 状态栏左侧：`[DEBUG]` ← 输入层徽标        状态栏右侧：断点/位置/编码…
```

- **命中时**：光标跳到停止行并居中、状态栏写 `add — Thread 1 hello.c:4`、树头一行 Locals 摘要、
  提示行弹出 `Debug ▸ r 重启 · T 结束会话 · c 继续 · p 暂停 · n 单步跳过 · s 单步进入 …`
- **右栏永远是"编辑区右边的全高列"，底部永远"横跨整宽"**——无论你关掉再开时焦点在哪
  （早先会跟着焦点在当前活动叶上分裂：焦点在底部时开右栏，右栏只有半屏高）
- **面板只在有会话时出现**；会话结束（不管是程序自己退出还是你按 `T`）都会收起；
  **异常退出的输出仍留在 Output 缓冲里**，工作区恢复后用 `:dapui-output` 可以再看
- **调试工作区**：有调试会话时切到独立的 debug 布局（停止文件 + dapui），**原布局保留**；
  `:debug-workspace` 或 `space G w` 可随时切回原布局看代码/改文件，再切回调试布局时
  停止文件与 dapui 状态还在。命中停止时如果人在原布局，会自动切回调试布局再跳行；
  最后一个会话结束后回到原布局（分屏、终端、面板、文档、光标、滚动位置都恢复）
- **默认布局**：`layout = "full"`，即右侧 Sessions/Call Stack/Variables/Watch + 底部
  Output/REPL/Breakpoints；`:dapui-layout compact|console` 可切换成只有右栏/只有底部
- 会话**期间打开的源文件**（单步跳进去的、`> 系统帧` 里的）在会话结束后会**关掉**
  —— 只关"本次会话新开、且你没改过"的；你自己原先开着的文件不动
- `:debug-log` 复用**同一个**临时 buffer（敲几次都只有一个）

---

## 2. 键位

### 2.0 全局（不暂停也能按）

| 键 | 动作 |
|---|---|
| `F5` | 无会话打开 launch picker；暂停时继续；运行中提示 |
| `F9` | 切换断点 |
| `F10` / `F11` / `S-F11` | 单步跳过 / 单步进入 / 单步跳出（暂停时） |
| `S-F10` | 反向单步（adapter 支持 `stepBack` 时） |
| `S-A-F10` | 反向继续（`reverseContinue`，adapter 支持 `stepBack` 时） |
| `A-T` | 结束当前线程（`terminateThreads`，adapter 支持时） |
| `A-r` | 重启当前栈帧（adapter 支持 `restartFrame` 时） |
| `F6` | 编辑器 → 变量树 → 底部 → 编辑器循环聚焦 |

### 2.1 暂停时（编辑器里直接按，不用进模式）

| 键 | 动作 | 键 | 动作 |
|---|---|---|---|
| `n` | 单步跳过 | `s` | 单步进入 |
| `o` | 单步跳出 | `c` | 继续 |
| `p` | 暂停 | `T` | 结束会话 |
| `D` | 断开（进程继续跑，attach 用） | `r` | 重启（**先重建**） |
| `b` | 切换断点 | | |
| `t` | 切线程 | `f` | 切栈帧 |
| `S` | 切会话 | `v` | 变量**弹层**（浮层列表：`名字 / 值 / 类型` 三列、回车复制值、可 `/` 过滤；寄存器不列）|
| `R` | 跑到光标 | `K` | 光标下标识符求值（DAP hover 弹层） |
| `C-c` / `C-l` | 条件断点 / 日志断点 | `e` / `E` | 启用 / 禁用异常断点 |
| `?` | 键位速查（**开一个窗口**显示完整表，`:bc` 关掉） | | |

> 普通/平级模式下想看完整键位：**`:keys`** 打开 picker 浮窗（也可 `<space>K`；`Enter` 复制键序列）。
> 想要可搜索/可导出的全文 buffer：**`:keys-buffer`**。注意 `<space>?` 是**命令面板**，不是键位表。

> **编辑照常**：`i` 是插入、`d` 是删除。这些调试键**只在暂停时**接管，运行中完全不抢。
> 想改键：`init.js` 的 `setup.keys.debug`（legacy `[keys.debug]`，见 §6.3）。

### 2.2 快速入口：`F9` 断点 · `<space>G` 菜单

| 想做的事 | 最短路径 |
|---|---|
| 打断点/取消 | **`F9`**（或在 `setup.keys.normal` 里自绑 `"A-b" = ":debug-toggle-breakpoint"`；legacy `[keys.normal]`） |
| 启动 | **`:debug-start`**（无参数 ⇒ 配置 picker） |
| 切回原布局 / 回到调试布局 | **`:debug-workspace`** 或 **`<space>G w`** |
| 断开但保留进程 | **`:debug-detach`** 或 `D`（attach 场景） |
| 其它调试动作 | 暂停时直接按（§2.1）；**会话级**动作才用 `<space>G …` 菜单 |

`<space>G` 是**一次性、会话级**菜单：按完一个动作立刻回到普通模式，**不会**卡住、
也不会吞掉 `j/k` 之类的移动键。

| 键 | 动作 | 键 | 动作 |
|---|---|---|---|
| `l` | 启动 / attach | `w` | 切 debug / user 工作区 |
| `b` | 断点开关 | `C-c` / `C-l` | 条件 / 日志断点 |
| `e` / `E` | 启用 / 禁用异常断点 | `p` | 暂停运行中的会话 |
| `S` | 会话列表 | `T` | 结束会话 |
| `D` | 断开（进程继续） | `?` | 完整调试键表 |

单步、变量、切帧等只在**暂停**时有意义，暂停时 `n/s/o/c/...` 已经自动接管，
不需要再从菜单按一遍；条件/日志断点和异常过滤器在**启动前/运行中**也能用，所以留在菜单。
完整表随时按 `?`（buffer）或 `:keys`（picker）。

### 2.3 面板里（焦点在树/底部时）

面板**只负责导航/展开/搜索/帮助**；业务操作统一走 `a` 动作菜单或 `:dapui-*` 命令。
这样面板不会和全局调试键（`c`/`n`/`s`/`o`/`b`/`e`/`E`…）抢字母。

| 键 | 动作 |
|---|---|
| `j` / `k`、`↑` / `↓` | 上下移动（Output 页 = 滚动） |
| `h` / `l` | 折叠 / 展开变量树 |
| `g` / `G` | 到顶 / 到底 |
| `Tab` / `S-Tab` | 树内切 Call Stack / Variables / Watch；底部切 REPL / Output / Breakpoints |
| `Enter` | 树：展开节点，选中别的会话 = 切过去；断点页：跳到源码 |
| `/` | 变量树过滤；Output 页过滤输出 |
| `]` / `[` | 过滤态下跳到下一个 / 上一个匹配 |
| `V` | 变量树多选模式：`j/k` 扩选，`a` 菜单批量复制/加监视/删监视 |
| `m` | 断点页：标记/取消标记当前断点（批量操作） |
| `a` | 打开当前上下文的**动作菜单** |
| `?` | 调试键位帮助（全局调试键 + 当前面板键位） |
| `q` | 关面板（REPL 页 `q` 是普通字符） |
| `Esc` | 焦点回编辑器（面板保留） |

`a` 菜单按焦点和页动态生成：

- **变量树**：监视、设值、编辑/删除监视、数据断点、复制值/位置、复制整棵子树、展开已加载分支、预览栈帧、打开源码、模块、已加载源码、反汇编、折叠全部、清空监视/只删失败监视；选中会话节点时可重命名/固定/关闭会话。
- **变量树多选（`V`）**：批量复制子树、把变量加入监视、删除选中的监视。
- **断点页**：启用/禁用、删除、条件、日志、命中条件、所有位置、跳源码、复制、标记、批量启停/删除标记、按当前文件过滤、函数断点、异常过滤器。
- **Output**：切换输出会话、跳转到 `path:line`、过滤、清空、复制当前行、复制全部可见输出。
- **REPL**：清空转录（REPL 是文本输入框，`a`/`?`/`q` 都作为输入字符）。

面板**有焦点**时底部会多一行键位提示（没焦点就不占那一行）。

`F5` / `F9` / `F10` / `S-F10` / `S-A-F10` / `F11` / `S-F11` / `A-T` / `A-r` 在面板焦点下也直接执行，不必先 `Esc` 回编辑器。

菜单里的输入类操作（设值、条件、日志、过滤等）和异常多选都是**圆角浮层**：
边框 + 标题 + 输入行 + 底部提示，跟 `picker` 的浮层同一套观感。
`Esc` 取消 / `Enter` 确认；输入框超宽时保留**尾部**（光标永远在最后）。

**其余键全部冒泡**给 §2.1 那张表 —— 面板不是第二套键位：`t` 到哪都是"切线程"。
REPL 页是唯一例外：可打印字符归输入框，`Tab` 补全、`Enter` 求值/续行、`↑/↓` 历史、`C-l` 清转录。

### 2.4 回面板（`Esc` 出来之后）

| 想去 | 命令 / 键 |
|---|---|
| 右侧变量树 | `:dapui-focus tree`（`A-1` 是**示例**，需自己绑） |
| 底部面板 | `:dapui-focus bottom`（`A-2` 是**示例**，需自己绑） |
| 底部指定页 | `:dapui-repl` / `:dapui-output` / `:dapui-breakpoints` |
| 切换布局 | `:dapui-layout [full\|compact\|console]` |
| 调整尺寸 | `:dapui-resize tree\|bottom <列/行>`（同时写入布局文件） |
| 动作菜单 / 帮助 | `:dapui-menu`（按当前焦点/页生成） / `:dapui-help` |
| 变量树动作 | `:dapui-watch` / `:dapui-set-value` / `:dapui-edit-watch` / `:dapui-delete-watch` / `:dapui-data-breakpoint` / `:dapui-copy-value` / `:dapui-copy-subtree` / `:dapui-expand-branch` / `:dapui-clear-failed-watches` / `:dapui-collapse-all` |
| 多选动作 | `:dapui-select-toggle` / `:dapui-select-copy` / `:dapui-select-watch` / `:dapui-select-delete-watches` / `:dapui-select-clear` |
| 会话管理 | `:dapui-session-rename` / `:dapui-session-pin` / `:dapui-session-close` |
| 断点动作 | `:dapui-breakpoint-toggle` / `-delete` / `-condition` / `-log` / `-hit` / `-locations` / `-open` / `-copy` / `-mark` / `-toggle-marked` / `-delete-marked` / `-filter-file` |
| Output 动作 | `:dapui-output-open` / `:dapui-output-filter` / `:dapui-output-clear` / `:dapui-output-copy` / `:dapui-output-copy-all` |
| 变量排序 | `:dapui-sort-variables [none\|name\|value\|type]`（省略 = 循环） |
| 模块 / 源码 | `:dapui-modules` / `:dapui-loaded-sources`（adapter 支持时） |
| 反汇编 / 内存 | `:dapui-disassemble [address]` / `:dapui-memory [address] [count]`（adapter 支持时） |
| 单步粒度 | `:debug-step-granularity [line\|statement\|instruction\|default]`（adapter 支持时） |
| 单步目标 | `:debug-step-in-targets`（`stepInTargets`；选择要进入的分支） |
| 跳转目标 | `:debug-goto-targets`（`gotoTargets`；选择当前帧位置的跳转点） |
| 同行多断点位置 | `:debug-breakpoint-locations`（`breakpointLocations`；模板/内联代码一行多处时选列） |
| 查看 adapter 源码 | `:debug-source`（JIT/反汇编/远程无本地文件时走 DAP `source`，内容进临时 buffer） |
| 异常条件 | `a` 菜单 → 异常过滤器图形编辑；或用 `:dapui-exception-condition <filter> <condition>`（空条件 = 清除） |
| 两个都关 | `:dapui-close`；树开/关 = `:dapui` |

> `A-1` / `A-2` / `A-d` **不是默认键**；文档里只作为 `setup.keys.debug` / `setup.keys.normal` 的写法示例。

---

## 3. 常见任务怎么做

### 3.1 "我只想跑到那一行看看"

光标放目标行 → **`R`**（跑到光标）。实现是打一个临时断点再 `c`，命中后自动摘掉，不脏你的断点表。

### 3.2 "这个变量现在是多少？"

| 想做的事 | 用什么 |
|---|---|
| 光标下那个标识符 | **`K`**（DAP `evaluate(context: hover)` 结果用 hover 弹层显示）；`:dapui-eval <expr>` 也可查看（`y` 复制） |
| 看一片局部变量 | 右侧树（命中自动展开 Locals）；树头也有 `a=2 b=3 s=5` 摘要 |
| 一直盯着几个表达式 | **`w`** 加监视（**会持久化**，重开 hx 还在） |
| 算个复杂表达式 / 调个函数 | 底部 **REPL**（`:dapui-repl`）：`Tab` 补全、`↑/↓` 历史、多行、`C-l` 清屏 |
| 改一个值再继续 | 树里选中变量按 **`e`** |

### 3.3 条件断点 / 日志断点 / 异常断点

| 类型 | 怎么做 |
|---|---|
| 条件断点 | 光标行 `C-c` → 输入 `i > 100`（Breakpoints 页：`a` 菜单 → 编辑条件） |
| 命中条件 | Breakpoints 页 `a` 菜单 → 编辑命中条件 → 输入 `5`（命中第 5 次才停） |
| 日志断点（不暂停，只打印） | `C-l` → 输入 `i={i}` 之类 |
| 异常断点 | `e` 打开过滤器勾选（`E` 全关）；`◯` 说明未验证，后面会带 adapter 给的原因；勾选与条件按 adapter 持久化 |
| 异常详情 | 异常停止后 `:dapui-exception`；`exceptionInfo` 的 id/描述/details 也会写进 Output |
| 断点是否生效 | 行号左边的 **`●`** = adapter 已验证；**`◯`** = 还没验证（未启动会话 / 模块没加载）|
| 临时关掉断点 | Breakpoints 页 `a` 菜单 → 启用/禁用：保留条件/命中/日志，只停止发送给 adapter；`⊘` = 已禁用 |
| 函数断点 | Breakpoints 页 `a` 菜单 → 添加函数断点，或 `:dapui-function-breakpoint my_fn`；`ƒ` 标记，菜单里删除 |
| 断点页长什么样 | `● multi/main.c:9`（路径取末两段）右跟 `条件: v>0` / `日志: i={i}`；未验证的后面带 adapter 的原因；`a` 菜单 → 复制 `path:line[:col]` |

### 3.4 多线程 / 多协程

`t` 切线程（弹层里 `j/k` 选、`Enter` 确定），`f` 切栈帧；树里只列**当前线程**的帧，切线程后自动刷新。

### 3.5 改代码后再调

改完按 **`r`** —— 会**先重建**（`:debug-start` 时记住了构建命令），Output 里能看到构建流，
成功后自动启动新会话。想只构建不启动：**`:debug-build`**（`--release` 可加参数）。

### 3.6 同时调两个进程

`:debug-start` 两次即可。树里每个会话一个节点：

```
▾ #2 ⏸ t123 (当前)     ← 展开的
▸ #1 ⏸ t456 = lldb-dap  ← 折叠的，Enter 切过去
```

`S` 也能切（弹层选择）。关掉某一页用 `setup.plugins.dapui.show_all_sessions = false`（legacy `[plugins.dapui]`）回到"只画当前会话"。

### 3.7 程序崩了 / 输出在哪

- **每条会话的 Output 是独立的**：新会话一建就把上一轮的输出清掉（不会看到上次残留）
- Output 默认汇总**全部会话 + 构建输出**；`a` 菜单 → 切换输出会话，循环 `全部 → #1 → #2 → 全部`，
  或用 `:dapui-output-session [all|<id>]`。被过滤的会话结束时自动回「全部」，
  它的输出仍留在缓冲里可回看；构建输出（id=0）在任何过滤下都可见。
- 正常调试期：底部 **Output** 页（构建输出是**流式**的，第一行就自动切过去；
  多行输出按行拆开、CRLF 归一，最后半行会等下一块拼上或会话结束时刷出）
- 程序**异常退出**：面板会保留 Output 并报 `进程退出码 N`
- 想看调试器**协议层**在干什么：**`:debug-log`**（最近 500 条收发，`:debug-log 50` 只看 50 条，`:debug-log clear` 清空）

### 3.8 调试器本身出问题

```
:debug-log        ← 看 DAP 收发（不用 -vv、不用翻 helix.log）
:debug-sessions   ← 有几条会话、各自状态
~/.cache/helix/helix.log   ← 最后手段
```

---

## 4. 语言准备

| 语言 | 需要做什么 | 说明 |
|---|---|---|
| **C / C++** | 装 `lldb-dap`（或 Xcode 自带） | 零配置：自动 `cc -g -O0` / `make` / `cmake --build` |
| **Rust** | 同上 | 自动 `cargo build`，产物名从 `Cargo.toml` 推 |
| **Go** | `go` + `dlv` | 自动 `go build` |
| **Python** | `pip install debugpy` | 零配置：`python3 -m debugpy.adapter`，`:debug-start` 直接跑当前文件 |
| **JS / TS** | `js-debug`（VS Code 的 debug 扩展或 git clone） | 会在 `~/.vscode{,-server,-insiders}/extensions/ms-vscode.js-debug-*/src/dapDebugServer.js`、`~/vscode-js-debug/…` 里**自动探测**；找不到就报"缺 command" |

### 4.1 自定义启动配置（`.helix/launch.toml`）

```toml
[[config]]
name     = "run"
language = "rust"                       # 或者 adapter = "lldb-dap"
request  = "launch"                     # launch | attach
build    = "cargo build"                # 启动前构建（空/省略 = 不构建）；支持 ${program}
cwd      = "${workspaceFolder}"
[config.args]
program  = "${workspaceFolder}/target/debug/${cargoBin}"
args     = ["--verbose"]
env      = { RUST_BACKTRACE = "1" }
```

可用变量：`${workspaceFolder}` `${file}` `${fileBasename}` `${fileDirname}` `${cargoBin}`
`${cargoProfile}`，以及 **`build` 里**可用的 `${program}`。

`.helix/launch.json`（VS Code 格式，含注释）也支持；两级合并，后者优先。

### 4.2 attach

**本机按进程 attach**：`:debug-start` / `space G l` 选一个 `request = "attach"` 的配置；
如果配置里没有 `processId`/`pid`，也没有 `port`/`host`，会先弹出进程列表（PID / 进程 / 命令）。
列表按进程名排序，只显示当前用户进程，已排除 hx 自身和系统伪进程；输入内容会按 PID/进程名/命令过滤。
Unix 用 `ps`（含命令行），Windows 用 `tasklist`（不提供命令行，命令列留空）。
选中进程后自动补 `processId` 并启动；固定项包括“直接启动 / 不附加进程”、
“刷新进程列表”和“结束一个进程…”。结束进程会进入二级 Picker：Unix 发送 `SIGTERM`，
Windows 用 `taskkill /PID`。

**远程 attach**：

```vim
:debug-remote 127.0.0.1:4711 gdbserver     " 地址 + 模板名
```
模板来自 `.helix/launch.toml` 的 `request = "attach"` 条目或 `languages.toml`。

### 4.3 远程 / 容器路径映射

adapter 在容器或远程机器里运行时，它报告的源码路径通常和本机不同：

```text
adapter 报告：/app/src/main.rs
本机实际：  ~/project/src/main.rs
```

在配置里加 `pathMappings`（**远程/adapter 路径 → 本地路径**）：

```toml
[[config]]
name    = "docker"
request = "attach"
cwd     = "/app"

[config.args]
host = "127.0.0.1"
port = 5678

[config.args.pathMappings]
"/app" = "${workspaceFolder}"
```

`.vscode/launch.json` 也支持：

```json
{
  "pathMappings": { "/app": "${workspaceFolder}" },
  "substitutePath": [
    { "from": "/app", "to": "${workspaceFolder}" }
  ]
}
```

数组写法同时接受 `remote`/`local`、`from`/`to`、`remoteRoot`/`localRoot`
三组字段。规则：

- 最长前缀优先（`/app/src` 会先于 `/app` 匹配）
- 只按路径边界匹配，`/app` 不会误匹配 `/application`
- 映射同时用于：栈帧源码路径、停止行跳转、断点事件回填、发送断点前的反向转换、
  `:dapui-modules` / `:dapui-loaded-sources` 里可打开的源码路径
- `pathMappings` / `substitutePath` 只给编辑器用，启动前会从 adapter 参数里移除
- DAP `startDebugging` 起的**子会话默认继承父会话的映射**（栈帧/断点/modules/loadedSources
  同样生效）；子会话配置里显式写了 `pathMappings` 或 `substitutePath` 时以子会话为准
- 不映射 `program` / `cwd`：这两个字段仍按配置原样发送

---

## 5. 能力边界（提前知道，少踩）

| 能做 | 不能做（adapter 不支持） |
|---|---|
| 单步/继续/暂停/重启、条件与日志断点、异常断点 | **反向调试**（`supportsStepBack=false`） |
| 多线程、多会话、栈帧切换 | **内存视图/反汇编**（`memoryReferences=false`） |
| 变量树（分页、设值）、监视、表达式求值 | 跨会话的断点宏/脚本 |
| 程序输出、构建输出、协议流水 | 图形化时间线/火焰图 |

---

## 6. 配置

### 6.1 `setup.plugins.dapui`（legacy `[plugins.dapui]`）

```js
helix.setup({
  plugins: {
    dapui: {
      open_on: "first_stop",
      layout: "full",
      panel_size: 40,
      labels: "zh-CN",
    },
  },
});
```

| 键 | 默认 | 作用 |
|---|---|---|
| `layout` | `"full"` | 调试工作区布局：`full`=右栏+底部 / `compact`=只有右栏 / `console`=只有底部 |
| `open_on` | `"first_stop"` | 展开时机：首次命中停止 / `start`=会话创建时 / `off`=不自动展开 |
| `bottom_page` | `"output"` | 底部默认页：`output` / `repl` / `breakpoints` |
| `focus_on_auto_open` | `false` | 自动开面板时抢焦点（默认不抢，你好继续按调试键） |
| `panel_size` | `40` | 树宽（列） |
| `labels` | `"en"` | 分组名语言：`en`（Watches/Locals/Globals…）或 `"zh-CN"`（监视/局部/全局…） |
| `locals_summary` | `false` | 树顶那行 `a=2 b=3` 摘要（展开 Locals 就有同样信息） |
| `persist_watches` | **`false`** | 默认**不跨重启**（每次开 hx 都是干净的）。开成 `true` 才按工作区落盘 `dapui-watches-<工作区 slug>` |
| `persist_breakpoints` | `true` | 把断点（含条件/命中/日志/启用状态、数据断点变量路径、异常过滤器与条件）存到工作区 `.helix/breakpoints.json`；加载在 startup / 会话创建时 |
| `persist_layout` | `true` | 把布局 preset、`panel_size`、`bottom_size`、`bottom_page` 存到工作区 `.helix/dapui-layout.json`，下次调试自动恢复 |
| `status_style` | `"full"` | 状态栏调试段：`full`=文件:行 函数 · 线程 · 原因 / `compact`=会话+线程 |
| `just_my_code` | `false` | 单步时**跳过不在工作区**的源码（std/core/系统库）：落到工作区外就自动 `stepOut`，最多 12 跳；断点/异常停在库里不受影响 |
| `frame_name` | `"short"` | 栈帧名显示：`short`=main/len · `keeper`=Point::len · `full`=rsdbg::add |
| `align_columns` | `false` | 变量名补空格对齐（`a    = 2`）；默认写成一格 `a = 2` |
| `columns_header` | `false` | 变量列表上方画列头（`name = value type`）；多占一行，小屏可不开 |
| `max_frames` | `20` | 树里最多列几个"有源码"的帧 |
| `max_depth` | `2` | 停止时自动展开几层 |
| `max_nodes` | `2000` | 树节点上限 |
| `sort_variables` | `"none"` | 变量排序：`none`=adapter 顺序 / `name` / `value`（数值优先）/ `type` |
| `show_all_sessions` | `true` | 多会话并排 |
| `breakpoint_marks` | `false` | 断点行首额外 `●`/`◯`（核心 gutter 已画，默认关） |
| `highlight_current_line` | `true` | 高亮当前执行行 |
| `current_line_scope` | `"dap.current-line"` | 当前行用哪个主题 scope |
| `inline_values` | `false` | （实验）Locals 写成当前行行尾虚拟文本 |
| `inline_count` | `8` | 行尾内联值最多显示几个 Locals |
| `output_lines` | `500` | Output 缓冲区保留的最大行数 |
| `output_timestamps` | `false` | Output 每行前显示 `HH:MM:SS` 时间戳 |
| `var_page` | `200` | 变量分页每页条数 |
| `var_max_pages` | `20` | 变量分页最多翻多少页 |
| `readonly_on_stop` | `"off"` | 命中时强制只读：`off`/`doc`/`all` |

> 主题可选定义语义 scope：`dap.stopped`、`dap.running`、`dap.breakpoint.disabled`、
> `dap.current-line`；未定义时分别回退到 `error`、`ui.virtual`、`ui.virtual`、
> `ui.cursorline.primary`/`ui.selection` 派生的底色。

> 状态栏 HUD 默认由 `statusline` 插件的 `DBG(...)` 段显示；如果禁用/卸载了它，
> dapui 自己的 `dap` 段会兜底。
>
> `runInTerminal` 兜底：`[terminal]` 未配置时依次尝试 `HELIX_TERMINAL`、
> `TERMINAL`、`xdg-terminal-exec`（tmux/wezterm 仍优先）。
> DAP 单条请求默认 20s 超时，可用 `HELIX_DAP_TIMEOUT_SECS=60` 调大；超时会自动向 adapter 发 `cancel`。

> 工作区切换是核心配置：`[editor] debug-switch-on-stop = true`（默认）。
> 设 `false` 后命中停止不抢当前工作区，布局仍准备好，用 `space G w` 手动进入。

> 旧的 `auto_open` / `auto_open_bottom` / `auto_open_repl` / `perspective` 已删除；
> 用 `open_on = "off"` 关闭自动展开，用 `bottom_page` 选底部页。

### 6.2 提示不要占屏幕（which-key）

```js
helix.setup({
  plugins: {
    "which-key": {
      mode: "popup",             // 普通编辑：popup=底部浮层+分页 / box / line / status
      debug_workspace_mode: "hintline", // debug 工作区：状态栏上方常驻一行，不盖编辑器
      // status_style 在 [plugins.dapui]：full=文件:行 函数 · 线程 · 原因
      min_entries: 2,            // 当前层子键少于这个数就不弹
      sort_by_frecency: true,
      keys_help_command: ":keys",
      on_debug_hint: "status",   // 暂停提示：off / status / full
    },
  },
});
```

- **每次命中都会推一次 `Debug` 键位表** —— 默认 `on_debug_hint = "status"` 只在状态栏写一行；
  改成 `"full"` 才会按 `mode`（`popup`/`box` 等）画浮层，`"off"` 则完全不显示
  （想看键位随时按 `?`）。
- 前缀菜单（`space`/`g`/`m`…）走 `mode`；`status` 模式下也只在状态栏写一行摘要。
- **debug 工作区 hintline**：`debug_workspace_mode` 默认 `"hintline"`。进入 debug 工作区后，
  状态栏上方固定留 1 行给 which-key（不画 popup、不盖编辑器）；编辑区因此少 1 行，
  但比 18 行浮层稳定。回到 user 工作区自动恢复 `mode`。
  - `debug_workspace_mode = "status"`：零额外行，但提示和状态栏共享一行
  - `debug_workspace_mode = "popup" / "box" / "line"`：仍按对应形态画
  - 完整表仍可 `?`（buffer）或 `:keys`（picker）主动查看
- 状态栏 `layers` 段在 debug 工作区会显示 workspace 徽标（默认排在 `NORMAL` 后面）：
  `NORMAL DBG(running)` / `NORMAL DBG(paused) main:42` / `NORMAL DBG(idle)`；
  其他输入层用 ` │ ` 接在后面（如 `NORMAL DBG(paused) main:42 │ PANE(RESIZE)`）。
  debug 工作区里的 `DEBUG` 不再重复显示；user 工作区暂停时仍显示 `DEBUG`。
- 优先级：`debug_workspace_mode` 会覆盖 `mode`，也会覆盖 `on_debug_hint = "full"`；
  想在该工作区保持 full，把 `debug_workspace_mode` 设为 `"popup"` 或 `"box"`。
- 层徽标（`DEBUG`，与 `PANE`/`LOCKED`/… 同在 `layers` 段）由 `statusline` 插件显示；
  dapui 的 `dap` 段只在 **user 工作区**报会话（`#1 ⏸ t1`），debug 工作区由 `DBG(...)` 统一表达。

### 6.3 自定义调试键：`setup.keys.debug`

```js
helix.setup({
  keys: {
    debug: {
      "A-1": "@:dapui-focus tree<ret>",   // 暂停时一键进变量树
      "A-2": "@:dapui-focus bottom<ret>", // 暂停时一键进底部面板
      s: "dap_next",                      // 改内置键（例：s 改成跳过）
      i: "dap_step_in",                   // 加新键（代价：暂停时 i 不能进插入）
    },
  },
});
```

> `A-1` / `A-2` 只是**示例**，默认没有绑定；默认入口是 `:dapui-focus tree|bottom`，
> 无参数或 `F6` 会在编辑器 → 树 → 底之间循环。

legacy `config.toml`（仅在不存在 `init.js` 时读取）：

```toml
[keys.debug]
"A-1" = "@:dapui-focus tree<ret>"
"A-2" = "@:dapui-focus bottom<ret>"
"s"   = "dap_next"
"i"   = "dap_step_in"
```

- 语法与 `setup.keys.normal`（legacy `[keys.normal]`）完全一致；在**内置表之上合并**（同名替换、新键追加）
- 只影响"暂停时的接管"；不暂停时 `normal` 那套照旧
- which-key 的 `Debug ▸ …` 提示**自动跟随**
- `:config-reload` 即刻生效

### 6.4 只读

```vim
:read-only        " 当前 buffer 切换强制只读（i/a/d/粘贴/插件编辑/LSP 改写全部被拒）
:read-only all    " 所有打开的 buffer
```
调试期自动只读：`setup.plugins.dapui.readonly_on_stop = "doc" | "all"`（legacy `[plugins.dapui]`；默认 `off`，gdb 式不锁文件）。

---

## 7. 排错

| 症状 | 原因 / 处理 |
|---|---|
| 按 `n` 没反应 | 会话没在**暂停**（运行中不接管键）；或焦点在命令行/插入模式 |
| 右侧栏选中行看不出选的是哪一行 | 选中行最前面有 **`›`** 记号；面板**没焦点**时不铺底色。**全栏不再有其它底色**（早先 `ui.text.focus` 带 bg，帧/作用域每行一条色带）|
| Rust 栈帧名是 `_RNv…` 这种符号 | 已修：核心用 `rustc-demangle` 解 v0/legacy（并去掉 lldb 的 `[inlined]`、` at x.rs:12` 尾巴和 `@@GLIBC` 版本号）→ 显示 `main` / `add`；`frame_name` 可切 `keeper`（`Point::len`）/`full`（`rsdbg::add`）|
| 栈帧里一堆 `call_once` / `lang_start` | 已修：源码**不在当前工作区**的帧（std/core 的库源码）折叠进 `… +N system frames` |
| 变量名和 `=` 之间空格太多 | 缩进每级 1 格、名字列只按**变量名**算（帧不参与）、上限 14 ⇒ `a   = 2  int` |
| 监视表达式显示成红色 `?` | 求值失败（换了程序 / 变量不在当前帧）：右侧暗色文字是原因；`d` 删掉、`W` 清空 |
| `Globals`/`Registers` 展开是空的 | 会标 `(empty)`；adapter 不报数量时它仍会列出来（无法事先判断） |
| `<space>G` 之后按 `j` 不动 | 已修：菜单改成**不 sticky**（按完一个动作就退出，不会一直吞键）|
| 配置里写 `":cmd<ret>"` 启动就报 `Bad config` | 核心命令**不带** `<ret>`（`<ret>` 只在 `@...` 按键序列里用）：`"A-b" = ":debug-toggle-breakpoint"`。报错信息现在会直接提示这一点 |
| 暂停时 `i` 是插入，不是单步 | 设计如此：单步进入是 **`s`**（gdb 约定）。想改：`setup.keys.debug`（legacy `[keys.debug]`）里写 `"i" = "dap_step_in"` |
| 断点打上了但不生效 | 行首是 `◯`（未验证）：① 会话没启动 ② 那个模块没加载（`dlopen` 后才验证）③ 代码改了没重建 → 按 `r` |
| 单步跳的行号不对 | 跑的是**旧二进制**（DWARF 行号表过期）→ `r`（会重建）；或编译没开 `-g` |
| `:debug-start` 报 `Command not provided` | 该语言模板没有 adapter 命令（node 没探测到 js-debug）→ 按提示在 `languages.toml` 配 `command/args` |
| `构建完成但产物不存在` | 没探测到 `program` → `:debug-start <模板> <可执行文件>`，或在 `launch.toml` 写 `program` |
| 面板没出现 | `open_on = "off"`；或还没命中（`:dapui` 手动开） |
| 结束调试后面板/buffer 一堆没关 | 已修：`T` 与"程序正常退出"走同一条收尾（收面板、清只读、恢复调试工作区、关掉本次会话新开的未修改文件）。调试期间手动开的 dapui 面板也会随工作区一起收起 |
| 敲了几次 `:debug-log` 就多了几个无名 buffer | 已修：复用同一个临时 buffer（`?` 的速查页同理）|
| 断点行首出现**两个**标记（行号前后各一个）| 已修：核心 gutter 画 `●/◯`，dapui 的 `breakpoint_marks` 默认改成 **关** |
| `<space>G l` 的配置列表没对齐 | 已修：改用 picker 的**真列**（配置/请求/来源/语言），不再手写 `{:<12}` 拼一行 |
| 树里一半是 `__libc_start_main` 之类 | 「… N 个系统帧（无源码）」是折叠组，展开才看（正常） |
| Output 里行粘在一起 / 看着乱 | 已修：按 `\n` 拆行 + `\r\n` 归一（adapter 常把多行塞进一个 `output` 事件）|
| REPL 里打不出 `1`/`2`/`3` | 已修：REPL 页里数字是**输入**；切页用 `Tab`（输入为空时）或 `:dapui-*` |
| 状态栏那个 `⏸`/`▶` 图标不搭 | 已修：改用 nerd-font（pause/play/clock/stop），层徽标改成 `\uf188 DEBUG` 暗色（不再是 `[DEBUG]` 胶囊）|
| 变量只显示 200 个 | 分页：下面一行 `… 更多（start=200，按 l 加载）`，按 `l` 继续 |
| `… （adapter 不支持分页…）` | 该 adapter 忽略 `start`，只能取到这一页 |
| 状态栏消息一闪就没了 | 面板/插件也会写状态栏；关键信息看 `:debug-log` 或 Output |
| 配置里写错 `keys.xxx`（legacy `[keys.xxx]`） | 只会**警告并忽略那一段**（其余配置照常） |

---

## 8. 一页纸速查

```
起步        F9 打断点（或 <space>G b）· :debug-start（无参=选配置）
暂停时      n 跳过 · s 进入 · o 跳出 · S-F10 反向单步 · S-A-F10 反向继续 · A-T 结束线程 · A-r 重启帧 · c 继续 · p 暂停 · T 结束 · D 断开 · r 重启(重建)
            b 断点 · C-c 条件 · C-l 日志 · t 线程 · f 帧 · S 会话
            R 跑到光标 · K 光标求值(hover) · ? 速查
            :debug-step-granularity line|statement|instruction · :debug-step-in-targets · :debug-goto-targets
            :debug-breakpoint-locations · :debug-source
树/面板     jk hl gG 导航 · Tab/S-Tab 切 section · Enter(切会话/展开) · w 监视 · W 清空 · B 数据断点 · M 模块 · L 源码 · I 反汇编 · O adapter 源码 · e 设值 · y 复制 · / 过滤
            q 关 · Esc 回编辑器
布局        :dapui-layout full|compact|console · :dapui-resize tree|bottom N · space G w 切 user/debug 工作区
回面板      :dapui-focus tree|bottom · F6 编辑器→树→底→编辑器
底部页      Output(流式构建/程序输出·默认 · / 文本过滤 · Enter 跳源码 · a 菜单：会话过滤/清空/复制) · REPL(补全/历史/多行/C-l) · Breakpoints(m 标记 / a 菜单：增删/条件/日志/命中/位置/批量/文件过滤/异常 · Enter 跳转)
提示        普通编辑 popup；进 debug 工作区自动 status(不挡 dapui)；完整表 :keys(picker) / :keys-buffer
诊断        :debug-log [N|clear] · :debug-sessions
只读        :read-only [all] · setup.plugins.dapui.readonly_on_stop = "off"|"doc"|"all"
改键        setup.keys.debug（legacy [keys.debug]；合并到内置表，提示自动跟随）
```
