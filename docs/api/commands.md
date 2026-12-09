# API:命令注册表

> 详细参考。总览见 [`docs/plugin-api.md`](../plugin-api.md)。
>
> **状态**：native 命令可 `list` / `get` / **`run`**（入队，命令边界执行），
> 并可 `advise` / `override_native`。JS 命令仍走 `define` / `override` / `run`。
> 同步 `around` 不在本版本（`runOriginal()` 是重新入队，见下）。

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

## 执行命令

```js
// JS 命令：同步执行
helix.command.run("my-command");
helix.command.run("my-command", { path: "/tmp/a.txt", text: "abc" });

// native 命令：入队，命令边界执行（不等待完成）
helix.command.run("write");
helix.command.run("write", { args: "a.txt" });
helix.command.run("move_char_left");           // static
helix.key("normal_mode");                       // 只要 static 时
helix.cmd("open", "src/main.rs");               // typed + args 语法糖
```

native 命令需要完整的 `commands::Context`（含 `Jobs`），`apply_ui_requests`
拿不到；所以它是**入队**，由 `Application::drain_native_commands` 在命令边界
用真实 Context 执行：

- 结果/错误进状态栏 + `:js-log`；
- 深度上限 8，防插件互相触发导致无限循环；
- 需要"调用自身"时用 `{ raw: true }`（跳过 advice）。

## advice / override native

```js
const id = helix.command.advise("write", {
  before: (ctx) => helix.log("about to write " + ctx.path),
  after: (ctx, { ok }) => helix.log("write ok=" + ok),
});

helix.command.unadvise("write", id);

helix.command.override_native("write", (ctx, runOriginal) => {
  if (ctx.text.trim() === "") {
    helix.echo("refuse to write empty file");
    return;
  }
  runOriginal();   // 原命令以 raw 重新入队，下一拍执行
});
```

- `before` 按注册顺序，`after` 逆序；单个回调抛错只进 `:js-log`/状态栏。
- `override` 每命令一个；替换后不再执行原命令（除非回调自己调 `runOriginal()`）。
- `runOriginal()` **不是同步 around**：它把原命令入队，当前 JS 栈退出后执行。
- `:js-advice` 列出当前的 advice / override。
- 需要 `editor` 能力（`:js-permission`）；内置插件自动放行。

## 与旧 API 的关系

- `helix.register_command(name, fn, doc?)` 保持原行为；
- `helix.run_command(name, ctx?)` 仍然只运行 JS 命令；
- `helix.command.define` 是 `register_command` 的带返回值封装；
- `helix.command.run` 支持 native（入队）与 JS 命令（同步）；
- `helix.command.list` 不会列出 `helix.map` 生成的隐藏 `__mapped_*` 命令。

## 限制

- native 命令的 `run` 是**异步**的（下一拍执行），不能靠返回值拿结果；
- `override_native` 没有同步 around；需要"执行原命令之后再做事"用 `after`；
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
