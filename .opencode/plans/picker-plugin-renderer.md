# 内置 Picker 插件化渲染层计划

> 状态：已实现核心与插件（2026-12-07），待全量回归、release 构建与安装验证。
> 目标：把内置 picker 的外观抽成默认加载的 `plugins/picker` 插件；核心保留匹配、预览、模态键和数据源。
> 原则：不做“双实现”——外观归插件，机制归核心；插件失败/卸载时回退 Rust 原生 picker。
> 当前项目：`/home/muyang/code/rs/helix`。

日期：2026-12-07  
范围：把内置 picker 的外观抽成默认加载的 `plugins/picker` 插件，匹配/预览/键位仍留核心。

## 1. 目标与已确认决策

### 目标

- 内置 picker（file / buffer / jumplist / diagnostics / symbol / changes / DAP 等）统一成 picker-ui 观感。
- picker 外观由 JS 插件绘制，核心只提供状态和机制。
- `plugins/picker-ui` 与 `plugins/examples/picker.js` 合并成 `plugins/picker`。
- 插件卸载后自动回退 Rust 原生 picker。
- 保留 nucleo 匹配、多列过滤、预览、LSP/diagnostics 数据源和模态键行为。

### 已确认的视觉与行为

- 浮层：80% × 70%，居中；极小终端 clamp。
- 圆角边框；标题 `picker · <name>`。
- 单列表；不画列头。
- 查询行：`> query`，插件画 `▏` 光标。
- 选中行：`▸` + 整行 `ui.selection` 底色。
- 底栏：`[matched/total]  ↑↓ 移动 · Enter 打开 · Esc 关闭 · C-t 预览`。
- 预览默认关闭；`C-t` 打开，核心仍在右侧渲染预览。
- file picker：文件名优先，目录弱化，如 `config.md  docs/api/`。
- buffer picker：去掉 `id` / `flags`；显示 `filename  dir/`，修改过的加 `●`。
- jumplist：去掉 `id` / `flags`；显示 `filename:line  dir/`，内容摘要保留。
- changes（`space-g`）：`~ + - → !` 状态符 + 路径；目录弱化，文件名正常。
- diagnostics：多列合并成单行；`source/code` 空值不占位。
- 默认键位本批不切换到 JS 数据源；`space f` / `space b` / `space s` / `space j` / `space d` / `space g` 仍走核心命令，但外观由插件接管。

---

## 2. 架构

对齐 which-key 的模式：

```text
which-key: 核心算键位提示状态 -> set_keymap_hint(fn) 画提示层
picker:    核心算 picker 状态 -> set_picker_render(fn) 画整个 picker
```

### 核心保留

- nucleo 模糊匹配与排序
- `%column:query` 列过滤
- 行窗口、分页、选中、滚动
- `Enter` / `Esc` / `Tab` / `Shift-Tab` / `C-n` / `C-p` / `C-d` / `C-u` / `C-t`
- 预览求值、大文件缓存、语法高亮
- picker 源注册表与分发
- Rust 原生渲染作为 fallback

### 插件接管

- 80% × 70% 居中浮层的绘制
- 圆角边框、标题、查询行、分隔线
- 列表行、选中行底色、`▸` 标记
- 滚动条
- 底部状态行
- 行文本的弱化/强调样式

---

## 3. 核心新增 API

### 3.1 `helix.set_picker_render(fn | null)`

文件：

- `helix-js/src/popup.rs`（或新增 `helix-js/src/picker_render.rs`）
- `helix-js/src/api.rs`
- `helix-js/src/host.rs`
- `helix-js/src/permissions.rs`
- `helix-js/src/commands.rs`

要求：

- 注册/清空整块 picker 渲染器。
- 绑定插件属主；`:plugin-unload picker` 自动清空。
- 回调抛错 / 返回空 -> 核心回退 Rust 渲染。
- 查询入口 `has_picker_render()` 只查注册表，不执行 JS。

回调参数：

```js
{
  width, height,
  title,              // "files" / "buffers" / "diagnostics" / ...
  query,
  prompt_cursor,      // 查询光标在 "> " 之后的显示列宽
  matched,            // 命中数
  total,              // 总数
  cursor,             // 全局选中下标
  offset,             // 可见窗口起点
  running,            // 后台仍在注入条目
  preview,            // 该 picker 是否支持预览
  rows: [["cell1", "cell2"], ...]
}
```

说明：

- `rows` 只包含当前可见窗口。
- `cursor - offset` 是选中行在 `rows` 里的下标。
- `rows` 的每个 cell 是纯文本；插件按标题/列位置决定样式。
- `preview` 只表示“有预览能力”，不代表预览已打开；是否打开由核心 `show_preview` 控制，插件底栏据此显示 `C-t`。

### 3.2 渲染流程

文件：`helix-term/src/ui/picker.rs`

- `Picker` 新增 `title: Option<String>` 和 `.with_title(...)`。
- `render()`：
  1. 计算 80% × 70% 居中浮层。
  2. 如果预览开启且宽度足够，左右分栏。
  3. 如果 `has_picker_render()`：
     - 计算 `PickerRenderState`
     - 调 JS 画 picker 区域
     - 成功后 `return`，不再走 Rust chrome
  4. 否则走现有 Rust 渲染（fallback，允许保留旧观感）。
  5. 预览区域始终由 Rust `render_preview` 画。
- `required_size()` 改为按浮层内部高度计算页大小。
- `cursor()`：
  - 有 JS 渲染器 -> `(None, CursorKind::Hidden)`，由插件画 `▏`。
  - 无 JS 渲染器 -> 原有逻辑。

### 3.3 浮层尺寸

文件：`helix-term/src/ui/overlay.rs`

- `overlaid` 不再做 90% 收缩，只裁掉底部状态栏区域。
- Picker 自己计算 80% × 70% 居中矩形。
- 极小终端 clamp 到可用区域（约最小 40 × 10）。

---

## 4. 显示文本与过滤文本分离

文件：`helix-term/src/ui/picker.rs`

给 `Column` 增加：

```rust
filter_text: Option<ColumnFormatFn<T, D>>
```

并提供：

```rust
Column::new(...).with_filter_text(...)
```

规则：

- 渲染使用 `format`
- nucleo 匹配使用 `filter_text.unwrap_or(format)`
- 未设置时行为完全不变

用途：

- file/buffer/jumplist 显示成“文件名优先”
- 过滤仍按完整路径/路径+行号
- `%path:...` 等列过滤语义不变

---

## 5. 各内置 picker 的显示调整

### 5.1 file picker

文件：`helix-term/src/ui/mod.rs`

- 单列显示：`filename  dir/`
  - 文件名正常色
  - 目录 `ui.text.directory`
- 过滤文本：完整相对路径
- `truncate_start(false)`，避免左侧截断把文件名截掉
- 标题：`files`
- file explorer 标题：`explorer`

### 5.2 buffer picker

文件：`helix-term/src/commands.rs`

- 去掉 `id` 列
- 去掉 `flags` 列
- 单列显示：`filename  dir/`
- 修改过的 buffer 尾部弱化 `●`
- 不再显示 `*` / 数字 id
- 过滤文本：完整相对路径
- 标题：`buffers`
- `truncate_start(false)`

### 5.3 jumplist picker

文件：`helix-term/src/commands.rs`

- 去掉 `id` 列
- 去掉 `flags` 列
- 路径列显示：`filename:line  dir/`
- 保留 `contents` 列作为内容摘要
- 过滤文本：`path:line`
- 标题：`jumplist`
- `truncate_start(false)`

### 5.4 changed file picker（space-g）

文件：`helix-term/src/commands.rs`

- 状态列从长文字改成单符号：
  - `~` modified -> `diff.delta`
  - `+` untracked / new -> `diff.plus`
  - `-` deleted -> `diff.minus`
  - `→` renamed -> `diff.delta.moved`
  - `!` conflict -> `diff.delta.conflict`
- 路径列：目录弱化、文件名正常
- renamed 显示 `旧路径 → 新路径`
- 标题：`changes`
- 预览仍支持 `C-t`

### 5.5 diagnostics picker

文件：`helix-term/src/commands/lsp.rs`

- 保留 `severity` / `path` / `message`
- `source` / `code` 只在确实有值时加入列
- 插件把多列合并成单行；空列不再占位
- 标题：`diagnostics` / `workspace diagnostics`

### 5.6 symbol picker

文件：`helix-term/src/commands/lsp.rs`

- 去列头由插件保证
- `kind` / `name` / `container` 保留
- workspace symbol 才保留 `path`
- 标题：`symbols` / `workspace symbols`

### 5.7 其他内置 picker

统一补标题，不改数据逻辑：

- global search -> `search`
- command palette -> `commands`
- theme / language / registers / tags / LSP commands / server panel
- DAP threads / variables / configs / sessions / stack frames
- 插件 picker 源 -> 源名

涉及文件：

- `helix-term/src/commands.rs`
- `helix-term/src/commands/lsp.rs`
- `helix-term/src/commands/dap.rs`
- `helix-term/src/commands/syntax.rs`
- `helix-term/src/commands/typed.rs`
- `helix-term/src/ui/js_picker.rs`
- `helix-term/src/application.rs`

---

## 6. `plugins/picker` 插件

### 6.1 文件结构

```text
plugins/picker/
  plugin.js
  tests/picker.test.js
```

合并来源：

- `plugins/picker-ui/plugin.js`：绘制/交互骨架、路径工具、命令名
- `plugins/examples/picker.js`：files / grep / buffers / symbols 源
- 新增：changes 源、整块 picker 渲染器

删除：

- `plugins/picker-ui/`
- `plugins/examples/picker.js`

### 6.2 插件声明

```js
helix.plugin("picker", {
  deps: [],
  version: "0.2",
  schema_version: 1,
  permissions: { process: true, fs_read: true },
});
```

### 6.3 渲染器

- 加载时：

```js
helix.set_picker_render(render_picker);
```

- 卸载时：

```js
helix.set_picker_render(null);
```

渲染：

- `draw.rect(0, 0, w, h, { border: "round", title: " picker · " + title + " ", style: "ui.popup" })`
- 查询行：`> ` + query + `▏`
- 分隔线：`draw.hline`
- 列表：
  - 选中行 `draw.fill(..., { style: "ui.selection" })`
  - `▸ ` 标记
  - 文件名/主文本 `ui.text`
  - 目录 `ui.text.directory`
  - diagnostics severity 按主题 error/warning/info/hint
  - kind/container/source/code 弱化
- 滚动条：`│` + `█`
- 底栏：
  - `[matched/total]`
  - `↑↓ 移动 · Enter 打开 · Esc 关闭`
  - 支持预览时再加 `· C-t 预览`
  - 窄宽度自动降级短文案
- 空列表：`no matches` / `loading ...`
- 返回 `helix.draw.done()`

### 6.4 数据源与命令

保留源：

- `files`
- `buffers`
- `grep`
- `symbols`
- `changes`

命令：

- `pick`
- `pick-files` / `picker-files`
- `pick-buffers` / `picker-buffers`
- `pick-grep`
- `pick-symbols`
- `pick-changes`
- `pick-diag`

说明：

- `:pick` 改为打开核心 picker（`helix.picker.run(source)`），由插件渲染。
- 不再使用旧 `open_popup` 自绘 picker。
- 默认键位不改；插件源作为可选命令，等性能/忽略规则验证后再决定是否切换默认键。
- `pick-diag` 保留，输出 `renderer=on`、源列表、打开次数等，供集成测试断言。

---

## 7. 默认加载与镜像

### 仓库默认入口

文件：`plugins/init.js`

```js
safe_load("picker"); // 替换 safe_load("picker-ui")
```

### 用户配置

文件：`/home/muyang/.config/helix/init.js`

- `safe_load("picker-ui")` -> `safe_load("picker")`
- 移除 `safe_load("examples/picker.js")`

### runtime 镜像

- 新增 `runtime/plugins/picker/`
- 删除 `runtime/plugins/picker-ui/`
- 删除 `runtime/plugins/examples/picker.js`
- 运行 `plugins/tools/sync_runtime.sh` 更新已有副本；新目录需手动复制

---

## 8. 测试计划

### 8.1 helix-js

- `set_picker_render` 注册/清空
- 插件卸载自动清 hook
- 渲染器抛错 -> 核心回退
- `has_picker_render()` 不执行 JS

命令：

```bash
cargo test -p helix-js --lib
```

### 8.2 helix-term 单元

- `Column::with_filter_text`：显示文本与过滤文本分离
- 80% × 70% 居中计算
- `required_size` 页大小

命令：

```bash
cargo test -p helix-term --lib
```

### 8.3 新增集成测试

文件：`helix-term/tests/test/picker_plugin_render.rs`  
注册：`helix-term/tests/integration.rs` 加 `mod picker_plugin_render;`

覆盖：

1. 加载 `plugins/picker/plugin.js`，打开 file picker：
   - 首行 `╭ picker · files`
   - 宽度小于整屏
   - 无列头
2. buffer picker：
   - 不出现 `id flags path`
   - 显示文件名优先
3. 文件名优先 + 完整路径过滤：
   - 临时目录 `docs/api/config.md`
   - 显示 `config.md  docs/api/`
   - 输入 `api/config` 仍命中并打开
4. `C-t` 预览：
   - 默认无 `preview`
   - 按 `C-t` 后出现
5. `space-g` changes picker：
   - 标题 `picker · changes`
   - 显示 `~` / `+` / `-` / `→` / `!`
6. 卸载插件：
   - `:plugin-unload picker`
   - picker 仍能打开，回退 Rust 渲染

### 8.4 需要更新的现有测试

- `helix-term/tests/test/plugin_draw.rs::picker_ui_draws_with_draw_api`
  - 路径改到 `plugins/picker/plugin.js`
  - `> _` 改为插件新光标 `▏`
- `helix-term/tests/test/plugin_terminal_hooks.rs::picker_ui_opens`
  - 改为新插件命令/诊断字段
- `helix-term/tests/test/plugin_picker.rs::plugin_picker_builtin_plugin_buffers_source`
  - 加载 `plugins/picker/plugin.js`
- `helix-term/tests/test/filetree.rs::filetree_find_command_opens_from_picker`
  - picker 打开后先 `<C-t>` 再等待预览
- `helix-term/tests/test/plugin_picker.rs::plugin_picker_preview_callback_runs`
  - 打开后先 `<C-t>`

### 8.5 Node 测试

文件：`plugins/picker/tests/picker.test.js`

覆盖：

- 绝对路径存储 / 相对显示
- `normalize` / `files_only`
- 行合并与截断
- footer 文案
- changes 状态符映射
- scrollbar 位置

命令：

```bash
node --test plugins/picker/tests/*.test.js
```

### 8.6 性能

- 复用/改造 `bench_picker_frame`
- 记录整块 JS 渲染耗时
- 若明显偏高，增加状态签名缓存（theme/state 不变时复用上次 Content）

命令：

```bash
cargo test -p helix-js --lib bench_picker_frame -- --ignored --nocapture
```

---

## 9. 文档更新

- `docs/api/picker-theme.md`
  - 内置 picker 外观
  - `helix.set_picker_render` 状态协议
  - preview 默认关闭
  - `plugins/picker` 取代 `picker-ui` / `examples/picker.js`
- `docs/plugin-api.md`
  - API 列表加 `set_picker_render`
- `docs/api/ui.md`
  - 与 `set_component_render` 的区别
- `docs/api/config.md`
  - `[plugins.picker-ui]` -> `[plugins.picker]`（如果有配置）
- `plugins/README.md`
  - `picker-ui` 行改为 `picker`
- `README.zh-CN.md`
  - 插件列表更新
- 其他引用 `picker-ui` / `examples/picker.js` 的文档同步更新

---

## 10. 验证与交付

1. `cargo fmt`
2. `cargo check -p helix-term`
3. `cargo test -p helix-js --lib`
4. `cargo test -p helix-term --lib`
5. `cargo test -p helix-term --features integration --test integration picker`
6. `cargo test -p helix-term --features integration --test integration filetree`
7. `cargo test -p helix-term --features integration --test integration plugin_draw plugin_terminal_hooks`
8. `node --test plugins/picker/tests/*.test.js`
9. `cargo test -p helix-js --lib bench_picker_frame -- --ignored --nocapture`
10. tmux 实测：
    - file picker
    - buffer picker
    - jumplist
    - diagnostics
    - `space-g` changes
    - `C-t` 预览
    - 80×24 小终端
    - `:plugin-unload picker` fallback
11. `cargo build --release`
12. 更新 `~/.local/bin/hx`
13. 同步 `runtime/plugins`
14. 更新用户 `~/.config/helix/init.js`

提交（一个功能提交，带回归测试）：

```text
feat(picker): 内置 picker 改为默认插件渲染
```

---

## 11. 风险与取舍

- **JS 每帧渲染成本**：release 实测约 0.125ms/帧/个可见 picker；picker 打开时才运行。若慢机器/大列表觉得卡，可 `:plugin-unload picker` 回退 Rust。
- **默认键位不切换**：file/buffer 默认仍用核心数据源，避免 `read_tree` 与核心 ignore/流式行为的差异；插件源先作为可选命令。
- **预览仍由核心画**：插件只接管 chrome/list，保留语法高亮和大文件缓存。
- **合并 picker-ui 的测试/文档改动面较大**：按清单逐项更新，避免残留引用。
- **Rust fallback 外观不强制统一**：插件卸载/失败时回退旧 Rust picker，保证可用性优先。
- **`overlaid` 尺寸变化影响所有 picker**：当前所有 31 个 `overlaid` 调用点都是 picker；已核查无非 picker 用途。

---

## 12. 实际验证记录（2026-12-07）

- `cargo test -p helix-js --lib`：**346 passed**
- `cargo test -p helix-term --lib`：**307 passed**
- `node --test plugins/picker/tests/picker.test.js`：**9 passed**
- picker 相关 integration（`--test integration picker`）：**16 passed**
- 全量 integration：**534 passed / 6 failed**
  - 5 条为改动前既有失败：`plugin_input_multiline_enter_newline_and_line_move`、`plugin_yank_error::plugin_load_failure_yankable`、`server_arsenal_ui_smoke`、`server_arsenal_wide_desc_truncated_inside_frame`、`server_arsenal_batch_two_installs`
  - 1 条 `plugin_keys_live::which_key_prefix_hint_includes_scope_inside_panel` 已在干净的 HEAD worktree（`9704e3b89`）复现，确认与本次 picker 改动无关
- 手动已验证：file picker（文件名优先/圆角/底栏）、buffer picker（无 id/flags）、`space-g` changes（`~ + - → !`）、`C-t` 预览、`~/.local/bin/hx` 替换后的实际启动。
