# 阶段 0 规格：基线、门禁与无头原型

> **状态：** 已批准（用户已批准主计划全部 phase，2026-12-14）。
> **母计划：** `docs/superpowers/plans/2026-12-14-helix-redesign-from-scratch.md` §7 阶段 0、§8 DoD。
> **一句话：** 在不动现有行为的前提下，先拿到可复算的基线、能拦住新全局状态的机械门禁，以及一个不依赖 TUI 的最小 `Session` 原型。

## 1. 目标

1. 固化当前仓库的测试、集成测试、api-check 与性能基线，作为后续每个阶段的等价性对照。
2. 建立可执行的「禁止新增全局编辑器状态」门禁，防止阶段 1 迁移期间继续在 `OnceLock` / `thread_local!` / 裸指针里加状态。
3. 用新增测试搭一个不依赖终端 UI 的最小无头原型，证明打开、编辑、选区变化和最小行视图派生的主链路可在 headless 下运行。

## 2. 非目标

- 不改变现有编辑器行为，不修改现有生产路径，不引入新依赖。
- 不拆 crate，不引入 `helix-session` / `helix-protocol` 实体，不迁移 `ACTIVE` 或任何全局表。
- 不改布局树、输入路由、插件宿主、配置模型或测试框架。
- 不把原型接入 CLI / TUI 主流程；它只是一条可运行的回归测试。

## 3. 交付物与设计

### 3.1 基线文档

新增 `docs/architecture-redesign-baseline.md`，记录：

- 日期、`git rev-parse HEAD`、`git status --porcelain`、`rustc --version`；
- 以下命令的退出状态与关键计数/输出摘要：
  - `cargo fmt --all --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test -p helix-js --lib`
  - `cargo test --workspace --lib`
  - `cargo integration-test`
  - `cargo xtask api-check`
  - `cd tools/engine-bench && cargo run --release -- run`
  - `cargo bench -p helix-view --features bench --bench word_index`
- 基线数字以本次命令输出为准；若与 `docs/architecture-audit.md` 的旧数字不同，只记录现状，不修改旧文档。

### 3.2 「禁止新增全局编辑器状态」门禁

- 新增脚本 `contrib/ci/check_global_state.sh`（POSIX sh + `rg` 优先，`grep -R` 回退）。
- 扫描范围：`helix-view/src`、`helix-term/src`、`helix-js/src`。
- 计分模式（按文件统计匹配次数）：`thread_local!`、`OnceLock`、`LazyLock`、`lazy_static!`、`static mut`、`static <NAME>: ... Mutex/RwLock/OnceCell/OnceLock`、`ACTIVE` 活动宿主指针声明。
- 基线清单 `contrib/ci/global_state_baseline.txt`：每行 `<count>\t<path>`，由脚本 `--write-baseline` 生成并随代码提交。CI 默认模式发现当前计数大于清单视为失败；计数减少允许，清单更新需人工提交并在 PR 说明。
- 在 `docs/CONTRIBUTING.md` 增加规则：上述三个 crate 禁止新增进程级编辑器状态；新状态必须进入显式会话/上下文，例外需在 PR 说明理由并由维护者批准。
- 验收：对当前树运行脚本通过；在临时文件里加入一行 `thread_local!` 等模式后脚本失败；删除临时文件后再次通过。

### 3.3 无头原型

- 新增 `helix-view/tests/headless_smoke.rs`（只新增测试文件，不改生产代码与现有测试）。
- 最小场景：
  1. 用 `Document::from` 从内存 `Rope` 打开文档；
  2. 用 `Transaction::change` 插入一段文本并 `apply`；
  3. 用 `Selection` 更新选区并断言映射后的位置；
  4. 从文档文本派生前两行的只读视图快照并断言等于预期。
- 该测试不创建 `Application`、不启动终端、不依赖 `helix-term`；只调用现有公开 API。
- 验收：`cargo test -p helix-view --test headless_smoke` 通过，且不改变任何现有测试数量。

## 4. 完成判据

- [x] `docs/architecture-redesign-baseline.md` 已生成并可复算（命令、HEAD、环境、计数齐全）。
- [x] `contrib/ci/check_global_state.sh` 与基线清单已落盘；正反例验证均通过。
- [x] `docs/CONTRIBUTING.md` 已加入禁止新增全局状态规则。
- [x] `helix-view/tests/headless_smoke.rs` 通过；`cargo test -p helix-view` 现有测试不变。
- [x] `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、相关测试全绿（既有基线失败已按用户批准的方案 A 做最小修复；复测 584 integration passed）。
- [x] 无行为变化，无新依赖，无 commit/tag/push/版本变更（除非用户另行授权）。

## 5. 风险与回退

- 基线命令耗时较长（尤其 `integration-test` 与 bench）；若超时只记录未完成，不以旧文档数字冒充实测。
- 全局状态门禁按计数而非精确行号，代码移动可能造成误报；阶段 1 删除旧表后应同步降低清单。
- 无头原型若发现现有公开 API 无法完成最小场景，先停在 blocker 并报告缺少的公开面，不擅自改生产代码。
- 回退：全部为本阶段新增文件与文档规则，按文件删除/回退即可。
