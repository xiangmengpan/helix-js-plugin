# dapui UX 增强（P0/P1）

## 目标

结合其他调试器/编辑器的优点，在不抢编辑器键位、不增加常驻行的前提下：

1. 提供 Emacs hydra 式的按需调试单键菜单；
2. 断点页支持 Space 直接启停；
3. 树面板支持左/右位置配置。

## 范围

### P0：`:dapui-hydra`（Emacs 风格）

- 新命令 `:dapui-hydra`，并绑定 `space G h`。
- 弹出紧凑的调试动作菜单；按键执行后自动关闭。
- `Esc` / `q` 关闭；未映射键关闭（hydra 语义）。
- 菜单内容按会话状态生成：
  - 无会话：`l` 启动、`b` 断点、`S` 会话、`?` 全表
  - 运行中：`p` 暂停、`T` 结束、`D` 断开、`b` 断点、`S` 会话、`?`
  - 暂停：`n/s/o/c/p/r/T/D/b/C-c/C-l/t/f/S/v/K/R/?`
- 命令通过 `helix.run_command` 调核心命令（与面板 F 键同路径）。

### P1：Breakpoints 页 Space

- `BOTTOM_KEYS` 增加 `space` → `toggle`。
- `key_breakpoints` 处理 `toggle` → `bp_action("toggle")`。
- footer 提示加 `Space toggle`。

### P1：`tree_side` 配置

- `plugins.dapui.tree_side = "right" | "left"`，默认 `right`。
- `open_tree` 使用该值打开右侧/左侧面板。

## P2（本轮继续）

- [x] 选中栈帧 `Enter` = 切帧 + 跳源码（新增 `helix.dap.switch_frame`）
- [x] `:dapui-inline-values [on|off|toggle]` 运行时开关（默认仍关）
- [x] 反汇编常驻 tab（`:dapui-disassembly`；寄存器暂未单独固定）
- [x] dapui 弹层 `col` → `box`（frame / disasm / memory / exception / eval 的边框与标题现在真正生效）
- [x] 不引入常驻 which-key 提示行

## 文件

- `plugins/dapui/plugin.js`
  - `hydra_entries` / `open_hydra` / `hydra_key`
  - `dapui-hydra` 命令 + `space G h` 映射
  - `BOTTOM_KEYS.space` + `key_breakpoints` toggle
  - `tree_side` 配置与 `open_tree` 使用
- `plugins/dapui/tests/dapui.test.js`
  - hydra 弹出 + `n` → `dap_next` + Esc 关闭
  - Space 启停断点
- `docs/dap-usage.md`
  - §2.2 `space G h`；
  - §2.3 `Space`；
  - hydra 说明。
- `docs/plugin-api.md`
  - dapui 命令/配置补充。
- 同步 `runtime/plugins/dapui/`（gitignored）。

## 验证

- `node --test plugins/dapui/tests/dapui.test.js`
- `node --test runtime/plugins/dapui/tests/dapui.test.js`
- `cargo test -p helix-term --lib`
- 相关 integration：`plugin_dapui` / `debug_perspective`
- 重新 `cargo build --release -p helix-term` 并安装到 `~/.local/bin/hx`

## 状态

- [x] P0 `:dapui-hydra` + `space G h`
- [x] P1 Breakpoints 页 `Space` 启停
- [x] P1 `tree_side = right|left`
- [x] Node 测试（154 passed）
- [x] Rust integration（plugin_dapui 4 passed）
- [ ] release 构建（本轮按要求先不构建；`switch_frame` 需要下次构建后生效）

## 后续修复（焦点 / which-key）

- [x] dapui `dap-stopped` 保持原焦点：从 tree/bottom 单步后不会被踢回编辑器
- [x] which-key `debug_workspace_mode` 默认 `off`（debug 工作区完全不提示）
- [x] 文档与测试同步（dapui 156、which-key 62）
