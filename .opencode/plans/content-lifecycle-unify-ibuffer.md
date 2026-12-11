# 内容生命周期统一：最小清理 + ibuffer

> 目标仓库：`/home/muyang/code/rs/helix`
>
> 分两步：
>
> 1. **最小清理**：删遗留 layers 特判、删跨重启恢复、明确 `C-w b` 替换语义。
> 2. **彻底简化**：统一隐藏/替换语义、退役 `PERSISTENT`、`space B` 改成 ibuffer、删除 `C-w c`。
>
> 相关文件：`helix-term/src/compositor.rs`、`helix-term/src/commands/typed.rs`、
> `helix-term/src/commands.rs`、`helix-term/src/ui/`、`helix-term/src/application.rs`、
> `helix-term/src/keymap/default.rs`、`helix-term/tests/`、`docs/plugin-api.md`

## 0. 最终心智模型

统一后只保留四条用户规则：

```text
q    关闭这个 pane
     - buffer：只关 View，Document 留在 bufferline
     - 终端/面板：销毁

x    收起这个内容（非 buffer）
     - 终端/面板都隐藏，状态保留
     - buffer/editor 拒绝

X    强制销毁这个内容
     - 终端/面板：杀 pty / 销毁面板
     - buffer：拒绝，指向 :bc

:bc  关闭 Document
     - 和 pane 无关
```

管理入口：

```text
space B   ibuffer：buffer + 可见内容 + 隐藏内容
space p   provider 菜单
C-w c     删除
```

终端关闭仍然只走 `C-w q` / `C-w X` / `:pane-close` / `:content-close`；
终端 Normal 模式下单独按 `q` 保持无操作（不新增关闭键）。

---

# 第一步：最小清理

## 1.1 删除遗留 layers 终端/面板特判

现状：

- `close_active_leaf` 和 `kill_active_content` 都会先检查 `self.layers` 里有没有
  `PluginTerminal` / `PluginPanel`，有就先清 layers 并直接返回。
- 生产代码里终端/面板已经全部走布局树；只有测试还在手工 push 到 layers。

改动：

- `compositor.rs::close_active_leaf`：删除 `layer_has_term` / `layer_has_panel` 分支。
- `compositor.rs::kill_active_content`：删除 `layer_ui` 分支。
- `compositor.rs::input_layer_active` 里对 `PluginTerminal` / `PluginPanel` 的排除保留
  （它们不是输入层，但不再需要关闭特判）。
- 删除测试 `window_mode_x_closes_layer_terminal`，改为布局树终端的关闭测试。
- 如果确认 `layers` 里不再可能出现这两类组件，后续可把 `type_name` 字符串判断也删掉。

收益：关闭只有一条路径，不再出现“q 优先关掉了某个覆盖层，而不是当前 pane”。

## 1.2 删除跨重启隐藏恢复

现状：

- `hidden_state.rs` 负责 `hidden-content.json`、session 合并、描述符去重、
  provider 匹配、写入/清理。
- `compositor.rs` 有 `restored_hidden`、`restored_touched`、`hidden_session`，
  以及 `load_hidden_content_state` / `persist_hidden_content_state` /
  `live_hidden_descriptors` / `mark_restored_touched`。
- `content_menu.rs` 有 `Restored` 变体和 `restored_entries`。
- 重启后 `↺` 只重新执行 provider 命令，不恢复 pty/屏幕，语义误导。

改动：

- 删除 `helix-term/src/ui/hidden_state.rs`。
- `compositor.rs`：
  - 删除 `restored_hidden` / `restored_touched` / `hidden_session` 字段。
  - 删除 `load_hidden_content_state`、`persist_hidden_content_state`、
    `live_hidden_descriptors`、`mark_restored_touched`。
  - `remove_leaf`、`close_content_by_id`、`put_current_buffer_in_pane`、
    `set_pane_buffer`、`set_pane_content`、`restore_hidden_content` 里的
    provider 匹配与持久化调用全部删除。
- `content_menu.rs`：
  - 删除 `Restored` 变体与 `restored_entries`。
  - 菜单只列 `◌` 本会话隐藏内容。
- `application.rs`：删除启动时 `load_hidden_content_state` 调用。
- `commands/typed.rs`：
  - 删除插件卸载后的 `persist_hidden_content_state` /
    `prune_missing_providers` 调用。
- 旧文件迁移：启动时若存在 `<data_dir>/hidden-content.json`，改名为
  `hidden-content.json.bak`，只做一次，并写日志。旧数据不参与任何逻辑。
- JS 文档：
  - `helix.content.list()` 的 `hidden` 字段保留（当前会话仍有隐藏内容）。
  - `helix.pane.set_content` 保留（当前会话隐藏内容恢复仍需要）。
  - 删除“跨重启恢复入口”“`↺`”“hidden-content.json”相关说明。

收益：隐藏内容只在当前会话有效，不再有半吊子的跨重启恢复。

## 1.3 明确 `C-w b` 的替换语义

现状：

- `C-w b` 把当前 buffer 放进活动 pane。
- 旧内容是 buffer：只关 View。
- 旧内容是持久终端：隐藏。
- 旧内容是面板/其它：销毁。
- 规则隐式依赖 `PERSISTENT`，用户无法预测。

第一步先做一个**保守明确化**（真正的统一放到第二步）：

- 旧内容是 buffer：关 View，Document 留下（不变）。
- 旧内容是非 buffer：**隐藏**（不再区分 terminal/panel）。
- 旧内容是 editor：拒绝（不变）。
- 状态栏提示：`旧内容已隐藏；C-w c 可恢复`。

这一步只把“terminal 隐藏、panel 销毁”的不对称改成“统一隐藏”，为第二步铺路。
注意：此时 `C-w c` 仍是唯一恢复入口。

## 1.4 第一步测试

- 删除/改写 layers 终端测试。
- 删除跨重启恢复测试；新增“旧 hidden-content.json 被改名 .bak”测试。
- `C-w b` 替换 panel 后，panel 应进入隐藏内容（C-w c 可见）。
- 回归：
  ```bash
  cargo fmt --all
  cargo test -p helix-term --lib
  cargo test -p helix-term --features integration --test integration content
  cargo test -p helix-term --features integration --test integration plugin_terminal
  cargo test -p helix-term --features integration --test integration pane_modes
  ```

---

# 第二步：彻底简化

## 2.1 统一隐藏语义，退役 `PERSISTENT`

现状：

- `hide_active_pane` 只允许 `ContentCaps::PERSISTENT` 的内容隐藏。
- 目前只有 `PluginTerminal` 声明 `PERSISTENT`；面板拒绝隐藏。
- `put_current_buffer_in_pane`、`set_pane_buffer`、`set_pane_content`、
  `restore_hidden_content` 都用 `PERSISTENT` 决定旧内容隐藏还是销毁。

改动：

- `hide_active_pane`：
  - buffer / editor 拒绝。
  - 所有非 buffer 内容：`detach_pane` 隐藏。
  - 状态栏：`内容已隐藏；space b 可恢复/销毁`。
- 所有“替换旧内容”的路径统一为：
  - 旧 buffer：关 View。
  - 旧非 buffer：隐藏。
  - 旧 editor：拒绝。
- 删除 `ContentCaps::PERSISTENT`：
  - `displayable.rs` 中删除该 bit。
  - `PluginTerminal::capabilities()` 去掉 `PERSISTENT`。
  - 删除 `compositor.rs` 里所有 `PERSISTENT` 判断。
- `:content-hide` 文档改为：隐藏活动 pane 的非 buffer 内容。
- 面板也能隐藏，filetree 的展开状态/滚动位置会随组件保留在当前会话。

收益：

- `x` 对所有非 buffer 内容行为一致。
- 不再需要解释“为什么终端能藏、面板不能”。
- `C-w b` 替换不再偷偷杀死终端。

## 2.2 `space B` 改为 ibuffer

设计目标：

- 一个列表管理 **buffer + 可见内容 + 隐藏内容**。
- provider 不进来（留在 `space p`）。
- 弹出层，不是独立 pane。
- 完整版：分组、排序、标记（含按类型/正则标记）、批量操作。

### 2.2.1 样式

```text
╭─ ibuffer ──────────────────────────────────────────────────────╮
│ > /term                                                4/9     │
├────┬──────────────────┬──────────┬─────────────────────────────┤
│    │ 名称             │ 类型     │ 路径 / 标题                 │
├────┼──────────────────┼──────────┼─────────────────────────────┤
│ ▸  │ main.rs          │ buffer   │ src/main.rs            ●    │
│ *  │ lib.rs           │ buffer   │ src/lib.rs                  │
│    │ notes.md         │ buffer   │ docs/notes.md               │
├────┴──────────────────┴──────────┴─────────────────────────────┤
│ ◌  │ zsh              │ terminal │ /home/me                    │
│ ◌  │ build            │ terminal │ cargo watch                 │
│ ▸  │ 文件树           │ panel    │ pane 3                      │
╰────┴──────────────────┴──────────┴─────────────────────────────╯
3 buffers · 2 hidden · 1 visible · 1 marked
Enter 打开/恢复   k 关闭/销毁   d 标记   x 执行   / 过滤   ? 帮助   q 退出
```

### 2.2.2 行符号

| 符号 | 含义 |
|---|---|
| `▸` | 当前 buffer，或当前可见内容 |
| `●` | buffer 已修改 |
| `◌` | 隐藏内容 |
| `*` | 已标记 |

### 2.2.3 分组与排序

分组固定顺序：

1. `Buffers`
2. `Terminals`
3. `Panels`
4. `Other`（picker/custom）

- 组头显示数量；`T` 折叠/展开当前组（`Tab` 是下一项）。
- 组内排序默认最近使用。
- `s n` 名称、`s r` 最近、`s k` 类型、`s s` 大小。

### 2.2.4 键位

| 键 | 行为 |
|---|---|
| `j` / `k` / `↓` / `↑` | 移动 |
| `Tab` / `S-Tab` | 下一项 / 上一项 |
| `T` | 折叠/展开当前组 |
| `Enter` | buffer 切换；隐藏内容恢复；可见内容聚焦 |
| `C-s` / `C-v` | buffer 分屏打开 |
| `k` | 当前行关闭：buffer 关 Document（修改时拒绝）；内容销毁 |
| `K` | 强制关闭 buffer / 销毁内容 |
| `d` / `m` | 标记/取消标记 |
| `u` | 取消当前标记 |
| `t` | 反转当前标记 |
| `U` | 清空标记 |
| `x` | 执行标记：关 buffer / 销毁内容；修改 buffer 跳过 |
| `X` | 强制执行标记（修改 buffer 也关） |
| `% m` | 标记当前组全部 |
| `% n` | 正则标记名称 |
| `% u` | 正则取消标记 |
| `/` | 过滤模式：输入即筛选；Enter 保留；Esc 清空 |
| `g` | 刷新（保留排序/过滤/折叠/标记） |
| `q` / `Esc` | 关闭 |

### 2.2.5 数据来源

- buffer：`editor.documents`，包含当前/可见/修改/路径/行数/最近使用。
- 内容：遍历 `main_tree.contents().entries()`，跳过 `Buffer` / `Editor`；
  `pane_of_content(id)` 有值 = 可见，没有 = 隐藏。
- provider：不进入列表。

### 2.2.6 实现结构

新增 `helix-term/src/ui/ibuffer.rs`：

- `IbufferItem`、`IbufferKey`、`IbufferGroup`、`IbufferSort`、`IbufferState`。
- `Ibuffer` 实现 `Component`，弹层尺寸 `80% × 70%`，居中，外层 `overlaid`。
- 渲染用 `UnicodeWidthStr` 手动算列宽，避免依赖 Table。
- 组件内部状态：cursor、marks、collapsed、sort、filter、input mode。
- 动作 callback 拿 `&mut Compositor` 和 `Context`：
  - 先保存 state → pop → 执行 → 需要时 reopen 刷新。
  - `Enter` 打开后不重开；`k/x/g` 执行后重开。
- `Compositor::open_ibuffer(editor, js)` 构建条目并 push。
- 新增 `ibuffer` MappableCommand，替换 `buffer_picker` 的 `space B` 绑定。
- 可选 `:ibuffer` typed 命令；`last_picker` 暂不支持 ibuffer。

### 2.2.7 删除 `C-w c`

- 删除 `helix-term/src/ui/content_menu.rs`。
- `ContentPlaceholder` 移到 `ui/placeholder.rs` 或 `ui/content.rs`
  （`restore_hidden_content` 仍需要）。
- 删除 `ui/mod.rs` 的 `content_menu` 模块。
- `compositor.rs`：
  - 删除 `open_content_menu`、`run_content_menu_entry`。
  - 删除 Pane 模式 `Some('c')`。
- `input_router.rs`：删除 `c` 提示。
- 文档：`C-w c` 从键位表移除；隐藏内容统一由 `space B` 管理。

## 2.3 文档同步

- `README.md` / `README.zh-CN.md`
  - Pane 行删除 `c`，`x` 描述改为“隐藏任意非 buffer 内容”。
  - 增加 `space B` ibuffer 描述。
- `docs/plugin-api.md`
  - 删除 `C-w c` 行与内容菜单章节。
  - `C-w x` / `:content-hide` 改为“隐藏任意非 buffer 内容”。
  - 删除 `hidden-content.json`、`↺`、跨会话恢复整节。
  - 生命周期表按最终心智模型重写。
  - `pane.set_buffer` / `pane.set_content` 的旧内容处理改为“非 buffer 隐藏”。
  - `space B` 增加 ibuffer 键位表。
  - provider 段保持 `space p`。
- `docs/typable-cmd.md`（如涉及）同步 `:content-hide` 描述。

## 2.4 测试

### 单元

- ibuffer 分组、过滤、排序、标记、折叠。
- `% m` / `% n` / `% u`。
- 批量执行跳过修改 buffer。

### 集成

1. `C-w x` 隐藏面板/终端，`space B` 出现 `◌` 行。
2. `Enter` 恢复隐藏内容；活动 pane 是主编辑器时新开分屏。
3. `k` 销毁隐藏终端；pty 结束。
4. `d` + `x` 关闭未修改 buffer；修改 buffer 被跳过并提示。
5. `% m` + `x` 批量销毁隐藏终端。
6. `/term` 过滤；`Esc` 清空；`T` 折叠；`s n` 排序。
7. `C-w c` 不再打开菜单。
8. 旧 `hidden-content.json` 改名为 `.bak`，启动无 `↺`。
9. `C-w b` 替换面板后，面板进入隐藏列表，不销毁。

### 回归

```bash
cargo fmt --all
cargo test -p helix-term --lib
cargo test -p helix-term --features integration --test integration content
cargo test -p helix-term --features integration --test integration pane_modes
cargo test -p helix-term --features integration --test integration plugin_terminal_hooks
cargo test -p helix-term --features integration --test integration which_key
cargo test -p helix-term --features integration --test integration \
  -- --skip server_arsenal --skip plugin_input_multiline
```

## 2.5 提交拆分

第一步：

1. `refactor(content): 移除 layers 终端/面板关闭特判`
2. `refactor(content): 删除隐藏内容跨重启恢复`
3. `refactor(content): C-w b 替换旧内容统一隐藏`

第二步：

4. `refactor(content): 统一隐藏语义并退役 PERSISTENT`
5. `feat(ui): space b 改为 ibuffer 内容管理器`
6. `refactor(content): 删除 C-w c 内容菜单`
7. `docs: 同步内容生命周期与 ibuffer`

## 2.6 风险与取舍

1. **面板也能隐藏**
   - filetree 等面板隐藏后组件状态保留；插件卸载仍按 owner 清理。
   - 隐藏面板不会杀进程（面板本来也没有进程）。
2. **`C-w b` 会隐藏旧内容**
   - 不再“偷偷销毁”，但隐藏列表可能积累。
   - ibuffer 提供 `k`/`x` 批量销毁。
3. **ibuffer 是自定义组件**
   - 不复用 Picker 的 nucleo 模糊匹配；先用大小写不敏感子串过滤。
   - `space '` last picker 暂不重开 ibuffer。
4. **退役 `PERSISTENT`**
   - 插件 API/文档/测试需要同步；旧插件如果读 caps 会少一个 bit。
   - 这是内部协议，当前只有 terminal 使用。
5. **删除 `C-w c`**
   - 肌肉记忆会断；状态栏与文档明确指向 `space B`。
   - 可保留 `:content-list` 作为 ibuffer 的 typed 别名，降低脚本迁移成本。
6. **旧数据**
   - `hidden-content.json` 改名 `.bak`，不删除；用户可手动清理。

## 2.7 验收

手工：

1. `C-w x` 隐藏终端/面板 → `space B` 出现 `◌` 行 → `Enter` 恢复。
2. `space B` 中 `k` 销毁隐藏终端；pty 结束。
3. `d` 标记多个 buffer，`x` 关闭；修改 buffer 提示跳过。
4. `% m` 标记所有 terminal，`x` 批量销毁。
5. `/term` 过滤、`T` 折叠、`s n` 排序。
6. `C-w c` 无反应；`space p` provider 菜单正常。
7. 重启后没有 `↺`；旧文件变成 `.bak`。
