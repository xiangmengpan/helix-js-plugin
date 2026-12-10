# server-manager 单文件配置：设置并入 recipes，去掉隐藏层

> 基线：`9f7cadde4`（方案 B 运行时挂接已完成），工作区干净。
>
> 问题：没有 `config.toml` 的用户（主配置走 `init.js`）无法设置 `mirror` /
> `attach-local`；用户可见的配方来源有 3 个（内置 / config.toml / recipes），
> 文档路径看起来有 5～6 跳。
>
> 目标：**`~/.config/helix/server-manager-recipes.toml` 成为唯一的用户文件**
> （配方 + `mirror` + `attach-local`），没有 `config.toml` 也能完整使用。

---

## 0. 结束状态

```
内置配方（编译进 hx）
        +
~/.config/helix/server-manager-recipes.toml   ← 唯一用户文件
        ↓
:server install / update / remove
        ↓
managed/bin
        ↓
运行时挂接（Plan B）
```

用户只需要知道三句话：内置能装什么、我的一个文件补什么、装完自动挂接。

---

## 1. 优先级

| 层 | 来源 | 说明 |
|---|---|---|
| 1 | 编译期内置 `runtime/server-manager-builtin.toml` | 不再支持 `config_dir/runtime/` 整体覆盖（删隐藏层） |
| 2 | `server-manager-recipes.toml` 的 `[server-manager]` | **唯一用户入口**：`mirror` / `attach-local` / `registry` |
| 3 | `config.toml [server-manager]` | legacy fallback（可选；后读、低优先；不写进主文档） |

同名配方：recipes 覆盖 config.toml；config.toml 覆盖内置。

---

## 2. 改动

### C0. 设置解析器（核心）

`helix-term/src/server_manager/recipes.rs` 新增：

```rust
pub(crate) struct Settings {
    pub mirror: Option<String>,
    pub attach_local: bool,
}

/// config.toml 作底，recipes 文件的 [server-manager] 覆盖。
pub(crate) fn merged_server_manager_table() -> Option<toml::Table>;

/// 用合并后的表刷新 registry（mirror + registry 扩展）。
pub(crate) fn apply_merged_server_config() -> Result<()>;

pub(crate) fn settings() -> Settings;
```

规则：

- `mirror` / `attach-local`：recipes 优先，缺省回落 config.toml，再缺省 `false`；
- `registry.*`：config.toml 作底，recipes 同名覆盖；
- `dir` 继续忽略。

### C1. 生产调用点切到合并表

把下面这些 `apply_server_config(disk_server_manager_table())` 换成
`apply_merged_server_config()`：

- `helix-term/src/server_manager/attach.rs`（`desired()`）
- `helix-term/src/server_manager/install.rs`（`run_task`）
- `helix-term/src/commands/typed/server_ops/mod.rs`
- `helix-term/src/commands/typed/ui_requests/server.rs`

`attach::desired()` 的 `attach_local` 改读 `settings().attach_local`。

`apply_server_config(cfg)` 保留（单表、测试注入用），生产不再直接传 config 表。

### C2. 删除内置配方的 runtime 整体覆盖

`registry::builtin_specs()` 不再扫描 `runtime_dirs()`：

- 只 `include_str!("../../../runtime/server-manager-builtin.toml")`；
- 删掉 `config_dir/runtime/server-manager-builtin.toml` 整文件覆盖路径；
- 单条覆盖仍走 recipes 文件同名条目。

### C3. 测试与文档

- 单测：recipes 文件的 `[server-manager] mirror/attach-local` 覆盖 config.toml；
  没有 config.toml 时也能读到；registry 同名覆盖。
- 集成测试：只有 `server-manager-recipes.toml`（无 config.toml）+ `attach-local = true`
  ⇒ `desired()` 收 local 工具 / `attach` 生效。
- 文档：
  - `docs/server-manager.md`：主路径只写一个文件；
  - `docs/plugin-api.md` §4.16、`docs/arsenal.md` 同步；
  - 删掉“config.toml 是主入口 / runtime 整文件覆盖”的措辞。

---

## 3. 迁移与兼容

| 现有配置 | 行为 |
|---|---|
| `config.toml [server-manager] mirror/attach-local` | 继续生效（legacy fallback），文档不再推荐 |
| `config.toml [server-manager.registry.*]` | 继续生效（低优先），文档不再推荐 |
| `config_dir/runtime/server-manager-builtin.toml` | **不再读取**（删隐藏层）；要覆盖单条请写 recipes |
| `~/.config/helix/server-manager-recipes.toml` | 升为唯一用户文件；新增 `[server-manager]` 设置 |

可选后续：一个版本后打印“config.toml [server-manager] 已 deprecated”并停止读取。

---

## 4. 不做

- 不引入 Mason。
- 不改 attach/reconcile 语义。
- 不改安装/下载/解压。
- 不合并 `languages.toml`（它是语言配置，不是工具配置）。

---

## 5. 验收

1. 没有 `config.toml` 时，recipes 文件里的 `mirror` / `attach-local` 生效。
2. 没有 `config.toml` 时，`:server install` 正常，装完自动挂接。
3. recipes 同名配方覆盖 config.toml 与内置。
4. `config_dir/runtime/server-manager-builtin.toml` 不再影响行为。
5. `cargo test -p helix-term --lib`、完整集成回归、`api-check` 全绿。
6. 文档主路径只出现一个用户文件。

---

## 6. 提交粒度

```text
C0  feat(server): recipes 文件承载 mirror/attach-local 设置
C1  refactor(server): 生产路径改用合并后的 server-manager 表
C2  refactor(server): 删除内置配方的 runtime 整体覆盖
C3  test(server): 覆盖无 config.toml 的单文件配置
C4  docs: server-manager 收敛为单用户文件
```
