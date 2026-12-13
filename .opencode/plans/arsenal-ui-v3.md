# arsenal UI v3 实施计划

## 目标
把 `:arsenal` 主窗从"字多、色平、列错位"整理成：干净行首、描述弱化、状态分色、已安装优先、少键位 + 菜单/帮助。

## 键位（最终）
- 移动：`j` `k` `↑` `↓`；首尾：`g` `G`（高级）
- 搜索：`/`
- 页签：`Tab` / `Shift+Tab`
- 动作菜单：`Enter`（始终打开；有标记时顶部含批量项）
- 安装：`i`
- 标记：`t`
- 全部升级：`U`（高级）
- 帮助：`?`
- 关闭/清查询：`Esc`（`q` 全部移除）
- 已删除：`u` `x` `v` `d` `L` `y` `C` `r` `l` `a` `q`

## 布局
- 删除 `L/D/!/F` 类型字母。
- 行：留白 1 + 游标 2 + 标记 1 + 空格 1 + 名称 + 2 + 描述 + 2 + 状态 + 留白 1 = 内宽。
- 描述 `ui.virtual`；名称 `ui.text`；选中整行 `ui.selection`。
- 状态颜色：`▲`/`needs go` → `warning`；`local` → `ui.text.inactive`；`–`/`no source` → `ui.virtual`；进度 → `ui.text.focus`。
- 状态列固定槽、右留白，杜绝越界。

## 排序
`▲可升级` → `✓已装` → `local` → `未装可装` → `no source`；组内保持原配方顺序。纯函数 `sort_rows()`。

## 页签 / footer / 帮助
- 页签去 `│`，当前 `▸lsp` + `ui.text.focus`；窄窗 `lint/fmt/inst`。
- 头部右侧 `▲N · 可见/总数`。
- footer 只留当前场景 4–5 个主键 + 右侧 `当前/总数`。
- 新增 `?` 帮助弹窗（常用 + 高级 + 菜单键位）。
- `render` 的 cursor 行同步 `S.sel`，修复 j/k 后 footer 不跟随。

## 搜索态（核心 helix-js/src/dialog.rs）
- `↑`/`↓` 在搜索态移动游标。
- `Tab`/`Shift+Tab` 透传给插件切页签，查询保留。
- `Enter` 按当前高亮执行，不再强制回到第 1 行。
- panel 移除 `q` 关闭，只保留 `Esc`。

## 数据
- `runtime/server-manager-builtin.toml`：32 条中文描述英文化、压缩。
- `contrib/server-manager-recipes.toml`：4 条中文描述英文化。
- 安装命令/版本要求保留在 `i`/菜单的 info 里。

## 文件
- `plugins/arsenal/plugin.js`
- `helix-js/src/dialog.rs`
- `helix-js/src/tests/popup_panel.rs`
- `plugins/arsenal/tests/arsenal.test.js`
- `helix-term/tests/test/server_manager.rs`
- `docs/arsenal.md`
- `runtime/server-manager-builtin.toml`
- `contrib/server-manager-recipes.toml`
- `cargo xtask sync-runtime`

## 验证
- `node --test plugins/arsenal/tests/arsenal.test.js`
- `cargo test -p helix-js popup_panel`
- arsenal 集成测试（smoke / wide desc / batch）
- 80/120 列手工确认：右框对齐、CJK 截断、进度、菜单、`?`。

## 进度（实现后）
- [x] 插件布局/颜色/排序/页签/footer/`?` 帮助
- [x] 核心搜索态 ↑↓/Tab/Enter + 去 q
- [x] 配方描述英文化
- [x] node 测试 51/51
- [x] helix-js popup_panel 34 passed
- [x] arsenal 集成测试（smoke / 宽字符 / 批量）
- [x] runtime 插件副本同步
