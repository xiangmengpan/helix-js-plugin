# 第三方插件迁移指南：破坏性升级到契约 v2（历史）

> 契约 v2 已被 v3 取代；当前迁移请见 [`plugin-migration-v3.md`](plugin-migration-v3.md)。

> 适用版本：插件 manifest `schema_version: 2`、协议 `PROTOCOL_VERSION = 2`。
> v1 manifest / v1 协议帧不再兼容，会直接报错并提示按本指南迁移。

## 1. 变更摘要

- **单一契约**：内置插件和第三方插件使用同一套 `HostCall` / `PluginCall` 类型与能力检查。
- **双传输**：内置插件默认 `inprocess`，第三方插件默认 `process`；只有 `process` 传输承诺超时/崩溃隔离。
- **声明式 SDK**：插件入口改为全局 `definePlugin(spec)`，不再用命令式 `helix.register_command` / `helix.on` / `helix.set_statusline` 等注册 UI 和命令。
- **manifest v2**：`plugin.json` 的 `schema_version` 必须是 `2`；入口由 manifest 决定，不再允许无 manifest 的长期插件形态。
- **声明式设置 / 能力**：设置 schema 由 manifest 的 `contributes.settings` 声明（宿主校验并在 `plugin.config()` 前合并默认值；`spec.settings` 仅保留兼容）；文件/进程能力仍由 manifest `permissions` 在宿主边界检查。

## 2. manifest v1 → v2

| v1 写法 | v2 写法 |
|---|---|
| `"schema_version": 1` 或省略 | `"schema_version": 2`（必须） |
| 只有 `plugin.js`、无 manifest | 增加 `plugin.json`，至少包含 `name` / `schema_version: 2` |
| 隐式 `runtime` | 保持可选；内置缺省 `inprocess`，第三方缺省 `process` |
| 无能力声明 | `permissions: { process, fs_read, fs_write, editor }`；未声明能力 fail-closed |
| 靠脚本里 `helix.plugin(name, { deps, permissions })` 注册 | 保留加载期 `deps` / `permissions` 字段；运行期仅作一致性校验 |
| `activationEvents` / `contributes` 仅少数插件有 | 作为正式声明字段（`contributes.commands/events/keymaps/settings`；`activationEvents` 白名单） |

库插件（只导出同步构造器函数，如 `widgets`）在 manifest 中声明 `"library": true`，由调用方在同一 JS Realm 通过 `helix.load(name)` 加载其 `exports`。普通插件由协议运行时加载，不提供可跨协议传递的函数导出。

```json
{
  "name": "my-plugin",
  "version": "1.0.0",
  "schema_version": 2,
  "runtime": "inprocess",
  "deps": [],
  "permissions": { "process": false, "fs_read": true, "fs_write": false },
  "activationEvents": ["onStartup"],
  "contributes": {
    "commands": [{ "name": "my-plugin.run", "doc": "Run my plugin" }],
    "events": ["save"],
    "keymaps": [{ "mode": "normal", "key": "space p", "command": "my-plugin.run" }]
  }
}
```

## 3. 旧 API 替换表

| 旧写法（v1 直接 API） | v2 SDK / 契约写法 |
|---|---|
| `helix.plugin("name", { deps, permissions, onUnload })` | `definePlugin({ name, deps, permissions, onUnload })` |
| `helix.register_command("cmd", fn, doc)` | `definePlugin({ commands: { cmd: { doc, run } } })` |
| `helix.on(event, fn)` | `definePlugin({ events: { [event]: fn } })` |
| `helix.define_config(name, schema)` / `helix.get_config(name)` | `definePlugin({ settings: schema })` / `plugin.config()` |
| `helix.set_statusline(render, opts)` | `plugin.setStatusline(render, opts)` 或状态栏声明式 hook |
| `helix.set_keymap_hint(render)` | `plugin.setKeymapHint(render)` |
| `helix.set_prompt_render(render)` | `plugin.setPromptRender(render)` |
| `helix.set_picker_render(render)` | `plugin.setPickerRender(render)` |
| `helix.map(mode, key, command)` | manifest `contributes.keymaps`（静态）或 `keymap.bind` 契约消息 |
| `helix.open_panel({ render, onKey, ... })` | `definePlugin({ surfaces: { key: { kind: "panel", render, onInput } } })` + `plugin.openSurface(key)` |
| `helix.open_popup({ render, onKey, ... })` | `surfaces.<key>.kind: "popup"` + `plugin.openSurface(key)`；确认/输入用 `plugin.prompt` / `plugin.confirm` |
| `helix.el(type, children, opts)` 手拼树 | `render` 返回纯数据节点 `text` / `row` / `col` / `box` / `scroll` / `button` / `input` |
| `helix.echo(text)` | 处理函数返回 `effects: [{ type: "echo", text }]` 或 `plugin.echo(text)` |
| `helix.open_file(path, opts)` | `effects: [{ type: "open_file", path, row, col, scratch? }]` 或 `plugin.openFile` |
| `helix.run_command(name, ctx)` | `effects: [{ type: "run_command", name, ctx }]`；原生命令加 `native: true` |
| `helix.read_file/write_file/read_dir` | `plugin.fs.readFile/writeFile/readDir/...`（受 `permissions` 约束） |
| `helix.run/run_async` | `plugin.process.run/runAsync`（受 `process` 约束） |
| `helix.server.rows(cb)` / `server.task(items, cb)` | `plugin.server.rows(cb)` / `plugin.server.task(items, cb)`（经协议桥回投事件） |
| `helix.dialog.panel/select` | `plugin.dialog.panel/select`（协议运行时内原生弹窗状态与回调） |
| 自由读取宿主状态 | 只读数据面 `plugin.buffers/currentBuffer/cwd/diagnostics/layout/viewport` + 订阅的 `snapshot_delta` |

### effects 形状

```js
definePlugin({
  name: "demo",
  commands: {
    "demo.run": {
      doc: "Run demo",
      run(state, ctx, plugin) {
        return [
          { type: "echo", text: "hello" },
          { type: "open_file", path: "/tmp/out.txt", scratch: true },
        ];
      },
    },
  },
});
```

`onInput` 返回 `{ outcome: "handled" | "pass" | "close", effects?: [...] }`。节点事件（`button.onPress` / `input.onChange`）返回 effects 数组。

## 4. 生命周期与能力边界

- 卸载/重载时宿主回收平台注册（命令、事件、面板、键位、状态栏、内容提供者），并调用 `onUnload`。
- 能力检查在宿主边界进行：未授权 `fs.read` / `process.run` 返回 `CapabilityDenied`，宿主不执行。
- 第三方 `process` 插件超时后实例被标记死亡，后续请求返回 `NotRunning`；`inprocess` 不承诺崩溃隔离。
- 权限决定持久化在 `<config_dir>/permissions.json`，`:js-permission allow|deny|list` 与插件请求共用同一存储。
- 协议帧上限 8 MiB；未知消息返回 `Unsupported`，参数非法返回 `InvalidParams`，过期编辑返回 `StaleRevision`。

## 5. 迁移步骤

1. 在插件目录补 `plugin.json`，把 `schema_version` 升到 `2`，声明 `name`、`main`、`runtime`、`permissions`。
2. 把入口脚本改为 `definePlugin(spec)`，把注册调用映射到 `commands` / `events` / `surfaces` / `settings`。
3. 把渲染回调改为返回纯数据节点，副作用改为 effects。
4. 把 `open_popup` / 对话框 / 原生 picker 改为声明式表面、`plugin.prompt` / `plugin.confirm` 或 `plugin.picker`；需要原生 dialog 面板时可继续用 `plugin.dialog.panel/select`（协议运行时已支持）。
5. 把文件/进程/数据读取改为 `plugin.*` 封装，确认 manifest `permissions` 与事实一致。
6. 本地用 `:plugin-load <path/to/plugin.json>` 验证，再运行 `cargo integration-test` 与 `tsc --noEmit -p plugins/jsconfig.json`。

## 6. 验证命令

```bash
cargo test -p helix-protocol
cargo test -p helix-plugin-host
cargo test -p helix-js --lib
cargo test -p helix-term --features integration --test integration -- plugin_contract_slice
cargo xtask protocol-schema --check
cargo xtask api-check
```
