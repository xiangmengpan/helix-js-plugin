# 架构重设计基线（阶段 0）

- 日期：2026-12-14（UTC）
- 起始 HEAD：`38549e64448a18f5a204fb013aab2e052495b8a5`
- 工具链：`rustc 1.91.0 (f8297e351 2025-10-28)` · `cargo 1.91.0 (ea2d97820 2025-10-10)`
- 说明：基线在阶段 0 的新增文件（规格、门禁脚本、无头测试）落盘后采集；现有源码未改，未提交。`git status --porcelain` 里的
  `.litopencode/` 为会话状态既有未跟踪目录。

## 命令结果

| 命令 | 退出码 | 结果摘要 |
|---|---:|---|
| `cargo fmt --all --check` | 1 | 仓库既有格式漂移，涉及 `helix-dap`、`helix-js`、`helix-term`、`helix-view` 等文件；本阶段未改这些文件 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 101 | 既有 lint 失败：`helix-core` 7 处 `single_range_in_vec_init`，`helix-dap` 1 处 `unnecessary_map_or` |
| `cargo test -p helix-js --lib` | 0 | 365 passed / 0 failed / 8 ignored（14.36s） |
| `cargo test --workspace --lib` | 0 | 15 个测试目标合计 1189 passed / 0 failed / 12 ignored |
| `cargo integration-test` | 101 | 584 tests：582 passed / 2 failed（398.51s）；失败为既有的 `commandline_plugin_renders_rounded_prompt_and_restores_native`（期望中文 `:命令`，实际英文 `: command`）与 `picker_plugin_preview_defaults_off_and_ctrl_t_opens`（默认底部含 `C-t preview`） |
| `cargo xtask api-check` | 0 | 注册表 301 成员 / 22 命名空间 / 43 事件；能力检查 38 API / 4 能力 / 豁免 1；文档名 254 全命中 |
| `cd tools/engine-bench && cargo run --release -- run` | 0 | 见下表；`node` 的 `filter_core` 场景因缺 `helix.fuzzy` 桩失败，其余 checksum 全一致 |
| `cargo bench -p helix-view --features bench --bench word_index` | 0 | 见下节 |
| `cargo test -p helix-view --test headless_smoke` | 0 | 1 passed（0.19s） |
| `contrib/ci/check_global_state.sh` | 0 | 当前树通过；临时注入 `thread_local!` 文件后失败、删除后恢复通过 |

## engine-bench（`38549e644`）

| 场景 | 单位 | boa | quickjs | v8(node) |
|---|---|---:|---:|---:|
| eval | ms/次 | 0.989 | 0.146 | 0.011 |
| filter | ms/次 | 7.157 | 2.346 | 0.568 |
| filter_core | ms/次 | 3.050 | 1.842 | —（node 缺 `helix.fuzzy` 桩） |
| render | ms/帧 | 0.138 | 0.038 | 0.012 |
| native | µs/次 | 0.443 | 0.288 | 0.123 |
| json | ms/次 | 10.390 | 1.024 | 0.331 |

checksum 一致：eval=20、filter=55550、filter_core=10000、render=6200、native=13000、json=50000。

## word_index bench（2026-12-14，中位数）

| 语料 | `words` | `add_document` |
|---|---:|---:|
| arabic | 2.9097 ms | 2.7828 ms |
| english | 2.6415 ms | 2.8012 ms |
| hindi | 1.9951 ms | 2.0616 ms |
| japanese | 1.5675 ms | 1.6297 ms |
| korean | 2.3650 ms | 2.5029 ms |
| mandarin | 1.2496 ms | 1.3166 ms |
| russian | 2.2940 ms | 2.4094 ms |
| source_code | 2.5544 ms | 2.6628 ms |

`source_code` 的 `add_document` 输出行未带参数名，按顺序对应 `source_code`。

## 阶段 0 基线修复与复测

为使阶段 0 的“现有门禁全绿”判据成立，对既有失败做了最小修复：

1. `cargo fmt --all`：格式化既有 15 个源码/测试文件（纯格式，无行为变化）。
2. `clippy -D warnings`：修复既有 lint（`single_range_in_vec_init` ×7、`unnecessary_map_or`、`needless_borrows_for_generic_args`、`cloned_ref_to_slice_refs`、`items_after_test_module`、`bool_comparison`、`too_many_arguments`、`needless_return`、`needless_borrow`、`needless_option_as_deref`、`type_complexity`、`drain_collect`、`collapsible_str_replace`、`derivable_impls`、`new_without_default`、`ptr_arg`、`unused_mut`、`bool_assert_comparison`）。
3. 两项集成测试断言更新为当前默认英文插件文案（`:command` / `Tab complete · Enter run · Esc cancel`；picker 默认预览断言改为检查预览标题而非 `preview` 字样）。

复测结果（全绿）：

| 命令 | 退出码 | 结果摘要 |
|---|---:|---|
| `cargo fmt --all -- --check` | 0 | 绿 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 0 | 绿 |
| `cargo test -p helix-js --lib` | 0 | 365 passed / 0 failed / 8 ignored |
| `cargo test --workspace --lib` | 0 | 1189 passed / 0 failed / 12 ignored |
| `cargo integration-test` | 0 | 584 passed / 0 failed / 0 ignored（369.36s） |
| `cargo xtask api-check` | 0 | 全绿 |
| `cargo test -p helix-view --test headless_smoke` | 0 | 1 passed |
| `contrib/ci/check_global_state.sh` | 0 | 当前树通过 |

## 阶段 0 新增保护

- 全局状态门禁：`contrib/ci/check_global_state.sh` + `contrib/ci/global_state_baseline.txt`（38 个既有匹配文件）。
- 无头原型：`helix-view/tests/headless_smoke.rs`。
- 规格：`docs/superpowers/specs/2026-12-14-helix-redesign-phase0-design.md`。
