# 文档索引

> **找不到东西时先看这里。**
> 当前文档按主题分组；历史设计记录在 [`superpowers/`](superpowers/) 与 [`history/`](history/)，**不要当作当前行为依据**。

## 一、入门

| 文档 | 内容 |
|---|---|
| [`guide/`](guide/) | 教程 01–10：概览 → 启动 / 按键 / 编辑 / 渲染 → 深入 core / view / term / lsp |
| [`../README.zh-CN.md`](../README.zh-CN.md) | 项目总览（中文）· [`../README.md`](../README.md)（English） |
| [`../plugins/README.md`](../plugins/README.md) | 插件目录本身的说明 |

## 二、插件系统

| 文档 | 内容 |
|---|---|
| [`plugin-api.md`](plugin-api.md) | **插件 API 总览与索引** —— 从这里进（含 `helix.keymap.*`） |
| [`plugin-layout.md`](plugin-layout.md) | **布局与命名约定**：一个插件 = 一个目录 + `plugin.js` · 入口 · `deps` · 覆盖 · 分发 |
| [`plugin-vs-core.md`](plugin-vs-core.md) | 该插件化 vs 该留核心的判定清单 |
| [`plugin-isolation.md`](plugin-isolation.md) | 第三方插件隔离设计方案（**未实现**） |
| [`api/plugin.md`](api/plugin.md) | `:plugin` 管理器的 9 个操作与插件生命周期 |
| [`api/config.md`](api/config.md) | 插件配置：`define_config` · `setup.plugins.<名>` · `setup.plugins.<名>.keys`（legacy `config.toml`） |
| [`config-precedence.md`](config-precedence.md) | 配置优先级：`init.js setup` ↔ 运行期 JS · `:config-reload` vs `:plugin-reload` |
| [`../plugins/helix.d.ts`](../plugins/helix.d.ts) | 类型定义（编辑器补全用） |

## 三、API 参考

按域拆分（签名 / 示例 / 优缺点）：

| 文档 | 域 |
|---|---|
| [`api/commands.md`](api/commands.md) | 命令注册与执行 |
| [`api/config.md`](api/config.md) | 配置 |
| [`api/content.md`](api/content.md) | 文档内容读写 |
| [`api/dap.md`](api/dap.md) | DAP 调试 |
| [`api/editing.md`](api/editing.md) | 编辑操作 |
| [`api/events.md`](api/events.md) | 事件 |
| [`api/fuzzy.md`](api/fuzzy.md) | 模糊匹配 |
| [`api/keymap.md`](api/keymap.md) | 键位 |
| [`api/loading-commands.md`](api/loading-commands.md) | 命令加载 |
| [`api/lsp.md`](api/lsp.md) | LSP |
| [`api/objects.md`](api/objects.md) | 对象模型 |
| [`api/picker-theme.md`](api/picker-theme.md) | Picker 主题 |
| [`api/plugin.md`](api/plugin.md) | 插件生命周期 |
| [`api/process-fs.md`](api/process-fs.md) | 进程与文件系统 |
| [`api/server.md`](api/server.md) | LSP/DAP server 管理 |
| [`api/terminal-layout.md`](api/terminal-layout.md) | 终端与布局 |
| [`api/ui.md`](api/ui.md) | UI / 面板 |
| [`api/var.md`](api/var.md) | 变量 |

## 四、架构与实现

| 文档 | 内容 |
|---|---|
| [`architecture.md`](architecture.md) | 上游 Helix 的 crate 概览与数据流 |
| [`architecture-audit.md`](architecture-audit.md) | **架构体检 → 重构执行目标（G0–G12）** —— 进度真相源 |
| [`architecture-plugin-engine-bench.md`](architecture-plugin-engine-bench.md) | 插件引擎横评（boa / QuickJS / V8） |
| [`explicit-host-inventory.md`](explicit-host-inventory.md) | “隐式宿主”重构总结（已完成，历史参考） |

## 五、使用与运维

| 文档 | 内容 |
|---|---|
| [`dap-usage.md`](dap-usage.md) | DAP 调试使用说明 |
| [`markdown-preview.md`](markdown-preview.md) | `:markdown-preview-float` / `:markdown-preview-pane` 预览 |
| [`arsenal.md`](arsenal.md) | `:arsenal` 工具市场 |
| [`server-manager.md`](server-manager.md) | **已废弃**：`:server` 前端已由 arsenal 取代；注册表 / 安装后端仍在用 |
| [`releases.md`](releases.md) | 发布流程 |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | 贡献指南 |
| [`vision.md`](vision.md) | 项目愿景（上游） |

## 六、历史记录

| 位置 | 内容 |
|---|---|
| [`history/`](history/) | 从当前文档拆出的历史施工记录（随仓库跟踪）——先看 [`plugin-layout-migration.md`](history/plugin-layout-migration.md) |
| [`superpowers/`](superpowers/) | 旧设计归档：`specs/` 92 篇（随仓库跟踪）；`plans/` 与 `handoff/` 是本机 agent 产物，已被 `.gitignore` 忽略，不随仓库分发 |

它们用于回答**“为什么这么设计”**；**不是**当前 API / 路径 / 行为的依据 ——
其中的名字与路径可能已过时。主题入口见 [`superpowers/README.md`](superpowers/README.md)。

## 七、仓库根

- [`../README.md`](../README.md)（English）· [`../README.zh-CN.md`](../README.zh-CN.md)（中文）
- [`../plugins/README.md`](../plugins/README.md) —— 插件目录说明
