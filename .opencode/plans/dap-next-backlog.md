# DAP 下一批改进计划（待审核）

> 当前版本：`hx 25.07.1 (e01f1e74)`
> 状态：P1–P7 已完成（2026-12-12）。
> 原则：每个逻辑项单独提交；先完成批准范围，再统一编译安装 hx。

## 范围结论

- 本轮完成 **P1–P7**。
- P6 用 DAP raw `request` 逃生口实现；P7 补了 typed `stepInTargets` / `gotoTargets` 与单步粒度。

---

## P1：数据断点恢复完整化（已完成）

### 现状

- 已持久化 `adapter + 作用域名 + 变量名 + accessType`
- 停止时按作用域名重新解析 `dataId`
- 只保证顶层变量；嵌套变量、作用域重构时会静默跳过
- 缺完整的恢复路径测试

### 目标

- 支持嵌套变量：`Local > self > field`
- 保存路径而不是只保存变量名
- 重新解析失败时在 Output 里给一条可见提示，不打断停止
- 覆盖「重启后恢复」「变量不存在」「多个作用域同名变量」

### 设计

1. dapui 变量节点增加 `path`：
   - scope 节点：`[scope.raw_name]`
   - var 节点：`parent.path + [name]`
2. 数据断点 spec 从：

```json
{ "scope": "Local", "name": "field" }
```

改为：

```json
{ "path": ["Local", "self", "field"], "accessType": "write" }
```

旧格式兼容：没有 `path` 时回退 `[scope, name]`。

3. 恢复流程：

```text
当前 frame
  → scopes
  → 按 path[0] 找 scope
  → 逐段 variables(variablesReference) 找下一层
  → 最后一段用 parent variablesReference + name 调 dataBreakpointInfo
  → setDataBreakpoints
```

4. 失败提示：

```text
Output: [data-breakpoint] 跳过 Local.self.field（变量不存在）
```

不弹窗，不中断停止流程。

### 文件

- `plugins/dapui/plugin.js`
- `plugins/dapui/tests/dapui.test.js`
- `docs/plugin-api.md`
- `docs/dap-usage.md`

### 测试

- 顶层变量恢复
- 嵌套变量逐层解析
- 路径缺失/变量不存在
- 旧格式文件兼容
- 多作用域同名变量取正确作用域

### 验收

- 重启 hx 后，同一 adapter 的数据断点能自动恢复
- 嵌套变量能恢复
- 恢复失败不影响调试会话

---

## P2：异常过滤器条件图形化（已完成）

### 现状

- `:dapui-exception-condition <filter> <condition>` 可用
- 没有列表/编辑界面；用户必须记命令和过滤器 id

### 目标

- Breakpoints 页提供异常过滤器编辑入口
- 能看到哪些过滤器已启用、哪些有条件和条件内容

### 方案 A（轻量，推荐）

在 Breakpoints 页增加 `E`：

```text
E → 打开异常过滤器编辑器
  行：☑ uncaught   [condition]
      ☐ caught
  Space 切换启用
  c     编辑当前行条件
  Enter 应用
  Esc   取消
```

实现为自定义弹层（与 ibuffer/ask_multi 类似），不新增核心 API。

### 方案 B（更小）

保留 `e` 多选过滤器，选完后对每个 `supportsCondition` 的过滤器依次弹 `ask_text` 编辑条件。缺点是连续弹窗。

建议采用 A。

### 文件

- `plugins/dapui/plugin.js`
- `plugins/dapui/tests/dapui.test.js`
- `docs/dap-usage.md`
- `docs/plugin-api.md`

### 测试

- 打开时回显已启用过滤器和条件
- Space 切换
- c 编辑/清除条件
- Enter 发送 `filterOptions`
- 不支持 condition 的过滤器禁用 c

---

## P3：多会话 Output 过滤（已完成）

### 现状

- Output 是汇总视图
- 每条输出有 `sid`，但 UI 没有按会话筛选
- 多会话时构建输出、程序输出容易混在一起

### 目标

- Output 页可按会话过滤
- 默认「全部」，可切到某个会话
- 状态栏/标题显示当前过滤

### 设计

- 新增 `B.out_session = null | sid`
- Output 页 `s` 循环：全部 → 会话 #1 → #2 → …
- `visible_output()` 按 `out_session` 过滤
- 会话结束时如果正过滤该会话，自动回「全部」
- 可选命令：`:dapui-output-session [all|id]`

### 文件

- `plugins/dapui/plugin.js`
- `plugins/dapui/tests/dapui.test.js`
- `docs/dap-usage.md`

### 测试

- 两个会话交错输出，过滤只显示目标会话
- 切换到不存在的会话
- 会话结束自动回退
- 构建输出 `sid=0` 的归类

---

## P4：子调试会话继承 pathMappings（已完成）

### 现状

- 主会话通过 `pathMappings` 映射源码路径
- DAP `startDebugging` 启动的子会话没有验证是否继承映射

### 目标

- 子会话复用父会话的 pathMappings
- 子会话的栈帧、断点、modules/loadedSources 同样映射

### 设计

- `Registry::start_client` / `StartDebugging` 分支把父 `Client` 的映射传给子 client
- 如果子会话显式带自己的 `pathMappings`，以子会话为准
- 避免映射被重复应用（source path 已本地化时不再映射）

### 文件

- `helix-term/src/commands/dap.rs`
- `helix-view/src/handlers/dap.rs`
- `helix-dap/src/client.rs`
- `helix-dap/src/registry.rs`
- 测试按现有 DAP 单元测试扩展

### 测试

- 父会话映射 → 子会话栈帧
- 子会话覆盖映射
- 无映射时行为不变

---

## P5：Windows attach 进程枚举（已完成）

### 现状

- `list_processes` 仅 Unix
- Kill 仅 Unix `SIGTERM`
- Windows 提示“请在配置里写 processId”

### 目标

- Windows 用 `tasklist` 或 PowerShell 枚举进程
- Kill 用 `taskkill /PID`
- 保持现有 Picker 结构

### 文件

- `helix-term/src/commands/dap.rs`
- `docs/dap-usage.md`

### 测试

- Windows CI 不具备时至少做编译期分支
- Unix 行为回归

---

## P6：Disassembly / 内存 / 指令断点（已完成）

> 建议单独立项，不与 P1–P4 混做。

### 能力

- `disassemble`
- `readMemory` / `writeMemory`
- `setInstructionBreakpoints`
- 指令单步粒度 `steppingGranularity`
- 反汇编视图或 Picker
- 内存查看器

### 粗略阶段

1. `helix-dap-types` + client 请求/响应
2. dapui 反汇编 Picker / 底部页
3. 指令断点 UI 与持久化
4. 内存查看器
5. 能力门控与文档

### 风险

- adapter 差异大
- UI 复杂
- 需要真实 lldb-dap / gdb 验证
- 可能引入大量新状态，建议单独 worktree

---

## P7：单步目标 / 粒度 / hover（已完成）

- `steppingGranularity`：`Next` / `StepIn` / `StepOut` 带粒度；命令
  `:debug-step-granularity [line|statement|instruction|default]`。
- `stepInTargets`：`:debug-step-in-targets` 打开目标 Picker，`stepIn` 带 `targetId`。
- `gotoTargets` / `goto`：`:debug-goto-targets` 对当前帧位置选跳转目标。
- `K` 光标求值改成真正的 hover 弹层（复用 LSP `Hover` 组件）。
- 调试器命令缺失时错误信息提示 `:server install <adapter>`；安装本身仍归 server-manager。

## 执行顺序建议

```text
P1 数据断点恢复完整化
P2 异常过滤器条件图形化
P3 多会话 Output 过滤
P4 子会话 pathMappings
────────────────────────
P5 Windows attach
P6 Disassembly / 内存 / 指令断点
```

## 每步验证

```bash
node --test plugins/dapui/tests/dapui.test.js
cargo test -p helix-term --lib
```

涉及核心 DAP 时再加：

```bash
cargo test -p helix-dap
cargo test -p helix-term --features integration --test integration \
  -- --skip server_arsenal --skip plugin_input_multiline
```

## 全部完成后的安装

```bash
cargo build --release --locked
cargo xtask install-plugins
install -m 755 target/release/hx ~/.local/bin/hx
hx --version
```
