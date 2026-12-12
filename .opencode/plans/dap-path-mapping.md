# DAP 远程/容器路径映射

## 目标

让 adapter 报告的远程源码路径能映射到本地工作区，并让本地断点在发送时映射回 adapter 路径。

覆盖：

- Docker / 容器内进程
- 远程 attach
- 路径布局与本地不同的 launch 场景

## 配置格式

`.helix/launch.toml` 对象形式（adapter/远程路径 → 本地路径）：

```toml
[config.args.pathMappings]
"/app" = "${workspaceFolder}"
```

`.vscode/launch.json` 同时支持：

```json
{
  "pathMappings": { "/app": "${workspaceFolder}" },
  "substitutePath": [
    { "from": "/app", "to": "${workspaceFolder}" }
  ]
}
```

数组也接受 `remote`/`local`、`from`/`to`、`remoteRoot`/`localRoot` 三组字段。

`pathMappings` / `substitutePath` 只用于编辑器侧映射，不传给 adapter。

## 实现

1. `helix-dap/src/client.rs`
   - 新增 `PathMapping { remote, local }` 与解析函数。
   - `Client` / `DapHandle` 持有映射（`Arc` 共享）。
   - `to_local_path` / `to_remote_path`：最长前缀匹配。
   - `stack_trace` 出口把 `StackFrame.source.path` 转成本地路径。
   - `set_breakpoints` 入口把本地路径转成 adapter 路径。
2. `helix-term/src/commands/dap.rs`
   - `start_session_with` 在创建 handle 前解析映射并剥离 launch 参数。
3. `helix-view/src/handlers/dap.rs`
   - `Breakpoint` 事件的 `source.path` 映射回本地后再写断点表/发事件。
4. 文档
   - `docs/dap-usage.md` 增加远程/容器路径映射示例与边界说明。
5. 测试
   - 对象/数组/最长前缀/双向映射。
   - 断点事件路径映射走 handler 的现有测试或新增单元测试。

## 验证

```bash
cargo test -p helix-dap
cargo test -p helix-term --lib
cargo test -p helix-term --features integration --test integration -- --skip server_arsenal --skip plugin_input_multiline
cargo xtask api-check
```

## 风险

- 不映射 `program` / `cwd`，只映射 DAP 源码路径。
- 前缀按路径边界匹配，避免 `/app` 误匹配 `/application`。
- 映射不改变断点存储路径；存储始终使用本地路径。
