# 内置 JS 插件层优化与重设计实现计划

> 设计依据：`docs/design/2026-12-19-plugin-system-redesign-design.md`（契约 v2）、`docs/plugin-vs-core.md`、`docs/plugin-layout.md`、`docs/plugin-api.md`。
> 状态：已批准（用户要求按推荐执行，每步提交 commit）；本文件定义实现契约。
> 范围：`plugins/`、`helix-js/`、`helix-plugin-host/`、`helix-term/`、`xtask/` 及 `docs/` 中与内置 JS 插件契约、加载、键位、渲染样式、配置和测试相关的文件。
> 不触碰：主工作区已有的未跟踪 `.handoff/`、`.litopencode/`、`docs/superpowers/`，以及用户层插件目录；不 push、tag、publish 或 bump version；每完成一行独立 commit。

Orchestration: single lane

## 目标与非目标

**目标：** 在开发期允许破坏性更新、不承诺第三方旧插件兼容的前提下，收敛内置 JS 插件的静态契约与配置默认值，沉淀共享文本/测试/UI 基础设施，统一内置插件键位到 Helix 语义和作用域声明，统一弹窗/面板/状态栏等插件的视觉样式，让宿主持有标准界面、配置快照、生命周期和注册清理，补齐 manifest 驱动的懒加载与 runtime 制品校验，并完成大插件结构拆分和真实界面回归。

**非目标：**
- 不更换 JS 引擎，不引入新语言；不做旧插件兼容层；如实现需要在开发期破坏性调整插件契约，允许更新 `PROTOCOL_VERSION` / `schema_version` 并同步生成物、测试与文档，不为未发布的第三方插件保留兼容 shim。
- 不改 Helix 核心默认 Normal/Insert/Select 键位表与主题 scope 语义；插件键位只在自身作用域和命令入口声明，不抢占全局 Normal 键，除非用户显式把键映射到插件命令。
- 不做插件市场、插件签名、版本求解或插件间共享状态。
- 不把 `filetree`、`arsenal` 的业务逻辑搬出 JS 到 Rust；只把通用宿主能力、标准界面和共享基础设施收回核心/SDK。
- 默认开启插件集合保持现状（D4），除非用户在批准时明确否决；开发期允许统一键位/样式带来的破坏性内部调整。
- 不触碰主工作区已有本地文件，不创建 PR，不发布。

**范围外边界：** 所有实现只修改本仓库内文件；验证产生的临时证据文件放在仓库内临时目录或按现有流程清理，不改动用户 `~/.config/helix` 下的配置和插件。

## 现状依据

- `plugins/README.md` 记录 10 个内置插件，`plugins/init.js` 默认 eager 加载 6 个（`tutor`、`plugin-manager`、`dashboard`、`picker`、`statusline`、`filetree`），其余按需加载。
- `plugin.json` 与 `definePlugin(...)` 双写 `name`、`deps`、`permissions`、`settings`、`commands`；除 `tutor` 外，内置 manifest 基本没有 `contributes` / `activationEvents`，漂移目前只告警。
- 键位分散在多种实现里：`filetree` 有 `keymapScopes` 但仍保留 `tree_action` 的第二份键名兜底表；`arsenal`、`dashboard`、`which-key` 主要在 `onKey` 或 switch 中直接认键名；插件的 `?` 帮助、`:keys`、which-key 提示尚未完全共享同一份声明。
- UI 样式不统一：`picker`/`commandline` 用 `draw.rect` 自绘圆角框，`which-key`/`widgets` 用 `el("box")`，`arsenal` 自绘 frame/宽度，`filetree` 自绘面板；选中/焦点样式在 `ui.selection` 与 `ui.text.focus` 之间混用，图标、边框、底栏和空态/错误态各自实现。
- `plugins/which-key/plugin.js` 因宿主未可靠合并配置默认值而保留 `DEFAULT_CFG`；`picker`、`commandline`、`arsenal`、`dashboard` 各自重复显示宽度或截断实现；`statusline`、`which-key`、`filetree`、`arsenal` 使用模块级可变状态并依赖手写 `onUnload`。
- `picker`、`commandline` 通过 `setPickerRender` / `setPromptRender` 接管整屏绘制，重写了核心标准布局策略；`docs/plugin-vs-core.md` 把通用列表排版与绘制判为核心职责。
- `statusline` 每帧读配置并跨边界取图标，`ICON_CACHE` 每帧重建，git 分支由插件进程查询；`which-key` 每次 render 重建缓存。
- 7 个插件的 node 测试各自手写 `global.helix` / `definePlugin` 桩；内置插件还依赖 `plugins/` 到 runtime 的镜像同步，`docs/plugin-layout.md` 记录了镜像漂移事故。

## 已定假设与决策门

- **D1（默认选择）**：picker/prompt 的标准 Chrome 收回核心，插件保留 `setPickerRender` / `setPromptRender` 作为显式 override 扩展点；内置 `picker` 继续提供数据源，内置 `commandline` 保持可选 override。若用户否决，停在 implementation row 6 前回写方案。
  > 2026-12-20 追加调整（用户反馈）：核心默认渲染器保持不变，但统一外观改由内置插件默认提供：`picker` / `commandline` / `statusline` / `which-key` 统一 `settings.renderer`（默认 `plugin`，`core` / 卸载 / 失败回退核心默认），内置 `init.js` 默认加载四者；协议 UI 树新增 `Box` / `RichText` 以在协议运行时保留边框/标题/多段样式。详见 `docs/plugin-vs-core.md` 第七节。
- **D2（默认选择）**：内置插件继续由 `plugins/` 源生成 runtime 制品，并复用现有 `api-check` 的 `runtime/plugins` 逐文件校验并扩展到显式 runtime 路径；暂不改成二进制内嵌只读层。若用户选择内嵌，停在 implementation row 8 前另开分发变更。
- **D3（默认选择）**：内置插件与宿主同版本，删除内置源码里仅用于旧宿主的 `typeof` / `try-catch` 兼容探测和不再需要的兼容 API；保留 `PLUGIN.permissions()` 能力检查与能力拒绝路径；开发期不承诺第三方旧插件兼容。
- **D4（默认选择）**：保持当前默认加载集合；为所有内置插件补齐 manifest 激活声明，使被 `helix.load` 或命令/事件触发时能按声明懒加载。
- **D5（默认选择）**：内置插件键位符合 Helix 哲学：面板/弹层保持单一 Normal 语义，不造第二套模式；导航/帮助/搜索/返回/确认按核心键位命名与现有 panel/popup 预设统一，优先复用 `extends: "panel"` 等核心 scope 约定；键位全部来自声明表并与 `?`、`:keys`、which-key 同源；`:`、`C-w`、`C-p` 等全局前缀按 scope passthrough 透传；纯文本输入不声明 scope，字符作为内容输入；不占用全局 Normal 键。
- **D6（默认选择）**：内置插件 UI 统一到 Helix 主题语义和共享 UI 构造器：边框/标题/间距/底栏/选中与焦点/滚动/空态/错误态/图标使用统一基线和主题 scope，不硬编码颜色或自绘不一致边框；`ui.selection` 与 `ui.text.focus` 等选中语义不混用；`widgets` 组件库并入 SDK 共享 UI 构造器或明确退役，内置插件统一复用。
- 决策门：实现中允许破坏性更新与契约调整；若需要修改用户目录/宿主配置，或既有集成测试回归无法在范围内修复，停止并报告最小阻塞点；协议/契约变更须同步 schema、IDL、文档和测试，不保留兼容层；键位或 UI 统一若需要改变现有内置插件的默认操作/视觉，必须同步测试和文档并在 Row 3/Row 4 停下报告范围。

## 依赖与顺序

- 建议顺序：1 → 2 → 3 → 4 → 5 → 6 → 7 → 8 → 9 → 10。
- Row 1（契约/配置）和 Row 2（共享工具/测试宿主）是所有后续迁移的基础。
- Row 3（键位）和 Row 4（UI 样式）依赖 Row 1 的声明式 manifest/配置与 Row 2 的共享工具，并为 Row 6 的标准渲染边界提供统一语义和视觉基线。
- Row 6 依赖 D1 和 Row 4；Row 7 依赖 Row 5 的实例数据面；Row 8 依赖 D2 和 Row 1 的 manifest 声明；Row 9 依赖 Row 2、Row 3、Row 4、Row 5 已完成，否则不能安全拆分大插件；Row 10 依赖前面所有行为变更完成。

## TODOs

- [x] 1. 收敛内置 manifest 与配置默认值 — Action: 以 `plugin.json` 作为内置插件静态契约唯一来源，声明 `name`、`version`、`permissions`、`activationEvents`、`contributes`（`commands`/`events`/`keymaps`）和 `settings` schema；`definePlugin` 只提供运行时行为、surface/event 实现和动态 scope/content provider 声明，并在加载时对照 manifest 校验名称集合；宿主在 `plugin.config()` 返回前合并 schema 默认值并在配置 reload 后刷新；删除 `which-key` 的 `DEFAULT_CFG`、插件内重复默认值与 JS 侧重复静态声明；Output: 以 manifest 为单源的静态契约与宿主配置默认值解析实现、符合契约的内置 `plugin.json` 和插件代码；Verification: `cargo xtask api-check`、`cargo xtask api-idl --check`、`cargo test -p helix-js --lib`、`node --test plugins/which-key/tests/which-key.test.js`、新增的 manifest 漂移 fixture 测试（缺失、多余或实现缺失必须失败）与 lazy 插件激活前不执行顶层代码的测试、`cargo test -p helix-term --features integration --test integration plugin_entry::builtin_manifests_align_and_load_inprocess`。
- [x] 2. 建立共享文本/布局工具与统一测试宿主 — Action: 复用现有 `helix.text.width/truncate/pad`，按需在 `helix.text` 或 `sdk_prelude.js` 提供缺失的 `tailFit`、`ellipsis` 等共享纯函数，删除 `picker`、`commandline`、`arsenal`、`dashboard` 中重复的宽度/截断实现；在 `plugins/tools/` 新增共享 node 测试宿主，迁移现有插件测试文件里的 `global.helix` 与 `definePlugin` 桩并保持能力拒绝语义；同步生成的 `helix.d.ts` / IDL；Output: 可复用的文本工具与生成物、单一测试宿主模块、去重后的插件源码和测试；Verification: `cargo xtask api-check`、`cargo xtask api-idl --check`、`tsc --noEmit -p plugins/jsconfig.json`、`git grep -n "function tail_fit\|function disp_width\|function wc_len" plugins/` 仅剩零命中或共享实现命中，以及全部内置插件现有 node 测试在迁移后通过。
- [x] 3. 统一内置插件键位到 Helix 语义与声明式作用域 — Action: 盘点所有内置插件面板/弹层的键位与 `onKey` switch；为每个非文本输入表面声明 `keymapScopes` / manifest `contributes.keymaps`，键位条目标注 `action` 或 `command`、`desc`/`desc_en`；把 `filetree` 的 `tree_action` 兜底键表、`arsenal`/`dashboard`/`which-key`/`plugin-manager` 的散落键名判断改为按 action 分派的单一来源；复用核心 panel/popup scope 预设统一 `Esc`/`Enter`/`?`/`/`/`h`/`j`/`k`/`l`/`Tab` 等语义，并对 `:`、`C-w`、`C-p` 使用 passthrough；文本输入层不声明 scope；确保 `?` 帮助、`:keys`、which-key 提示和 `helix.keymap.scope_entries` 读取同一份表；Output: 统一的内置插件 keymap 声明表、按 action 分派的输入处理代码，以及键位预设/文档说明；Verification: `node --test` 通过各插件键位测试（含 `filetree.test.js`、`arsenal.test.js`、`which-key.test.js`）、`cargo test -p helix-term --features integration --test integration plugin_keys_live`、`filetree`、`which_key_auto`、`which_key_popup`、`plugin_palette` 通过，并在真实界面验证插件未聚焦时核心 Normal 键位不变、聚焦时 `?`/`:keys`/which-key 显示同一份键位表。
- [x] 4. 统一内置插件 UI 样式与共享组件基线 — Action: 依据 D6 明确并实现统一视觉基线：统一弹窗/面板边框、标题、内容内边距、底栏/键位提示、选中/焦点（单一 `ui.selection` 或 `ui.text.focus` 语义）、滚动指示、空态、加载态和错误态；所有颜色/边框/文字只引用核心主题 scope 与 `helix.icons`，清除插件内硬编码颜色、边框字符和重复 frame/footer 排版；将 `widgets` 的 box/list/table/form 等构造器并入 SDK 共享 UI helpers 或明确退役，内置 `statusline`、`which-key`、`dashboard`、`filetree`、`arsenal`、`plugin-manager`、`picker`/`commandline` 的剩余表面统一复用该基线；Output: 共享 UI 样式/构造器与迁移后的内置插件表面，以及主题/样式 token 说明；Verification: 相关 node 测试通过（含 `which-key.test.js`、`filetree.test.js`、`arsenal.test.js`、`statusline.test.js`），`cargo test -p helix-term --features integration --test integration plugin_draw`、`plugin_statusline`、`which_key_popup`、`commandline_plugin_render_contract`、`filetree` 通过，真实界面检查所有内置弹窗/面板的标题、边框、选中行、底栏和错误/空态样式一致，且 `git grep -nE '#[0-9a-fA-F]{3,8}|set_theme\\(' plugins/` 无硬编码颜色。
- [x] 5. 收口插件实例生命周期与卸载清理 — Action: 在 SDK 预置层和宿主注册表中为插件实例提供显式状态与资源作用域，自动回收 surfaces、popup/panel 句柄、事件与键位注册、监听器和异步任务；迁移内置插件中的 `let PLUGIN`、`S`、`G`、`popup_id`、`renderer_on` 等模块级可变状态，删除只为旧宿主缺失 API 的探测和多重回退，清理不再需要的兼容 API；保留 `PLUGIN.permissions()` 能力检查；Output: 实例生命周期 API、宿主自动清理逻辑和迁移后的内置插件状态/卸载代码；Verification: `cargo test -p helix-js --lib`、`cargo test -p helix-term --features integration --test integration plugin_contract_slice`、`cargo test -p helix-term --features integration --test integration plugin`，以及新增断言 `:plugin-unload` / `:plugin-reload` 后面板、弹窗、键位、监听器计数清零的集成测试。
- [x] 6. 落实标准渲染边界（D1） — Action: 按 D1 确认结果，把 picker/prompt 的默认边框、标题、列表/候选、文档、底栏、选中样式和 CJK 截断策略收敛到核心标准渲染器并复用 Row 4 的统一视觉基线；保留 `setPickerRender` / `setPromptRender` 显式 override API 与核心回退路径，若 D1 确认开发期移除默认插件 override 机制则同步删除并更新文档；让内置 `picker` 默认只提供源与命令，内置 `commandline` 保持可选 override；同步改写或删除依赖旧默认渲染路径的 `plugins/picker/tests/picker-render.test.js`、`plugins/picker/tests/picker.test.js`、`plugins/commandline/tests/commandline.test.js` 中不再成立的断言，并补核心渲染/override 回归测试；如 D1 被否决则不执行重构，只记录现状与替代方案；Output: 核心渲染器与插件扩展接口、更新后的 picker/commandline 注册路径及测试；Verification: `node --test plugins/picker/tests/picker.test.js plugins/commandline/tests/commandline.test.js`、`cargo test -p helix-term --features integration --test integration commandline_plugin_render_contract`、`picker_plugin_render`、`plugin_picker`、`plugin_palette` 通过，旧 `picker-render.test.js` 已按决定改写或删除并保留核心渲染/override 回归覆盖，并在 `tools/engine-bench` 记录改动前后 render 场景结果。
- [x] 7. 提供状态快照与热路径缓存 — Action: 通过现有 `StatuslineCtx` 扩展或只读宿主快照提供 `statusline` 需要的 git 分支、进程统计、输入层徽标、诊断、配置版本等事实，并明确每类数据来源与失效规则：配置/图标按配置或主题 revision 失效，VCS 分支随 buffer-open/cwd-change 或核心 VCS 数据面更新，不再由插件每帧读配置、重建图标缓存或自行起 git 进程；让 `which-key` 复用版本化配置、frecency 和面板几何缓存；如字段进入协议，同步更新 `helix.d.ts`、API IDL 与 protocol schema 生成物；Output: 只读快照/上下文字段、缓存失效实现和简化后的 `statusline` / `which-key` 渲染路径；Verification: `cargo test -p helix-term --lib`、`cargo xtask api-idl --check`、`cargo xtask protocol-schema --check`、`cargo test -p helix-term --features integration --test integration plugin_statusline`、`which_key_auto`、`which_key_popup` 通过，inprocess 与 process 两种状态栏路径测试通过，node 侧断言配置/外部数据调用次数受版本控制且无每帧多余跨边界调用。
- [x] 8. 补齐懒加载声明与 runtime 制品校验 — Action: 按 D4 保持默认加载集合，为内置插件 manifest 补全 `activationEvents` 与 `contributes`；对命令驱动且不依赖启动期全局状态的插件启用懒加载，保持 `statusline` 等启动期钩子按 `onStartup` 加载；按 D2 复用现有 `cargo xtask api-check` / `plugins/tools/check_api_surface.mjs` 的 `runtime/plugins` 逐文件校验，并扩展为在显式 runtime 目录或临时生成的 runtime 制品上运行而不是在未安装镜像时跳过；保留用户层目录覆盖与 `:plugin-reload` 语义；Output: 完整的声明式 manifest、确定性 runtime 生成/校验入口和懒加载接线；Verification: `cargo test -p helix-term --features integration --test integration plugin_entry::builtin_manifests_align_and_load_inprocess`、新增懒加载激活集成测试、`cargo xtask api-check`、`cargo xtask api-idl --check`、`cargo xtask protocol-schema --check` 通过，显式 runtime 目录下镜像漂移会使校验失败，未触发命令前插件保持 lazy、顶层代码未执行、首次触发后加载、用户层覆盖仍生效。
- [x] 9. 拆分大插件并清理遗留兼容代码 — Action: 将 `filetree`、`arsenal`、`which-key` 的纯逻辑、数据获取、渲染和输入处理拆到入口加私有模块，先用现有相对 `helix.load` 私有模块机制验证导出与生命周期；清理内置源码中旧宿主探测分支和重复助手；若私有模块机制在真实加载路径不可用，保持单文件但完成重复代码清理并在计划记录中说明阻塞点；Output: 更小的插件入口和私有 `lib` 模块、清理后的兼容分支以及拆分/阻塞记录；Verification: `node --test plugins/filetree/tests/filetree.test.js`、`node --test plugins/arsenal/tests/arsenal.test.js`、`node --test plugins/which-key/tests/which-key.test.js` 通过，`cargo test -p helix-term --features integration --test integration filetree`、`server_manager`、`which_key_auto`、`which_key_popup` 通过，`tsc --noEmit -p plugins/jsconfig.json` 通过，并用 `git grep -nE "typeof (PLUGIN|helix)\\." plugins/` 人工核对剩余命中仅为能力检查。
- [x] 10. 同步文档与收尾清理 — Action: 更新 `plugins/README.md`、`docs/plugin-api.md`、`docs/plugin-layout.md`、`docs/plugin-vs-core.md` 与相关设计记录，记录最终 D1–D6 结论、键位预设/UI 样式基线、所有破坏性契约调整、共享 SDK、测试宿主、懒加载和制品校验流程；清理验证临时文件并保留主工作区既有未跟踪文件；Output: 与实现一致的文档、生成物和清理回执；Verification: `cargo xtask docgen` 运行前后 `book/src/generated/` 哈希一致，`tsc --noEmit -p plugins/jsconfig.json` 通过，`bash contrib/ci/check_global_state.sh` 通过，`git status --short` 只包含本计划预期改动和原有本地未跟踪项。

## Final verification

- [x] F1. 契约与配置闭环 — Verification: 从干净 runtime 加载全部内置插件，manifest 静态契约与运行时注册完全对应（缺失、多余或不一致均失败），漂移 fixture 按预期失败，配置默认值在首次加载、`:config-reload` 与 `:plugin-reload` 后一致，`plugin_entry::builtin_manifests_align_and_load_inprocess` 通过。
- [x] F2. 共享能力与测试基础设施 — Verification: 插件源码中不再存在重复的宽度/截断/助手实现，全部内置插件 node 测试（含 Row 6 迁移后的 picker/commandline 测试）通过共享测试宿主，`tsc --noEmit -p plugins/jsconfig.json` 与 `cargo xtask api-idl --check` 通过。
- [x] F3. 键位与 UI 统一验证 — Verification: 所有内置插件面板/弹层键位来自声明表且 `?`、`:keys`、which-key、`helix.keymap.scope_entries` 同源，插件聚焦时不破坏 Helix Normal 键位、文本输入层不声明 scope、`:`/`C-w`/`C-p` 正常透传；所有内置弹窗/面板复用统一边框、标题、底栏、选中/焦点、空态/错误态和主题 token，无硬编码颜色或重复边框实现；相关 node 与 `plugin_keys_live`、`plugin_draw`、`plugin_statusline`、`which_key_popup`、`commandline_plugin_render_contract` 集成测试通过。
- [x] F4. 真实界面回归 — Verification: 在真实编辑器路径验证 `:pick`、`:pick-files`、`:` 补全、`:statusline`、`:which-key`、`:filetree`、`:arsenal` 的关键操作与键位；状态栏在 inprocess/process 路径表现一致；卸载/重载后无残留弹窗、面板、键位或监听器；`picker_plugin_render`、`plugin_picker`、`commandline_plugin_render_contract`、`plugin_palette`、`plugin_statusline`、`which_key_auto`、`which_key_popup`、`filetree`、`server_manager` 相关集成测试通过。
- [x] F5. 懒加载与分发验证 — Verification: 未触发前插件保持 lazy 状态、顶层代码未执行且命令/文档可见，首次使用正确激活；用户层同名目录覆盖、核心回退与 `:plugin-reload` 仍然生效；显式 runtime 目录下 `cargo xtask api-check` 能检出插件源与 `runtime/plugins` 的任意逐文件漂移。
- [x] F6. 全量仓库门禁 — Verification: `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo test --workspace --lib`、`cargo xtask api-check`、`cargo xtask api-idl --check`、`cargo xtask protocol-schema --check`、`tsc --noEmit -p plugins/jsconfig.json`、全部内置插件 node 测试和 `bash contrib/ci/check_global_state.sh` 全部退出 0；主工作区原有 `.handoff/`、`.litopencode/`、`docs/superpowers/` 未被修改。

## 风险与停止规则

- 静态 manifest 单源或配置默认值合并若导致既有内置插件/契约测试语义不一致，回到规划修正设计；开发期允许破坏性更新，但必须同步 schema/IDL/文档和测试，不保留第三方兼容 shim。
- 键位统一若需要改变现有内置插件默认操作（例如统一 `Esc`/`q` 语义或导航键），允许开发期破坏性更新，但必须在 Row 3 同步更新 `?`/`:keys`/which-key、测试和文档；若需要抢占全局 Normal 键则停止并报告，不绕过 scope 声明。
- UI 样式统一若需要新增核心主题 scope 或共享布局基线，先在核心/SDK 提供构造器和主题 token，不在单个插件内另造样式；出现无法统一的主题/布局不变量时在 Row 4 停下报告。
- picker/prompt 渲染边界迁移若导致既有 override 测试或默认外观回归，在 Row 6 停下，报告回归并决定回退或按破坏性更新调整测试与文档，不保留无声兼容路径。
- 状态栏/which-key 快照若需要扩大协议消息类型，允许开发期破坏性更新并在 schema/IDL/文档门禁中显式体现，必须同步 inprocess/process 测试。
- 大插件拆分依赖相对加载机制；若真实加载路径不支持或影响生命周期回收，保持单文件并记录为最小阻塞，不做自造模块系统。
- 所有验证串行执行，不并发 cargo；不 `reset`、`stash`、`clean` 用户工作区；不改用户 home 下配置与插件。
- 清理回执：删除临时证据文件，不触碰既有未跟踪文件；无 commit/tag/push/publish/version bump，除非用户另行批准。用户已批准每行独立 commit；不 push/tag/publish。

**DoneClaim：** 所有内置插件共享以 `plugin.json` 为单源的静态契约、统一配置默认值解析和共享文本/测试/UI 基础设施；键位遵循 Helix Normal 语义并通过作用域声明表统一暴露，弹窗/面板/状态栏使用统一 Helix 主题视觉基线；插件实例状态与宿主自动清理完成，picker/prompt 标准渲染边界和状态快照按 D1–D6 落地，懒加载与 runtime 制品校验通过，大插件完成拆分或记录阻塞，真实界面回归与 F1–F6 全量门禁通过，且未修改主工作区既有本地文件。

## Done when

- check: `cargo test -p helix-term --features integration --test integration plugin`
