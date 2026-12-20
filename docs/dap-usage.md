# DAP 调试使用说明

> 面向使用者：怎么开始调、怎么调得顺、出了问题怎么查。
> 参考手册见 `docs/plugin-api.md` 的 DAP 一节。

## 0. 一分钟起步（C 为例）

```bash
hx main.c
```

1. 光标移到想停的行，按 **`space G b`**（或 `:debug-toggle-breakpoint`）打断点（行首出现 `●`）。
2. **`:debug-start`** 回车（或 `space G l` 打开启动 Picker；`space G s` 无会话启动、暂停时继续）——
   自动探测构建方式 → 构建（输出进 `:debug-output`）→ 启动 → 命中。
3. 用 `space G` 菜单控制：`space G n` 单步跳过、`space G i` 单步进入、`space G o` 单步跳出、
   `space G u` 反向单步、`space G c` 继续、`space G p` 暂停、`space G b` 断点。
4. 想看变量：**`:debug-variables`** 在固定 `inspect` 槽位打开只读 `*debug-variables*` buffer；
   光标放到某一行执行 `:debug-set-value 42` / `:debug-copy-value` / `:debug-expand`。
5. 想改代码：直接回编辑器就是完整 Helix（`i` 插入、`c` 修改、`p` 粘贴、`r` 替换都照旧）。

## 1. 界面长什么样

- 调试 UI 只使用两个固定可复用槽位：右侧 `inspect`（同一时刻显示一个只读调试 buffer）和底部
  `terminal`（`runInTerminal` 内置终端）。预设只操作调试自有槽位，不改变用户创建的普通分屏与键位。
- 每个调试会话首次 start / stop 时，自动应用一次最近使用的 `:debug-layout` 预设（默认 `full`）：
  主源码区 + `inspect` 显示 `*debug-variables*` + 底部 `terminal` 槽位；后续 stop 只刷新/复用固定槽位，
  不累积分屏、不抢焦点。
- 状态栏的 **`dap` 段** 显示当前调试状态：
  `DBG ⏸ add · main.c:4 · t1`（暂停）或 `DBG ▶ adapter`（运行）。
- 调试视图都是原生 picker 或只读 scratch buffer；变量/输出/反汇编/内存/异常 buffer 在固定 `inspect`
  槽位内切换，普通搜索/yank/滚动照旧：

| 命令 | 视图 |
|---|---|
| `:debug-layout [preset]` | 应用调试布局预设；无参数打开预设 Picker |
| `:debug-variables` | 只读 `*debug-variables*`：Locals + Watches（行 -> 节点） |
| `:debug-output` | 只读 `*debug-output*`：程序输出、构建输出、eval 结果 |
| `:debug-disassemble [address]` | 只读 `*debug-disassembly*` |
| `:debug-memory [address] [count]` | 只读 `*debug-memory*` |
| `:debug-exception-info` | 只读 `*debug-exceptions*` |
| `:debug-breakpoints` | 断点 picker（Enter 跳转） |
| `:debug-switch-thread` / `:debug-switch-stack-frame` / `:debug-sessions` | 原生 picker |
| `:debug-exception-filters` | 异常过滤器 picker（Enter 切换） |
| `:debug-modules` / `:debug-loaded-sources` | 原生 picker（Enter 打开本地路径） |
| `:debug-eval [expr]` | 无参数打开命令提示符（预填选区/光标词）；结果写 Output |

### 1.1 `:debug-layout` 预设

`:debug-layout [preset]` 是普通可重映射命令（无默认键位），无参数打开预设 Picker；带参数直接应用：

| 预设 | `inspect` 槽位 | `terminal` 槽位 |
|---|---|---|
| `full`（默认） | 显示 `*debug-variables*` | 确保/复用底部唯一 DAP terminal 槽位 |
| `variables` | 显示变量 | 已有 terminal 叶子保持原样，不重建；不存在则不新建 |
| `output` | 显示输出 | 同上 |
| `assembly` | 显示反汇编 | 同上 |
| `memory` | 显示内存 | 同上 |
| `exceptions` | 显示异常 | 同上 |
| `none` / `default` | 关闭调试管理的 `inspect` 槽位 | 关闭 DAP terminal 叶子（Drop 终止 pty）；若已 detach 则保留终端（复用键已在 detach 时清除）；不删除用户分屏 |

- 切换预设复用同一个 `inspect` 叶子与同一个 `terminal` 叶子，只替换 buffer 或进程，不新增分屏。
- 每个调试会话首次 start/stop 自动应用一次最近预设；本会话执行 `:debug-layout none` 后不再自动弹出。
- 最近预设与槽位状态只保存在内存，不写项目/用户配置文件或布局文件。

## 2. 键位

只有普通 normal 键表和 `space G` 普通菜单，没有隐藏调试模式，也没有面板专属键位。
默认不占用 F 功能键；所有调试动作都在 `space G` 下。

### 2.1 `<space>G` 调试菜单（普通键位，一次性）

| 键 | 动作 | 键 | 动作 |
|---|---|---|---|
| `s` | 启动 / 继续（无会话开 Picker，暂停时继续） | `l` | 启动 / attach Picker |
| `c` | 继续 | `p` | 暂停 |
| `n` | 单步跳过 | `i` | 单步进入 |
| `o` | 单步跳出 | `u` | 反向单步 |
| `r` | 重启（先重建） | `b` | 切换断点 |
| `B` | 断点 picker | `C-c` / `C-l` | 条件 / 日志断点 |
| `e` / `E` | 启用 / 禁用异常 | `F` | 异常过滤器 picker |
| `t` / `f` | 线程 / 栈帧 picker | `S` | 会话 picker |
| `v` | 变量 buffer | `O` | Output buffer |
| `x` | `:debug-eval` 提示符 | `K` | 光标下求值 |
| `R` | 跑到光标 | `T` | 结束会话 |
| `D` | 断开（进程继续） | `?` | 命令速查 buffer |

这些键只在 `space G` 前缀后生效；未按前缀时，普通模式 `n/s/o/c/p/r` 仍保持 Helix 原义。
需要更多快捷键就在 `init.js` 里用 `helix.map("normal", ...)` 绑成单键或组合键，
或写进 legacy `[keys.normal]`；`[keys.debug]` 与 `keys.debug` 已删除（会得到警告并被忽略）。

## 3. 常用任务

### 3.1 断点

- 当前行开关：`space G b` / `:debug-toggle-breakpoint`。
- 条件/日志：`:debug-edit-condition` / `:debug-edit-log`。
- 查看/跳转：`:debug-breakpoints` picker；未验证断点会显示 adapter 给的原因。
- 函数断点：`:debug-function-breakpoint <name>`。
- 查询位置：`:debug-breakpoint-locations`。
- 数据/指令断点保留 `helix.dap.set_data_breakpoints` / `set_instruction_breakpoints` API，默认核心 UI 不提供专门视图。

### 3.2 变量与监视

`:debug-variables` 打开只读 buffer。把光标放到一行后：

| 命令 | 作用 |
|---|---|
| `:debug-set-value <value>` | 设置该变量（watch 也支持） |
| `:debug-copy-value` | 复制该行变量值 / 当前选区 |
| `:debug-expand` / `:debug-collapse` | 展开 / 折叠复合变量 |
| `:debug-add-watch [expr]` | 添加 watch（省略时用选区或光标词） |
| `:debug-clear-watches` | 清空 watches |

停止时会自动刷新已打开的变量 buffer（不抢焦点）。

### 3.3 求值与输出

- `:debug-eval` 打开提示符，预填当前选区或光标下标识符；`:debug-eval a + b` 直接求值。
- 结果写入核心 Output 日志并显示在状态栏；`:debug-output` 随时查看，`:debug-output-clear` 清空。
- 光标下标识符 hover 求值：`:debug-eval-under-cursor` / `K`。

### 3.4 异常与线程/栈帧

- `:debug-exception-filters` 打开 picker 切换过滤器；`:debug-enable-exceptions` / `:debug-disable-exceptions` 整个开关。
- `:debug-exception-info` 把当前线程的 exceptionInfo 写成只读 buffer。
- `:debug-switch-thread`、`:debug-switch-stack-frame`、`:debug-sessions` 都是原生 picker。

### 3.5 反汇编 / 内存 / 模块

- `:debug-disassemble [address]`：无地址时用当前帧 `instructionPointerReference`。
- `:debug-memory [address] [count]`：读内存十六进制/ASCII 视图。
- `:debug-modules` / `:debug-loaded-sources`：picker 展示，Enter 打开有本地路径的条目。

### 3.6 会话/重启/断开

- `:debug-start [--release] [模板] [参数…]`，`:debug-build [--release]` 只构建。
- `:debug-restart`：adapter 支持 restart 就直接发，否则客户端重开并重放断点。
- `:debug-terminate` / `:debug-detach`（进程继续）/ `:debug-terminate-thread` / `:debug-restart-frame`。

### 3.7 `runInTerminal`

adapter 请求启动终端时，默认在核心内置终端（底部固定 `terminal` 槽位，按 `reuse_key="dap"` 复用同一叶子）
里按 `args`/`cwd`/`env` 启动 debuggee，拿到子进程 pid 后回复 adapter；不再要求配置外部终端。
重复 `runInTerminal` 与 `terminate` 后再次 launch 都原地复用该终端叶子（旧 pty 随旧组件 Drop 清理）；
`detach` 让终端继续运行并清除复用键。

启动配置里显式写 `console = "externalTerminal"` 且配置了 `[editor] terminal` 时优先用外部终端；
内置终端不可用（无 JS 宿主、平台不支持 pty 或启动失败）时回退外部终端：
`[editor] terminal`、`tmux`/`wezterm`、`HELIX_TERMINAL`、`TERMINAL`、`xdg-terminal-exec`。
需要扩展时仍可用 `helix.dap.reply_run_in_terminal` API。

## 4. 状态与文件

- 核心持有全部调试状态：断点表、watch 表达式、Output 日志、异常过滤器、变量视图节点映射、内存中的
  `DebugPanelSlots`（固定槽位与最近预设）。
- **不写**项目内 `.helix/dapui-layout.json`、`.helix/breakpoints.json` 或任何布局/配置文件；旧文件可以手动删除或忽略。
- 每会话首次 start/stop 自动应用一次最近 `:debug-layout` 预设（默认 `full`）；后续 stop 只刷新/复用固定槽位；
  `:debug-layout none` 关闭调试管理的槽位并抑制本会话后续自动弹出，用户自己创建的分屏不受影响。
- `terminate` 保留 terminal 叶子供下次复用；`detach` 保留终端继续运行并清除 DAP 复用键。
- `:read-only` / `:read-only all` 仍可手动强制只读；调试不会自动切换只读。

## 5. 启动配置与自动构建

启动配置按三级合并：`.helix/launch.toml` > `.vscode/launch.json` > `languages.toml` 的
`[language.debugger].templates`。支持 `${workspaceFolder}` `${file}` `${fileBasename}` 等变量，
未知变量会报错。

`:debug-start` / `space G l` 会按项目自动推导构建方式和产物（Cargo / CMake / Make / 单文件 C/C++ / Go / Python/JS）。
产物不存在时先构建再启动（输出进 `:debug-output`）；配置里显式写的 `build` 每次启动前都会执行。
第一次自动构建会生成 `.helix/launch.toml`（已存在则不动）。

## 6. 排错

1. **断点没拦住**：用 `:debug-log` 看 `setBreakpoints` 回包；返回空数组表示 adapter 认不出该行
   （常见是旧 lldb 读不了新 DWARF，用 `-gdwarf-4` 重编）。
2. **命令没反应/没会话**：状态栏会报原因；先 `:debug-start` 并等停止事件。
3. **旧的 `:dapui-*`/F6/hydra 不存在**：这是破坏性重设计的一部分，改用 `:debug-*` 与 `space G` 菜单；
   脚本/配置里的 `[keys.debug]`、`setup.keys.debug` 也会得到明确忽略警告。
4. **更详细的协议流水**：`:debug-log [N|clear]`。
