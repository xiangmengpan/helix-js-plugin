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
| [`plugin-api.md`](plugin-api.md) | **单文件 API 参考**（含契约 v2 `definePlugin` SDK 与破坏性变更提示）：配置 · 命令 · 键位 · 事件 · UI/鼠标 · 对象 · 进程/终端 · LSP/DAP · 生命周期 · 限制与速查 |
| [`plugin-layout.md`](plugin-layout.md) | **布局与命名约定**：一个插件 = 一个目录 + `plugin.js` · 入口 · `deps` · 覆盖 · 分发 |
| [`plugin-vs-core.md`](plugin-vs-core.md) | 该插件化 vs 该留核心的判定清单 |
| [`plugin-isolation.md`](plugin-isolation.md) | 契约 v2 双传输（inprocess/process）、能力边界与隔离实现 |
| [`plugin-migration-v2.md`](plugin-migration-v2.md) | 第三方插件破坏性迁移指南（v1 manifest/API → v2 SDK 替换表） |
| [`plugin-redesign-baseline.md`](plugin-redesign-baseline.md) | 插件系统重设计行 0 基线（构建/测试/静态盘点） |
| [`plugin-redesign-inventory.md`](plugin-redesign-inventory.md) | 旧 API/manifest 盘点与迁移/豁免状态 |
| [`config-precedence.md`](config-precedence.md) | 配置优先级：`init.js setup` ↔ 运行期 JS · `:config-reload` vs `:plugin-reload` |
| [`../plugins/helix.d.ts`](../plugins/helix.d.ts) | 类型定义（编辑器补全用） |

## 三、API 参考

插件 API 已合并为**一个文件**：[`plugin-api.md`](plugin-api.md)。按主题跳转：

| 主题 | 章节 |
|---|---|
| 架构 / 执行模型 | [§1](plugin-api.md#1-架构与执行模型) |
| 加载、生命周期、命令 | [§4.1](plugin-api.md#41-加载生命周期与命令) · [§4.2](plugin-api.md#42-命令注册表) |
| 键位（全局 + `filetype`/`buffer` 局部） | [§4.3](plugin-api.md#43-键位) |
| 编辑 / 内容 / 选区 | [§4.4](plugin-api.md#44-编辑与选区) · [§4.5](plugin-api.md#45-内容协议与文档内容) |
| 插件配置 / `init.js setup` / `set_option` | [§4.6](plugin-api.md#46-插件配置) |
| 事件 | [§4.7](plugin-api.md#47-事件) |
| UI / 面板 / 鼠标命中 / widgets | [§4.8](plugin-api.md#48-ui面板与鼠标) |
| 对象模型 / picker / 变量 | [§4.9](plugin-api.md#49-统一对象模型) · [§4.10](plugin-api.md#410-picker-与主题) · [§4.11](plugin-api.md#411-变量) |
| 进程 / 文件 / 终端 / 布局 | [§4.12](plugin-api.md#412-进程与文件系统) · [§4.13](plugin-api.md#413-终端与布局) |
| LSP / DAP / server | [§4.14](plugin-api.md#414-lsp) · [§4.15](plugin-api.md#415-dap) · [§4.16](plugin-api.md#416-server-管理) |
| 生命周期 / 卸载回收 / manifest | [§4.18](plugin-api.md#418-插件生命周期) |
| 已知限制 / 能力模型 / 速查索引 | [§5](plugin-api.md#5-已知限制) · [§6](plugin-api.md#6-api-速查索引) |
| `widgets` 组件库 | [§4.8](plugin-api.md#48-ui面板与鼠标) |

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
| [`server-manager.md`](server-manager.md) | `:server` 后端：注册表、安装/升级/卸载、运行时语言挂接（前端市场窗见 arsenal） |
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
