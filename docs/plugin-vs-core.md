# 该插件化 vs 该留核心 —— 判定清单

> **一句话总则**:插件决定**「什么」**,核心负责**「怎么把它画到屏幕上、且不出错」**。
>
> 契约 v3 下的落地边界：插件通过 `definePlugin` 声明命令/事件/表面/模板/设置，核心持有唯一 keyed `UiNode` 布局、焦点、命中、输入路由、撤销、能力检查与绘制路径；表面与模板在状态/视口修订变化时求值并推送缓存帧，paint 阶段不执行 JS。传输与能力模型见 [`plugin-isolation.md`](plugin-isolation.md)，迁移见 [`plugin-migration-v3.md`](plugin-migration-v3.md)。

本清单不是原则推演 —— **每一条判据后面都挂着一条本项目的实测数字或一次真实事故**
(来源:2026-10 的 picker / 布局 / 模式三轮改造,见文末「证据」)。

---

## 一、三道闸门(任一答「是」⇒ 该留核心)

| 闸门 | 问法 | 判据 |
|---|---|---|
| **G1 是否在每帧路径上?** | 它每帧都被调用吗? | 是 ⇒ **默认留核心**。v3 要求每帧路径零 JS：插件只推送带 revision 的 keyed 树，paint 只做纯 Rust 布局。实测缓存树布局 **0.26 ms/帧** vs 每帧 JS 求值 **1.64 ms/帧**(debug，30 行表面)；release 旧每帧 JS 渲染 0.125 ms/帧。详见 [`architecture-plugin-engine-bench.md`](architecture-plugin-engine-bench.md) |
| **G2 它是否承载不变量?** | 比例 / 焦点 / 事件路由 / 资源清理 / 几何一致性 | 是 ⇒ **机制留核心**,只把**决策**外移。实例:`move_panel` 搬走后**丢了比例** |
| **G3 是否已有一份插件侧实现?** | 别处是否已有同样功能 | 是 ⇒ 先**消除重复**,再谈搬运。实例:`files` 源曾有**两套**实现(核心 `Space f` + 插件源) |

## 二、分类判定表(用真实例子标定)

| 对象 | 判定 | 依据 |
|---|---|---|
| **有哪些源**(files / grep / buffers / symbols) | ✅ **插件** | 纯决策,打开时一次 —— **已是现状** |
| **过滤 / 排序 / 评分** | ✅ **插件** | 决策;不在每帧渲染路径 |
| **行内注记 / 图标 / git 状态** | ✅ **插件**(按 picker 逐个开) | 核心**画不出** ⇒ 只有这种才值得动渲染 |
| **新增一类 picker** | ✅ **插件** | 框架机制已在核心 |
| **通用列表的排版与绘制** | ❌ **核心** | G1:JS 版只是把核心策略**重写一遍**(CJK 宽度 / 主题色 / 选中标记) |
| **`Picker<T,D>` 框架(窗口 / 匹配 / 预览)** | ❌ **核心** | G2:框架承载生命周期与不变量 |
| **分屏 / 浮窗 / 堆叠的几何** | ❌ **核心** | G2:几何一致性(堆叠改用旁表表示以避开 ~67 处匹配点) |
| **状态栏内容** | ✅ **插件**(可整体替换) | 已是现状;核心保留上游默认作 fallback |
| **模式机(模式栈 / 前缀)** | 机制 ❌ 核心 / 策略 ✅ 插件 | 机制 = 模式栈;策略 = 每个模式有哪些键(插件可推) |
| **终端模拟** | ❌ **核心** | 它是**能力**,不是策略 |
| **安装期依赖求解** | ❌ **不做**(核心与插件都不做) | 只有加载期 `deps` 有真实需求;git 源仅 HEAD 一个版本 ⇒ 版本求解是纯负担(见 `plugin-api.md` §5) |
| **插件间共享状态** | ❌ **不做** | 共享即隐式耦合,且重载时的清理时机无法定义;显式做法 = `deps` 依赖一个中间插件,或写插件根下的文件 |

## 三、四条红线(每条对应一次真实事故)

| 红线 | 事故 |
|---|---|
| **R1 每帧路径引 JS** | 实测「响应慢 10 多秒」;帧成本见横评(0.125 ms/帧 release;旧的 3.2ms 是 debug 数字) |
| **R2 搬走「承载不变量」的东西** | `move_panel` 搬出核心后**丢了面板比例**,修完才恢复 |
| **R3 留两套实现** | `Space f` 的核心遍历 vs 插件的 `files` 源 ⇒ 必然漂移 |
| **R4 把「搬走但没接线」当完成** | 桩命令 / 文档自称「未接线」/ 默认渲染器注册了却因**未同步运行副本**而未生效 |

## 四、落地流程(从最便宜、零风险的一端开始)

```
① 只读暴露:先用只读 API 把数据交给插件(picker_state / layout 快照)
   ⇒ 零行为变化,且能**证伪**「插件真的需要它」
② 插件决定:源 / 格式 / 键位 / 默认值(打开时一次 ⇒ 免费)
③ 核心留默认:默认实现**不删**,当 fallback + 性能最优路径
④ 量代价:基准 + 真机各测一次(不量就上 = 一次掉几十帧,或响应 10 秒)
⑤ 最后才动渲染:且**按实例**开(哨兵 id=0 只留给「确实要全局」的场合)
```

## 五、两难时的默认答案

> **先做 ①「只读暴露」** —— 最便宜、零回归,且能把「我猜插件需要它」变成「有证据要它」。
> 若做完①发现插件只是在**重写**核心已有的策略 ⇒ **停手**。
> (这正是 picker 通用渲染的实况:实测判**否定**。)

## 六、速查

```
Q1 每帧?          是 → 核心
Q2 承载不变量?    是 → 机制留核心,决策给插件
Q3 已有两份实现?  是 → 先合并,再判定
以上皆否          → 插件 ✓(顺手确认:核心留 fallback + 代价量过)
```

---

## 七、内置 JS 插件优化结论（2026-12）

- **D1 渲染边界（核心默认 + 内置插件统一外观）**：核心原生 picker / `Prompt` / 状态栏 / keymap hint Info 的默认渲染保持不变，并作为回退；四个内置 UI 插件（`picker` / `commandline` / `statusline` / `which-key`）随默认加载通过声明式 `definePlugin({ templates })` 提供统一插件外观。四者统一 `settings.renderer`（`plugin` 默认 / `core` 时跳过 override、回退核心默认）；卸载或渲染抛错同样回退核心默认。
- **D2 制品与校验**：内置插件仍由 `plugins/` 源生成 runtime 制品；`cargo xtask sync-runtime` 同步 `<plugin>/lib/**`；`cargo xtask api-check [--runtime <dir>]`（或 `HELIX_RUNTIME`）复用 `check_api_surface.mjs` 逐文件校验源与 `<runtime>/plugins`，显式目录缺失/漂移直接失败。
- **D3 同版本契约**：内置插件与宿主同版本，移除旧宿主探测/兼容回退（保留 `PLUGIN.permissions()` 能力检查）；`statusline` 不再声明 `process`/`fs_read` 能力或注册 `buffer-open`/`cwd-change` 事件。
- **D4 激活声明**：`arsenal` / `plugin-manager` / `tutor` 用 `onCommand:` 懒加载（激活前只注册命令桩与文档，顶层不执行、协议运行时不启动）；`dashboard` / `picker` / `commandline` / `statusline` / `which-key` / `filetree` 保持 `onStartup` 并由内置 `init.js` 默认加载。
- **D5 键位基线**：面板/弹层键位全部来自 `keymapScopes` / manifest `contributes.keymaps`，`?`、`:keys`、which-key 提示同源；不占用全局 Normal 键，`:`/`C-w`/`C-p` 作为 passthrough；纯文本输入不声明 scope。
- **D6 UI 基线**：共享 `plugin.ui` 构造器（`box` 统一 round 边框 + `ui.popup` 表面/背景 + `ui.text` 标题），列表选中统一 `ui.text.focus`，文本输入光标保留 `ui.selection`，禁止插件硬编码颜色或自绘边框；`picker` / `commandline` 的视图改走 `plugin.ui` 组件树，`which-key` 默认 `popup` 主弹层与 `:which-key` 作用域弹层统一同一组 scope（其 `box`/`line` 文本形态保留为核心 `Info` 的 `{text, position}` 回退，不参与 `plugin.ui.box` 外观）。协议 UI 树以 `UiNode` 承载 `Box` / `RichText` / `Scroll` / `Input` 等节点。
- **D7 表面推送与 paint 零 JS**：表面与模板只在状态/动作/视口修订变化时求值，结果按 revision 推送并由宿主缓存；paint 只读缓存 `UiNode` 并做布局/命中/绘制。旧 `CompNode` / `DrawOp` / `render_popup` 拉取路径已删除；挂起或慢 worker 不阻塞 UI，输入经 15 ms 短等待异步派发，恢复后由 pump 应用更新。
- **共享基础设施**：`plugins/tools/text.js`（显示宽度/截断/pad/tailFit/ellipsis）与 `helix.text.*` 同口径；`plugins/tools/test_host.js` 统一 node 测试宿主（`definePlugin`/text/keymap/UI 桩）。
- **状态快照/热路径**：`StatuslineCtx` 提供 `git_branch`、`input_badges`、`proc_stats`、`config_revision`、`theme_revision`；`helix.revision()` 增加 `config`/`theme`/`frecency`/`panes`；`statusline`/`which-key` 按版本缓存配置、图标、frecency、面板几何与进程统计，无每帧多余跨边界调用。
- **结构**：`filetree` / `arsenal` / `which-key` 入口拆分到 `<plugin>/lib/*.js`（引擎用 `helix.load("./lib/...")`，node 测试用 `module.exports`），协议运行时按入口路径解析私有模块并随宿主回收/重载。

### 破坏性/契约调整
- `plugins/picker` / `commandline` / `statusline` / `which-key` 统一 `settings.renderer`（默认 `plugin`，核心默认渲染保留为 `core`/失败回退）；`init.js` 默认加载 `commandline` 与 `which-key`。
- `StatuslineCtx` 新增只读快照字段；状态栏插件的段数据改从 ctx 获取。
- `helix.revision()` 返回值新增 `config`、`theme`、`frecency`，`panes` 改为 pane 清单实际内容修订号。
- 内置 `plugin.json` 的 `activationEvents`/`contributes`/`permissions` 与代码对齐，manifest 与运行时 contributes 漂移拒载。

---

## 附:证据

| 数字 / 事实 | 出处 |
|---|---|
| 每帧 JS 渲染 **0.125 ms**(release;30 行 × 3 列 + 每行样式读取)= 预算 **0.75%** | `cd tools/engine-bench && cargo run --release -- run --scenario render` |
| 「响应慢 10 多秒」的根因 = **每帧**做状态馈送 + 组件渲染 | 修复提交 `f54f0fb10`(加廉价探针守卫) |
| 堆叠 pane:旁表表示 **~10 处**改动 vs `LayoutNode` 加变体 **~67 处**匹配点 | 见当前布局树实现与测试 |
| `sync_layout_cache()` **37 处**调用 / 仅 **10 处**设种类 | 实测 grep(与 `docs/plugin-api.md` §4.7 一致) |
| 内置 picker 的**默认渲染**由 `plugins/picker` 通过声明式 `picker` 模板提供（共享 `plugin.ui.box` 基线）；核心原生 picker 保留为 `renderer="core"`/卸载/失败回退 | `plugins/picker/plugin.js`、`plugins/picker/plugin.json`、`helix-term/src/ui/picker.rs` |
| 内置 `commandline` / `statusline` / `which-key` 与 `picker` 同一模板模式：核心默认保留、插件默认提供统一外观、`renderer=core` 回退 | `plugins/{commandline,statusline,which-key}/plugin.{js,json}`、`plugins/init.js`、`helix-js/src/{prompt_template,popup}.rs` |
| 表面缓存帧布局 0.26 ms/帧 vs 每帧 JS 求值 1.64 ms/帧（debug，30 行表面，50 次平均） | `cargo test -p helix-term --features integration --test integration bench_surface_cached_paint_vs_per_frame_js -- --ignored --nocapture` |
| 状态栏热路径快照与版本化缓存：git 分支/输入徽标/进程统计/配置与主题版本来自 `StatuslineCtx`，`statusline` 每帧不跨边界读配置/图标 | `helix-js/src/types.rs::StatuslineCtx`、`helix-term/src/ui/statusline.rs`、`plugins/statusline/plugin.js` |
| 共享 UI/测试基线：`plugin.ui`、`keymapScopes`、`plugins/tools/{text,test_host}.js` | `helix-js/src/sdk_prelude.js`、`plugins/tools/` |
| 大插件拆分：`filetree`/`arsenal`/`which-key` 私有 `lib/` 模块由相对 `helix.load` 加载（含协议 worker） | `plugins/*/lib/`、`helix-plugin-host/src/lib.rs`（`entry` 路径基准） |
| 核心功能盘点:除状态栏外**没有**「该搬的功能」 | `docs/plugin-layout.md` |

## 相关文档

- [`plugin-layout.md`](plugin-layout.md) —— 布局 / 插件的机制边界
- [`plugin-api.md`](plugin-api.md) —— 插件 API 与已知限制
- [`plugin-api.md` §4.7](plugin-api.md#47-事件) —— 事件形状(`layout-change` 的形状陷阱已于 2026-10-13 统一为 `(kind|null, doc)`)
