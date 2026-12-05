# init.js 作为统一配置入口

> 状态：Phase 1 已完成并提交（`662798c55`）；Phase 2 的语言叠加层已完成并提交（`8b3540104`，`setup.languages` / `language-servers`），grammar 定义与 `use-grammars` 已接入 setup 和 `-g fetch/build`（`b8df228b5`）；Phase 3 的诊断/迁移命令已完成并提交（`d839cd150`），精确来源与 `config.toml` 弃用提示已提交（`20429a4dd`），`:config-migrate write` 写入 + 自动备份已实现并提交（`cf25eb295`）；server-manager 生成状态已迁到 data dir（`957959805`，`managed/languages.toml`）；init.js 声明的 grammar 启动时自动安装已提交（`f0bfe7433`）；**init.js 已成为唯一用户配置入口**：存在 `init.js` 时不再读取 `config.toml` / workspace `.helix/config.toml`，只有没有 `init.js` 时才走兼容加载。验证：workspace lib 1024 passed / 10 ignored，helix-loader 19 passed，config 37 passed，fmt / clippy / diff check 全绿。

## 1. 目标

把用户可见的配置入口逐步收敛到 `init.js`：

- 用户只维护 `~/.config/helix/init.js`（后续再讨论 workspace 级）。
- 声明式配置放在 `helix.setup({...})`，在编辑器创建前应用。
- 动态行为放在 `helix.start(() => {...})`，在编辑器、keymap、theme、LSP 就绪后执行。
- Rust 内部继续使用强类型 `Config`，不把核心配置动态化。
- `config.toml` 保留为兼容层，迁移完成后再移除。
- `languages.toml` 先保留为内部/高级层；普通语言与 grammar 最终自动化。

非目标（Phase 1）：

- 不删除 `config.toml`。
- 不把 `languages.toml` 合入 `init.js`。
- 不做 workspace 级 JS 配置。
- 不做 `:config-migrate` / `:config-explain`。
- 不做运行时热重载 `helix.setup`。

## 2. 目标模型

```js
// ~/.config/helix/init.js
helix.setup({
  editor: {
    line-number: "relative",
    soft-wrap: { enable: true },
  },
  keys: {
    normal: {
      "C-s": ":write",
    },
  },
  theme: "onedark",
  plugins: {
    "which-key": { delay: 300 },
  },
  logging: {
    level: "info",
  },
});

helix.start(() => {
  helix.load("my-plugin");
  helix.map("normal", "C-p", "my-command");
});
```

规则：

- `helix.setup` 只接受可 JSON 序列化的数据；函数、循环引用报错。
- 多次调用 `helix.setup` 深合并；对象递归合并，数组整体替换，后者覆盖前者。
- `helix.start` / `helix.load` 在引导阶段是空操作；完整运行时仍执行真实逻辑。
- Phase 1 只支持用户级 `~/.config/helix/init.js`。

## 3. 当前加载架构

四层：

1. `config.toml`：编辑器设置、keymap、theme、`[plugins.<name>]` 值；全局 + 受信任 workspace。
2. `languages.toml`：语言注册表 + `[[grammar]]` tree-sitter 构建元数据。
3. `init.js` + `plugins/<name>/plugin.js`：动态行为、UI、运行时 keymap/theme。
4. `grammars/`：编译后的原生产物，不是用户配置。

当前启动顺序：

```text
main.rs
  -> Config::load_default()
  -> Application::new()
     -> Editor
     -> set_runtime_keymaps()
     -> EditorView::new(Keymaps::new(...))
     -> JsHost
     -> set_active()
     -> cache native commands/keymaps
     -> evaluate init.js / load plugins
```

Phase 1 在 `Config::load_default()` 返回前插入 bootstrap：

```text
Config::load_default()
  -> 读取 config.toml（保持原逻辑）
  -> bootstrap 读取 ~/.config/helix/init.js
  -> 提取 helix.setup({...})
  -> apply_init_setup() 覆盖到 Config
  -> 返回
```

## 4. Phase 1：`helix.setup` 引导层

### 4.1 `helix-js`

新增 `helix-js/src/setup.rs`：

```rust
pub fn load_init_setup(path: &Path) -> Result<Option<serde_json::Value>, String>
```

实现要点：

- 文件不存在返回 `Ok(None)`。
- `config.toml` 不存在但 `init.js` 存在时，把缺失的 TOML 当作空配置继续加载；没有 `init.js` 时保留原有 `NotFound` 行为。
- 创建最小 boa `Context`。
- 注入 `Rc<RefCell<Option<serde_json::Value>>>`。
- 注册 `helix` 对象：
  - `setup(value)`：要求对象，`JsValue::to_json` 后深合并。
  - `start(fn)`：空操作。
  - `load(name)`：空操作。
- 用 `Source::from_bytes` 执行文件。
- JS 异常转成可读错误，带上下文。
- 导出给 `helix-term` 使用。

测试 `helix-js/src/tests/setup_model.rs`：

- 单次 `setup` 提取。
- 多次 `setup` 深合并，数组替换。
- 文件不存在。
- 非对象参数报错。
- `start` / `load` 不报错。

### 4.2 运行时兼容

`init.js` 会在完整 JS host 创建后再次执行。为避免第二次执行 `helix.setup` 报“未定义”：

- 实际采用方案 B：在 `build_engine` 里挂一个不进公共 API 表的 `helix.setup` no-op。它只用于第二次求值不抛错，没有运行期语义，因此不需要改 d.ts/docs/运行时副本。
- 方案 A（未采用）：在 `helix-js/src/api.rs` 注册根级 `helix.setup`，会扩大公共 API 面并需要同步文档。

限制：bootstrap 只识别字面量 `helix.setup`；`setup` 必须放在顶层，且在它之前不要调用其它运行期 API（`helix.start` / `helix.load` 是 no-op，可放心放顶层）。

### 4.3 `helix-term/src/config.rs`

新增：

```rust
impl Config {
    fn apply_init_setup(&mut self, setup: &serde_json::Value) -> Result<(), ConfigLoadError>;
}
```

支持的顶层键：

| setup 键 | 行为 |
|---|---|
| `editor` | 当前 editor 配置转 JSON，深合并后反序列化回 `helix_view::editor::Config` |
| `keys` | 按现有 `KeysConfig` 反序列化，合并进 `self.keys` |
| `theme` | 反序列化为 `theme::Config` |
| `plugins` | 转为 `toml::Table` 后覆盖 |
| `logging` | 反序列化为 `LoggingConfig` |

规则：

- 以 `config.toml` 加载结果为 base；`init.js` 覆盖。
- 未知顶层键：报错或 warning，Phase 1 选报错更安全。
- workspace trust 逻辑不变；Phase 1 不读取 workspace `init.js`。
- 解析/应用失败时给出明确错误；不要让编辑器静默使用半套配置。

### 4.4 测试

- `Config::apply_init_setup`：
  - editor 深合并，未提供字段保留 TOML 值。
  - keys 合并，默认/TOML 键保留。
  - theme/plugins/logging 覆盖。
  - 未知键报错。
- `helix-js` 单元测试覆盖 bootstrap。
- 定向命令：
  - `cargo test -p helix-js setup`
  - `cargo test -p helix-term --lib config`
  - `cargo check -p helix-js -p helix-term`
  - `cargo fmt --all --check`
  - 涉及 API/d.ts 时再跑 api-check、tsc。

### Phase 1 实现记录（未提交）

- 新增 `helix-js/src/setup.rs`、`helix-js/src/tests/setup_model.rs`。
- 修改 `helix-js/src/lib.rs`、`helix-js/src/tests/mod.rs`、`helix-term/src/config.rs`、`helix-term/src/main.rs`。
- `Config::load_default` 在 `config.toml` 缺失但 `init.js` 存在时从空配置启动；两者都缺失时仍保留 `NotFound`。
- `build_engine` 挂运行期 `helix.setup` no-op，避免同一份 init.js 第二次求值报错；不进入公共 API 表。
- 文档：`docs/api/config.md` 增加“init.js 的声明式入口（Phase 1）”。
- 验证：
  - `cargo test --workspace --lib`：**1006 passed / 10 ignored**
  - `cargo test -p helix-term --lib config`：37 passed
  - `cargo test -p helix-js setup`：9 passed
  - `cargo xtask api-check`：全绿（247 members / 21 namespaces / 31 events）
  - `cargo fmt --all --check`、`cargo clippy -p helix-js -p helix-term --lib -- -D warnings`、`git diff --check` 通过
  - 临时 `XDG_CONFIG_HOME` 下只放 `init.js`（无 `config.toml`）验证：启动会读取并应用 setup。

## 5. Phase 2：languages 与 grammar

- `helix.setup({ languages: { rust: {...} } })` 映射到现有 `languages.toml` 语言定义。
- `language-servers` 映射到 `[language-server]`；叠加发生在 `languages.toml`（含受信任 workspace）之后，init.js 优先。
- 内置语言定义继续 embedded。
- 普通 grammar 按语言自动安装；自定义 grammar 作为高级配置。
- server-manager 生成状态移到 data dir，避免混入用户配置。
- `languages.toml` 仍可读，但不再是普通用户必须维护的文件。

Phase 2 已完成部分（2026-12-05，已提交 `8b3540104`；验证见文首状态行）：

- `Config` 增加 `init_language_setup`，携带 `languages` / `language-servers` / `grammars` / `use-grammars` 原始 JSON。
- `helix-loader::config::setup_lang_overlay` + `apply_setup_overlay`：对象式语言转成 `[[language]]`，`language-servers` 转成 `[language-server]`，`grammars` 转成 `[[grammar]]`（支持 `source` 和 `git/path` 简写），`use-grammars` 整体替换内置选择器。
- `helix-core::config::user_lang_loader_with_setup`：`languages.toml` 合并后叠加 init.js；按 `name` 合并语言/语法。
- `main` / `Application::refresh_config` 均使用带 setup 的 loader。
- `hx -g fetch` / `hx -g build` 与 `hx --health languages` 都先读取用户级 init.js setup，再处理 grammar。
- 单元测试：overlay 映射、按 name 合并/追加、非法形状拒绝、`use-grammars` 替换、grammar 选择；Config 测试确认语言/语法段被保留。
- server-manager 生成状态已迁到 `helix_loader::managed_dir()/languages.toml`：
  - `helix-loader` 新增 `managed_dir()` / `managed_lang_config_file()`；
  - `user_lang_config` 在用户/受信任 workspace 之后合并生成层，保持旧“受管段最后覆盖”的语义；
  - `rewrite_languages_toml` 只写生成文件；旧用户 `languages.toml` 里的 `# >>> helix-managed` 段会在下一次安装/卸载时一次性剥离；
  - 用户自定义语言/同名 server 仍不覆盖，只提示手动挂接。
- 普通 grammar 自动安装（2026-12-05，未提交）：
  - 仅处理 `setup.grammars` 显式声明的 grammar，以及 `setup.languages` 的 `grammar` 字段/语言名；
  - 只补缺失的编译产物，不批量拉取全部 grammar；
  - 后台线程执行，失败仅写日志（`:log-open`），不阻塞启动；
  - 新 grammar 需重启后加载；`hx -g fetch/build` 仍用于全量/强制/严格更新。

## 6. Phase 3：迁移与移除 config.toml

### 已实现（诊断/迁移第一刀）

- `:config-check`：重新加载 `config.toml` + `init.js setup` + 语言 loader，只报告，不替换运行中配置。
- `:config-explain <path>`：显示最终值；来源区分
  `init.js` > 受信任 workspace `.helix/config.toml` > 全局 `config.toml` > 内置默认。
  支持 `editor` / `keys` / `theme` / `plugins` / `logging`；`languages` / `language-servers`
  走独立 loader，暂不支持逐项解释。
- `Config` 保存 `source_global` / `source_workspace` 原始 JSON，仅供来源判断；
  `logging` 与 `editor.workspace-trust` 只认用户级；workspace `[plugins]` 整段替换全局。
- `:config-check` 在同时存在 `config.toml` 与 `init.js` 时提示迁移。
- `:config-migrate`：导出当前最终 `editor` / `keys` / `theme` / `plugins` / `logging`
  为 `helix.setup({...})`，默认写 scratch buffer 预览。
- `:config-migrate write`：写入 `~/.config/helix/init.js`；已有文件先复制为
  `init.js.bak.<时间戳>`，再覆盖；命令式代码需从备份手动合并。
- `KeyTrie::to_json`：键位导出为配置文件可再解析的形状（`KeyEvent::Display`，非展示用 `<...>`）。
- 测试：config explain/migrate 5 个；`KeysConfig` 回读校验；`KeyTrie::to_json` 1 个。
- **init.js 唯一入口**：`Config::load_default` 先检查 `config_dir/init.js`；存在则只从
  `helix.setup` 构建 `Config`，不再读取 `config.toml` / 受信任 workspace 配置。
  只有没有 `init.js` 时才走兼容 TOML 加载。
- `:config-check` 在两者同时存在时报告 `config.toml 已忽略（init.js 为唯一入口）`；
  仅存在 `config.toml` 时提示 `:config-migrate write`。
- 测试：`init_only_builds_config_and_ignores_legacy_sources`、`no_init_file_returns_none`、
  `missing_config_preserves_not_found`；`cargo test -p helix-term --lib config::` 37 passed。

### 未实现

- 硬删除兼容代码与磁盘上的旧 `config.toml`（保留迁移期回退；用户可继续用旧文件启动）。

## 7. 优先级与一致性

当前加载顺序：

```text
存在 init.js:
  内置默认 < init.js setup
  （config.toml / workspace .helix/config.toml 不读取）

不存在 init.js:
  内置默认 < config.toml 全局 < config.toml 受信任 workspace
```

后续需要统一/保持：

- keymap：`setup.keys`（启动）与 `helix.map`（运行时）的覆盖关系。
- theme：`setup.theme` 与 `set_theme` 的覆盖关系。
- plugin options：`setup.plugins` 与插件 `define_config` 默认值的校验关系。

原则：启动配置决定初始状态；运行时 API 是显式覆盖，不反向改写 `init.js`。

## 8. 风险

- `init.js` 是程序，启动失败会影响编辑器；必须有清晰错误与 fallback。
- 提前执行 JS 会触及 trust/安全边界；目前只读用户配置目录。
- `Config` 是强类型；JSON → Rust 的反序列化错误要可定位。
- 兼容期双路径（有无 `init.js`）必须固定且有文档；`config.toml` 存在但被忽略时要有提示。
- 同一 `init.js` 会执行两次（bootstrap + 完整 host）；必须保证 `helix.setup` 幂等/空操作。
- 不要在每帧路径执行 JS；setup 只在启动时一次。
- 不暴露 `Document` / `Rope` / `KeyTrie`。

## 9. 验收标准

- 存在 `~/.config/helix/init.js` 且含 `helix.setup` 时，设置生效，且 `config.toml` 不参与。
- 不存在 `init.js` 时，行为与旧版 `config.toml` 完全一致。
- `helix.start` / `helix.load` 在 bootstrap 不报错，完整运行时正常。
- `:config-check` 能说明当前走的是 init.js 还是兼容 `config.toml`。
- `:config-migrate write` 可从旧 `config.toml` 生成 `init.js` 并备份已有文件。
- 坏 JS / 非法 setup 给出明确错误，不静默半应用。
- 定向测试、fmt、clippy 通过。
- 不修改 `CHANGELOG.md`、`runtime/` 安装副本。
