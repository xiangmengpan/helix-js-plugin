# dapui pretty pipeline 收口

## 目标

把“入口 + 语言分派 + 类型短名”收口，避免 `map_variables` 直接调用 Rust 专用函数。

## Stage 1：统一入口

- `plugin.js` 增加 `PRETTY_PROFILES`：
  - `rust` -> 现有 `pretty_rust_nodes` + `short_rust_type`
  - `cpp` / `c` -> C/C++ profile（当前只做类型短名，不跑 Rust evaluate）
  - `go` / `python` / `javascript` / `typescript` -> 通用 profile（不跑语言特定 evaluate）
- `pretty_variables(nodes, language)`：先看 `pretty` 配置，再按 profile 分派。
- `short_var_type(type, language)`：按 profile 选类型缩短函数。
- `map_variables` 只调用 `pretty_variables`，不再直接调 `pretty_rust_nodes`。

## Stage 2：C/C++ 基础

- `short_cpp_type`：
  - 去掉 `std::`
  - 不做 Rust 的 `unsigned long -> usize`
- C/C++ 先依赖 lldb-dap 已提供的 value/children；不做 Rust eval。
- Go/Python/JS 先走通用 profile，保留 DAP 原始值。

## Stage 3：测试与同步

- 新增：
  - `pretty_variables` 对未启用语言 no-op
  - C/C++ 类型短名不套 Rust
  - Rust 旧行为不变
- `node --test plugins/dapui/tests/dapui.test.js`
- 同步 runtime/plugins 与 `dapui/lib/render.js`
- `cargo xtask api-check`

## 后续

- 再把 Rust async resolver 搬到 `lib/pretty/rust.js`
- 再分别添加 `cpp.js` / `go.js` / `python.js` / `javascript.js`
- 本轮先完成统一入口，不改变现有 Rust 美化结果。

## 进度

- Stage 1/2 done：`pretty_variables` + `PRETTY_PROFILES`；Rust 行为不变；
  cpp/c 使用 `short_cpp_type` 且不做语言特定 evaluate；go/python/js/ts/zig 通用 profile。
- dapui tests 187 passed；api-check 全绿。
- 尚未把 Rust resolver 拆到 `lib/pretty/rust.js`（后续）。

## 第三步

- C/C++ profile 加入 `std::string` / `char*` 字符串摘要；只处理 value 里已有字面量，
  不跑 Rust evaluate。dapui tests 188 passed。

- C++ vector/list/deque/array 使用 `indexedVariables` 显示 `[N]`；
  dapui tests 189 passed；api-check 全绿。

- Go/Python/JS 容器：基于 DAP indexed/named 子项显示 `[N]` / `{N}`；
  类型识别 `go_container_kind/python_container_kind/js_container_kind`。
  dapui tests 190 passed；api-check 全绿。

- C++ std::map/set/unordered_* 使用 namedVariables 显示 `{N}`；
  dapui tests 190 passed；runtime/lib 同步；api-check 全绿。

- 已把 Rust 纯 helper 物理提取到 `dapui/lib/pretty/rust.js`：
  short_rust_type/String/Vec/map/variant/smart/extract；`render.js` 通过
  `helix.load("./pretty/rust.js")` / Node require 聚合导出。
  dapui tests 190 passed；runtime/`lib` 已手动同步；api-check 全绿。

- C++ std::optional: `Has Value=false` -> None；`Has Value=true { Value=... }` -> Some(...)。
  std::variant: `Active Type = ... { Value=... }` -> `type: value`。
  dapui tests 191 passed；runtime/pretty 同步；api-check 全绿。

- C++ std::string_view/basic_string_view 摘要用 `_M_str` 字面量。
- Rust Vec<T> 非 primitive 项通过 DAP variables 前 8 项预览（Vec<String>/struct）。
- Go/Python/JS map/dict/object 通过 DAP variables 前 3 项 key=value 预览。
  dapui tests 192 passed；runtime/lib 同步；api-check 全绿。

- 最后一批：Go/Python/JS map/dict/object 前 3 项 key=value；C++ string_view `_M_str`；
  lldb20 `*mut/*const` Box 裸指针尝试 `*name`；Rust Vec<String> DAP 子项前 8 项。
  dapui tests 193 passed；runtime/lib 同步；api-check 全绿。
