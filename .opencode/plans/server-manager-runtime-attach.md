# 方案 B：server-manager 改为运行时挂接（不再生成 languages.toml）

> 基线：`9c25b5b2f`（`docs(plan): 新增 Emacs 级插件化计划`），工作区干净。
>
> 目标：让 server-manager 从「**编辑配置文件**」简化为「**按注册表把已装工具接进内存里的语言配置**」。
> 装完立即生效、用户手写配置永远优先、卸载不残留。
>
> 本 Plan 只改「语言配置怎么生效」，**不改**下载/解压/校验/版本/注册表/arsenal 界面。
>
> 审核重点：§3 的设计决策（尤其 D3/D4）、§5 的触发时序、§8 的分阶段提交粒度。

---

## 0. 一句话判断

现在的链路是：

```
registry + managed/ → rewrite_languages_toml() → ~/.local/share/helix/managed/languages.toml
                    → loader 合并（最后）→ LSP/DAP/formatter
```

方案 B 的链路是：

```
languages.toml（手写）+ init.js setup → Configuration
        + 注册表里「已装/可用」的配方 → 运行时 overlay
        → Loader → LSP/DAP/formatter
```

`managed/languages.toml` 这个文件消失；`langs_toml.rs` 里约 500 行的文本手术删除。

---

## 1. 现状盘点（为什么值得改）

### 1.1 生成层大部分是重复

扫描 `languages.toml` + `runtime/server-manager-builtin.toml` 的结果：

| 事实 | 数量 |
|---|---|
| 内置 `[language-server.*]` 定义（含 `[language-server]` 内联表） | **218** |
| server-manager 内置配方 | 49 |
| 配方中「内置没有定义、必须新挂」的 LSP | **3**（`vscode-langservers` / `bashls` / `sqls`） |
| 配方中「内置已定义、只是语言没挂上」的组合 | **4 对**（`pyright→python`、`vscode-*→json/css/html`、`bashls→bash`、`sqls→sql`） |
| 需要新挂的 DAP | **1**（`lldb-dap→swift`） |
| 需要新挂的 formatter | **17 个配方**（black/prettier/stylua/rustfmt/…） |

结论：生成层 90%+ 的工作是重复内置声明，真正有价值的是
「受管二进制的绝对路径」和那 20 来条缺失挂接。

### 1.2 现存的三个具体问题

1. **覆盖内置 `language-servers`**：生成 `[[language]] language-servers = ["pyright"]` 在合并时是**整体替换**；
   装 `pyright` 会把 python 内置的 `ty/ruff/jedi/pylsp/zuban` 挤掉。
2. **必须重启**：`install/remove` 只改文件，`loader` 只在启动/`:config-reload` 读。
3. **文本手术脆弱**：marker 段、用户自定义语言检测、冲突提示、半截 TOML 报错
   （历史上出现过 `objective-c` 生成条目缺 `scope` 导致启动失败）。

### 1.3 可利用的现成能力

- `helix.lsp.register_server` 已经有「运行时给 Loader 挂 server」的完整链路：
  `helix-js/src/lsp.rs` → `Loader::with_runtime_server` → `application.rs::sync_runtime_lsp_servers`。
- `Loader::clone_for_rebuild`、受影响语言文档重挂、`shutdown_language_server` 都已具备。
- `managed/ignored.txt` 已经存在，可继续作为「不挂接」名单。

---

## 2. 目标架构

```
┌────────────────────────────────────────────────────────────┐
│ ① base: languages.toml（builtin → 用户 → workspace）        │
│    + init.js helix.setup({ languages, language-servers })   │
│    → helix_core::syntax::config::Configuration              │
└──────────────────────────┬─────────────────────────────────┘
                           │  server_manager::attach::apply()
┌──────────────────────────▼─────────────────────────────────┐
│ ② managed overlay（纯内存）                                 │
│    已装(Managed) / 本机可用(Local) / !ignored 的配方         │
│    LSP: 新 server 或替换同名裸 command                      │
│    DAP: 语言没有 debugger 时补                              │
│    fmt: 语言没有 formatter 时补                             │
└──────────────────────────┬─────────────────────────────────┘
                           │  Loader::new(conf) + set_scopes
┌──────────────────────────▼─────────────────────────────────┐
│ ③ JS runtime overlay（保持现状）                           │
│    helix.lsp.register_server / unregister_server            │
└──────────────────────────┬─────────────────────────────────┘
                           ▼
                 editor.syn_loader（ArcSwap）
```

要点：

- ①② 在 `Loader::new` **之前**完成 ⇒ `hx --health`、启动、`:config-reload` 共用同一份纯函数。
- ③ 保持在 `Loader` 之后，语义与现在完全一致。
- 每次 reconcile 都从 **①base** 重新算，不做增量修改 ⇒ 卸载/禁用天然正确。

---

## 3. 设计决策（请重点审核）

### D1：挂接点选 `Configuration`，不新增 `Loader` 方法

理由：

- `hx --health` 用的是 `Configuration`（`health.rs::languages()` 直接读 `user_lang_config`），
  如果只给 `Loader` 加方法，health 还得另写一套。
- `Loader::new(Configuration)` 会重建 `Language` 索引，从 base 重建是安全的。
- JS 的 `with_runtime_server` 继续用于③，不动。

新增/调整的 core API：

```rust
// helix-core/src/config.rs
/// 与 user_lang_loader_with_setup 同源，但返回合并后的 Configuration。
pub fn user_lang_config_with_setup(
    trust: &WorkspaceTrust,
    setup: Option<&serde_json::Value>,
) -> Result<Configuration, LanguageLoaderError>;

// 原函数改为调用它：
pub fn user_lang_loader_with_setup(...) -> Result<Loader, LanguageLoaderError> {
    let conf = user_lang_config_with_setup(trust, setup)?;
    Loader::new(conf).map_err(LanguageLoaderError::LoaderError)
}
```

> `Configuration` / `LanguageConfiguration` / `LanguageServerConfiguration` 均已 `pub`+`Clone`
> （`helix-core/src/syntax/config.rs:17`），无需新增可见性。

### D2：二进制用绝对路径，**不改进程 PATH**

- 所有挂接的 `command` 写 `managed/bin/<bin>` 或 `availability::Local` 返回的绝对路径。
- 不引入 Mason 式 PATH 前置：避免全局环境副作用、Rust 2024 `set_var` unsafe、测试串环境。
- 代价：`:terminal` 里不能直接敲受管命令；可后续单独做 `helix.server.env()`，不属于本次。

### D3：用户配置优先

| 情况 | 处理 |
|---|---|
| LSP 名在 `Configuration.language_server` 已存在，且 `command == spec.bin_name`（裸名） | 把 command 换成受管绝对路径（这是「补路径」，不是改配置） |
| LSP 名已存在，command 是绝对路径或与 `bin_name` 不同 | **跳过**，记 `Skipped::UserDefined`，不覆盖 |
| LSP 名不存在 | 插入 `[language-server.*]`，并给目标语言 `language_servers` **追加**（不替换） |
| 语言已挂同名 server | 不重复追加 |
| DAP / formatter 已有值 | **跳过**，用户优先 |
| 语言在内置里不存在 | 跳过并记 `Skipped::UnknownLanguage`（不生成半截配置） |

> 这一条同时修掉 §1.2-1 的覆盖 bug。

### D4：默认挂接范围 = Managed；Local 可选

- **默认只挂 `Availability::Managed`**：注册表里有、且装在 `managed/` 下。
  这避免「用户 PATH 里恰好有 black/prettier」导致启动时静默改变 `:format` 行为。
- 新增可选开关（config.toml，不经 init.js）：

  ```toml
  [server-manager]
  attach-local = true   # 默认 false；true 时把 PATH 里已有的配方也挂上
  ```

- `ignored.txt` 仍然生效（`unmanage` 写入）。
- `unmanage` 语义扩展：受管项也可「停用挂接」而不卸载；`remove` 仍然是卸载。
  保留 `unmanage` 名字，文档说明它 = disable attach。

> **待你拍板**：是否接受默认不挂 Local。若希望完全保持现状（当前 rewrite 会挂 Local），
> 把默认改成 `true` 即可，但集成测试里需要隔离。

### D5：删除 `managed/languages.toml` 与 loader 的受管合并层

- `helix-loader/src/config.rs::user_lang_config` 删除 `managed_config`（4 层 → 3 层）。
- `managed_lang_config_file()` 保留，仅用于**迁移与删除**。
- 启动时（`main` 或 `Application::new`）做一次迁移：
  - 若 `managed/languages.toml` 存在 → 重命名为 `languages.toml.bak`（不覆盖已有 `.bak`，追加时间戳）。
  - 不删除用户数据；只是不再读取。

### D6：用「期望挂接集合」diff，而不是按 loader 文本 diff

- `Application` 保存 `applied_managed: Vec<Attachment>`。
- 每次 reconcile：
  - 新 `desired()` → `apply()` 得到 `report.attached`；
  - 与 `applied_managed` 求差：新增/变更 ⇒ `touched_languages`；消失 ⇒ `removed_servers` + `touched_languages`；
  - 与 JS 的 `applied_js` 合并处理（同名冲突 JS 报错，维持现状）。
- 只有 `touched_languages` 的文档重挂语言并 `launch_language_servers`；
  只有 `removed_servers` 才 `shutdown_language_server`。

---

## 4. 详细改动（按文件）

### 4.1 `helix-core/src/config.rs`

- 新增 `user_lang_config_with_setup`。
- `user_lang_loader_with_setup` 改为调用它。
- 新增单测：setup overlay 后 Configuration 字段正确。

### 4.2 `helix-loader/src/config.rs`

```diff
- let managed_config = crate::managed_lang_config_file();
- let files = if trusted { vec![global, workspace, managed] } else { vec![global, managed] };
+ let files = if trusted { vec![global, workspace] } else { vec![global] };
```

- 注释改成「server-manager 不再生成语言配置；见 docs/server-manager.md」。

### 4.3 `helix-term/src/server_manager/attach.rs`（新增，预计 350～450 行）

```rust
use helix_core::syntax::config::{
    Configuration, DebugAdapterConfig, DebugTemplate, FormatterConfiguration,
    LanguageServerConfiguration, LanguageServerFeatures,
};
use crate::server_manager::{registry, Availability, Kind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source { Managed, Local }

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub kind: Kind,
    pub language: String,
    pub command: String,          // 绝对路径
    pub args: Vec<String>,        // LSP args（配方暂无该字段，先留空）
    pub source: Source,
    // 让 apply() 保持纯函数：把配方里 DAP/fmt 需要的字段一并带上
    pub dap_cmd: Option<Vec<String>>,
    pub format_args: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Report {
    pub attached: Vec<Attachment>,
    pub skipped: Vec<Skip>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Skip {
    UnknownLanguage { recipe: String, language: String },
    UserDefined { recipe: String, language: String },
    AlreadyAttached { recipe: String, language: String },
}

/// 读取 config.toml + recipes 文件 + 内置注册表；按 availability/ignored/attach-local 过滤。
pub fn desired() -> Vec<Attachment>;

/// 纯函数：把挂接写进 Configuration。不碰磁盘、不做 UI。
pub fn apply(conf: &mut Configuration, atts: &[Attachment]) -> Report;
```

`desired()` 的实现要点：

1. `apply_server_config(disk_server_manager_table().as_ref())`（启动时也要调一次，现在只在 `:server` 命令里调）。
2. 对 `registry::all()`：
   - `Availability::Managed` ⇒ 收；
   - `Availability::Local(_)` 且 `attach_local()` ⇒ 收；
   - `Missing` / ignored ⇒ 跳过；
   - `Kind::Linter` ⇒ 不收（`:lint` 直接跑，见 `lint.rs`）。
3. 每个 `spec.languages` 生成一条 `Attachment`；`command` 取
   `spec.bin_path()`（Managed）或 `local` 路径（Local），统一 `abs_bin`。

`apply()` 的规则见 §3 D3；DAP/formatter 构造：

```rust
// DAP（仅当 lang.debugger.is_none()）
let (cmd, args) = att.dap_cmd.as_ref()
    .map(|p| (p[0].clone(), p[1..].to_vec()))
    .unwrap_or((att.command.clone(), vec![]));
lang.debugger = Some(DebugAdapterConfig {
    name: att.name.clone(),
    transport: "stdio".into(),
    command: cmd,
    args,
    port_arg: None,
    templates: vec![DebugTemplate {
        name: "launch".into(),
        request: "launch".into(),
        completion: vec![],
        args: Default::default(),
    }],
    quirks: Default::default(),
});

// Formatter（仅当 lang.formatter.is_none()）
lang.formatter = Some(FormatterConfiguration {
    command: att.command.clone(),
    args: att.format_args.clone(),
});
```

LSP（名不存在时）：

```rust
conf.language_server.insert(att.name.clone(), LanguageServerConfiguration {
    command: att.command.clone(),
    args: att.args.clone(),
    environment: Default::default(),
    config: None,
    timeout: 20,                 // 与 config.rs::default_timeout 一致
    required_root_patterns: None,
});
lang.language_servers.push(LanguageServerFeatures {
    name: att.name.clone(),
    only: Default::default(),
    excluded: Default::default(),
});
```

> 与旧生成逻辑完全对齐：旧 `rewrite_languages_toml` 里 DAP 的
> `transport="stdio"` / `templates=[{name="launch",request="launch",args={}}]`、
> formatter 的 `format_args` 都照搬。

单测（纯函数，无需 Application/env）：
- 空 Configuration + rust-analyzer Managed ⇒ 生成 `[language-server]` + 追加 `language_servers`；
- python 已有 5 个 server + pyright ⇒ 变成 6 个（不是替换）；
- 用户 command 是绝对路径 ⇒ `UserDefined` 跳过；
- formatter 已有值 ⇒ 跳过；
- 未知语言 ⇒ `UnknownLanguage`，不写半截条目；
- `ignored` ⇒ 不产生 Attachment。

### 4.4 `helix-term/src/application.rs`

新增字段：

```rust
pub struct Application {
    ...
    base_lang_config: helix_core::syntax::config::Configuration,
    applied_managed: Vec<server_manager::attach::Attachment>,
    // applied_lsp_servers 保留，但现在只表示 JS 注册
}
```

`Application::new` 顺序调整（关键）：

```rust
let mut editor = Editor::new(..., ArcSwap::from_pointee(lang_loader), ...);

// 新增：从传入 loader 反推 base（此时 loader 尚未挂接）
let base = loader_to_configuration(&editor.syn_loader.load());
// 新增：先挂受管，再装主题（set_scopes 要作用在新 loader 上）
let mut conf = base.clone();
let atts = server_manager::attach::desired();
let report = server_manager::attach::apply(&mut conf, &atts);
let mut loader = helix_core::syntax::Loader::new(conf)?;
loader.set_scopes(editor.theme.scopes().to_vec());
editor.syn_loader.store(Arc::new(loader));

Self::load_configured_theme(...);   // 原有
// ... 之后才打开 args.files
```

`loader_to_configuration`：

```rust
fn loader_to_configuration(loader: &Loader) -> Configuration {
    Configuration {
        language: loader.language_configs().cloned().collect(),
        language_server: loader.language_server_configs().clone(),
    }
}
```

> 注意：必须在 `load_configured_theme` **之前**替换 loader，否则 `set_scopes` 丢主题作用域。
> 集成测试默认走 `test_syntax_loader`（`lsp.enable=false`），挂接需隔离，建议：

```rust
let atts = if cfg!(feature = "integration") && std::env::var_os("SM_TEST_ATTACH").is_none() {
    Vec::new()
} else {
    server_manager::attach::desired()
};
```

> `SM_MANAGED_DIR` / `SM_SERVER_CONFIG` 是进程级环境，并行测试会互相影响；
> attach 的核心逻辑必须能用纯函数测（§6.1），Application 级用例单独串行跑。

reconcile 函数（替换 `sync_runtime_lsp_servers`）：

```rust
fn reconcile_language_overlays(&mut self, force: bool) {
    let js_dirty = self.take_js_lsp_dirty();
    let managed_dirty = server_manager::attach::take_dirty();
    if !force && !js_dirty && !managed_dirty { return; }

    // ① + ②
    let mut conf = self.base_lang_config.clone();
    let report = server_manager::attach::apply(&mut conf, &server_manager::attach::desired());
    let mut loader = Loader::new(conf)?;          // 失败 ⇒ set_error，保留旧 loader
    loader.set_scopes(self.editor.theme.scopes().to_vec());

    // ③ 复用现有 JS 逻辑：把 host.runtime_servers() 应用到 loader
    let js = self.apply_js_servers(loader, &mut touched, &mut removed)?;

    // diff managed
    let (touched_m, removed_m) = diff_attachments(&self.applied_managed, &report.attached);
    // 合并 touched/removed，store，重挂文档，launch/shutdown

    self.applied_managed = report.attached;
    self.base_lang_config = ...; // 不变；只有 config-reload 才重建
}
```

触发点（全部替换现有 `sync_runtime_lsp_servers` 调用）：

| 位置 | 现在 | 之后 |
|---|---|---|
| `application.rs:954` | `sync_runtime_lsp_servers(false)` | `reconcile_language_overlays(false)` |
| `application.rs:1092` | 同上 | 同上 |
| `application.rs:1526`（config reload） | `applied_lsp_servers.clear(); sync(true)` | 重建 base → `reconcile(true)` |
| 启动末尾（新增） | — | `reconcile_language_overlays(true)` 一次 |

> 启动尾部的 force 是必须的：`Application::new` 里已经挂过 ①②，
> 但 ③（init.js 注册的 server）要等首帧才重放；同时把 `applied_managed` 初始化。

### 4.5 `helix-term/src/server_manager/install.rs` + `commands/typed/server_ops/*`

- 删除 `rewrite_languages_toml()` 引用（生产代码 11 处：9 个调用 + 1 个 import + 1 个 re-export；测试里另有 16 处，见 §4.8）。
- 每次写操作成功后调用 `attach::mark_dirty()`（进程级 `AtomicBool`）。
- `TaskOutcome` 的提示文案去掉「重启后生效」，改成「已挂接」/「已停用挂接」。
- `remove()` 不再在内部 rewrite；只卸载文件 + `mark_dirty()`。
- `unmanage` 允许 Managed（写 `ignored.txt`）+ Local。

`install.rs` 关键 diff：

```diff
-pub fn remove(name: &str) -> Result<()> {
-    ...
-    rewrite_languages_toml().map(|_| ()).map_err(...)
-}
+pub fn remove(name: &str) -> Result<()> {
+    ...
+    attach::mark_dirty();
+    Ok(())
+}
```

### 4.6 `helix-term/src/health.rs`

`languages()` 在拿到 `syn_loader_conf: Configuration` 后、排序前插入：

```rust
let report = crate::commands::server_manager::attach::apply(
    &mut syn_loader_conf,
    &crate::commands::server_manager::attach::desired(),
);
```

- `hx --health` 因此能看到「装了什么、挂在哪个语言」。
- `print_health` 的 `--health languages` 也走同一段。
- 失败只记 warning，不影响 health 输出。

### 4.7 `helix-term/src/server_manager/langs_toml.rs`（大幅删减）

**删除**（约 500 行）：

- `split_managed` / `rewrite_languages_toml` / `render_*` / `LangRewrite`
- `user_lang_config_file` / `lang_config_file`（`langs_toml.rs` 里的两个）
- `known_language_ids` / `user_langs` 扫描 / conflict 提示逻辑
- `abs_bin` 若只被以上代码使用则一并删（先 grep 确认）

**保留并搬家**（可改名 `recipes.rs`）：

- `disk_server_manager_table`
- `recipes_file_table`
- `parse_registry_table`
- `apply_server_config`
- `ignored_local` / `set_ignored` / `is_ignored`
- `needs_version`
- `is_upgradable` / `set_mirror` 等 registry 辅助（按实际引用）

> 目标：`langs_toml.rs` 从 597 行降到 ~150 行，名字不再叫 `langs_toml`。

### 4.8 调用点清单（删除 rewrite）

生产引用共 11 处（9 个调用 + 1 个 import + 1 个 re-export）：

```text
helix-term/src/commands/typed/server_ops/update.rs:53
helix-term/src/commands/typed/server_ops/install.rs:52
helix-term/src/commands/typed/server_ops/unmanage.rs:15
helix-term/src/commands/typed/server_ops/sync.rs:133
helix-term/src/commands/typed.rs:6833（原生 picker 的 install 分支）
helix-term/src/server_manager/install.rs:12（import）
helix-term/src/server_manager/install.rs:354（remove 内部）
helix-term/src/server_manager/install.rs:417,448,475（run_task 的 install/update/unmanage）
helix-term/src/server_manager/mod.rs:31（re-export）
```

测试里还有 16 处断言/调用（`mod.rs` 的 `langs_*` 用例），随 B5 一起删。

每个点替换为：

```rust
server_manager::attach::mark_dirty();
```

并在状态栏提示里删掉「重启后生效」。

### 4.9 `helix-term/src/commands/typed/server_ops/status.rs` / `doctor.rs`

- `status`：把「生成的语言挂接: <path>」改成
  「运行时挂接: N（LSP x / DAP y / fmt z）；ignored: [...]」。
  数据来自 `attach::desired()`。
- `doctor`：**不要**再读 `languages.toml` 判断引用；
  改为查 `attach::desired()` 里是否有该 name，并区分 Managed/Local。
- `sync`：仍按 `.helix/servers.toml` 装卸；完成后 `mark_dirty()`。

### 4.10 文档

- `docs/server-manager.md`：重写「生成层」章节 → 「运行时挂接」；
  删掉「重启后生效」「改写用户 languages.toml」。
- `docs/arsenal.md`：删掉「生成语言挂接」措辞。
- `docs/plugin-api.md` §4.16：更新 `:server` 表格、`status`、重启说明。
- `docs/config-precedence.md`：4 层 → 3 层；删 managed 层。
- `docs/README.md` / `README.md` / `README.zh-CN.md`：若有「生成语言挂接」措辞同步。
- `book/src/plugins.md`：LSP 段落补一句「受管工具由 server-manager 在启动时挂接」。
- `docs/architecture-audit.md`：更新 server_manager 模块职责与行数。

---

## 5. 触发时序（状态机）

### 5.1 启动

```
main:
  Config::load_default
  user_lang_config_with_setup → lang_loader（无受管层）
  Application::new
    Editor::new
    base = loader_to_configuration(lang_loader)
    conf = base + attach::apply(desired(), attach-local)
    Loader::new(conf) + set_scopes + store
    load_configured_theme
    打开 args.files（此时语言配置已含受管挂接）
    加载 init.js（可能 register_server → dirty）
  首帧:
    reconcile(force=true)      # 重放 JS server；初始化 applied_managed
```

### 5.2 安装 / 更新

```
:server install 或 arsenal → run_task
  install/update（写 managed/）
  attach::mark_dirty()
主循环下一帧:
  reconcile(false)
  desired() 多了一条 → diff 出 touched language
  Loader 重建 → 文档重挂 → launch_language_servers
  （已开的同类文档立即出现新 client）
```

### 5.3 卸载

```
:server remove
  remove_adhoc（删 managed/<name> + bin 软链）
  attach::mark_dirty()
reconcile:
  desired() 少了 → removed_servers + touched
  shutdown_language_server(name)
  文档重挂（不再启动该 server）
```

### 5.4 unmanage / 恢复

```
:server unmanage <name>
  ignored.txt toggle
  attach::mark_dirty()
reconcile:
  desired() 增减该 Attachment → 挂接/摘除
```

### 5.5 `:config-reload`

```
refresh_config:
  base = user_lang_config_with_setup（重读文件 + init.js setup）
  store base
  reconcile(force=true):
    base + attach + JS 全部重算
```

### 5.6 插件卸载

- 不变：`drop_runtime_servers_owned` 标记 dirty → `reconcile` 摘掉 JS server。

### 5.7 `hx --health`

- `main` 在 `--health` 分支前已经 `initialize_config_file`，可直接
  `apply_server_config(disk_server_manager_table())` + `attach::apply`。
- 不启动编辑器，不写任何文件。

---

## 6. 测试计划

### 6.1 单元测试（纯函数，重点）

`server_manager::attach`：

1. `empty_config_attaches_managed_lsp`：空 Configuration + rust-analyzer Managed
   ⇒ `language_server` 有键、rust 的 `language_servers` 追加。
2. `append_does_not_replace_builtin_servers`：python 已有 5 个 + pyright ⇒ 6 个。
3. `user_absolute_command_is_not_overridden` ⇒ `Skip::UserDefined`。
4. `same_name_bare_command_gets_managed_path`：`command = "clangd"` + Managed clangd
   ⇒ command 变成受管绝对路径。
5. `dap_only_when_missing`：python 已有 debugpy ⇒ 装 debugpy 不覆盖；
   swift 没有 ⇒ 补 lldb-dap。
6. `formatter_only_when_missing`：rust 已有 formatter ⇒ 装 rustfmt 不覆盖。
7. `unknown_language_is_skipped`。
8. `ignored_recipe_is_not_attached`。
9. `attach_local_false_by_default` / `attach_local_true_attaches_local`。

`helix-core`：

10. `user_lang_config_with_setup` 与 `user_lang_loader_with_setup` 结果一致（同一份 setup）。
11. 移除 managed 层后，用户 `languages.toml` 优先级不变（用 temp dir + `SM_LANGS_TOML`）。

### 6.2 集成测试

- 现有 `helix-term/tests/test/server_manager.rs`：
  - 删掉断言生成文本的用例；
  - 保留「安装/卸载落盘/软链/失败记录」；
  - 新增「install 后 `attach::desired()` 含该配方」「remove 后不含」。
- 新增一个 `Application` 级用例（受 env gate 控制，串行）：
  - `SM_MANAGED_DIR` 指向临时目录，伪造一个 Managed 配方；
  - 启动 app → `app.editor.syn_loader.load()` 里语言已挂上；
  - `:server remove` → 下一帧 loader 不再有该 server。
- `plugin_parity` 现有 7 条必须全过（JS 注册路径不能被 reconcile 破坏）。

### 6.3 回归命令

```sh
cargo fmt --all
cargo xtask api-check
cargo test -p helix-core
cargo test -p helix-term --lib
cargo test -p helix-term --features integration --test integration \
  -- --skip server_arsenal --skip plugin_input_multiline
```

基线：`549 passed; 0 failed`。

### 6.4 手工验收

1. 删掉 `~/.local/share/helix/managed/languages.toml` 后启动，已装 server 仍工作。
2. 装 `pyright`（或任意未内置挂接的 LSP）：python 内置 5 个 server 仍在。
3. 装/卸任意 LSP：当前窗口不重启就生效/消失。
4. 用户 languages.toml 写死 `command = "/opt/..."`：受管安装不覆盖。
5. `hx --health languages` 能显示受管二进制 ✓。
6. `:server status` / `:server doctor` 文案与新语义一致。

---

## 7. 迁移与兼容

| 对象 | 处理 |
|---|---|
| `managed/languages.toml` | 启动时改名 `.bak.<timestamp>`；不再读取 |
| 用户 `languages.toml` 里的旧 `# >>> helix-managed` 段 | 上一版已迁移；本次不再处理（loader 不读 managed 文件） |
| `managed/ignored.txt` | 继续使用；语义扩展为「禁用挂接」 |
| `[server-manager]` config | 保留；新增 `attach-local`（可选） |
| `helix.server.*` API | 不变；install/remove 后行为从「重启生效」变成「立即生效」 |
| `.helix/servers.toml` | 不变 |
| `:server sync` | 不变；完成后 mark_dirty |
| `hx --health` | 输出更准确（能看到受管挂接） |

---

## 8. 分阶段任务（建议提交粒度）

> 每个编号一个 commit，message 用约定式中文。

> 顺序原则：**每个 commit 都能编译、能跑测试、旧行为不退化**。
> 先加新通道（B0–B2），再一次性切换（B3），最后删旧代码（B4）与补文档（B6）。

### B0. core：暴露 Configuration（无行为变化）

- [ ] `user_lang_config_with_setup` + 单测
- [ ] `user_lang_loader_with_setup` 改为复用
- commit: `refactor(loader): 暴露合并后的语言配置`

### B1. attach 模块 + 单测（未接线）

- [ ] `attach.rs`（`Attachment` / `desired` / `apply` / `Report` / `Skip`）
- [ ] 9 条纯函数单测
- [ ] 此时没人调用，旧生成层照常工作
- commit: `feat(server): 注册表驱动的语言挂接`

### B2. Application：启动挂接 + reconcile（双通道并存）

- [ ] `base_lang_config` / `applied_managed`
- [ ] `loader_to_configuration`
- [ ] `reconcile_language_overlays`（复用 JS 逻辑）
- [ ] 替换 3 个调用点 + 启动 force
- [ ] 配置 reload 路径
- [ ] 此阶段 loader 仍合并 `managed/languages.toml`；attach 遇到已有绝对路径会
      `UserDefined` 跳过 ⇒ 不会重复挂接
- commit: `feat(term): 启动与安装后运行时挂接语言服务`

### B3. 切换：删受管层 + rewrite 改 mark_dirty（单点回滚）

- [ ] `user_lang_config` 去掉 `managed_config`（4 层 → 3 层）
- [ ] 启动迁移：`managed/languages.toml` → `.bak.<timestamp>`
- [ ] 生产代码 11 处 `rewrite_languages_toml` 引用改成 `attach::mark_dirty()`
- [ ] `remove()` / `unmanage` 语义
- [ ] 文案去掉「重启后生效」
- commit: `refactor(server): 安装卸载改用运行时挂接`

> 这是唯一的“开关 commit”：revert 它即恢复旧链路（B0–B2 都是增量，无需回滚）。

### B4. 删除文本手术

- [ ] `langs_toml.rs` 删 ~500 行，保留 helpers 并改名 `recipes.rs`
- [ ] 删对应单测（`mod.rs` 的 `langs_*` 用例）
- [ ] `git grep rewrite_languages_toml` 为空
- commit: `chore(server): 删除 managed languages.toml 生成代码`

### B5. health/status/doctor

- [ ] `health.rs` 应用挂接
- [ ] `status` / `doctor` 文案与数据源
- commit: `fix(server): health 与 status 反映运行时挂接`

### B6. 测试与文档

- [ ] 集成测试新增/改写
- [ ] 文档 9 处
- [ ] `cargo xtask api-check`
- commit: `test(server): 覆盖运行时挂接与迁移`
- commit: `docs: server-manager 改为运行时挂接`

---

## 9. 验收标准

1. `git grep 'managed/languages.toml'` 只剩迁移/文档说明，不再有生成代码。
2. `git grep rewrite_languages_toml` 为空。
3. 删除 `managed/languages.toml` 后，已装 LSP/DAP/formatter 仍全部可用。
4. 装 `pyright` 不减少 python 原有 `language-servers`。
5. 安装/卸载/禁用后**不重启**即生效。
6. 用户绝对路径 command、已有 debugger/formatter 不被覆盖。
7. `cargo test -p helix-term --features integration --test integration ...` ≥ 549 passed。
8. `cargo xtask api-check` 全绿。
9. `hx --health languages` 正确显示受管工具。
10. `docs/` 中不再出现「重启后生效」「生成的语言挂接」等旧措辞。

---

## 10. 风险与回退

| 风险 | 影响 | 缓解 |
|---|---|---|
| Loader 重建丢查询缓存 | 安装后短暂卡顿（毫秒级） | dirty 门控；只在安装/卸载/reload |
| `LanguageConfiguration` 从 loader 克隆丢字段 | 语言配置异常 | 单测对比 base loader 前后 `language_configs` 数量/语言 id |
| 用户自定义 command 被误覆盖 | 配置失效 | 只在 `command == bin_name` 时覆盖；有 `UserDefined` 单测 |
| 集成测试受本机 managed 目录影响 | 并行 flaky | `Application::new` 在 `feature="integration"` 下默认不挂接，需 `SM_TEST_ATTACH=1`；attach 用纯函数测 |
| `set_scopes` 丢失 | 高亮错乱 | reconcile 重建后显式 `set_scopes(editor.theme.scopes())` |
| 旧 `.bak` 迁移失败 | 用户仍能启动 | 失败只 warning；loader 已不读该文件 |
| 多 bin 配方（vscode-langservers） | css/html 仍不可用 | 既有问题；本次不解决，文档标注 |

**回退**：B1 之前所有提交可独立 revert；B1 之后若需回退，恢复
`managed_config` 合并 + `rewrite_languages_toml` 两个提交即可（建议保留 tag）。

---

## 11. 待你拍板的 4 个问题

1. **Local 默认挂不挂？** 建议默认不挂（`attach-local = false`），避免静默改 `:format`。
2. **`managed/languages.toml` 迁移方式**：改名 `.bak` 还是直接删除？建议改名。
3. **`unmanage` 是否保留名字**？建议保留（兼容），文档写「= 停用挂接」。
4. **是否接受 ~3.5 天、8 个 commit 的节奏**？如果只想先止血，可把 B3 拆成两步：
   先只挂 LSP（DAP/formatter 继续走旧生成文件），验证通过后再切 DAP/formatter。
   这样第一步约 1.5 天，风险最小。

---

## 12. 附：为什么不是「PATH 前置」

Mason 的做法是把 `mason/bin` 放进 `vim.env.PATH`，然后让 nvim-lspconfig 用裸名启动。
对本仓库不划算：

- Helix 的 LSP/DAP/formatter 启动点分散（`helix-lsp`、`helix-dap`、`helix-term/commands`），
  统一改 PATH 要动进程环境；
- Rust 2024 下 `std::env::set_var` 是 unsafe，且会影响子进程/终端；
- 测试并行时全局环境极易串。

在 attach 时写绝对路径，等价且更可控；`:terminal` 里敲不到受管命令属于可接受的小代价。
