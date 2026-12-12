# DAP 剩余能力清单与执行顺序

## 本次执行范围

按“先中小项、后大模块”推进；每一步单独提交，**全部完成后再编译 hx**。

### Phase 1：多会话 watches 隔离

- [x] watches 按会话（adapter）隔离
- [x] 切换会话时恢复对应 watches
- [x] 旧版全局 watches 兼容
- [x] node 测试

### Phase 2：数据断点持久化

- [x] 保存变量表达式 + accessType
- [x] 新会话命中后重新解析 dataId
- [x] 恢复失败时静默跳过，不影响会话
- [x] node 测试（基础恢复路径由实现覆盖）

### Phase 3：attach 进程 picker

- [x] 只列当前用户进程
- [x] 刷新列表（Picker 第二项）
- [x] 结束选中进程（二级 Picker + SIGTERM）
- [x] Unix/非 Unix 降级清晰
- [x] 测试

### Phase 4：下一批 P1–P4（已完成，详见 `dap-next-backlog.md`）

- [x] 数据断点嵌套路径恢复（变量路径持久化 + Output 跳过提示）
- [x] 异常过滤器条件图形化（Breakpoints 页 `E`）
- [x] Output 按会话过滤（`s` / `:dapui-output-session`）
- [x] 子调试会话继承 `pathMappings`

### Phase 5：Windows attach（已完成）

- [x] `tasklist` 枚举当前用户进程（CSV 解析）
- [x] 跳过自身/系统伪进程，按名字排序
- [x] `taskkill /PID` 结束进程
- [x] Unix `ps` 行为回归；CSV 解析在非 Windows 上可测

### Phase 6：反汇编 / 指令断点 / 内存（已完成）

- [x] caps 暴露 `disassemble` / `instructionBreakpoints` / `writeMemory`
- [x] 栈帧 JSON 带 `instructionPointerReference`
- [x] `:dapui-disassemble [address]` / 树里 `I`
- [x] 反汇编弹层：Enter 指令断点、`o` 源码、`r` 刷新
- [x] 指令断点持久化 + 停止后 `setInstructionBreakpoints`
- [x] `:dapui-memory [address] [count]` 十六进制视图
- [x] `readMemory` / `writeMemory`（`w`，支持改地址）

## 后续大模块（单独立项）

- Step-In Targets / Goto Targets
- hover 求值
- adapter 自动安装引导

## 验证策略

每一步：

```bash
node --test plugins/dapui/tests/dapui.test.js
cargo test -p helix-term --lib
```

全部完成后：

```bash
cargo build --release --locked
cargo xtask install-plugins
install -m 755 target/release/hx ~/.local/bin/hx
```
