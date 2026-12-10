# C-w c 内容菜单 Picker 化（符号版）

## 目标

把 `C-w c` 的自绘内容菜单改成 **Picker 风格的居中列表**：

- 输入即过滤
- 顶部 `> query` + `匹配/总数`
- 单列，行首用符号区分类型
- 去掉“当前可见内容”条目（`C-w h/j/k/l` 已能聚焦，不需要占菜单）

## 符号

| 符号 | 含义 |
|---|---|
| `◌` | 本会话隐藏内容（live ContentId） |
| `+` | 插件 provider（打开/新建） |
| `↺` | 上次会话恢复项 |

## 样式

```text
╭──────────────────────────────────────────────╮
│ > term                                  2/5  │
├──────────────────────────────────────────────┤
│ ◌  terminal · build                          │
│ +  terminal · new shell            (C-w T)   │
│ ↺  terminal · zsh               (上次会话)   │
╰──────────────────────────────────────────────╯
```

## 决策：不直接复用 `Picker<T, D>`

Picker 的回调签名是：

```rust
Fn(&mut compositor::Context, &T, Action)
```

`compositor::Context` 只有 `editor/jobs/js`，**拿不到 `Compositor`**，因此无法调用
`run_content_menu_entry`（需要 `&mut Compositor`）。

直接复用需要给 `Context` 增加 deferred-callback 通道，涉及 19 个构造点，收益低。
本次改为在 `ContentMenu` 内实现 Picker 同款交互/外观：

- 查询过滤
- 顶部 prompt + count
- 边框 + 分隔线
- 选中行高亮
- 无 preview（内容不是文件路径）

## 改动

1. `helix-term/src/ui/content_menu.rs`
   - `ContentMenu` 增加 `query`
   - `handle_event`：字符输入 / Backspace / Esc / Enter / j/k / Up/Down / Tab
   - `render`：边框、prompt、count、分隔线、过滤后的行、滚动
   - `label()` 改为符号前缀
   - 删除 `Visible` 变体
2. `helix-term/src/compositor.rs`
   - `open_content_menu` 不再收集 `Visible` 条目
   - `run_content_menu_entry` 删除 `Visible` 分支
3. 测试
   - 内容菜单过滤：输入 `term` 后只剩 terminal 条目
   - 符号 label
   - 空查询/无匹配
4. 文档
   - `docs/plugin-api.md` 的 `C-w c` 描述改为符号 + 搜索
   - `docs/arsenal` 不受影响

## 验收

- `cargo test -p helix-term --lib`
- `content` / `which_key` 集成测试
- 手工：`C-w c` 输入 `term` 过滤，Enter 恢复/打开，Esc 关闭
