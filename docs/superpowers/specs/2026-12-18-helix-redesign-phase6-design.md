# 阶段 6 规格：配置统一与契约生成

> 母计划：`docs/superpowers/plans/2026-12-14-helix-redesign-from-scratch.md` §7 阶段 6。
> 状态：完成（统一设置注册表/startup 标记、来源诊断、共享 reload 报告、协议 schema/TS、API IDL 与 `helix.d.ts` 生成均已落地）。

## 1. 目标

1. 统一设置注册表：schema/默认值/来源/startup 标记；`init.js setup`、运行期覆盖、插件设置并入；legacy `config.toml` 仅作导入。
2. 统一 reload 模型与诊断输出；`get_config` / `get_option` 带来源。
3. 用 IDL 生成替代源码扫描式 `api-check`；`helix.d.ts` 切换为生成物。

## 2. 已落地边界

- 统一设置注册表：`helix.settings()` 把 `editor.*` 选项与 `plugins.<scope>.<key>` 插件配置并入同一数组；每项包含 `path`/`kind`/`scope`/`key`/`value`/`source`/`startup` 与 `schema`（`type`/`default`/`options`/`items`/`doc`/`startup`）。
  - 编辑器选项：`Config::option_sources_json()` 现在输出规范化 JS 来源标签（`defaults` / `config.toml` / `init.js setup`），与 `:config-explain` 的细分来源并行；`Config::option_schemas_json()` 提供 canonical default/type 与 `startup` 标记（`editor.workspace-trust.*` 为启动期门禁），在启动与 `:config-reload` 推入宿主。
  - 插件配置：`define_config` schema 支持可选 `startup: true`（内置 `statusline.zones` 已标注）；`get_config_docs()` 返回 `startup`；运行期 `:plugin-set` 覆盖映射为 `runtime` 来源。
  - 运行期 `helix.set_option` / `:plugin-set` 覆盖与 `init.js setup` / legacy `config.toml` 合并结果在同一注册表中可见；`helix.get_option`/`get_config` 的 `withSource` 与注册表共用来源缓存。
- 重载诊断：`helix-term/src/reload.rs` 的共享 `ReloadReport`/`ReloadKind` 统一 `:config-reload`、`:plugin-reload` / `:plugin-reload <name>` 与 `helix.reload_plugins()`：收集 messages/warnings/errors，严重级固定 error > warning > info，全部 warning/error 写日志，状态栏只显示一份摘要；`:config-reload all` 保留配置错误不被插件重载摘要覆盖。
- Legacy 配置：`init.js` 存在时 `config.toml` 完全忽略；无 `init.js` 时 legacy 路径加载并附带 `Config::mark_legacy_toml()` 迁移警告（`:config-migrate write` 导入）；legacy 兼容路径仅作 Import 保留。
- 协议契约：`helix-protocol` derive `schemars::JsonSchema`；`cargo xtask protocol-schema [--check]` 生成 `docs/protocol/plugin-protocol.schema.json` 与 `plugins/helix.protocol.d.ts`（含 runtime 镜像）。
- JS API IDL：`cargo xtask api-idl [--check]` 从编译期 `helix_js::api::describe()` 生成 `docs/protocol/helix-api.idl.json` 并生成完整 `plugins/helix.d.ts`（`typescript.preamble`/`epilogue` + 生成 `EventName` 联合，runtime 镜像同步）；`api-check` 校验 IDL/声明漂移。

## 3. 剩余目标

- 阶段 6 计划项全部完成；无阻塞项。legacy `config.toml` 仅作兼容导入（保留兼容测试与迁移流程）。

## 4. 验收

- 配置来源/优先级文档可简化为单一解析规则且行为兼容测试通过。
- 统一设置注册表与共享 reload 报告有单元/集成覆盖；`get_option`/`get_config`/`helix.settings()` 来源一致。
- 类型面（协议 schema/TS、`helix.*` 声明）由生成器产出无漂移。
- fmt/clippy/workspace lib/全量 integration/api-check/headless/global 门禁全绿。
