# which-key 浮层底部分页

> 状态：已实现（2026-12-05）。
> 目标：which-key 从 `autoinfo` 小浮层改为底部 floating popup；内容超过可用高度时不再截断/隐藏，改为分页显示。
> 原则：不重写 keymap；不抢前缀键的后续输入；不在每帧路径做全量扫描。

---

## 1. 现状

当前 which-key 走：

```text
KeymapResult::Pending(node)
  → node.hint_info()
  → helix_js::keymap_hint(...)
  → which-key 插件 render(ctx)
  → ctx.editor.autoinfo = Info
```

特点：

- `Info` 是叠加在编辑区上的小浮层；
- 位置只有右下/左下/右上/左上/居中；
- 没有输入处理，不能翻页；
- 内容放不下时由插件 `cap_lines` 截断，显示“还有 N 个键”；
- `min_entries` 太小时直接隐藏；
- `set_keymap_hint` 返回 `{text, position}` / `{hide:true}`。

用户要求：

- 底部 floating popup；
- 放不下不截断、不隐藏；
- 翻页查看全部。

---

## 2. 目标行为

前缀键按下后：

```text
┌──────────────────────────────────────────────┐
│ g  1/4   Tab/Shift-Tab 翻页                  │
│ f    format                                  │
│ d    debug                                   │
│ ...                                          │
└──────────────────────────────────────────────┘
```

- 浮在屏幕底部，横跨或居中；
- 高度受限，按高度计算每页条目数；
- 页脚/标题显示 `当前页/总页数`；
- `Tab` / `Shift-Tab` 翻页；
- `PageDown` / `PageUp` 也可翻页；
- `Esc` 关闭并取消当前前缀；
- 其他任意键关闭浮层，并把键交回编辑器继续原 keymap；
- 某个前缀只有一个条目也显示，不因“太少”隐藏；
- 放不下时绝不截断成“还有 N 个键”。

---

## 2.1 配置方式（init.js）

现在没有 `config.toml`，所有配置都在 `init.js`：

```js
helix.setup({
  plugins: {
    "which-key": {
      mode: "popup",   // 新默认；写 "box" 恢复旧行为
      popup_height: 18,
      min_entries: 1,
    },
  },
});

helix.start(() => {
  helix.load("which-key"); // which-key 默认不自动加载
});
```

- `which-key` 不在内置 `plugins/init.js` 的自动加载列表里。
- `helix.setup` 必须在顶层，且在插件加载之前。
- 计划中不再使用 `[plugins.which-key]` TOML 示例。

## 3. 核心改动

### 3.1 底部浮层布局

当前 `Popup` 只有两种布局：

```rust
enum PopupLayout {
    Anchor,           // 相对光标/锚点
    Float { ... },    // 居中
}
```

新增：

```rust
Bottom {
    width_px: Option<u16>,
    height_px: Option<u16>,
    // 可选百分比
}
```

或等价地在 `Popup::floating` 上加 `PopupPlace::Bottom`。

几何：

```text
width  = width 或视口宽度
height = height 或内容高度，clamp 到视口
x      = 居中或 0（which-key 用 0，横跨整宽）
y      = viewport.height - height - 1   // 预留给 statusline
```

注意 `Popup` 的 `position` 是**锚点位置**，不是 top-left；底部模式不能复用锚点逻辑，必须新增布局分支。

### 3.2 `open_popup` 支持 bottom

`OpenPopupReq` 增加：

```rust
pub bottom: bool,
```

JS：

```js
helix.open_popup({
  position: "bottom",
  width,
  height,
  render,
  onKey,
});
```

`position` 字符串目前只接受 `"center"`；扩展 `"bottom"`：

- `center == false`、`bottom == true`；
- `size_pct` 仍可用于宽高百分比；
- `position` 对象仍走 anchor 模式。

handler：

```rust
if bottom {
    ui::Popup::new(...)
        .bottom(width, height, size_pct)
        .auto_close(false)
} else if center { ... } else { ... }
```

### 3.3 关闭 + 透传

不新增 `PopupKeyResult::Passthrough`，直接用现有语义组合：

```js
onKey(key) {
  if (is_page_key(key)) {
    page = ...;
    show_popup();      // 重新 open_popup 同 layer，触发重绘
    return "handled";
  }
  // 其他键：关闭浮层，但让编辑器收到这个键
  if (popup_id != null) helix.close_popup(popup_id);
  popup_id = null;
  return "ignore";
}
```

为什么可行：

- `PopupKeyResult::Ignored` → `EventResult::Ignored(None)`；
- compositor 会继续把事件交给 `main_tree`；
- `helix.close_popup` 只入队，事件处理结束后才移除弹层；
- 因此当前键先到编辑器，旧弹层随后关闭。

这比重写 popup 的 passthrough 语义更小、更安全。

### 3.4 分页状态

which-key 内部：

```js
let entries = [];
let page = 0;
let page_size = 1;
let popup_id = null;
let popup_height = 0;
```

渲染回调从 `ctx.height` 算：

```text
body_lines = ctx.height - 2   // 边框/标题/页脚
page_size = max(1, body_lines)
pages = ceil(entries.length / page_size)
```

当前页：

```js
entries.slice(page * page_size, (page + 1) * page_size)
```

页脚：

```text
g  1/4  Tab/Shift-Tab 翻页
```

如果只有一页，页脚可以只显示标题。

### 3.5 重新打开刷新

插件没有通用 `request_redraw`，但 `open_popup` 本身会让事件循环请求重绘。

翻页时：

```js
show_popup(); // 同 layer "which-key" 替换旧弹层
```

同 layer 会替换旧层，不会堆多层。

### 3.6 关闭时机

- 新 hint（新的前缀）到来：重置 `page=0`，替换当前 popup；
- hint 为空 / 无 entries：关闭 popup；
- 任何非翻页键：关闭 + ignore；
- `Esc`：关闭 + ignore（让编辑器取消前缀）；
- 插件卸载/reload：`onClose`/图层回收，JS 句柄可 `popup_exists` 自检。

---

## 4. which-key 插件改动

### 4.1 移除截断路径

删除/停用：

- `cap_lines` 的“还有 N 个键”；
- `max_lines` 作为截断上限；
- 超过高度时的 `{hide:true}`。

`max_lines` 可以保留为**每页最大行数**，不再是“总内容上限”。

### 4.2 `min_entries`

- 不再因为“放不下”隐藏；
- 是否保留 `min_entries` 作为“太少不显示”的用户选项由实现决定；
- 建议默认改为 `1`，即只要有键就显示；
- 用户可配置为 `2` 恢复旧噪音控制。

### 4.3 模式

保留：

- `mode = "popup"`：新默认，底部 floating popup + 分页；
- `mode = "box"`：旧 autoinfo 行为（截断/四角/不接管按键）；
- `mode = "line"` / `"status"`：继续用 autoinfo/状态栏（兼容路径）。

### 4.4 回退

如果 `open_popup` 抛错（旧宿主/无 API），回退旧 `set_keymap_hint` 文本路径，保证不崩。

---

## 5. 文件级改动

### core popup

- `helix-js/src/types.rs`
  - `OpenPopupReq.bottom`
- `helix-js/src/popup.rs`
  - 解析 `position: "bottom"` → `bottom = true`
  - `OpenPopupReq` 构造
- `helix-term/src/commands/typed/ui_requests/popup.rs`
  - bottom 分支调用 `Popup::bottom(...)`
- `helix-term/src/ui/popup.rs`
  - `PopupLayout::Bottom`
  - `Popup::bottom(width, height, pct)`
  - `render_info_bottom`

### plugin

- `plugins/which-key/plugin.js`
  - 底部 popup
  - 分页状态
  - `onKey` 翻页/关闭+ignore
  - 移除截断
  - 回退旧路径
- `plugins/helix.d.ts`
  - `PopupOptions.position: Pos | "center" | "bottom"`
  - 注释说明 bottom 与 anchor 的区别

### docs

- `docs/api/ui.md`
  - `open_popup` 的 bottom 模式
- `docs/api/which-key` 或插件文档
  - 分页键、关闭/透传语义
- `docs/plugin-api.md` 若命名空间/事件无变化则只更新说明

### tests

- `helix-js/src/tests/popup_panel.rs`
  - `open_popup({position:"bottom"})` → `OpenPopupReq.bottom == true`
- `helix-term/src/ui/popup.rs` 单测
  - bottom 几何：贴底、避开 statusline、width clamp
- `plugins/which-key/tests/which-key.test.js`
  - 超过一页 → 显示 `1/N`
  - Tab/Shift-Tab 翻页
  - 非翻页键 → close + ignore
  - 单条目不再隐藏
  - 旧宿主无 popup API → 回退
- integration
  - 真实前缀 `g` 打开 popup
  - 大量插件绑定 > page_size 时可翻页
  - Tab 翻页后继续按普通键，命令仍执行
  - Esc 取消前缀

---

## 6. 性能

- 分页只在 render/hint 时对当前 entries 切片，O(page_size)；
- 不扫描全量 keymap；
- 每页最多几十行；
- 翻页触发一次 `open_popup` 替换，不涉及布局树 reflow；
- popup 是 floating 层，不进入 `LayoutTree`，不挤压 pane；
- 比底部 dock 更轻，适合每个前缀键出现/消失。

风险：

- `open_popup` 替换会产生新 id，需要正确更新 `popup_id`；
- `close_popup` 入队后到事件结束才执行，必须保证当前键先被编辑器消费；
- 如果宿主把 `ignore` 当成消费，按键会丢——集成测试必须覆盖；
- 弹层每次前缀出现会进入 layer 栈；需要确保新 hint 替换旧层而不是堆叠；
- 模态输入层可能影响下一个前缀；用 close+ignore 解决，需测试连续前缀。

---

## 7. 验收

- 前缀键按下 → 底部浮层出现；
- 内容超过高度 → 分页，不截断、不隐藏；
- `Tab`/`Shift-Tab` 翻页，页码正确；
- 按普通命令键 → 浮层关闭且命令执行；
- `Esc` → 浮层关闭且取消前缀；
- 连续前缀（如 `g` 后 `z`）不被浮层挡住；
- 单条目也显示；
- 旧 `mode=line/status` 仍可用；
- 无 popup API 时回退不崩；
- 不破坏现有 which-key/keymap 测试；
- 性能无可感知退化。

---

## 8. 默认决策

- 位置：底部，横跨视口宽度；
- 高度：`min(max_lines + 2, viewport.height - 3)`，至少 3 行；
- 翻页键：`Tab` / `Shift-Tab`，同时接受 `PageDown` / `PageUp`；
- 其他键：关闭并透传；
- `Esc`：关闭并透传（取消前缀）；
- `min_entries` 默认改为 1；
- `mode` 默认改为 `popup`；`box` 保留旧行为；
- `line` / `status` 保留兼容；
- 代码注释必须说明：bottom 模式不进入 LayoutTree、分页只切当前 entries、
  非翻页键 close+ignore 的顺序。


---

## 9. 实现记录（2026-12-05）

- `OpenPopupReq` 增加 `bottom: bool`；`position: "bottom"` 与 `center` 互斥。
- `PopupLayout::Bottom` + `Popup::bottom(...)`：贴底、横跨/居中、预留 statusline，
  仍走 compositor 浮层，不进入 `LayoutTree`。
- which-key 新增 `mode = "popup"` 并设为默认；`box` / `line` / `status` 全部保留。
- popup 模式使用 `open_popup({position:"bottom"})`，分页状态保存在插件内：
  - 每页行数来自 render 的 `ctx.height - 1`；
  - `Tab` / `Shift-Tab` / `PageDown` / `PageUp` 翻页；
  - 非翻页键先 `helix.close_popup(id)` 再 `return "ignore"`，当前键继续到编辑器；
  - 重开同 layer 触发重绘，不堆层。
- 移除 popup 模式的 `cap_lines` 截断；`max_lines` 只服务 `box`。
- `min_entries` 默认改为 1。
- 插件自带 `DEFAULT_CFG`，避免动态 `:plugin-load` 时 define_config 默认值未合并
  导致“默认 popup 却跑成 box”。
- 配置示例改为 `init.js` 的 `helix.setup({ plugins: { "which-key": ... } })`；
  注明 which-key 默认不自动加载。
- 测试：
  - `ui::popup::tests::bottom_popup_sits_above_statusline`；
  - `tests::popup_panel::open_popup_accepts_bottom_position`；
  - which-key node 测试：底部分页、Tab/Shift-Tab、close+ignore、单条目不隐藏；
  - integration：底部 popup 渲染、Tab 消费、非翻页键 close+ignore 后 `g l` 继续执行。

验证（2026-12-05）：

- workspace lib **1053 passed / 10 ignored**
- `cargo test -p helix-js --lib` **313 passed / 8 ignored**
- which-key node 测试 **36 passed**
- api-check **260 members / 22 namespaces / 36 events**
- fmt / clippy / tsc / `git diff --check` 通过
- 完整集成 **519 passed / 4 failed / 523 total**，4 个失败均为已知既存问题

---

## 10. 审查修复（2026-12-05）

- **配置 schema 同步**：`mode` 默认改为 `popup`、`options` 增加 `"popup"`，
  并声明 `popup_height`（默认 18）。此前 enum 不含 popup，`helix.setup` 会校验失败并
  回退到 `box`，`get_config` 又用 schema 默认值覆盖插件侧 `DEFAULT_CFG` ⇒ 默认实际仍是 box。
- **Debug 策略**：popup 模式先按 `on_debug_hint` 判定；`off`/`status` 关闭浮层后走统一
  策略分支，不再紧接着被 `render_popup` 打开。
- **Esc 透传**：`Popup` 新增 `delegate_unhandled`，bottom 浮层启用。
  内容未消费的按键（尤其 Esc）原样冒泡给编辑器，`keymap` 的 pending 前缀才会被取消；
  否则 `g` `Esc` `l` 仍会执行 `gl`。Ctrl-d/u 也不再被外层滚动兜底截走。
- **重开泄漏**：`show_popup_view` 在重开前先 `helix.close_popup` 旧实例；
  宿主 `replace_or_push` 只替换 compositor 层，不注销 JS 注册表。
- **平级模式退出**：监听 `pane-mode-change`，`Normal` 时关闭 popup
  （引擎退出平级模式只清 `autoinfo`，不会再有 hint 回调）。
- **测试**：
  - node：schema 默认值、Debug off/status 不弹、翻页先关旧实例、pane 模式退出关闭浮层；
  - integration：Esc 关闭并取消 `g` 前缀（`l` 只右移一格）；
  - `plugin_keys_live` 改为按默认 popup 分页断言作用域段。

验证（修复后，2026-12-05）：

- workspace lib **1053 passed / 10 ignored**
- `cargo test -p helix-js --lib` **313 passed / 8 ignored**
- which-key node 测试 **39 passed**
- api-check **260 members / 22 namespaces / 36 events**
- fmt / clippy / tsc / `git diff --check` 通过
- 完整集成 **520 passed / 4 failed / 524 total**，4 个失败均为已知既存问题
