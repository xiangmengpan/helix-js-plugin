# Pane 模式收敛与 avy 标签聚焦

> 状态：Phase 1（模型收敛）已完成；Phase 2（统一 Pane 键位）已完成（r/y/v/=/a）；Phase 3（avy 标签聚焦）已完成；Phase 4（文档与清理）已完成。
>
> 目标仓库：`/home/muyang/code/rs/helix`
>
> 相关代码：`helix-term/src/compositor.rs`、`helix-term/src/input_router.rs`、
> `helix-term/src/commands.rs`、`helix-js/src/`、`helix-term/tests/`

## 1. 背景

当前 fork 的窗口交互是 zellij 风格，`PaneMode` 有 6 个值：

```rust
enum PaneMode {
    Normal,
    Locked,
    Pane,    // 聚焦 / 分屏 / 关闭 / 全屏 / 最小化
    Resize,  // 尺寸增减
    Move,    // 与方向邻居交换 / 浮动窗平移
    Scroll,  // 滚动回看
}
```

对应 5 个特殊状态和 5 个状态栏徽标：

```text
LOCKED / PANE / RESIZE / MOVE / SCROLL
```

这不是 Helix 核心要求，而是交互策略。问题不在于“操作多”，而在于：

1. 每个模式都有自己的入口键、键位表、提示、徽标、测试和文档；
2. 用户需要记住“我现在在哪个模式”，而不是只记住要做什么；
3. 大量操作其实可以放在一个 `Pane` 模式里，用局部前缀或直接键完成；
4. 窗口多时，方向聚焦不如 Emacs `ace-window` / avy 风格的标签跳转直接。

## 2. 目标

把用户可见的窗口模式收敛为两个：

```text
Pane     窗口操作
Locked   按键穿透
```

其他操作并入 `Pane`：

- 聚焦：`h/j/k/l` + avy 标签
- 交换/移动：`H/J/K/L`
- 缩放：`Pane` 内的局部 `resize` 前缀
- 滚动：`Pane` 内的局部 `scroll` 前缀
- 分屏/关闭/最大化/最小化/浮动/堆叠：保留现有动作

状态栏只显示 `PANE` / `LOCKED`；`resize` / `scroll` 作为 `PANE` 内的提示，
不再各自占一个全局模式徽标。

### 非目标

- 不改编辑模式 `Normal / Select / Insert`
- 不改终端 `TermInputMode`（normal/insert）
- 不改插件 popup/panel 的 key scope 机制
- 不重写 `LayoutTree`，不动 pane 布局不变量
- 不把窗口操作搬到 JS 每帧路径

## 3. 目标键位

### 3.1 `Pane` 模式

入口：`C-p`

| 键 | 动作 |
|---|---|
| `h/j/k/l` | 方向聚焦 |
| `H/J/K/L` | 与方向邻居交换；浮动窗则平移 |
| `a` | avy 标签聚焦 |
| `r` | 进入局部 resize 前缀（见 3.2） |
| `y` | 进入局部 scroll 前缀（见 3.3） |
| `d` / `v` | 水平 / 垂直分屏 |
| `D` / `V` | 整宽 / 整高分屏（对应现有 `D` / `R`） |
| `n` | 新建/聚焦下一个 pane（保留现有语义，实施时核对） |
| `p` / `P` / `Tab` | 下一个 / 上一个 / 下一个（堆叠组内切换） |
| `x` | 关闭当前 pane |
| `f` | 最大化/还原（zoom） |
| `z` | 最小化/还原 |
| `w` / `e` | 浮动/收回 |
| `i` | 浮动窗 pin |
| `s` | 堆叠（保留现有语义） |
| `=` | 均衡布局（新增或复用现有 equalize） |
| `Esc` / `C-p` | 退出到 `Normal` |

说明：

- 当前 `Pane` 模式里 `H/J/K/L` 已经是交换，不是缩放；本计划保留这个语义，
  不再把“缩放”和“交换”混在同一组大小写键上。
- `r` 当前用于垂直分屏；收敛后垂直分屏改到 `v`，`r` 专用于 resize 前缀。
- `D` / `R` 的 `R` 与 resize 冲突，统一改成 `D` / `V`；兼容期可保留 `R` 别名。

### 3.2 局部 resize 前缀

在 `Pane` 中按 `r` 后：

| 键 | 动作 |
|---|---|
| `h/j/k/l` | 按方向增大 |
| `H/J/K/L` | 按方向减小 |
| `=` / `+` | 双向增大 |
| `-` | 双向减小 |
| `Esc` | 回到 `Pane` |
| `C-p` | 直接退出到 `Normal` |

浮窗仍走 `float_scale`；平铺窗走 `window_mode_resize_signed`。

### 3.3 局部 scroll 前缀

在 `Pane` 中按 `y` 后：

| 键 | 动作 |
|---|---|
| `j/k` | 下/上 3 行 |
| `d/u` | 下/上 12 行 |
| `f/b` | 下/上 24 行 |
| `Down/Up` | 下/上 3 行 |
| `PageDown/PageUp` | 下/上 24 行 |
| `Esc` | 回到 `Pane` |
| `C-p` | 直接退出到 `Normal` |

滚动仍复用 `pane_scroll`：终端滚动回看，编辑器/BufferLeaf 只移动 `view_offset`。

## 4. avy 标签聚焦

### 4.1 行为

在 `Pane` 中按 `a`：

1. 收集所有可见、可聚焦的 pane leaf；
2. 按屏幕阅读顺序排序（先 `y` 后 `x`）；
3. 在每个 pane 的左上角或中心绘制一个字母标签：
   `a s d f g h j k l ...`；
4. 用户按标签字母，焦点跳到对应 pane；
5. `Esc` 取消；无效键取消并恢复原焦点。

规则：

- 当前焦点 pane 也显示标签，便于确认；
- 只有一个 pane 时直接 `echo`，不进入标签状态；
- 浮动 pane 参与；固定 rail 不参与；最小化/不可见 pane 不参与；
- 超过 26 个 pane 时，v1 只标前 26 个，其余可用方向聚焦；后续可扩展两字母。

### 4.2 实现方式

优先原生实现，不经过 JS 每帧路径。

建议新增：

```text
helix-term/src/ui/pane_labels.rs
```

内容：

```rust
pub struct PaneLabels {
    labels: Vec<(KeyEvent, u64)>, // key -> leaf id
    active: bool,
}
```

- `build(tree, area) -> PaneLabels`：从 `LayoutTree` 的 leaf rects 生成标签；
- `render(surface, tree)`：在最终 frame 上直接绘制标签；
- `handle_key(key) -> Option<u64>`：返回选中的 leaf；
- `cancel()`。

接入点：

- `Compositor` 增加 `pane_labels: Option<PaneLabels>`；
- `Pane` 模式按 `a` 时构建；
- 渲染流程在正常 compositor 层渲染之后、flush 之前，调用 `render_pane_labels`，
  直接写最终 `Surface`，避免透明 overlay 问题；
- 输入处理在最前面拦截：标签状态激活时，按键只给 `PaneLabels`，不进入
  `input_router` 的普通 pane 分发；
- 选中后复用现有聚焦逻辑（`window_mode_focus` / `main_tree.focus` + `editor.focus`）。

如果实现时发现 `Compositor` 的 render 管线不适合插入最终 overlay，
退化方案是新增一个全屏 `Component`，但必须避免清空底层内容。

## 5. 代码改造

### 5.1 模式模型

`helix-term/src/compositor.rs`：

```rust
pub enum PaneMode {
    Normal,
    Locked,
    Pane,
}

pub enum PanePrefix {
    None,
    Resize,
    Scroll,
}
```

- `Compositor` 增加 `pane_prefix: PanePrefix`；
- `set_pane_mode` 进入/退出 `Pane` 时重置 `pane_prefix = None`；
- 状态栏徽标只从 `PaneMode` 生成；
- `PanePrefix` 只影响 `pane_mode_key` 的分发和 Info 提示，不产生全局徽标。

### 5.2 输入路由

`helix-term/src/input_router.rs`：

- `PaneAction(PaneMode)` 保持不变，但 `PaneMode` 只剩三个值；
- `plan()` 中前缀键：
  - `C-p` 进入/退出 `Pane`
  - `C-g` 进入/退出 `Locked`
  - `C-n` / `C-h` / `C-y` 作为兼容入口：
    - `C-n` -> `Pane` + `PanePrefix::Resize`
    - `C-h` -> `Pane`（`H/J/K/L` 交换；不再单独 Move 模式）
    - `C-y` -> `Pane` + `PanePrefix::Scroll`
  - 兼容入口是否保留为默认，见 §8 的决策项。
- `pane_hints` 增加 `prefix` 参数：
  - `None`：顶层 Pane 提示
  - `Resize`：缩放提示
  - `Scroll`：滚动提示
- `badges` 只输出 `PANE` / `LOCKED`；`TERM` / `FILTER` 等其它层不变。

### 5.3 动作分发

`Compositor::pane_mode_key` 改为：

```rust
fn pane_mode_key(&mut self, key, cx) -> bool
```

内部按 `self.pane_prefix`：

- `None`：
  - `h/j/k/l` 聚焦
  - `H/J/K/L` 交换/浮动平移
  - `a` avy
  - `r` -> `PanePrefix::Resize`
  - `y` -> `PanePrefix::Scroll`
  - 其他现有 Pane 动作
- `Resize`：3.2 的键位；`Esc` 回 `None`
- `Scroll`：3.3 的键位；`Esc` 回 `None`

未绑定键仍然吞掉，不穿透。

### 5.4 JS 可见性

`Compositor::publish_pane_mode` / `helix.pane_mode.*`：

- `current()` 只返回 `"normal" | "locked" | "pane"`；
- `keymap()` 返回顶层 Pane 键位；
- 新增 `prefix()` 或把 `pane_prefix` 放进 `keymap()` 的提示，供 which-key 展示；
- 兼容映射：
  - `pane_mode.set("resize")` -> `Pane` + `Resize`（警告一次）
  - `pane_mode.set("move")` -> `Pane`
  - `pane_mode.set("scroll")` -> `Pane` + `Scroll`
- `pane-mode-change` 事件仍发 `normal/locked/pane`；前缀变化可发
  `pane-prefix-change` 或不发（v1 可只靠 `keymap()` 拉取）。

### 5.5 状态栏与 Info

- `RenderContext` 的 `pane_mode` 徽标参数只接受三个值；
- Info 提示显示：
  - Pane：顶层键位
  - Resize：`resize: h/j/k/l 增大, H/J/K/L 减小, Esc 返回`
  - Scroll：`scroll: j/k, d/u, f/b, Esc 返回`
- `docs/api/terminal-layout.md` / `docs/plugin-api.md` 更新。

## 6. 分阶段实施

### Phase 0：基线

- `cargo test -p helix-term --lib input_router::`
- `cargo test -p helix-term --lib compositor::`（若存在）
- 记录当前 5 个模式的键位、徽标、JS 输出、集成测试。
- 用 `grep -R "PaneMode"` 建立完整改动清单。

### Phase 1：模型收敛

- `PaneMode` 改为 `Normal/Locked/Pane`
- 新增 `PanePrefix`
- 修所有 `match PaneMode`、状态栏、JS 序列化
- 兼容旧入口先保留：`C-n/C-h/C-y` 映射到 Pane + 对应 prefix
- 这一阶段不改变操作能力，只改变状态模型

验收：

- 5 个徽标变成 2 个
- `C-p` / `C-g` 行为不变
- `C-n` + `h/j/k/l` 仍能缩放
- `C-y` + `j/k` 仍能滚动
- `C-h` + `h/j/k/l` 仍能交换

### Phase 2：统一 Pane 键位

- `H/J/K/L` 保持交换
- `r` 进入 resize；`v` 垂直分屏
- `y` 进入 scroll
- 增加 `=`
- 更新 hints、Info、docs、测试
- 是否移除 `C-n/C-h/C-y` 见 §8

### Phase 3：avy 标签聚焦（已完成）

- 新增 `helix-term/src/ui/pane_labels.rs`：
  - `PaneLabels::build` 收集平铺叶子与浮窗，排除 `fixed` / `rail`；
  - 按 `(y, x)` 阅读顺序排序，使用 `jump_label_alphabet` 分配单字母标签；
  - `render` 在最终 `Surface` 上画标签，不做透明层。
- `Compositor` 增加 `pane_labels` / `tree_area`；`a` 构建标签，
  单 pane 只提示；按键拦截在 `input_router` 之前；`Esc` 取消；
  选中后 `main_tree.focus` + `sync_editor_focus` + `sync_layout_cache`。
- 标签包含当前 pane 与浮窗；固定 rail、最小化叶子/最小化组内叶子不参与；
  zoom 时只标被 zoom 的叶子/组（浮窗被盖住，不参与）。
- hints 的 `a` 从占位改为“avy 标签聚焦”。
- 测试：
  - `pane_labels` 单元测试 3 个（阅读顺序、字母上限、带修饰键不匹配）；
  - 集成测试 `pane_mode_avy_labels_focus_and_cancel`（标签聚焦、Esc、单 pane）；
  - 验证：`pane_labels` 3 passed，`pane_modes` 25 passed，fmt / clippy 通过。

### Phase 4：文档与清理（已完成）

- 更新 `docs/plugin-api.md`、`docs/api/terminal-layout.md`、`docs/config-precedence.md`
  （如涉及键位说明）。
- `helix.pane_mode.current()` 的 TS 注释已改为只返回 `pane` / `locked`。
- 已删除 `PaneMode::Resize/Move/Scroll` 残留匹配与徽标；测试里只保留
  “状态栏不得出现 RESIZE/MOVE/SCROLL”的回归断言。
- `docs/architecture.md` 没有 pane 模式细节，无需修改。
- 验证：`cargo test --workspace --lib` **1027 passed / 10 ignored**；
  `pane_modes` 集成 25 passed；`pane_labels` 3 passed；fmt / clippy 通过。
- 收尾时修复 3 个仍用旧键 `<C-p>r` 的测试（改为 `<C-p>v`）：
  `window_mode_creates_splits_v_s_n`、`open_panel_left_registers_full_height_rail`、
  `rail_focus_enter_leave_and_split_stays_in_main`。
- 完整 `cargo integration-test`：**510 tests / 506 passed / 4 failed**。
  4 个失败均为既存问题（Phase 3 基线 `0a4b6470a` 已复现）：
  - `plugin_input_multiline_enter_newline_and_line_move`（旧测试，popup 自动聚焦后行为变化）
  - `server_arsenal_batch_two_installs`
  - `server_arsenal_ui_smoke`
  - `server_arsenal_wide_desc_truncated_inside_frame`
  本次 pane 改动无新增失败。

## 7. 测试

### 单元测试

- `input_router`：
  - 三个 PaneMode 的 layer/badge
  - `C-p/C-g` 切换
  - `C-n/C-h/C-y` 兼容映射
  - Pane + Resize/Scroll 前缀的 plan
- `PanePrefix`：
  - `Esc` 回 None
  - `C-p` 直接回 Normal
  - 未绑定键吞掉
- `pane_labels`：
  - 标签排序（先 y 后 x）
  - 单 pane no-op
  - 无效键取消
  - 焦点 leaf 正确

### 集成测试

在 `helix-term/tests/test/` 增加/扩展：

- 三 pane：`C-p a` + 标签 -> 焦点正确
- `C-p r h` -> 宽度变化
- `C-p y j` -> 滚动偏移变化
- `C-p H` -> pane 交换
- `C-g` 仍能穿透终端按键
- `C-n h` / `C-y j` 兼容路径（若保留）
- 状态栏只出现 `PANE`/`LOCKED`，不出现 `RESIZE/MOVE/SCROLL`

### 回归

- `cargo test -p helix-term --lib`
- `cargo test -p helix-term --features integration --test integration <pane 相关>`
- `cargo test --workspace --lib`
- `cargo fmt --all --check`
- `cargo clippy -p helix-term --lib -- -D warnings`
- `cargo xtask api-check` / `tsc`（若 JS/d.ts 改动）

## 8. 需要确认的决策

1. **`C-n/C-h/C-y` 是否保留？**
   - 推荐：保留一个版本，映射到 `Pane + prefix`，文档标 deprecated。
   - 备选：直接删除，只保留 `C-p`，减少键位面积。

2. **`r` 的垂直分屏改到 `v` 是否接受？**
   - 推荐：接受；`r` 专用于 resize，避免 `R`/`r` 冲突。
   - 备选：resize 用 `C-r`，保留 `r` 分屏。

3. **avy 标签是否包含当前 pane？**
   - 推荐：包含，便于确认；选中当前 pane 只是关闭 overlay。

4. **Pane 模式是 sticky 还是 one-shot？**
   - 推荐：sticky（和现在一致），`Esc` 退出；resize/scroll 是局部前缀。
   - 备选：`C-p` one-shot，执行一个动作后自动回 Normal；连续调整需要重复 `C-p`。

5. **是否加鼠标拖拽分隔线？**
   - 独立功能，不阻塞本计划；有鼠标支持后再加。

## 9. 风险

- **键位破坏**：`H/J/K/L` 当前是交换，不能误改成缩放；`r`/`R` 有冲突。
- **终端/插件按键**：`Locked` 必须保持完全穿透，否则终端应用会丢键。
- **状态栏/JS 兼容**：`helix.pane_mode.current()` 的旧值 `resize/move/scroll` 可能被插件读取；
  需要兼容映射或版本说明。
- **overlay 渲染**：TUI 没有透明层；标签必须画在最终 Surface 上，不能新建会清屏的组件。
- **测试面积**：`PaneMode` 在 compositor/input_router/statusline/JS/集成测试中都有引用，
  Phase 1 必须先做完整 grep 清单。
- **范围蔓延**：本计划不解决布局模型/floating/stack 的既有问题。

## 10. 验收标准

- 用户可见窗口模式只剩 `PANE` / `LOCKED`。
- 原有能力仍可达：聚焦、交换、缩放、滚动、分屏、关闭、最大化、最小化、浮动、堆叠。
- `C-p a` + 标签可以聚焦任意可见 pane，`Esc` 可取消。
- `C-n`/`C-y` 兼容路径（若保留）仍工作。
- 状态栏/which-key 不再出现 `RESIZE/MOVE/SCROLL` 徽标。
- 终端 `Locked` 按键穿透无回归。
- 单测、集成测试、fmt、clippy 通过。
