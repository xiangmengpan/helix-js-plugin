# server-manager 30 语言 DAP/formatter/linter 覆盖计划

> 目标版本：`hx 25.07.1`
> 当前实现版本：`hx 25.07.1 (a2250eb5)`，已构建安装。
> 范围：`server-manager` 的 `kind = "dap" | "formatter" | "linter"` 配方、挂接与选择规则。
> 不在范围：LSP 配方扩展、编辑器 formatter 链式执行。

## 1. 目标语言（30）

```text
rust c cpp zig
c-sharp
java kotlin scala
go
python
javascript typescript tsx
dart swift
php ruby perl
lua
elixir erlang
haskell
r julia
bash
html css json yaml markdown
```

SQL / TOML / Dockerfile 作为扩展项，不影响这 30 个验收。

## 2. “可用”分层

| 层级 | 定义 | 行为 |
|---|---|---|
| A 受管安装 | `:server install <name>` 直接下载或用 pip/npm/cargo/gem/dotnet 装进 `managed/` | 安装后自动挂接 |
| B 外部安装 | 配方可搜索、显示安装提示；工具由系统/pip/npm/VSIX 提供 | 写 `install-hint`；找到本机命令后可挂接（`attach-local = true`） |
| C N/A | 该语言没有有意义的工具 | 覆盖矩阵显式标记 |

建议：formatter/linter 尽量 A；DAP 能 A 就 A，VSIX/jar 类归 B；HTML/CSS/JSON/YAML/Markdown 的 DAP 为 C。

## 3. 多配方规则

registry 是工具目录，一个语言允许多个 formatter/linter/DAP 配方。

### formatter / DAP（单槽）

Helix 的 `language.formatter` 与 `language.debugger` 都是单值，必须选一个。

优先级：

```text
1. 用户 languages.toml 的显式 formatter / debugger
2. [server-manager.prefer.<lang>] formatter / dap
3. 配方 order（小者优先）
4. 配方名字典序
```

配置示例：

```toml
[server-manager.prefer.python]
formatter = "ruff-format"
dap = "debugpy"

[server-manager.prefer.rust]
formatter = "rustfmt"
dap = "lldb-dap"
```

规则：

- 配了但对应工具未装 ⇒ 该语言该槽位留空，不静默换别的。
- 未配置 ⇒ 按 `order` 选第一个可用候选。
- `:server status` / `hx --health` 显示 chosen 与被跳过的候选。

### linter（多槽）

`:lint` 默认跑当前语言全部已安装 linter；每个 linter 独立 `DiagnosticProvider`。

配置白名单：

```toml
[server-manager.prefer.python]
linters = ["ruff", "mypy"]

[server-manager.prefer.rust]
linters = ["clippy"]
```

规则：

- 未配置 `linters` ⇒ 跑全部已装匹配项。
- 配置 `linters = []` ⇒ 该语言默认不跑 linter。
- `:lint <name>` 忽略白名单，只跑指定配方。
- 后续可选：按 `(path,line,col,message,severity)` 去重；首期保留来源区分。

## 4. 当前基线（内置配方）

```text
DAP        3  (lldb-dap, debugpy, delve)
formatter 18
linter     8
```

主要缺口：

- DAP：JVM、.NET、JS/TS、Dart、PHP、Ruby、Lua、BEAM、Haskell、R/Julia/Perl、Bash。
- formatter：c-sharp、tsx、swift、elixir、erlang、haskell、scala、r、julia、perl。
- linter：rust、c/cpp、c-sharp、java、kotlin、tsx、dart、swift、php、ruby、lua、zig、elixir、erlang、haskell、scala、r、julia、perl、html/css/json。

## 5. 目标矩阵

### 系统 / 编译型

| 语言 | DAP | formatter | linter |
|---|---|---|---|
| rust | lldb-dap / codelldb | rustfmt | clippy |
| c / cpp | lldb-dap / codelldb | clang-format | clang-tidy |
| zig | lldb-dap | zig fmt | `zig ast-check`（B） |
| c-sharp | netcoredbg（B/A） | csharpier / dotnet-format | dotnet-format / roslynator |

### JVM / Go / Python

| 语言 | DAP | formatter | linter |
|---|---|---|---|
| java | java-debug（B） | google-java-format（B） | checkstyle（B） |
| kotlin | kotlin-debug-adapter（B） | ktlint | detekt（B） |
| scala | scala-debug-adapter（B） | scalafmt | scalafix（B） |
| go | delve | gofmt / goimports | golangci-lint |
| python | debugpy | ruff-format / black | ruff |

### Web

| 语言 | DAP | formatter | linter |
|---|---|---|---|
| javascript / typescript / tsx | js-debug（B） | prettier | eslint |
| html | C | prettier | htmlhint（B） |
| css | C | prettier | stylelint（B） |
| json | C | prettier | jsonlint（B） |

### 其他

| 语言 | DAP | formatter | linter |
|---|---|---|---|
| dart | dart debug adapter（B） | dart-format | dart analyze（B） |
| swift | lldb-dap | swift-format（B） | swiftlint（B） |
| php | php-debug-adapter（B） | php-cs-fixer | phpstan（B） |
| ruby | rdbg / ruby-debug-ide（B） | rubocop | rubocop-lint |
| perl | Perl::LanguageServer（B） | perltidy（B） | perlcritic（B） |
| lua | lua-debug（B） | stylua | luacheck（B） |
| elixir | ElixirLS（B） | mix-format（B） | credo（B） |
| erlang | erlang-language-platform（B） | erlfmt（B） | elvis（B） |
| haskell | haskell-debug-adapter（B） | ormolu（B） | hlint（B） |
| r | vscode-R debug adapter（B） | styler（B） | lintr（B） |
| julia | DebugAdapter.jl（B） | JuliaFormatter（B） | JET（B） |
| bash | bash-debug（B） | shfmt | shellcheck |
| yaml | C | yamlfmt / prettier | yamllint |
| markdown | C | prettier | markdownlint |

## 6. 实施阶段

### Phase 0：配方与选择能力

- [x] `Spec` 新增 `install_hint`（TOML `install-hint`）；B 层配方必须填写。
- [x] `[server-manager.prefer.<lang>]`：`formatter` / `dap` / `linters`。
- [x] formatter/DAP 按 prefer → order → name 选择；prefer 缺失时不回退。
- [x] linter 白名单；`:lint <name>` 绕过白名单。
- [x] `:server search` / `:server status` / `hx --health` 显示安装提示与冲突。

### Phase 1：formatter 覆盖

- [x] 补 c-sharp、tsx、swift、elixir、erlang、haskell、scala、r、julia、perl。
- [x] 同语言多 formatter 时用 `prefer` 或 `order` 唯一确定。
- [x] `format-args` 统一 stdin → stdout。

### Phase 2：linter 覆盖

- [x] 补 rust、c/cpp、c-sharp、java、kotlin、tsx、dart、swift、php、ruby、lua、zig、elixir、erlang、haskell、scala、r、julia、perl、html/css/json。
- [x] 每个 `lint-cmd` 至少能用 gcc/parsable 风格解析。
- [x] 多 linter 默认全跑，白名单可裁剪。

### Phase 3：DAP 覆盖

- [x] A：netcoredbg、kotlin-debug-adapter、scala-debug-adapter、haskell-debug-adapter。
- [x] B：java-debug、js-debug、php-debug、lua-debug、bash-debug、vscode-R、ElixirLS、erlang-language-platform、Perl::LanguageServer、DebugAdapter.jl。
- [x] C：HTML/CSS/JSON/YAML/Markdown 显式 N/A。
- [x] `dap-cmd` 支持 `{bin}`（jar/node 入口）；必要时支持 VSIX/zip 入口。

### Phase 4：测试与文档

- [x] 覆盖矩阵测试：30 语言 × 3 kind；DAP 允许 C。
- [x] 配方校验：language id 存在、kind 合法、A 层有源、B 层有 hint、requires 正确。
- [x] 文档：`docs/server-manager.md` 增补 30 语言矩阵、prefer 示例、A/B/C 说明。
- [x] `hx --health` 显示 DAP/formatter 选择结果。
- [x] 构建安装（`a2250eb5`）并跑集成测试。

## 7. 验收

- `:server search python` 能看到 formatter/linter/DAP 候选。
- A 层 `:server install` 后自动挂接；B 层显示准确安装命令。
- 同一语言多 formatter/DAP 时结果确定，且 `:server status` 能看出被跳过的候选。
- `:lint` 跑全部已装 linter；`prefer.linters` 可裁剪；`:lint <name>` 可单跑。
- 覆盖矩阵测试通过。
- `node`/`cargo` 测试与集成测试全绿。
