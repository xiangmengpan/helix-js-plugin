# 插件重设计基线（计划行 0）

- 日期：2026-12-19（UTC）
- 起始 HEAD：`88805aaa288a7baa64ce9fb84cdde7b295ea3957`（`redesign: complete phases 0-6 and phase 3D structural closure`）
- 工具链：`rustc 1.91.0 (f8297e351 2025-10-28)` · `cargo 1.91.0 (ea2d97820 2025-10-10)` · `node v24.20.0` · `tsc 5.3.3`
- 起始工作区：`git status --porcelain` 仅 `?? .handoff/`、`?? .litopencode/`（本地状态）；`docs/superpowers/plans/` 被 `.gitignore` 忽略，计划文件本身不入库。
- 说明：下列“变更前”命令在修改任何源码/插件之前运行；随后本轮开始行 3 的协议 v2 修改。

## 1. 变更前门禁（HEAD 88805aaa2）

| 命令 | 退出码 | 结果摘要 |
|---|---:|---|
| `cargo fmt --all --check` | 0 | 绿 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 0 | 绿（修改前捕获） |
| `cargo test --workspace --lib` | 0 | 17 个测试目标：1317 passed / 0 failed / 12 ignored（修改前捕获） |
| `cargo xtask api-check` | 0 | 注册表 303 成员 / 22 命名空间 / 43 事件；能力检查点 38 API / 4 能力 / 豁免 1；文档 256 名全命中；12 个 `plugin.json` 对齐；`runtime/plugins` 与 `plugins/` 107 文件一致 |
| `cargo xtask protocol-schema --check` | 0 | 绿（当时 `PROTOCOL_VERSION = 1`） |
| `cargo xtask api-idl --check` | 0 | 绿；IDL `members` 305 条（295 fn / 8 dynamic / 1 function_object / 1 const）、`events` 43、`globals` 1、`properties` 1、`api_version` 1 |
| `tsc --noEmit -p plugins/jsconfig.json` | 0 | 绿 |
| `contrib/ci/check_global_state.sh` | 0 | `ok: no new process-wide editor state` |
| `cargo integration-test` | 中断 | **基线未干净捕获**：二进制编译于修改前，采集到 597 个测试（`running 597 tests`），但后台运行期间行 3 已把 `plugin.json` 升到 `schema_version: 2`，旧二进制读到新 manifest 后插件类用例开始失败，故终止该次运行、失败不计入基线。参考：`docs/architecture-redesign-baseline.md` 记录更早 HEAD `38549e644` 为 584 passed；本轮结束前（F1）重跑全量 integration 作为回归门禁。 |

## 2. 并发工作区变化（非本计划范围）

- 基线开始后，`helix-term/src/ui/plugin_terminal.rs` 曾短暂出现与本计划无关的修改（新增 `TerminalSizeCache` 等），未由本计划任何命令产生；在本轮收尾前该修改已从工作区消失（推测来自并行会话）。本计划未触碰该文件，若其再次出现需由用户确认归属。

## 3. 高风险/已知限制（进入行 3–7 时记住）

- 现有 `helix.*` API 面：IDL 305 条成员 + 43 事件；大量成员在 `plugins/*.js` 中直接使用（见 `docs/plugin-redesign-inventory.md` 的静态扫描列）。
- 12 个内置插件当前全部 `runtime: "inprocess"`；第三方缺省 `process`（`helix-protocol::effective_runtime`）。
- 运行时权限决定目前仅在内存（`helix-js/src/permissions.rs` 的 `PermissionState.decisions`），行 5 要落持久化 `<config_dir>/permissions.json`。
- `PROTOCOL_VERSION` 行 3 起为 2；manifest `schema_version` 行 3 起要求为 2（`helix-protocol::MANIFEST_SCHEMA_VERSION`）。

## 4. 隔离 worktree 回归结果（2026-12-19）

- 在 worktree `plugin-contract-v2`（分支同名）上运行 `cargo test -p helix-term --features integration --test integration`：**597 passed / 0 failed / 0 ignored**（746.55s，退出 0）；该次二进制对应提交 `3cf4e011a`（契约 v2 + 双传输基础 + broker 处理器）。
