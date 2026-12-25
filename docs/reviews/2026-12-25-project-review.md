# 2026-12-25 项目代码审核报告

> 范围：`/home/muyang/code/rs/helix`（Helix 定制分支：JS 插件系统、zellij 式窗格、终端、DAP、server-manager、内置 JS 插件）。
> 性质：只读审核，不改源码。基线 `master` @ `b20551647`，工作树初始仅含未跟踪目录 `.handoff/`、`.litopencode/`、`docs/superpowers/`。
> 方法：5 条并行只读子通道（A 运行时/协议、B 编辑器界面/终端、C DAP/server/核心接口、D 内置插件/契约文档、E 测试与静态扫描），主会话对全部 S1/S2 关键项回读源码复核。
> 标记：`✔` = 主会话已回读源码或复跑确认；`△` = 通道静态分析结论（源码位置明确，未独立复跑）。本次未运行全量集成套件（约 22 分钟）。

## 1. 结论摘要

现有测试与静态门禁全绿（Rust 单元测试 861 项通过、node 插件测试 221 项通过、`clippy` 0 警告、`api-check`/`api-idl`/`protocol-schema` 通过），但源码审计发现 **9 个 S1 阻断级问题**，集中在三条主线：

1. **安全/信任边界失效**：`Process` 隔离实际是线程；权限种子可被 `helix.plugin("别名", ...)` 绕过；`helix.run_command` 原生回退不检查能力；DAP 构建命令与 `helix.dap.launch/attach` 绕过 workspace-trust；tar 解压可符号链接逃逸。
2. **崩溃/无界资源**：JS 控制的数组长度直接进入 `Vec::with_capacity` 可致分配器 abort；UI 节点递归解析无深度/节点数上限；文件 watcher 防抖从不清理 `pending`，重复回调且内存无界增长。
3. **状态机/编码缺陷**：协议 inflight 请求按数组下标引用运行时，卸载后越界 panic；空选区下溢；浮动叶子永远截获键鼠事件；终端按键转换丢 Alt/Shift+Tab；DAP 转录按字节截断 UTF-8 panic、多会话路由错乱、UI 事件循环内 await adapter 往返。

修复建议顺序见 §6。

## 2. S1 阻断级发现

- **[S1-1] `Process` 运行时不是进程，隔离承诺不成立** ✔
  位置：`helix-plugin-host/src/lib.rs:2303-2324`、`helix-plugin-host/src/main.rs:1-40`。
  机制：`IsolatedPluginHost::spawn_with_wake` 用 `std::thread::Builder::spawn` 起线程；超时 `mark_dead()` 只丢下 `JoinHandle`，既不 join 也不 kill。`helix-plugin-host` 二进制在全仓库没有任何启动点（仅自身引用）。死循环 JS 在超时后仍持续占用 CPU/内存，反复 reload 会泄漏线程；in-process 路径下 Boa 栈溢出/panic 直接带崩编辑器。
  触发：任何插件命令 `() => { while (true) {} }` 超时后线程继续存活。
  建议：真正 spawn `helix-plugin-host` 子进程，用 stdio 帧通信，超时/卸载时 kill 并回收；在实现前不要对外宣称 `process` 提供崩溃/超时隔离。

- **[S1-2] 权限种子可按插件名别名绕过** ✔
  位置：`helix-js/src/permissions.rs:237-247,254-265,578-593`；`helix-js/src/commands.rs:89-97,1138-1151,1200-1235`。
  机制：`host_locked` 只锁定被种入的精确插件名。脚本内调用 `helix.plugin("alias", { permissions: { process: true, fs_read: true, ... } })` 会把 `current_owner` 与 `last_declared` 改成 `"alias"`，并为 `"alias"` 插入一份未受限 manifest；随后注册的命令/事件绑定到 `"alias"`，`verdict()` 按该 manifest 放行。静态 manifest 与运行时声明的权限不一致时仅告警（`commands.rs:1100-1113`），不拦截。
  触发（零权限 worker）：`helix.plugin("alias",{permissions:{fs_read:true}}); helix.register_command("leak",()=>helix.echo(helix.read_file("/etc/hostname")));`
  建议：权限集按 worker/加载身份保存为权威值，worker 内拒绝把 owner 切换到未种入的名字，脚本声明的 permissions 不得覆盖静态/宿主权限。

- **[S1-3] `helix.run_command` 原生回退绕过 `CAP_EDITOR`** ✔
  位置：`helix-js/src/commands.rs:1538-1555`；对照 `helix-js/src/command_api.rs:376-383`（`helix.command.run` 有 `check(CAP_EDITOR)`）。
  机制：JS 注册表找不到命令名时直接向 `native_command_queue` 推 `NativeCommandReq{kind:Auto}`，不检查任何能力。核心会解析 typed 别名，包括 `sh`/`!`/`pipe`/`write`。
  触发：零权限插件执行 `helix.run_command("sh 'id > /tmp/pwn'")`。
  建议：原生回退前调用与 `js_command_run` 相同的 `permissions::check(CAP_EDITOR)`；同时审计 `helix.open_file`、`helix.buffer_open`、`helix.buffer.save` 的能力边界。

- **[S1-4] DAP 构建命令在 workspace-trust 检查之前执行** ✔
  位置：`helix-term/src/commands/dap/start.rs:36-43`（唯一 trust 检查）、`:893-952`（`dap_build_run` 执行 `sh -c <build>`）、`:1091-1127`（`launch_or_build` 先建后起）、`:284-313`（`BuildPolicy::Always`）。
  机制：`launch_or_build` 在调用 `start_session_with` 之前就运行 `dap_build_run`；`build` 可来自工作区 `.vscode/launch.json` / `.helix/launch.toml`。不受信任工作区执行 `:debug-start` 时，构建 shell（以及 cargo 的 `build.rs`）先于 trust 拒绝运行。`write_launch_toml_once` 也会向未受信任工作区写 `.helix/launch.toml`。
  建议：在 `launch_or_build`/`start_with_launch_config` 入口（构建解析与写文件之前）做 `TrustQuery::Dap` 检查。

- **[S1-5] `helix.dap.launch` / `attach` 完全没有 workspace-trust 检查** ✔
  位置：`helix-term/src/commands/dap/dispatch.rs:1213-1272`（`dispatch_dap_start` 直接 `Registry::spawn_raw`，并用调用方 `params.args` 覆盖参数）。
  全 `commands/dap` 目录中 `workspace_trust` 仅出现在 `start.rs:38-39`。
  建议：`dispatch_dap_start` 与 `StartDebugging` 子会话启动前复用同一 trust 门禁。

- **[S1-6] JS 控制的数组/对象长度直接用于 `Vec::with_capacity`，可致分配器 abort** ✔（样式已复核，其余位置同类）
  位置：`helix-js/src/picker.rs:35-39,433-438`；同类：`popup.rs:572,1680,2334-2338`、`objects_api.rs:339-343`、`dialog.rs:1252-1257`、`lsp.rs:239-243`、`server_tasks.rs:208-212`。
  机制：`{length: 1099511627776}` 通过 `as_number() as usize` 变成容量上限；Rust 分配失败直接 abort 进程。`picker.define` 只检查 `length` 属性存在，不要求 `is_array()`。
  建议：所有 JS 派生长度先对照小上限（协议 UI 节点上限、picker 行数上限等）并校验数组类型，使用 `try_reserve` 返回 JS 错误而非 abort。

- **[S1-7] UI 节点解析递归无深度/节点数上限，主宿主未在解析期校验** ✔
  位置：`helix-js/src/popup.rs:1973-2009`（`parse_node` 递归）、`:2320-2351`（`parse_children`）；校验器 `helix-protocol/src/ui.rs:138-189` 仅在 `helix-term/src/plugin_protocol.rs:2219`、`helix-plugin-host/src/lib.rs:1882` 被调用。
  机制：深层嵌套对象在 `parse_node` 递归阶段即栈溢出；宽树无界分配并注册 handler。校验即使后续运行也已来不及。
  建议：向解析函数传入深度与节点数上限，超限立即报错；缓存前调用 `validate_ui_tree`；`prompt_template`/`picker_template` 同样处理。

- **[S1-8] 文件 watcher 防抖从不清理 `pending`：重复回调与内存无界增长** ✔
  位置：`helix-term/src/plugins_watch.rs:63-94`。
  机制：`debounce_forward` 在 500ms 超时与通道断开时调用 `flush(&pending, ...)`，但 `flush` 只遍历不清理；首次事件之后每 500ms 都会把不断累积的整个事件向量重新发送给 JS。`pending` 在 watcher 生命周期内持续增长。
  触发：`helix.watch(...)` 后修改一次文件，等待 1–2 秒即可观察到重复 `create/modify` 回调与线性内存增长。
  建议：`flush` 用 `std::mem::take(&mut pending)` 或发送后 `clear()`；对事件去重/限流并设上限；同时修正 `event_to_change` 对 rename `From` 事件的路径取法（`:99-114`）。

- **[S1-9] tar 解压未拒绝符号链接/硬链接，可逃逸目标目录** ✔
  位置：`helix-servers/src/archive.rs:132-149`（仅判断 `is_dir`，其余直接 `e.unpack(&dest)`）。
  机制：tar 条目类型不受限；`link -> /tmp/out` 后跟 `link/pwn` 会经 `create_dir_all` 跟随符号链接写到 `out_dir` 之外。注释声明的“不逃逸”不成立。
  建议：拒绝 symlink/hardlink/设备/FIFO 条目，或先规范化父路径并校验仍位于 `out_dir` 下；增加恶意 tar 用例。

## 3. S2 严重缺陷

### 3.1 插件运行时/协议（A 通道）

- **[S2-1] `SnapshotDelta` 在校验 revision 之前就改缓存；Layout/Config 无 revision 校验** ✔
  `helix-plugin-host/src/lib.rs:1054-1103`：`cache_buffers`/`cache_diagnostics`/`cache_layout`/`apply_plugin_overrides_in` 先执行，之后才对 Buffer/Diagnostics 检查 `base_revision`；被拒的旧 delta 已污染缓存。Layout/Config 的 `published_kind` 恒为 `None`，旧 delta 会被直接接受。
  建议：先校验再写入；为所有资源记录 revision 或明确拒绝不支持修订的类型。

- **[S2-2] 协议 worker 丢弃多数 `UiRequest`，Promise 永不 settle 并拖慢后续 RPC** ✔（`UiRequest::BufferText` 已确认存在且未转发）
  `helix-plugin-host/src/lib.rs:352-495`（末尾 `_ => {}`）；`helix-js/src/types.rs:627-628`。`BufferText`、`Watch/Unwatch`、`ObjectOp`、`ContentOp`、`SetTheme`、`Fold*`、pane 操作等均被静默丢弃。`js_buffer_text` 已压入 resolver，Promise 永不完成，`settle_async_promises`（`:517-551`）随后每次命令空等 2 秒。
  建议：为每个 `UiRequest` 变体显式转发或返回错误并清理对应 resolver；加双传输变体对齐测试。

- **[S2-3] 长生命周期 `spawn` 回调被当成挂起 Promise：每次 RPC 延迟约 2 秒；`onExit` 抛错跳过清理** △
  `helix-js/src/shell.rs:1240-1245,720-729,1370-1384`；`helix-plugin-host/src/lib.rs:517-551,655`。`has_pending_promises_in` 以 `terms` 非空判挂起，子进程存活期间恒为真；`onExit` 抛错时 `?` 提前返回，跳过 `terms`/`term_workers`/`term_masters` 清理，延迟永久化。
  建议：区分待完成 Promise 与活动子进程注册；用 drop guard 保证清理。

- **[S2-4] 管道/PTY worker 阻塞在 `write_all`/`child.wait()`，忽略 `Kill`，孙进程残留** △
  `helix-js/src/shell.rs:224-300,571-599`：stdout/stderr EOF 后直接阻塞 `child.wait()`，不再轮询 `stdin_rx`，后续 `TermCtrl::Kill` 无法被消费；stdin/master 写为阻塞调用，子进程不读输入即卡死循环；kill 仅杀直接子进程，未杀进程组。
  建议：单事件循环持续轮询控制通道，使用 `try_wait`/超时，按进程组 kill，写操作有界/非阻塞。

- **[S2-5] 事件/回调异常泄漏 `current_owner`；多类回调缺少 owner 包装** △
  `helix-js/src/commands.rs:2340-2380`（`?` 早退跳过 `restore_owner`）；`helix-js/src/popup.rs:2489-2502`（`onClose` 前已 forget owner）；`input.rs:163-182,219-238`（`onChange` 未用 owner）；`permissions.rs:309-319`、`defer.rs:101-112`（`with_user_context`/`pump_due` 非 RAII）；`dialog.rs:970-1046,1231-1293`。
  建议：统一 RAII owner guard；`with_callback_owner` 覆盖所有注册回调；异常路径也必须恢复。

- **[S2-6] 各 worker 终端 ID 从 1 开始，跨 worker/宿主冲突** △
  `helix-js/src/popup.rs:686-709,797-808`；`helix-plugin-host/src/lib.rs:416-429`；`helix-term/src/commands/typed/ui_requests/term.rs:20-38`（`ensure_terminal_pty_in` 发现 `pty_id` 已存在直接返回 `Ok(())`，`host.rs:667`）。第二个 worker 的 `pty_id=1` 会复用第一个 worker 或本地终端。
  建议：宿主统一分配/重映射 `pty_id`，冲突显式报错。

- **[S2-7] `helix.load` 可读取并执行插件根之外任意路径，且按路径推导 owner** △
  `helix-js/src/commands.rs:524-568,676-690`（相对路径拼当前加载路径，绝对路径直通，`read_to_string` 无能力检查）；`helix-js/src/permissions.rs:475-484` 从路径尾段推导插件名。
  建议：规范化并限制在 `plugin_roots` 内（外部路径要求 `fs_read`）；不要从任意文件路径推导 owner。

- **[S2-8] `CapabilityBroker::EditPropose` 不检查 `Capability::Editor`，未知文档按 revision 0 接受** △
  `helix-plugin-host/src/lib.rs:1770-1776,1856-1862`；`helix-protocol/src/lib.rs:71-101`。`require(Editor)` 在 broker 中完全不存在；`revisions.get(doc_id).unwrap_or(0)` 允许任意 doc；接受提案后不递增 revision。
  建议：dispatch 前检查 `Capability::Editor`，拒绝未知 doc，更新 revision 并校验编辑区间。

- **[S2-9] `write_plugin_file` / `copy_plugin_file` 可经符号链接逃逸插件根** ✔
  `helix-js/src/state.rs:1512-1527,1543-1558` 仅做词法 `check_plugin_rel`；对照 `remove_plugin_file_in` 在 `:1481-1486` 有 canonicalize 校验。根内 `link -> /tmp/out` 可使写入落到 `/tmp/out/pwn.txt`。
  建议：写入/复制前规范化父目录并校验仍在真实根内，或拒绝符号链接组件（`O_NOFOLLOW`）。

- **[S2-10] `JsHost`/`HostState` 引用环泄漏每个 Boa realm；根设置重复 `Box::leak`** △
  `helix-js/src/host.rs:524,692-698`（无 `Drop`）；`helix-js/src/state.rs:737-742,802-805,1696-1699`。每次 worker 创建/重建泄漏整个引擎；`set_plugin_roots` 等每次调用都泄漏内存。
  建议：引擎数据保存 `Weak<HostState>` 或在 Drop 中显式断环；用 `Rc`/`Arc` 替代 `Box::leak`。

- **[S2-11] `Frame` untagged 解码总把带 `id` 的请求判成 `Response`** ✔
  `helix-protocol/src/lib.rs:537-544`。`Response` 仅要求 `id` 且忽略未知字段，排在首位，`{"id":1,"method":...}` 会被解成空 `Response`。
  建议：调整变体顺序或加 `deny_unknown_fields`/显式标签，并补全三种帧往返测试。

- **[S2-12] 已 drain 的 watcher/server-task 事件在首个回调异常时丢失；server-rows 回调泄漏** △
  `helix-js/src/watch.rs:92-129`、`server_tasks.rs:156-163`、`server_rows.rs:189-198`：循环内 `?` 提前返回，剩余事件丢弃，一次性回调未移除。
  建议：逐条投递并收集错误（或回填未投递事件），回调移除放进 guard。

- **[S2-13] `layout_api` 对可被 monkey-patch 的 `JSON.parse` 结果直接 `unwrap()`** △
  `helix-js/src/layout_api.rs:677,681,817`（`js_json_parse` 走全局 `JSON.parse`，`:569-584`）。插件覆盖 `JSON.parse` 返回 `null` 即在 `pane.list` 等路径 panic；in-process 无 panic 边界会带崩编辑器。
  建议：返回 `Result`/错误传播，禁止对 JS 返回值 `unwrap`。

### 3.2 编辑器 UI/终端（B 通道）

- **[S2-14] inflight 模板/输入用数组下标存运行时，卸载/重载后越界 panic** ✔
  `helix-term/src/plugin_protocol.rs:44-49,662-694`（`self.runtimes[inflight.runtime]`）、`:1191-1264`（`unload_all_runtimes` drain、`unload_runtime` remove 不清理/重映射 `inflight_templates`/`inflight_inputs`）。
  建议：用稳定 runtime id/name 作键，或在卸载/重载时清理并向对应请求回错。

- **[S2-15] 空选区列表导致 `ranges.len() - 1` 下溢 panic** ✔
  `helix-term/src/commands/typed/ui_requests/object.rs:32-48`。`helix.buffer.set_selection(id, [])` / `window.set_selection` 可直接触发。
  建议：空输入返回错误或 no-op，构造 `Selection` 前校验非空。

- **[S2-16] 存在浮动叶子时事件永远优先给最高 z 的 float，忽略 active 与鼠标坐标** ✔
  `helix-term/src/ui/layout.rs:2452-2458`。焦点切到平铺窗格后键盘仍进 float；点击 float 外的平铺窗格也会被 float 的 `PluginTerminal::local_select` 截获（坐标被夹进网格，`plugin_terminal.rs:1254-1265`）。
  建议：仅当 float 处于 active 或鼠标点在其矩形内时才路由给 float；否则按 active/命中叶子分发。

- **[S2-17] 终端按键转换忽略 Alt、Ctrl 非 ASCII 截断、缺 Shift+Tab/F 键** ✔
  `helix-term/src/ui/plugin_terminal.rs:579-621`。Alt+x 发送明文 `x`；`Ctrl+é` 经 `as u8 & 0x1f` 变为 `0x09`；`Shift+Tab` 返回 `None`。
  建议：Alt 发 `ESC` 前缀；Ctrl 仅对 ASCII 特殊处理；`Shift+Tab` → `\x1b[Z`；补齐功能键或显式忽略。

- **[S2-18] `SplitLeaf`/`pane.open` 创建终端叶子时不建 PTY，丢弃 `cmd`** ✔
  `helix-term/src/commands/typed/ui_requests/ui_op.rs:141-195`（`..` 丢弃 `SplitLeafReq.cmd`，`PluginTerminal::new(id, id, size)` 未调用 `ensure_terminal_pty_in`）；`pane.rs:89-127`。
  建议：把 cmd/argv/cwd/env 带入 `UiOp::SplitLeaf` 并走与 `open_terminal` 相同的 PTY 创建路径。

- **[S2-19] `open_terminal` 先启动 PTY 后校验 `side`/`cmd`/`at`，校验失败留下孤儿进程** ✔
  `helix-term/src/commands/typed/ui_requests/term.rs:29-66`。
  建议：先完成全部字段校验再创建 PTY，或在错误路径 kill/注销。

- **[S2-20] 全局插件键位增删不清理 merged 缓存** ✔
  `helix-term/src/keymap.rs:502-531`（`insert_binding_owned`）、移除路径、缓存 `:607-612,657-666`、使用 `:978`。局部绑定会清缓存，全局不会；已有局部/文件类型绑定的缓冲区看不到新的全局绑定/解绑。
  建议：每次全局 map 变更后调用 `clear_merged_cache()`。

- **[S2-21] 布局/测量按 `chars().count()` 而非显示宽度，CJK/emoji 换行截断错位** ✔
  `helix-term/src/ui/comp_layout.rs:104-160,175-238,359-451,826-831,844-960`，而 `DiffRenderer` 用 `unicode_width`。宽字符导致换行/裁剪溢列、行拼接错位、可能切断 grapheme。
  建议：统一以 grapheme/显示宽度做换行、截断、测量与 Row 裁剪。

- **[S2-22] `Scroll` 用 `u16::MAX` 作为子布局高度，可分配约 65535 行空白** ✔
  `helix-term/src/ui/comp_layout.rs:240-276`（`:247,263`）。内部含 flex 子节点时 `layout_col` 按 65535 行分配，耗 CPU/内存并把真实内容挤出窗口。
  建议：传入实际可用高度/剩余高度。

- **[S2-23] 命中表 `measure()/place()` 不考虑 flex 分配，与渲染位置不一致** △
  `helix-term/src/ui/comp_layout.rs:281-409` vs `:904-1028`（`layout_col`/`layout_row` 按 flex 分配）。含 `flex` 子节点的 Row/Col 点击区域偏移。
  建议：渲染与命中共享一次几何计算，或让 measure 感知 flex。

- **[S2-24] `apply_patch_batch` 在应用成功前就切入 proxy 模式，首次失败后表面永久空白** ✔
  `helix-term/src/ui/js_surface.rs:217-238`。错误批次（surface id 不匹配、旧 revision、畸形 patch）之后 `state.proxy` 仍为 `Some`，`refresh` 不再回退 JS 渲染。
  建议：仅在 `apply_batch` 成功后安装 proxy，失败时清除/保持原状态。

- **[S2-25] 非 proxy JS 弹窗不随终端尺寸变化重新布局；宽度按字符数、高度未 clamp** △
  `helix-term/src/ui/plugin_popup.rs:367-403`。
  建议：记录上次视口并对非 proxy 同样触发刷新；使用显示宽度并限制高度 ≤ 视口。

- **[S2-26] 若干关闭路径直接丢弃组件而不通知 JS 宿主（`onClose` 不执行、状态残留）** △
  `helix-term/src/ui/plugin_panel.rs:15-31` 无 `Drop`；`compositor.rs:1848-1851,3494-3515` 直接 drop `PluginPanel`；`ui/popup.rs:621-623` 的通用 Esc/Ctrl-C 关闭只 `compositor.remove(id)`（注意 `plugin_popup.rs:152,319`、`plugin_panel.rs:226,408` 已有显式通知路径，缺陷在通用/兜底路径）。
  建议：集中关闭入口统一调用 `close_popup_in`/`close_panel_state_in`，组件 Drop 兜底清理。

- **[S2-27] 无 `host_state` 的 `PluginTerminal` 关闭时不 kill PTY** △
  `helix-term/src/ui/plugin_terminal.rs:1552-1564`：仅 `host_state.is_some()` 时执行 `term_kill_with`/注销。
  建议：保存独立 pty 句柄/token，Drop 时总能终止。

- **[S2-28] 零尺寸窗格仍向 PTY 发 1x1 尺寸，光标写入越出矩形** △
  `helix-term/src/ui/plugin_terminal.rs:1664-1696`、`plugin_panel.rs:568-575`（只判 `height == 0` 不判 `width == 0`）。
  建议：宽或高为 0 时跳过渲染、PTY resize 与光标绘制，并裁剪到 `area`。

- **[S2-29] UI 线程同步等待协议 worker，慢/挂死 worker 阻塞按键与绘制** △
  `helix-term/src/ui/ui_proxy.rs:293-361`（每次 proxy 按键 15ms）、`compositor.rs:3058-3108`（关闭 500ms）、`keymap.rs:133-160`（250ms hint）。
  建议：改为非阻塞入队+回调/轮询，超时只留在后台边界。

- **[S2-30] `FocusLeaf` 未同步 `editor.views.focus`，`helix.pane.focus` 后编辑目标错误** △
  `helix-term/src/commands/typed/ui_requests/ui_op.rs:309` 只调 `compositor.focus_leaf(id, js)`。
  建议：调用 `sync_editor_focus(editor)`（`RestoreLayout` 分支 `:321` 已有此调用可对照）。

- **[S2-31] `RestoreLayout` 先写缓存后校验；成功后缺 `sync_layout_cache`/事件** ✔
  `helix-term/src/commands/typed/ui_requests/ui_op.rs:310-327`：先 `cache_layout(&json)` 再解析/恢复，失败时缓存与真实树分叉；成功分支只 `sync_editor_focus` + folds。
  建议：校验/恢复成功后再写缓存，并补 `sync_layout_cache` 与 `layout-change`/panes 同步。

- **[S2-32] `cursor_change` 不含文档身份；`selection-change` 只在光标移动分支发出** △
  `helix-term/src/plugins_cursor.rs:10-27`、`application.rs:2169-2190`。
  建议：跟踪 `(doc_id,row,col)`，并独立判断选区变化。

- **[S2-33] 终端选区覆盖整格样式丢前景/粗体/斜体** ✔
  `helix-term/src/ui/plugin_terminal.rs:1341-1344`：`Style::default().bg(c)` 替换整个样式，与注释“只换底色”不符。
  建议：修改现有样式的 `bg` 字段。

- **[S2-34] Shift 强制本地选择时，点击抬手仍向 PTY 发送鼠标释放** △
  `helix-term/src/ui/plugin_terminal.rs:1213-1242,1279-1294`：`local_select` 对单击 Up 返回 `None`，随后落到 `Some(report)` 分支写 PTY。
  建议：`force_local` 分支本地处理后直接 Consumed/Ignored，不再转发 report。

- **[S2-35] Esc 被内容忽略且 `delegate_unhandled == false` 时转发两次** ✔
  `helix-term/src/ui/popup.rs:626-632`：626 已经 `forward_to_contents`，631 再次调用。JS `onKey(Esc)` 副作用执行两遍。
  建议：删除第二次转发。

- **[S2-36] `node_key` 多个分支吞掉派发错误，可能双分发** △
  `helix-term/src/ui/js_surface.rs:696-780`：除 Enter 分支外未 `set_error`，错误被忽略后键继续落到容器级 onKey。
  建议：所有分支一致处理 `Err`（报错并消费）。

- **[S2-37] `ui_proxy` 接受相同 revision 的重复批次，非幂等 patch 会重复插入** ✔
  `helix-term/src/ui/ui_proxy.rs:101-106` 仅拒绝 `batch.revision < self.revision`。
  建议：拒绝 `<=`（或仅允许空 patch 的同版本）。

- **[S2-38] 渲染热路径大量逐帧分配与重复 JS 调用** △
  `plugin_terminal.rs:374-381`（每可见格新建 `String`，约 2000 次/帧）、`:1647-1663`（每帧构造 JSON 快照并注册闭包）、`comp_layout.rs:713-724`（整区清格）、`plugin_panel.rs:561-575`（终端覆盖时仍渲染正文）、`editor.rs:830-863`（每帧每文档同步调用 `helix_js::bufferline_icon`）。
  建议：复用缓冲、按脏状态更新、缓存图标/快照。

- **[S2-39] 状态栏替换模式宽度用 `u16` 相加，超长插件段溢出** △
  `helix-term/src/ui/statusline.rs:285-347`。建议改 `usize`/`u32` 并 clamp。

### 3.3 DAP / server-manager / LSP 接口（C 通道）

- **[S2-40] DAP 转录按字节 4000 截断，UTF-8 边界处 panic** ✔
  `helix-dap/src/transcript.rs:23`：`&body[..4000]`。响应 body >4000 字节且含多字节字符即可触发。
  建议：按字符边界截断（`floor_char_boundary`），补回归测试。

- **[S2-41] `select_thread_id` 在 `stackTrace` 失败后对缺失键索引 panic** ✔
  `helix-view/src/handlers/dap.rs:75-88`（`fetch_stack_trace` 错误时早退不插入，随后 `debugger.stack_frames[&thread_id]`）；`helix-term/src/commands/dap/pickers.rs:247` 同样直接索引。
  建议：改用 `.get(&thread_id).and_then(|f| f.first())`，失败时清空 `active_frame` 并提示。

- **[S2-42] 非活动会话的 `stopped` 事件会写坏当前活动会话** ✔
  `helix-view/src/handlers/dap.rs:261` 调 `select_thread_id(self, tid, true)`，而 `select_thread_id`（`:65-78`）用 `debugger!(editor)` 取活动 client，而非事件来源会话；多会话时把别的会话的线程 id/栈写进活动会话，通常还会触发 S2-41 的 panic。`dispatch.rs:256-262,283-285,405-420` 的 resume 回调同样操作“当前活动”而非发起会话。
  建议：把 `DebugAdapterId` 传入 `select_thread_id`/`fetch_stack_trace` 与回调，按会话 id 查找并在会话已消失时忽略。

- **[S2-43] `DapIntent::StartRequest` 不带会话 id，compound/并发启动把 launch/attach 发给错误会话** ✔
  `helix-term/src/commands/dap/start.rs:113-116`；`dispatch.rs:65-82` 取 `get_active_client()`。每个 `start_session_with` 插入时都设为活动；并发启动时两个请求都发给最后插入的会话。
  建议：意图中携带会话 id，派发时用 `get_client_mut(id)`。

- **[S2-44] DAP 事件处理在 UI 事件循环线程内 await adapter 往返（每请求 20 秒超时）** ✔（调用点已复核）
  `helix-term/src/application.rs:2308-2309` 直接 await `handle_editor_event`；`helix-view/src/handlers/dap.rs:232-242`（`Threads` + `stackTrace`）、`:664,678-687`（逐文件 `sync_breakpoints` + `configurationDone`）、`:732-738`（`disconnect`）、`:836-870`（`StartDebugging`）。慢/挂死 adapter 每个请求冻结输入与渲染最长 20 秒。
  建议：adapter I/O 移到后台 job，回调更新 Editor 状态。

- **[S2-45] server-manager 变更不会触发运行时语言重载** ✔
  `helix-term/src/application.rs:920-941`：`let managed_dirty = false;` 写死；`ServerService.revision()` 从未被查询；`:server sync` 打印“运行时挂接已刷新”但未强制 reconcile。安装/卸载后 `syn_loader` 仍无对应 LSP/格式化器/DAP，直到 `:config-reload`/重启。
  建议：记录上次应用的 service revision，变化即设 `managed_dirty = true` 或直接调用 `reconcile_language_overlays(true)`。

- **[S2-46] zip 解压 `by_index(i).unwrap()` 可被畸形归档 panic；解压无大小上限** ✔（unwrap 已确认）
  `helix-servers/src/archive.rs:106-113`（`unwrap`）、`:8-56`（整包读入内存并一次性解压 gzip/xz/zstd 到 `Vec`）。
  建议：用 `?` 传播错误；流式解压并对归档/解压后大小设上限。

- **[S2-47] DAP 错误响应丢弃 adapter 的 `message`** △
  `helix-dap/src/transport.rs:185-200`（`success:false` 转 `Err(Other(format_err!("{:?}", res.body)))`），`client.rs:1539-1547,1646-1652` 中读取 `response.message` 的分支不可达；用户看到 `None`。
  建议：错误信息包含 `res.message` 或让失败响应返回给 `call_impl`。

- **[S2-48] DAP `PathMapping` 根映射拼错分隔符** △
  `helix-dap/src/client.rs:146-172`：`from="/"` 时 `rest` 无前导 `/`，`format!("{to}{rest}")` 在 `to` 不以 `/` 结尾时得到 `/home/me/projsrc/main.rs`；Windows `C:\` 同理。
  建议：按 `to` 末尾分隔符做 join，补根前缀测试。

- **[S2-49] 折叠请求与拉取诊断共用同一取消控制器** △
  `helix-term/src/handlers/lsp_folds.rs:35` 使用 `doc.pull_diagnostic_controller.restart()`；`helix-view/src/document.rs:279-284` 只有 `color_swatch_controller` 与 `pull_diagnostic_controller`。二者互相取消，折叠范围或诊断丢失。
  建议：为折叠新增独立 `TaskController`。

- **[S2-50] `helix.dap.launch/attach` 失败不释放预留槽；成功不记录 start 信息** △
  `helix-term/src/commands/dap/dispatch.rs:1264-1295`、`start.rs:50`：错误分支不清理 `reserve()`；成功只设置 `caps`，不调用 `remember_start`/记录 language/build，`:debug-restart` 拒绝且 sessions 快照无 program。
  建议：所有错误分支释放槽位；插入回调时记录启动信息。

- **[S2-51] `:debug-terminate` typed 路径静默失败且异常时不 teardown** △
  `helix-term/src/commands/typed.rs:3126-3133` → `dispatch.rs:1372-1381`（`id: 0`）→ `apply_dap_side_effects`（`:627-629`）错误分支对 id 0 不提示；`sessions.rs:39-48,90-92` 只在成功回调 teardown，超时/流关闭后 client 残留；`DapAction::Terminate` 移除 `active_id()` 而非请求目标。
  建议：id 0 错误要 `set_error`；无论成功/终止失败都 teardown 目标会话；携带目标 id。

- **[S2-52] 断点重映射保留旧 `adapters` 且不刷新视图；响应竞态与行冲突覆盖** △
  `helix-view/src/breakpoint_remap.rs:71-78`（移动后不清 `adapters`/不 `refresh_view`，旧 adapter id 的 `changed` 事件把断点拉回旧行，`helix-dap/src/breakpoints.rs:262-291`）；`:394-425` 用当前断点列表 zip 响应（请求期间增删改会错绑）；`:420-421,290` `map.insert(line,..)` 覆盖同行的另一断点；`:212-225` 跨会话 id 回退。
  建议：重映射后清 adapters 并刷新；按请求快照匹配响应；冲突合并或拒绝；按会话限制回退查找。

- **[S2-53] `dap_config` 合并丢失 TOML `build`；JSONC 不支持尾逗号** △
  `helix-term/src/dap_config.rs:190-208`（同名片 TOML 覆盖未合并 `slot.build`）；`:441-445,561-604`（仅去注释未去尾逗号），标准 VS Code `launch.json` 尾逗号会整体解析失败。
  建议：合并 `build`；在字符串外剥离尾逗号并补测试。

- **[S2-54] 外部终端 `runInTerminal` 丢弃 `Child`，产生僵尸进程** △
  `helix-term/src/commands/dap/terminal.rs:99-119`。建议保留 Child 并在空闲/退出时 `try_wait`/reap，或后台等待线程。

- **[S2-55] 畸形 `capabilities` 事件把 `caps` 置空，后续 `capabilities()` expect panic** △
  `helix-dap/src/client.rs:935-946`（反序列化失败存 `None`）、`:589-591`（`expect("debugger not yet initialized!")`）。
  建议：合并失败时保留旧能力；`capabilities()` 返回 `Option`。

- **[S2-56] server-manager recipe 路径字段未校验，可越出 managed 根** △
  `helix-servers/src/manifest.rs:426-430,483-508,552`；`plan.rs:116-117`；`executor.rs:75,225,249`（`join(bin_rel)`/`join(bin_name)` 无 `safe_relative`）。`bin-name="../evil"` 可在 managed 根外建链/写 `.meta`/chmod。
  建议：manifest 边界拒绝含分隔符、`..`、绝对路径、盘符的字段；执行器统一 `safe_relative`。

- **[S2-57] `apply_install_tool` 在 `replace_link` 失败时跳过回滚；先删旧链再建新链** △
  `helix-servers/src/executor.rs:360`（错误直接传播，已有归档路径的回滚在 `:250-258` 未复用）；`replace_link` `:57-71` 先删除旧链接。
  建议：把 `replace_link` 纳入同一回滚闭包；先建临时链接再原子替换。

- **[S2-58] `:server update` 忽略版本参数；needs-version recipe 无法更新** △
  `helix-term/src/commands/typed/server_ops/mod.rs:99`、`update.rs:51`（`plan_update(&name, None, opts)`）；`plan.rs:84-98` 要求版本，`install.rs:22-30` 对已安装拒绝；错误提示指向不可达路径。
  建议：转发第二个参数版本并实现 `latest` 解析。

- **[S2-59] 内置 `sh -c` recipe 未引用 `{prefix}`/`{version}`** △
  `runtime/server-manager-builtin.toml:53,163,342,354`；`executor.rs:323-329` 原始字符串替换。managed 根含空格/元字符时失败或注入；版本字符串直接进入 shell。
  建议：shell 转义或改为 argv recipe；校验版本字符集。

- **[S2-60] `tcp_process` 端口 TOCTOU、`unwrap` panic、连接失败泄漏子进程** △
  `helix-dap/src/client.rs:434-471`（`:440` `get_port().await.unwrap()`；固定 `sleep(500ms)`；失败返回时子进程未 kill/reap）。
  建议：传播 bind 错误，轮询连接带超时，setup 失败 `kill_on_drop(true)` 并回收。

- **[S2-61] DAP 请求超时后 `pending_requests` 条目不清理** △
  `helix-dap/src/transport.rs:156-159,211,281-288`；`client.rs:1529-1536` 超时不移除 id。对不回复但存活的 adapter 反复超时会持续增长。
  建议：超时/取消时清理映射（或带 generation 的清理钩子）。

- **[S2-62] 流式构建/DAP 输出不刷新已打开的 `*debug-output*` 缓冲** △
  `helix-term/src/dap_output.rs:55-59`、`application.rs:1250-1262`；`debug_ui::refresh_output` 只在显式命令路径调用。
  建议：输出批次非空且输出缓冲可见时刷新（可去抖）。

- **[S2-63] managed DAP 可执行路径未替换，内置 `dlv` 等安装后无法启动** △
  `helix-term/src/server_projection.rs:129-132` 原样使用 `att.dap_cmd[0]`，`helix-dap/src/client.rs:321` 走进程 PATH，而 managed bin 目录不在 PATH（linter 路径有显式处理）。
  建议：`dap_cmd[0]` 为裸命令且匹配安装二进制时替换为绝对路径，并加投影测试。

### 3.4 内置 JS 插件（D 通道）

- **[S2-64] filetree `reveal` 对嵌套路径失效：懒加载目录未展开就 `find_node` 完整父链** ✔
  `plugins/filetree/plugin.js:1008-1040`（`find_node(panel.tree, parent_parts)`；中间目录 `children: null` 时返回 `null`，整个展开块跳过）。
  建议：从根沿 `parent_parts` 逐级 `ensure_children` 后下降并设 `expanded`，再定位目标。

- **[S2-65] filetree grep 清空查询后旧结果仍被接受（序号未递增）** ✔
  `plugins/filetree/plugin.js:1591-1628`：空查询分支不 `g.seq++`；完成回调只比较 `g.seq === seq` 与 `panel.grep === g`，未比较 `panel.query === q`。
  建议：空查询/重新调度也递增 seq，并在完成时校验当前 query。

- **[S2-66] which-key 作用域弹窗超长时截断内容与 footer，无滚动** △
  `plugins/which-key/plugin.js:769-800`；`plugins/which-key/lib/layout.js:137-147` 把高度压到 `max_body + 3` 但渲染仍塞入全部行+footer，核心 `comp_layout.rs:568-570,647-651` 裁剪。
  建议：使用 `scroll` 节点 + 翻页键位，footer 置于滚动区外。

- **[S2-67] picker `files` 源用 `fs.readTree(".")` 全量遍历，无过滤/上限** ✔
  `plugins/picker/plugin.js:462-474`；`helix-js/src/shell.rs:935-966` 递归遍历不忽略 `.git`/`target`。
  建议：改用 `rg --files`（保留 fallback）并设条目上限。

- **[S2-68] picker grep 用 `/^exit 1/` 判断无匹配，误吞 exit 127（未安装 rg）** ✔
  `plugins/picker/plugin.js:515-518`；filetree 已用严格 `is_no_match`（`plugins/filetree/lib/tree.js:207-214`）。
  建议：共享严格正则 `/^exit 1(:|\s|$)/` 并同步文档示例。

- **[S2-69] picker `changes` 解析 git 输出未处理 quoting/子目录/重命名** △
  `plugins/picker/plugin.js:544-564`：`core.quotePath` 下非 ASCII 路径被转义导致打开失败；路径相对 cwd 而非仓库根；`split(" -> ")` 对含该子串的文件名出错。
  建议：用 `git status --porcelain=v1 -z` 按 NUL 解析，基于 `git rev-parse --show-toplevel` 解析绝对路径。

- **[S2-70] commandline/picker 输入光标定位错误：始终显示尾部，左移时游标落在尾部首字符** △
  `plugins/commandline/plugin.js:114-134`、`plugins/picker/plugin.js:333-347`。
  建议：根据 cursor 计算可见窗口并让光标保持在窗口内。

- **[S2-71] filetree 的 find/filter/grep 输入模式把 Ctrl/Alt 组合当字符输入** △
  `plugins/filetree/plugin.js:1396-1450,1496-1527,1661-1717,1727-1742`（模式分发先于修饰键守卫）。`Ctrl-c` 被追加为 `"c"` 并触发搜索。
  建议：各输入模式开头检查 `key.ctrl || key.alt` 并返回 ignore/特殊处理。

- **[S2-72] filetree `glob_to_regex` 透传字符类，畸形范围抛未捕获异常** ✔
  `plugins/filetree/lib/tree.js:216-248`：`[z-a]` 使 `new RegExp` 抛错并从键处理逃逸。
  建议：校验/转义字符类内容并在构造处 try/catch，错误显示为过滤错误行。

- **[S2-73] filetree 持久化的空 filter 无法覆盖配置默认值** △
  `plugins/filetree/plugin.js:1163-1170`：`if (st.filter)` 忽略空串。
  建议：存在状态条目时（含空串）直接赋值。

- **[S2-74] filetree `:filetree-open <relative-dir>` 使用相对 root；含空格参数被截断** △
  `plugins/filetree/plugin.js:182-193,1148-1162`；`helix-term/src/commands/typed.rs:7088` 按空白切分。
  建议：相对路径基于 cwd 解析为绝对路径；合并剩余参数为路径。

- **[S2-75] `plugin.defer` 缺宿主实现时返回 null，调用方仅判函数存在导致调度永久丢失** △
  `helix-js/src/sdk_prelude.js:420-424`；`plugins/filetree/plugin.js:945-948,1576-1587`、`plugins/plugin-manager/plugin.js:484-486`。
  建议：检查返回 id 是否为 null 并立即回退执行。

- **[S2-76] filetree 重命名/删除在 Windows 走 shell 字符串 + 手写引号** △
  `plugins/filetree/plugin.js:1322-1326,1343-1350`、`plugins/filetree/lib/tree.js:397-407`；`helix-js/src/platform.rs:1-13` 明确说明 cmd 下字符串 shell 不可靠（`%VAR%`/`!` 会展开）。
  建议：Unix 用 argv 形式；Windows 走正确转义的 argv 或专用 fs rename/remove API。

- **[S2-77] which-key 避让几何三处错误：UTF-16 长度、占位 `"*"`、`center` 当左上角** △
  `plugins/which-key/plugin.js:124-160,646,682`；`plugins/which-key/lib/layout.js:5-9`。
  建议：用 `display_width` 与实际键位条文本；为 `box_at` 实现 center 矩形。

- **[S2-78] plugin-manager 安装路径含空格被截断** △
  `plugins/plugin-manager/plugin.js:20-24,284-288`；`helix-term/src/commands/typed.rs:7085-7089`。
  建议：安装参数用 `slice(1).join(" ")` 或带引号 argv 解析。

- **[S2-79] plugin-manager `safeName` 允许 `__proto__`，manifest 原型污染** △
  `plugins/plugin-manager/plugin.js:52-61,329-335,389`。
  建议：拒绝 `__proto__`/`prototype`/`constructor`，使用 `Object.create(null)` 或 `defineProperty`。

- **[S2-80] `readManifestEx` 把任何 `readDir` 失败当空 manifest，后续写操作可能覆盖已有 manifest** △
  `plugins/plugin-manager/plugin.js:69-78`。
  建议：仅 ENOENT 映射为空，其它错误在写路径向上传播。

- **[S2-81] 主文档与类型契约大面积过期（v2、已删除 API、错误权限语义）** ✔（抽样确认）
  `docs/plugin-api.md:3`（要求 `schema_version: 2`）、`:396,1791-1803,1993,2946,3718`（旧 `openSurface` 形态）、`:2313`（`plugin.ui.el` 不存在）、`:3898,3907`（v1/无 permissions 示例）；`docs/plugin-layout.md:221,242`；`plugins/README.md:43,59,100,193`；`plugins/examples/README.md:8,10`；`docs/README.md:18,21`；`docs/architecture.md:20`。实际宿主要求 v3 并 fail-closed。
  建议：统一更新为 v3/新 SDK 示例，核对数量与语义。

- **[S2-82] `plugins/helix.d.ts` 缺 `definePlugin`/插件 SDK 声明，`StatuslineCtx` 缺 `debug`，权限注释与实现相反** △
  `plugins/helix.d.ts:15,718-760,1105-1136,1245-1247`；`helix-js/src/types.rs:974-975`。
  建议：补齐 SDK/模板/`definePlugin` 类型与 `debug` 字段，注释改为 fail-closed。

- **[S2-83] `write_plugin_file` 文档称仅自己插件目录，实际可写整个用户插件根** △
  `docs/plugin-api.md:3926` vs `helix-js/src/state.rs:1512-1526`（`roots.last()` 根下任意相对路径）。
  建议：要么按 `<owner>/...` 限域，要么修正文档并说明根级能力。

- **[S2-84] 插件宽度工具与测试替身偏离真实实现（emoji/框线/组合字符）** △
  `plugins/tools/text.js:5`（宽字符区间不完整，缺 U+1F680 等）；`plugins/tools/test_host.js:25-33` 忽略 `helix.text`；各测试自定义宽度正则。真实宿主用 `unicode-width` + grapheme（`helix-js/src/text.rs:43-96`）。
  建议：测试宿主直接复用真实宽度表，补 emoji/组合字符/框线用例。

### 3.5 静态扫描高风险点（E 通道）

- **[S2-85] `host.rs` 引擎重入 `panic!`；in-process 路径无捕获边界** △
  `helix-js/src/host.rs:1549`（`with_engine_in` 重入 panic）；`helix-js/src/host.rs:803,810,822` 期望不变量。worker 捕获，in-process 直接崩编辑器。
  建议：重入改为返回错误；宿主扩展 downcast 失败不 panic。

## 4. S3 / S4 汇总

| ID | 位置 | 问题与建议 |
|---|---|---|
| S3-1 | `helix-js/src/shell.rs:103,396` | `output.lock().unwrap()` 受毒化后连锁 panic；改用 `unwrap_or_else(PoisonError::into_inner)`。 |
| S3-2 | `helix-js/src/pty/unix.rs:154-177` | `libc::ptsname` 非线程安全，多 worker 并发创建 PTY 存在竞态；改用 `ptsname_r` 或全局互斥。 |
| S3-3 | `helix-js/src/session_runtime.rs:332-376`；`helix-plugin-host/src/lib.rs:1791-1836` | 每个异步 fs effect 起一个新线程且无配额；broker `fs.read` 无大小限制、`process.run` 同步无超时/输出上限。改有界线程池+配额+超时+输出上限。 |
| S3-4 | `helix-js/src/theme.rs:152-189` | 任意插件可覆盖他人 scope，`set_theme({})`/`reset_theme()` 清空所有插件覆盖且不清 `theme_owners`。按 owner 隔离并清理所有权。 |
| S3-5 | `helix-plugin-host/src/lib.rs:2197-2212` | `InProcessPluginHost::request_async` 同步执行，文档却按异步语义调用；明确限制或异步入队。 |
| S3-6 | `helix-plugin-host/src/lib.rs:622-634` | `Activate` 仅返回成功不触发任何 JS 激活钩子/事件；实现激活派发或移除误导。 |
| S3-7 | `helix-plugin-host/src/main.rs:11-35` | 标准输入 `lines()` 无长度上限；非 UTF-8 直接退出；畸形 JSON 不返回错误帧。改 `read_until` 带上限并回错误响应。 |
| S3-8 | `helix-js/src/permissions.rs:44-81`；`helix-js/src/state.rs:938-944` | 版本段 `parse::<u64>().unwrap_or(0)` 溢出变 0，`min_editor` 可被绕过；`StaticManifestInfo::to_json` 漏 `editor`。 |
| S3-9 | `helix-js/src/pty/windows.rs`（26 处 unsafe） | ConPTY FFI 仅 Windows 编译/运行，Linux 无法验证；建议 CI 覆盖或显式标注未验证。 |
| S3-10 | `helix-js/src/proc_stats.rs:72,74,99,135,139,163` | `zeroed()` libc/Mach 结构体 FFI 假设仅在 Linux 验证；补平台测试。 |
| S3-11 | `helix-dap/src/client.rs:440,352-354,590,484,497`；`transport.rs:240,245` | `get_port().unwrap()`、stdio `expect`、`capabilities()` `expect`、`UnboundedSender::send().expect` 在资源耗尽/会话关闭/乱序初始化时 panic；改错误返回/忽略 send 失败。 |
| S3-12 | `helix-protocol/src/ui.rs:317` | `diff_node` 的 `expect("new key present in old order")` 对重复/畸形 key 树 panic；改返回错误或校验去重。 |
| S3-13 | `helix-term/src/ui/js_surface.rs:94,102`；`plugin_terminal.rs:811,819,876` | 过期 surface id/组件状态走 `expect("live ... state exists")` 会 panic UI 线程；返回错误/安全降级。 |
| S3-14 | `helix-term/src/application.rs:3426`；`commands/dap/start.rs:1388` | `uri.as_path().expect` 依赖 Uri 仅 File 变体；`completions.get(params.len()).unwrap()` 依赖提示状态同步；改安全匹配。 |
| S3-15 | `helix-term/src/ui/comp_layout.rs:1060-1104` | Scroll 命中表 `skip` 落在多行子节点内部时矩形未按行裁剪，命中与渲染不一致。 |
| S3-16 | `helix-term/src/ui/editor.rs:1529-1549` | `pos_and_view` 按 HashMap 首个包含点的视图派发点击，无 z-order/叶子裁剪；重叠视图可能命中底层视图。 |
| S3-17 | `helix-term/src/plugins_watch.rs:99-114` | rename `From`/`Both` 取 `paths.last()` 语义可疑（`From` 仅源路径），filetree 刷新错误路径；unwatch 未按插件卸载自动清理。 |
| S3-18 | `helix-term/src/keymap.rs:512-514,897-901,1022-1028` | 每次插件绑定/解绑整表克隆多次；`set_runtime_keymaps` 再克隆全部 trie。缓存/共享 `Arc`。 |
| S3-19 | `helix-term/src/ui/js_surface.rs:493-543` | `hit_test_screen` 每次鼠标移动克隆整张命中表，drop 时不清理 `hit_cache_id`。 |
| S3-20 | `helix-term/src/ui/plugin_terminal.rs:924-926`；`ui_requests/term.rs:275-282` | `TermResizeReq` 写入的 `TerminalEngineState.size` 从未被读取，API 静默无效；接线或删除。 |
| S3-21 | `helix-term/src/dap_output.rs` 相关；`helix-view/src/editor.rs:2534-2537` | debug output 每行 `Vec::remove(0)`（上限 4096）O(n) 搬移；改 `VecDeque`/环形缓冲。 |
| S3-22 | `helix-term/src/commands/dap/views.rs:210-240` | 每次 `K` 求值收集整篇文档 `Vec<char>`；用 Rope 边界迭代。 |
| S3-23 | `helix-term/src/commands/typed/server_ops/doctor.rs:164-181`；`server_snapshot.rs:16-27` | `:server doctor` 在 UI 线程串行探测 `--version`（每个最长 2s）；每面板请求新建 ServerService/线程导致版本缓存恒冷。后台化并复用服务/缓存。 |
| S3-24 | `helix-plugin-host/src/lib.rs:352-496` 相关；`helix-js/src/shell.rs` | 进程/PTY 资源上限（子进程数、输出缓冲）未在契约层限制；建议统一资源配额。 |
| S3-25 | `plugins/arsenal/plugin.js:111-119,143-145` | `canceled` 分支计数但完成条件只算 `done+fail`，有取消项时 `busy` 永不清除（当前宿主不发 canceled，潜在）。 |
| S3-26 | `plugins/filetree/plugin.js:160-163,1213-1224`；`ui_op.rs:100-107` | 多面板关闭时 `onClose` 再次 `save_state()` 覆盖持久化状态，丢失刚关闭面板的配置。 |
| S3-27 | `plugins/filetree/plugin.js:1801-1842`；`lib/view.js:33-43` | help popup 高度按 `CHROME=3` 计算但标题占正文行，开启边框时 footer 被裁 1 行。 |
| S3-28 | `plugins/statusline/plugin.js:147-151,55-61` | Windows 路径按 `/` 取文件名失败；`iconCache` 按完整路径无淘汰增长。用宿主路径助手并限容。 |
| S3-29 | `plugins/commandline/plugin.json:1-9`；`docs/plugin-api.md:2772` | commandline manifest 缺 `permissions` 字段，与“所有内置显式声明”文档不符；补 `permissions: {}`。 |
| S3-30 | `plugins/picker/plugin.js:270-272,569`；`helix-term/src/ui/picker.rs:1144-1146` | `cell_spans` 判断 `t === "search"` 而 grep 源标题为 `"grep"`，grep 行样式/高亮全部失效。 |
| S3-31 | `plugins/which-key/plugin.js:370-385` | `Math.max(12,...)`/`Math.max(5,...)` 硬下限覆盖用户配置的小尺寸并可能超出小视口。 |
| S4-1 | `helix-js/src/layout_api.rs` 等 | `JSON.stringify`/`JSON.parse` 经全局对象可被插件 monkey-patch；宿主关键路径建议直接调用 Boa 内建原语或校验类型。 |
| S4-2 | 全局 | 根 `layout_api.rs:677,681,817`、`picker.rs:433`、`popup.rs:572,1680,2334` 等大量 `unwrap`/`expect` 位于 JS 输入边界；建议系统清理为 `Result`。 |
| S4-3 | `helix-term/src/ui/plugin_terminal.rs:374-381,1647-1663`；`editor.rs:830-863` | 渲染逐帧分配、每帧快照注册、每帧同步 JS 取图标（见 S2-38）；缓存/脏标记优化。 |
| S4-4 | `helix-term/src/ui/statusline.rs:285-347` | 宽度 u16 溢出（见 S2-39）。 |
| S4-5 | `helix-js/src/host.rs`/`state.rs` | `Box::leak` 与 realm 泄漏（见 S2-10）建议纳入内存回归测试。 |

## 5. 测试与静态基线（通道 E 实测）

| 命令 | 退出码 | 结果 |
|---|---:|---|
| `cargo check --workspace` | 0 | 通过，0 warning / 0 error |
| `cargo clippy --workspace --all-targets` | 0 | 通过，0 warning |
| `cargo test -p helix-js --lib` | 0 | 346 passed / 6 ignored |
| `cargo test -p helix-protocol` | 0 | 27 passed |
| `cargo test -p helix-plugin-host` | 0 | 36 passed |
| `cargo test -p helix-servers` | 0 | 51 unit + 1 integration passed |
| `cargo test -p helix-term --lib` | 0 | 401 passed |
| `node --test plugins/*/tests/*.test.js` | 0 | 221 passed（7 文件） |
| `cargo xtask api-check` | 0 | 通过（269 impl / 32 protected / 1 exemption） |
| `cargo xtask api-idl --check` | 0 | Up-to-date |
| `cargo xtask protocol-schema --check` | 0 | Up-to-date |
| `tsc --noEmit -p plugins/jsconfig.json` | 0 | 通过；注意 `checkJs: false`，无实际类型检查 |

- 未运行：全量集成套件（`cargo integration-test`，约 22 分钟，464+ 用例）。
- 忽略测试：`helix-js` 6 个 reload/bench 用例、Windows ConPTY 往返、`plugin_rendering` 基准；建议在 CI 或定期任务中启用 reload 用例，因为它们覆盖插件生命周期高风险路径。
- 静态扫描（排除测试后近似值）：`helix-js` ~108 处 `unwrap/expect/panic/unsafe`，`helix-term/src` ~206（自定义模块约 15），`helix-dap` ~10，`helix-servers` ~6，`helix-protocol` ~4；`todo!`/`unimplemented!` 为 0。详见 §4 与 S2-85。
- 缺少回归测试的高风险路径：UTF-8 转录截断、tar 符号链接逃逸、workspace-trust 对 build/JS DAP 的拒绝、多会话 DAP 路由、空选区、watcher 防抖清理、卸载时 inflight 请求、权限别名提升、`run_command` 能力、深/宽 UI 树、回调异常后的 owner 恢复、`Frame` 解码往返。

## 6. 建议修复顺序

1. **P0（S1，优先阻断）**：S1-1 进程隔离真实化或降级声明 → S1-2/S1-3 权限模型收口 → S1-4/S1-5 trust 门禁前移 → S1-6/S1-7 输入上限 → S1-8 watcher flush → S1-9 tar 条目类型限制。
2. **P1（S2 崩溃/状态机）**：inflight 索引（S2-14）、空选区（S2-15）、浮动路由（S2-16）、终端按键（S2-17）、SplitLeaf/open_terminal（S2-18/19）、keymap 缓存（S2-20）、proxy 初始化（S2-24）、DAP UTF-8 截断/栈帧 panic/跨会话路由/事件循环阻塞（S2-40~44）、server revision 重载（S2-45）、SnapshotDelta 先验后写（S2-1）、协议 UiRequest 转发（S2-2）、filetree reveal/grep 与 picker 源（S2-64~69）。
3. **P2（S2 其余功能/安全加固）**：owner RAII、terminal id 命名空间、`helix.load` 限域、symlink 防逃逸、broker capability、Frame 解码、server 安装回滚/路径校验、DAP breakpoint 竞态等。
4. **P3（S3/S4 与文档）**：性能热点（逐帧分配、同步等待、doctor 探测）、`plugin-api.md`/`helix.d.ts`/`plugins/README.md` 对齐 v3 与 fail-closed、补齐 §5 列出的回归测试、让 `plugins/jsconfig` 开启 `checkJs`。

## 7. 本次审核收据

- 仅新增本文件 `docs/reviews/2026-12-25-project-review.md`；未修改任何源码/配置/测试。
- 未执行 commit、tag、push、publish、版本号变更；未清理或改写现有未跟踪目录。
- 所有子通道均为只读审核；未创建临时脚本或后台服务；`cargo`/`node` 运行仅产生构建缓存。
- 基线核对：执行前 `git status --short` 仅显示 `?? .handoff/`、`?? .litopencode/`、`?? docs/superpowers/`。
