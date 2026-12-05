# API:命令注册表（Phase 3）

> 详细参考。总览见 [`docs/plugin-api.md`](../plugin-api.md)。
>
> **状态**：Phase 3 提供 native 命令的只读清单，以及 JS 命令的
> `define` / `override` / `run`。native 命令的执行（`run`）和覆盖
> （`override`）还没有开放，属于 Phase 3b；不要把它当成“所有 Rust 命令
> 都能从 JS 动态替换”。

## 目标

统一对象模型里的 command 不是一个可变的 Rust 函数指针，而是一份**命令元数据**
加一个执行入口：

```text
{ name, kind, source, doc, aliases, owner? }
```

- `kind`：native 的 `static` / `typed`，或 JS 的 `plugin`
- `source`：`native` / `plugin`
- `doc`：帮助文本；没有时为 `null`
- `aliases`：native 命令的别名；JS 命令当前为空数组
- `owner`：JS 命令的注册插件；native 命令没有这个字段

native 命令由 Rust 在启动时注入一次，不进入每帧路径。JS 命令仍使用原来的
`helix.register_command` 注册表，`helix.command.*` 只是它的统一入口。

## 通用 API

```js
helix.command.list()
// → CommandInfo[]，native + JS；隐藏的 __mapped_* 不会出现

helix.command.get("write")
// → CommandInfo | null；也接受 native alias

helix.command.get("no-such-command")
// → null
```

## 定义与覆盖 JS 命令

```js
const info = helix.command.define("my-command", (ctx) => {
  helix.echo("hello");
}, "我的命令");

helix.command.override("my-command", (ctx) => {
  helix.echo("replaced");
});
```

规则：

- `define` 不允许与 native 命令/别名冲突，也不允许重复注册同名 JS 命令；
- 想替换已有 JS 命令请用 `override`；
- `override` 只接受已经注册的 JS 命令，不能覆盖 native 命令；
- `override` 不传 `doc` 时保留原文档；
- 函数参数收到的 `ctx` 与 `helix.register_command` 一致；
- 命令的 owner 绑定与插件卸载回收沿用现有实现。

## 执行 JS 命令

```js
helix.command.run("my-command");

helix.command.run("my-command", {
  path: "/tmp/a.txt",
  text: "abc",
  cursor: 1,
  selection: 1,
});
```

`run` 只执行 JS 命令。native 命令（例如 `write`、`open`）暂时会明确报错：

```text
helix.command.run: native command 'write' cannot be run through
helix.command.run yet (Phase 3b)
```

原因是 native 命令需要完整的 `commands::Context`（含 `Jobs`），而当前
`apply_ui_requests` 只有 `Option<&mut JsHost>`，不能安全地构造它。Phase 3b
会在 Application 层加一个命令执行器，而不是改 `apply_ui_requests` 的签名。

## 与旧 API 的关系

- `helix.register_command(name, fn, doc?)` 保持原行为；
- `helix.run_command(name, ctx?)` 仍然只运行 JS 命令；
- `helix.command.define` 是 `register_command` 的带返回值封装；
- `helix.command.run` 是 `run_command` 的带 native 检查的封装；
- `helix.command.list` 不会列出 `helix.map` 生成的隐藏 `__mapped_*` 命令。

## 限制

- native 命令只能 `list` / `get`，不能 `run` / `override`（Phase 3b）；
- 不暴露 `MappableCommand` / `TypableCommand` / keymap 内部结构；
- 没有命令参数补全、命令历史或动态重绑能力；
- 没有 native 命令的 `owner`（它们不属于某个插件）；
- 命令列表是启动时快照，不随 `:config-reload` 变化；JS 命令注册表则实时可查。

## 验收示例

```js
const write = helix.command.get("write");
if (!write || write.source !== "native") throw new Error("missing native write");

const names = helix.command.list().map((c) => c.name);
if (names.includes("__mapped_0")) throw new Error("hidden command leaked");

helix.command.define("demo", () => helix.echo("demo"));
if (helix.command.get("demo")?.source !== "plugin") throw new Error("define failed");

let rejected = false;
try {
  helix.command.override("write", () => {});
} catch {
  rejected = true;
}
if (!rejected) throw new Error("native override should be rejected");
```
