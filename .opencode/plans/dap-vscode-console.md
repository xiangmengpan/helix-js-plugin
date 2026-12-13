# DAP console / 多配置 按 VS Code 语义

## 目标

按 VS Code 的 launch 配置模型处理 stdin/终端，不再要求用户区分“终端模板”：

- `console = internalConsole | integratedTerminal | externalTerminal`
- lldb-dap <=20 自动换算 `integratedTerminal` -> `runInTerminal = true`
- 语言层提供默认 `default_console`，减少每个 target 的重复配置
- `:debug-start` 无参打开配置 picker；多个 `[[config]]` 可直接选
- 修 `[config.args]` 被错误嵌套成 `args` 的解析 bug

不构建 release hx；只做 `cargo check` / 单测 / 集成测试。

## Stage 1：修 launch.toml 的 args 展开

- `helix-term/src/dap_config.rs::parse_toml`
  - `args` 是 table 时展开到顶层；是 array 时保留为程序参数。
- 增加测试：`[config.args]` 的 `program`/`console`/`runInTerminal` 必须变成顶层字段。

## Stage 2：console 解析与 lldb-dap 适配

- `helix-core/src/syntax/config.rs::DebugAdapterConfig` 增加 `default_console: Option<String>`。
- 新增 helper：根据 `debugger.name` / `default_console` 准备 launch args：
  - 用户显式 `console` / `runInTerminal` 优先。
  - 无显式值时使用 `default_console`。
  - lldb-dap `integratedTerminal` 同时补 `runInTerminal=true`（兼容 20；21 仍保留 console）。
  - `internalConsole` 不补 `runInTerminal`。
- `languages.toml` 的 lldb-dap 调试器加 `default_console = "integratedTerminal"`（或只在代码里对 lldb-dap 兜底，优先配置字段）。
- 单测覆盖：默认值、用户覆盖、lldb 20 换算、非 lldb adapter 不强行加。

## Stage 3：启动入口

- `:debug-start` 无参：
  - 有用户 launch 配置（Source != Lang）-> 打开 `space G l` 同款 picker。
  - 没有用户配置 -> 保持现有语言模板/项目检测。
- `dap_launch` picker 的 `needs_terminal` 不再把 integratedTerminal 标成“需要外部终端”。
- 更新文档。

## Stage 4：验证

- `cargo check -p helix-term -p helix-view -p helix-core`
- `cargo test -p helix-term --lib`
- 相关 `dap_config` 单测 / `plugin_dapui` 集成测试
- `cargo xtask api-check`（若只改 core/dap 不涉及 JS API 则确认无漂移）

## 暂不在本批

- `compounds` 一键启动多个 target
- 自动检测 stdin 读取（DAP/pty 没有事件）
- release build / 安装 hx

## 进度

- Stage 1 done：`[config.args]` 展开 + 单测。
- Stage 2 done：`default-console`、`prepare_launch_args`、lldb runInTerminal 兼容 + 单测。
- Stage 3 done：`:debug-start` 无参 picker、picker `needs_terminal` 修正。
- Stage 4 done：helix-term 362 passed / 4 ignored；helix-core/loader 相关测试通过；
  plugin_dapui 8 passed；debug_perspective 3 passed；api-check 300/43 全绿。
- 未构建 release hx（按用户要求）。

## 下一步（已完成）

- 支持 VS Code `compounds`：
  - `launch.json` 顶层 `compounds`
  - `launch.toml` 的 `[[compound]]`（同时接受 `compounds`）
  - picker / `:debug-start <compound>` 按名字启动子配置
- 为 compounds 增加 TOML/JSON 解析测试与文档示例。
- 未构建 release hx。

- compounds 子配置查找改为 `load_launch_configs_inner(..., all_languages=true)`，支持跨语言引用。

## 第二批（2-6）

- 已完成真实 TUI 冒烟：debug hx + lldb-dap + Rust stdin 程序；Terminal 显示 `PROMPT:`，输入后程序继续退出。
- `console=externalTerminal`：`DapTerminalRequest` 携带 console；dapui 可用时也改走外部终端 fallback，不再误用内嵌 pty。
- `attach` 不再注入默认 `console`/`runInTerminal`；新增单测。
- compounds 子配置：显式 launch 配置走 `Always` build，语言模板走 `IfMissing`；跨语言查找。
- 新增 compounds TOML/JSON 解析测试、attach/console 单测。
- 验证：helix-term 363 passed / 4 ignored；helix-view 90 passed；plugin_dapui 8；debug_perspective 3；api-check 300/43。
- 未构建/安装 release hx。

- 新增 `resolve_compound_children` 单测（缺配置、跨语言、不递归 compound）。
- 最终验证：helix-term 364 passed / 4 ignored；attach/external/compound 单测通过。

## 全局调试键

- `PluginPanel` 增加 `debug_keys` + `helix.pane.set_debug_keys(id, enabled)`。
- dapui 在 Output/Memory/Disassembly/Breakpoints/Tree/Terminal Normal 开启；
  REPL 与 Terminal Insert 关闭。
- `PluginPanel::handle_event` 在页面按键前统一尝试 `debug_key`；仅在存在调试会话、
  Normal 模式、非 Terminal Insert 时生效。
- Terminal 里的 Ctrl-* 仍直通 pty；其它页面允许 C-c/C-l。
- dapui footer/docs 仍待更新。

- 全局 debug key 已实现：`PluginPanel::debug_keys` + `helix.pane.set_debug_keys`；
  dapui Output/Memory/Disassembly/Breakpoints/Tree/Terminal Normal 开启，REPL/Insert 关闭；
  终端 Ctrl-* 仍走 pty。footer 提示已更新。

- 最终验证：helix-term 364 / 4 ignored；helix-js 364 / 8 ignored；dapui node 176；
  plugin_dapui 8；api-check 301 成员 / 43 事件。未构建 release hx。

- Memory/Disassembly 刷新改为 C-r（r 留给全局 restart）；footer/docs 已同步。

## Rust String pretty

- dapui `rust_pretty`（默认 true）：对 `String` / `&str` 节点异步 `helix.dap.eval`，
  从 LLDB 指针 summary 提取实际字符串并更新 value。
- 表达式候选覆盖当前 Rust `String -> Vec -> RawVec -> NonNull` 布局；失败保留原始节点。
- `lib/render.js` 增加纯 helper 与单测；dapui node 178 passed。
- 仍未隐藏 String 内部字段，展开时仍可看到 raw 结构。

## Rust 类型短名

- `lib/render.js::short_rust_type`：String / Vec<u8> / RawVec<u8> / NonNull<u8> / usize 等。
- `map_variables` 保存 `raw_type`（完整 DAP type），`type` 用短名渲染；类型列会显示。
- `trim_value` 仍用 raw_type 去掉重复类型名。
- dapui node tests 179 passed；api-check 301/43 全绿。

- Rust 类型短名补充泛型默认参数：Vec<T, Global>/Box<T, Global>/RawVec<T, Global>/
  HashMap<K,V,RandomState>/HashSet<T,RandomState>/RawVecInner<Global>。
- dapui node tests 179 passed；api-check 301/43 全绿。

- 继续补充 Rust 类型：
  - Vec/slice/array 的短类型与长度显示（Vec<T> 用 evaluate `.len`，slice 用 `.length`，数组从类型长度）。
  - 泛型默认参数清理扩展到 Vec/RawVec/Box/Rc/Arc/HashMap/HashSet。
  - dapui node tests 180 passed；api-check 301/43 全绿。
  - Option/Result/Box/Rc/Arc 的值 pretty 仍未做。

- Vec/slice/array 长度 pretty 已加；Option/Result 暂不启用：LLDB DAP 的
  `$variant$/$variant$0` 同时存在，无法可靠判断 active variant，避免误显示。

- Option/Result：尝试过 $variants$/$discr$，但 lldb-dap 20 的 active variant 判断不可靠
  （Some/None、Ok/Err 两分支同时存在且有残留内存值），暂不显示，避免误报。

- Rc/Arc 值 pretty：evaluate `name.ptr.pointer->value`，字符串用 summary、标量直接显示；
  Box 在 lldb-dap 20 常显示为裸指针，暂不猜。dapui tests 181 passed。

- Rc/Arc inner value 和 HashMap/HashSet 条目数 `{N}` pretty 已加；
  dapui tests 182 passed；api-check 全绿。

- 补充 &String / &mut String / &&str；Box<T> 在 adapter 报告 Box 类型时用 `*name` 解引用。
  dapui tests 182 passed；api-check 全绿。

- BTreeMap/BTreeSet 长度：evaluate `name.length`，显示 `{N}`。
- dapui tests 182 passed；api-check 全绿。

- Option/Result 变体：用 lldb 20 `$variant$0` 的 `$discr$` 经验规则（0/高位 ⇒ 第一个变体），
  显示 Some/None/Ok/Err；失败回退原始树。dapui tests 184 passed。

- Option/Result 内部值：取 chosen variant 的 value/__0，深度 2；显示 Some(42)/Ok(7)，
  None 无内部值；失败回退变体名。dapui tests 185 passed。

- Option/Result inner value：chosen variant 的 value/__0（深度 2）；Some(42)/Ok(7)，
  失败回退变体名。dapui tests 185 passed；api-check 全绿。

- VecDeque/LinkedList 也识别为序列长度（evaluate `.len`）；dapui tests 185 passed。

- Vec/slice primitive 前 8 项：eval pointer + readMemory + base64 解码；显示 [1, 2, 3]
  或 [.., …]；失败回退 [N]。dapui tests 186 passed。

- 新增 `pretty` 语言数组配置（默认 `["rust"]`，`items:"string"`）：
  未列出的语言不跑 Rust 美化，也不做 Rust 类型缩短；旧 `rust_pretty` 仅兼容。
  dapui tests 187 passed；api-check 全绿。

- DAP session 增加 language：Client.language，启动配置/语言模板/重启传递，
  dap-session 事件与 sessions() 快照带 language；dapui pretty 优先用 session.language，
  再退回当前 buffer language。helix-term 364 passed；dapui 187 passed。
