# Emacs 级插件化 Plan：原生命令执行 + advice + 局部键位

> 基线：`2c8ca2a07`（`docs(book): 以 init.js 为主入口并保留 config.toml legacy`），工作区干净。
>
> 目标：把"每次加需求都要改 Rust 重编译"的占比压到 20% 以下。判据不是 API 数量，
> 而是插件能否**组合**已有能力：调用任意核心命令、给任意命令加前后逻辑、按 buffer/文件类型
> 只在自己的地盘上生效。
>
> 本 Plan 不改渲染引擎，不做沙箱；只补"可组合性"。

---

## 0. 一句话判断

现在的插件系统已经能**独立实现**功能（渲染、面板、终端、LSP、DAP、异步 IO 都有），
但还不能**复用**功能：

- JS 调不到任何原生命令（`helix.command.run("write")` 直接报 Phase 3b）；
- 改不了任何原生命令的行为（`override` 只接受 JS 命令）；
- 所有键位都是 per-mode 全局表（没有 buffer-private / filetype-private 层）。

这三条不补，"加需求"就只能继续写 Rust；补了之后，大多数需求变成"写一个 JS 函数 + 绑一个键"。

---

## 1. 现状盘点

### 1.1 已经具备（不用重做）

| 能力 | 位置 |
|---|---|
| JS 宿主 / 命令 / 事件 / 键位 / 渲染 / 面板 / 终端 / DAP / LSP 客户端 | `helix-js/`（约 260 个 API） |
| 异步进程、fs、PTY、promise 泵 | `helix-js/src/{commands,pty,watch}.rs` + `helix-term/src/application.rs` |
| 插件安装/更新/卸载/pin | `plugins/plugin-manager/plugin.js`、`:plugin install` |
| 权限声明与 fail-closed | `helix-js/src/permissions.rs`（`process` / `fs_read` / `fs_write`） |
| 插件作用域键位（面板/弹层单键） | `helix-js/src/keymap_scope.rs` |
| UI 树 + button/input 焦点路由 | `docs/api/ui.md`、`helix-term/src/ui/` |
| 命令参数通道 `helix.command_args()` | `helix-term/src/commands/typed.rs::run_plugin_command` |
| 键位快照 / `:keys` / which-key | `helix-term/src/keymap.rs` |
| 配置 schema / 设置面板数据源 | `helix.define_config` / `get_config_docs` |

### 1.2 缺口（按收益排序）

| # | 缺口 | 现状证据 | 后果 |
|---|---|---|---|
| 1 | JS 不能执行 native 命令 | `helix-js/src/command_api.rs:246` 明确拒绝；`commands.rs:1337` 只查 JS 注册表 | 插件只能从零实现，不能"先 `:write` 再做事" |
| 2 | 不能覆盖/建议 native 命令 | `command_api.rs:200`：native cannot be overridden | 保存/移动/打开等核心路径永远改不了 |
| 3 | 没有 buffer / filetype 局部键位 | `docs/api/keymap.md:105` 明说不支持；`Keymaps` 是 `HashMap<Mode, KeyTrie>` | 插件键全局生效，互相抢、无法按语言启用 |
| 4 | 没有实时求值 | 只有 `:js-log` / `:js-permission`，没有 `:js` | 调插件必须改文件 + 全量 reload |
| 5 | `:plugin-reload` 只能全量 | `typed.rs:6464::reload_all` | 大插件重载慢、丢状态 |
| 6 | 运行时改不了 `editor.*` | `docs/plugin-api.md` §2：`editor.*` 无 JS 写入口 | 插件不能动态开关 soft-wrap / line-number |
| 7 | LSP 只有 8 个固定方法 | `helix-js/src/lsp.rs:13` 的 `LspMethod` 是封闭 enum | 新 LSP 特性（inlay hint、code lens、自定义请求）仍需改 Rust |
| 8 | 组件树行级命中/可复用 widget 不足 | `docs/plugin-api.md` §4 | 表格、列表、拖拽类 UI 要自己算坐标 |

> #7、#8 属于"扩展面"，不是第一优先级；#1–#3 才是 90% 的分水岭。

---

## 2. 设计原则

1. **插件不直接持有 `Context`**：所有原生命令都走"入队 → 命令边界执行"，避免 JS 栈里二次借用。
2. **默认兼容**：新 API 全部增量；旧 `helix.run_command` / `helix.command.run` 语义不变（后者扩展）。
3. **能力可见**：native 执行、advice/override 都进 capability 模型，第三方插件首次使用时询问。
4. **失败隔离**：插件 advice 抛错只进状态栏/`:js-log`，不阻断原命令。
5. **局部优先**：键位解析顺序固定为 buffer > filetype > global；局部层只覆盖具体键，不整体遮蔽全局前缀。
6. **可回退**：`plugin.json` 未声明新能力 ⇒ 走旧路径；不做破坏性迁移。

---

## 3. Phase A：让插件能操作核心

### A1. 原生命令执行器（最高优先）

#### API

```js
// 统一入口：先查 static 命令，再查 typed 命令
helix.command.run("move_char_left");          // static（MappableCommand::Static）
helix.command.run("write");                    // typed（MappableCommand::Typable）
helix.command.run("write", { args: "a.txt" }); // typed 带参数
helix.cmd("open", "src/main.rs");              // 语法糖：typed + 参数按 shell 规则切分
helix.key("normal_mode");                      // 语法糖：static
```

- 返回值：`{ queued: true, name, kind: "static"|"typed" }`；**不等待执行完成**。
- 执行结果（错误）进状态栏 + `:js-log`；成功静默。
- `helix.run_command(name, ctx?)` 保持"只跑 JS 命令"不变，避免旧插件语义漂移。
- 新增 `options.raw: true`：跳过 advice（见 A2），供 override 调原命令。

#### 为什么必须入队

`apply_ui_requests(js: Option<&mut JsHost>, reqs)` 拿不到 `editor` / `jobs`
（`helix-term/src/commands/typed.rs:6271`）。native 命令需要完整的
`commands::Context { editor, jobs, callback, js, .. }`（`commands.rs:109`）。
在 `apply_ui_requests` 里硬造 `Context` 会二次借用 `JsHost` 并破坏 `Jobs` 生命周期。

#### 实现路径

1. `helix-js/src/types.rs`
   ```rust
   pub struct NativeCommandReq {
       pub name: String,
       pub args: Option<String>,
       pub kind: NativeKind,   // Auto | Static | Typed
       pub raw: bool,
   }
   pub enum UiRequest { ..., NativeCommand(NativeCommandReq) }
   ```
   并加一个宿主级队列：
   ```rust
   // helix-js/src/commands.rs（或新 native_command.rs）
   pub fn take_native_commands(st: &HostState) -> Vec<NativeCommandReq>
   ```
2. `helix-js/src/command_api.rs::js_command_run`
   - `find_native` 命中时不再报错，改为把 `NativeCommandReq` 入队并返回 `{queued:true}`。
   - 保留"名字不存在"的报错。
3. `helix-term/src/application.rs`
   - 三个 `apply_ui_requests(...)` 调用点（约 `325` / `606` / `741`）之后，统一调
     `self.drain_native_commands()`：
     ```rust
     fn drain_native_commands(&mut self) {
         for _ in 0..8 { // 防插件互相触发导致死循环
             let reqs = helix_js::take_native_commands(...);
             if reqs.is_empty() { break; }
             for req in reqs {
                 let cmd = resolve_command(&req); // Static 优先，其次 Typable
                 let mut cx = commands::Context {
                     register: None, count: None,
                     editor: &mut self.editor,
                     callback: Vec::new(),
                     on_next_key_callback: None,
                     jobs: &mut self.jobs,
                     js: self.js_host.as_deref_mut(),
                 };
                 cmd.execute(&mut cx);
                 // 命令可能又产生 UI 请求（open file / popup / 又一个 native）
                 let _ = commands::typed::apply_ui_requests(
                     self.js_host.as_deref_mut(),
                     helix_js::take_ui_requests(),
                 );
             }
         }
     }
     ```
   - 关键点：每次循环**重新借用** `js_host`，不在 `apply_ui_requests` 的借用期内执行。
4. `MappableCommand` 解析
   - static：`commands::STATIC_COMMAND_LIST` 按 name 查；
   - typed：`typed::TYPABLE_COMMAND_MAP` 按 name 查，参数用现有 `execute_command_line` 的切分逻辑；
   - 同名冲突：static 优先，文档写明；需要 typed 时用 `{ kind: "typed" }`。

#### 边界与语义

- **不返回输出**：native 命令没有统一输出模型；要读结果的场景继续用 `ctx.doc` / `helix.lsp.*`。
- **一次命令 = 一次撤销**：沿用现有语义；插件在前后做编辑会并入同一事务（视边界而定，见测试）。
- **禁止在 `save` 事件里同步触发 `:write`**：会递归；由深度上限（8）兜底并报错。
- **`:quit` 等会销毁 compositor 的命令**：执行后立即停止本批 drain，避免悬空引用。

#### 测试

- 单元：`js_command_run("write")` 返回 `queued`，队列里确有 Typed。
- 单元：`js_command_run("move_char_left")` → Static。
- 集成：插件命令里 `await` 后调用 `helix.command.run("write")`，文件落盘。
- 集成：native 命令打开文件后，后续 `ctx.path` 正确。
- 回归：不存在的命令仍然报 `not registered`。

---

### A2. 命令 advice / override

#### API

```js
const id = helix.command.advise("write", {
  before(ctx) { /* 只读 ctx；可 echo/log */ },
  after(ctx)  { /* 原命令执行完 */ },
});

helix.command.unadvise("write", id);

// 覆盖：决定是否放行
helix.command.override_native("write", (ctx, runOriginal) => {
  if (ctx.path && ctx.text.trim() === "") {
    helix.echo("refuse to write empty file");
    return;
  }
  runOriginal(); // 见下方语义
});
```

- `advise` 的 `ctx` 与 JS 命令 `ctx` 同构（`docs/api/editing.md`），但**只读**：
  在 before 里改文档等同"命令前编辑"，会并入同一撤销步；文档里要写清。
- `after` 在命令结束后调用；命令失败也调用（第二参 `{ ok: boolean }`）。
- 多个 before 按注册顺序，after 逆序（Emacs 惯例）。
- `override_native` 每个命令只允许一个；重复注册报错，先 `unadvise`。

#### `runOriginal` 的语义

第一版采用**安全版**：

- `runOriginal()` = 把原命令以 `raw: true` **重新入队**，在当前 JS 栈退出后的命令边界执行。
- 因此 `override` 适合"条件放行 / 改参数 / 前后加动作"，不适合"必须同步包裹"的场景。
- 真正的同步 `around`（在同一事务里前后包裹）留作后续可选增强，不在本 Phase。

> 这样做的原因：`MappableCommand::execute` 里若要同步回调 JS 再回执行 Rust，需要把
> `&mut Context` 借给 JS 层再取回，容易与 `cx.js` 的借用冲突。先交付 90% 的场景。

#### 实现点

`helix-term/src/commands.rs:263::MappableCommand::execute` 是 static 与 typed 的**唯一汇聚点**。

```rust
pub fn execute(&self, cx: &mut Context) {
    let name = self.name();
    if !cx.raw {
        if let Some(js) = cx.js.as_deref_mut() {
            if helix_js::advice::has(name) {
                // 1) before：失败只记日志
                let _ = helix_js::advice::run_before(js, name, cx);
                // 2) override：存在则执行 JS，不再执行原命令
                if helix_js::advice::has_override(name) {
                    let _ = helix_js::advice::run_override(js, name, cx);
                    let _ = helix_js::advice::run_after(js, name, cx, true);
                    return;
                }
            }
        }
    }
    match self { /* 现有分支 */ }
    if !cx.raw { /* after */ }
}
```

- `cx` 加 `pub raw: bool`（默认 false），只在 native 执行器构造时设置。
- `helix-js` 新增 `advice` 模块：
  ```rust
  pub struct AdviceRegistry {
      before: HashMap<String, Vec<(u64, JsValue)>>,
      after:  HashMap<String, Vec<(u64, JsValue)>>,
      over:   HashMap<String, (u64, JsValue)>,
  }
  ```
  按 owner 记，`:plugin-unload` 时清理（复用现有回收表）。
- `ctx` 序列化复用 `CommandContext`（`typed.rs:5706` 的构造逻辑抽成 `snapshot_ctx(doc, view)`）。

#### 能力与安全

- 新 capability：`advice`（可拆成 `advice` 与 `override` 两级）。
- 内置插件（runtime 根）自动放行；第三方未声明 ⇒ 首次询问（`:js-permission` 已有 UI）。
- 覆盖 `quit` / `write` / `open` 这类命令要记 `log::warn`，便于排障。
- 提供 `:js-advice` 诊断命令：列出"谁 advise 了谁"，与 `:keys` 的覆盖提示同风格。

#### 测试

- before 顺序、after 逆序。
- 一个 handler 抛错不影响原命令与其它 handler。
- override 阻止原命令；`runOriginal()` 在下一拍执行一次。
- `cx.raw = true` 时完全绕过 advice。
- 卸载插件后 advice 全部消失。

---

### A3. buffer / filetype 局部键位

#### API

```js
helix.map("normal", "K", "rust-doc", { filetype: "rust" });
helix.map("normal", "K", "rust-doc", { filetype: ["rust", "toml"] });
helix.map("normal", "gd", "my-goto", { buffer: doc });   // doc 来自 ctx / helix.by_path
helix.map("normal", "K", "", { filetype: "rust", unbind: true });
```

- `doc` 接受 `ctx.doc` 同构对象或 `helix.by_path(path)` 返回值；内部取 `DocumentId`。
- 优先级：`buffer` > `filetype` > 全局；同一层后注册覆盖先注册（与现在一致）。
- 局部层只覆盖**具体键**：本地没有的前缀仍回落到全局（例如插件只抢 `g d`，`g` 下其它键照常）。
- `:config-reload` / `:plugin-reload` 重放时保留 scope。

#### 实现

1. `helix-js/src/types.rs::MapKeyReq` 增加：
   ```rust
   pub enum KeyScope {
       Global,
       Filetype(String),
       Buffer(DocumentId),
   }
   ```
   `helix-js/src/commands.rs::js_map` 解析 `options.filetype` / `options.buffer`，
   `keymap_bindings` 的 key 从 `(mode, key)` 改为 `(scope, mode, key)`。
2. `helix-term/src/keymap.rs`
   ```rust
   pub struct Keymaps {
       pub map: ArcSwap<HashMap<Mode, KeyTrie>>,          // 现有：全局
       local_filetype: RwLock<HashMap<String, HashMap<Mode, KeyTrie>>>,
       local_buffer: RwLock<HashMap<DocumentId, HashMap<Mode, KeyTrie>>>,
       // 记住本次 pending 序列是从哪一层开始的
       pending_layer: Cell<LayerKind>,
       ...
   }
   ```
   - 新增 `get_for_doc(&mut self, mode, key, doc) -> KeymapResult`：
     1. 若 `state` 为空：按 buffer → filetype → global 顺序找"能处理这个键"的 trie；
     2. 若 `state` 非空：沿用 `pending_layer`；
     3. 某一层返回 `Pending` 就停在该层；返回 `NotFound` 才降级。
   - 现有 `get` 保留（测试/无 doc 场景），内部转调 `get_for_doc` 的 global 分支。
3. `helix-term/src/ui/editor.rs:1049`
   - `self.keymaps.get(mode, event)` 改为 `get_for_doc(mode, event, doc)`。
4. 生命周期
   - `Editor::close_document` / `buffer-close` 路径清理 `local_buffer`（并清 `pending_layer`）。
   - `:plugin-unload` 按 owner 删除对应 scope 的绑定（扩展现有回收表）。
5. 展示
   - `:keys` / `which-key` 的 `KeymapEntry` 增加 `scope: "global"|"filetype:rust"|"buffer:<id>"`。
   - 覆盖提示沿用 `describe_override`，文案补 scope。

#### filetype 的判定

- 复用 `Document` 的已解析语言：优先 `doc.language_config()` 的 name；
- 没有语言配置时回退到扩展名（`doc.path().extension()`）。
- 文档里明确：`filetype` 匹配的是**语言名**（如 `rust`、`toml`），不是 MIME。

#### 测试

- rust buffer 里 `K` 走插件命令，其它 buffer 里 `K` 走全局。
- 局部前缀 `g` 下只抢 `gd`，`gg` 仍走全局。
- 关闭 buffer 后 local map 被清掉，同 id 新 buffer 不继承。
- `:keys` 能看到 scope 标注。
- `:plugin-unload` 后局部绑定消失。

---

## 4. Phase B：开发闭环与运行时状态

> 这一阶段不扩大能力边界，但把"改插件 → 试"的循环从分钟级压到秒级。

### B1. `:js <expr>` 实时求值

```text
:js helix.get_config("filetree")
:js (() => { const d = helix.by_path("a.txt"); return d ? d.text.length : null })()
```

- 在活动宿主上 `eval`，结果用 `JSON.stringify`（失败回退 `String(v)`）回显。
- 异常：状态栏显示 message，完整栈写 `:js-log error`。
- 空参数：打开一个 `*js*` scratch buffer（可选，后续再做）。
- 实现：`helix-js` 新增 `pub fn eval_active(expr: &str) -> Result<String, String>`；
  `helix-term/src/commands/typed.rs` 注册 `js` typed 命令。
- 权限：用户手动输入 ⇒ 视为可信，不查 capability；但 `:js` 不能绕过插件自身的 capability
  归属（求值发生在"无属主"上下文，按现有规则 fail-closed 会拒绝 fs/process —— 需要显式
  给 `:js` 一个 `user` 属主，避免"用 :js 绕过权限"）。

### B2. `:plugin-reload <name>`

- 现状：`:plugin-reload` 全量（`reload_plugins` → `reload_all`）。
- 新增：记录每个插件的 entry path + deps + 加载顺序（`state.rs` 已有 `loaded_scripts`）。
- 语义：`unload_plugin(name)` → 重新 eval 该 entry → 重放其命令/事件/键位/配置。
  **不自动重载依赖**（与 Emacs `load-file` 一致）；需要时用 `:plugin-reload` 全量或逐个执行。
- 约束：顶层状态会重建（与全量一致）；`onUnload` 必须先跑。
- `:plugin-reload` 无参数仍全量，保持兼容。

### B3. 运行时选项

```js
helix.get_option("line-number");                 // "absolute"
helix.set_option("line-number", "relative");     // 全局
helix.set_option("soft-wrap.enable", true);
```

- 第一版只支持**全局**；`{ buffer: doc }` 作为 B3b（见下）。
- 实现：
  - `UiRequest::SetOption { path: String, value: Value }`；
  - Application 持有具体 `Arc<ArcSwap<Config>>`（`application.rs:79`），在命令边界应用：
    1. 白名单校验（只允许 `editor.*`）；
    2. `serde_json` → `Config` 对应字段；
    3. `editor.refresh_config(&old)` + `terminal.reconfigure(...)`；
  - `get_option` 读启动/刷新时推给宿主的配置快照（与 `cache_native_commands` 同模式）。
- 未知路径/类型不符 ⇒ 报错，不静默。
- B3b（可选）：`{ buffer }` 需要给每个 `Document` 包一层 `LayeredConfig`：
  `base: Arc<dyn DynAccess<Config>>` + `overrides: ArcSwap<Config>`，`load()` 返回合并结果。
  这会让 `doc.config` 从"共享同一份"变成"每文档一层"，需要单独评估回归面。

---

## 5. Phase C：扩展面

### C1. 通用 LSP 请求

```js
await helix.lsp.request("textDocument/inlayHint", { textDocument, range });
helix.lsp.notify("workspace/didChangeConfiguration", { settings: {...} });
```

- `helix-js/src/lsp.rs`：`LspMethod` 增加 `Custom { method: String, params: Value }`。
- `helix-lsp/src/client.rs`：新增
  ```rust
  pub fn raw_request(&self, method: String, params: Value)
      -> impl Future<Output = Result<Value>>
  ```
  复用现有 `call_with_timeout` 的请求 id / channel / timeout 逻辑，只是 method 不再来自 `R::METHOD`。
- `helix-term/src/application.rs::handle_lsp_request` 增加 Custom 分支：
  取当前 doc 的第一个 server，直接发请求；无 server → `resolve(null)`。
- `notify`：`Client::notify_raw(method, params)`，无 Promise。

### C2. 运行时注册语言服务器（较大）

```js
helix.lsp.register_server({
  name: "my-ls",
  command: "my-ls",
  args: ["--stdio"],
  filetypes: ["foo"],
  root_markers: [".foo-root"],
});
```

- 现状：server 定义在 `languages.toml` / `LanguageConfiguration`，`syntax::Loader` 是 `ArcSwap`。
- 方案：在 `syntax::Loader` 上加一层 `runtime_servers`（`RwLock<Vec<...>>`），
  `language_servers()` 查询时合并；注册/注销后重建 `ArcSwap<Loader>`。
- 难点：`LanguageConfiguration` 的语言名/语法必须已存在（tree-sitter grammar 不能运行时加），
  所以只能"给已有语言挂新 server"或"给已有语法起新语言名"。
- 作为 Phase C 的第二优先；如果只需要"新 LSP 特性"，C1 就够了。

### C3. UI 行级命中与 widget

- 现状：`el` 的 button/input 有 `onPress`/焦点；但列表/表格的行点击、悬停、拖拽要自己算。
- 增量：
  1. `helix.el` 节点统一 `id`，新增 `hitTest(x, y)`（返回最内层 id）；
  2. `open_panel({ onNodeEvent })` 或 `helix.on("component-event")` 已有基础上补 hover/drag；
  3. 用插件实现 `plugins/widgets/`：`table` / `list` / `form` / `tabs`，作为内置插件随 runtime 分发。
- 这一层不阻塞 A/B。

---

## 6. 文件清单（Phase A/B 为主）

```text
helix-js/src/
├── types.rs            # NativeCommandReq / KeyScope / advice 请求
├── command_api.rs      # run 支持 native；advise/override_native 入口
├── commands.rs         # native 队列、js_map scope 解析、eval_active
├── advice.rs           # 新增：registry + before/after/override 调用
├── keymap_scope.rs     # （不改）
├── lsp.rs              # Custom 请求（C1）
└── lib.rs              # 导出

helix-term/src/
├── application.rs      # drain_native_commands；SetOption；custom LSP
├── commands.rs         # MappableCommand::execute 接 advice；Context.raw
├── commands/typed.rs   # :js / :js-advice / :plugin-reload <name>
├── keymap.rs           # 局部键位层 + get_for_doc + 快照 scope
├── ui/editor.rs        # get_for_doc 调用
└── job.rs              # （不改，若 SelectOption 需要回调再动）

helix-lsp/src/client.rs # raw_request / notify_raw

plugins/
├── helix.d.ts          # 类型同步
└── (可选) widgets/     # C3

docs/
├── api/commands.md     # Phase 3b 改成"已实现"
├── api/keymap.md       # 局部键位
├── api/editing.md      # :js 的 ctx 语义
├── plugin-api.md       # §4 限制表、§5 索引
├── api/lsp.md          # 通用请求
└── config-precedence.md # 运行时选项与 setup 的关系
```

---

## 7. 测试计划

### 单元（helix-js）

- `native_command_run_queues_typed` / `native_command_run_queues_static`
- `native_command_run_unknown_still_errors`
- `advise_before_after_order` / `advise_error_is_isolated`
- `override_skips_original` / `raw_bypasses_advice`
- `map_scope_parse_filetype` / `map_scope_parse_buffer`
- `eval_active_returns_json` / `eval_active_reports_stack`

### 集成（helix-term）

- `plugin_native_write_roundtrip`：插件命令 → `helix.command.run("write")` → 文件落盘。
- `plugin_native_open_then_ctx`：native 打开文件后，后续回调看到新 doc。
- `plugin_advice_write_before_after`：before/after 都触发，顺序正确。
- `plugin_override_write_refuses`：override 阻止保存。
- `plugin_buffer_local_keymap`：只在目标 buffer 生效，关闭后失效。
- `plugin_filetype_keymap`：只在 rust buffer 生效，`gg` 不被遮蔽。
- `plugin_native_recursion_capped`：A 调 B 调 A 在 8 层内报错而不是栈溢出。
- `plugin_reload_single`：只重载指定插件，其它插件状态不变。

### 前端 / 工具

```sh
cargo xtask api-check                 # 新增 API 必须在声明表里
node --check plugins/init.js
tsc --noEmit -p plugins/jsconfig.json # 若可用
cargo test -p helix-js
cargo test -p helix-term --test integration plugin_
```

---

## 8. 风险与回退

| 风险 | 缓解 |
|---|---|
| native 命令重入导致 `Context` 双重借用 | 统一走 Application 队列；每轮重新借用 `js_host`；深度上限 8 |
| 插件 override 把编辑器搞坏（`quit`/`write`） | capability 询问 + `:js-advice` + 覆盖日志；`raw` 逃生门 |
| 局部键位导致 pending 序列跨 buffer 串味 | `pending_layer` 记录起始层；`buffer-close` 清理；测试覆盖 |
| filetype 判定与语言名不一致 | 只用 `language_config` 的 name，回退扩展名；文档写明 |
| `:js` 成为权限绕过通道 | 给 `:js` 设 `user` 属主，仍受 fs/process 检查 |
| 单插件 reload 因顶层状态残留失败 | 先 `unload_plugin`（跑 `onUnload`）再 eval；失败保留旧插件不在本 Phase 承诺 |
| `set_option` 改坏运行中配置 | 只允许 `editor.*` 白名单；应用后 `refresh_config`；可 `:config-reload` 复位 |

回退策略：

- A1/A2 由 capability 控制，未授权时行为等同今天（报错/忽略）。
- A3 只在 `options.buffer|filetype` 出现时启用；不传就是全局，旧插件零改动。
- B1/B2 是新增命令，不影响现有 `:plugin-reload` 全量语义。
- B3 白名单可单独关闭。

---

## 9. 非目标

- 不做 JS 沙箱 / Worker / WASM 隔离（另行设计）。
- 不做 tree-sitter grammar 的运行时安装。
- 不做完整 VS Code Extension Host / 贡献点求解器。
- 不做插件市场索引、签名、版本约束。
- 不做"同步 around"（第一版只做安全版 override）。
- 不改现有 `config.toml` / `init.js` 的配置优先级。

---

## 10. 推荐提交拆分

按可独立回滚的小步：

1. `feat(js): 原生命令队列与 NativeCommandReq`（helix-js only + 单测）
2. `feat(term): 命令边界执行原生命令`（Application drain + 集成测试）
3. `feat(js): 命令 advice 注册表`（helix-js only）
4. `feat(term): MappableCommand 接入 advice/override` + capability
5. `feat(js): 键位 scope（filetype/buffer）解析与重放`
6. `feat(term): 局部键位层与 get_for_doc`
7. `feat(js): :js 求值 + :js-advice 诊断`
8. `feat(js): :plugin-reload <name>`
9. `feat(js): 运行时选项 get/set（全局）`
10. `docs: 同步 commands/keymap/editing/plugin-api`
11. `feat(lsp): 通用 request/notify`（C1，可后置）

每个提交都要能单独 `cargo test` 通过；第 2、4、6 条必须带集成测试。

---

## 11. 验收标准

Phase A 完成时：

- [ ] 插件命令里能执行 `:write` / `:open` / `move_char_left` 等任意 native 命令。
- [ ] 能给 `write` / `save` / 自定义命令加 before/after，并能条件拦截。
- [ ] 同一插件能按 filetype 或 buffer 绑定键位，且不影响其它 buffer。
- [ ] `:plugin-unload` 后以上三类贡献全部消失。
- [ ] `cargo xtask api-check` 全绿；`docs/api/commands.md` 不再有 "Phase 3b 未实现"。

Phase B 完成时：

- [ ] `:js` 能在不重启、不改文件的情况下调 API、读结果、看异常。
- [ ] `:plugin-reload <name>` 只重载目标插件。
- [ ] `helix.set_option("line-number", "relative")` 立即生效。

**一句话**：先把"插件能调用/包裹/局部化核心命令"做到，再谈 REPL 与生态。
A1 + A2 是分水岭；A3 决定插件能否共存；B 决定你迭代有多快。
