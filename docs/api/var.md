# API:变量存储（Phase 5）

> 详细参考。总览见 [`docs/plugin-api.md`](../plugin-api.md)。
>
> **状态**：Phase 5 提供 JS 脚本层的 `global` / `buffer` / `window` / `pane` /
> `content` 五层变量存储。它不是 Rust `Config`，也不是 Emacs 的 buffer-local
> variable；核心代码不会读取这些变量来改变行为。

## 目标

给插件一个统一的、可引用、可清理的键值存储：

```js
helix.var.set("theme-name", "my-theme");          // global
helix.var.set("folded", true, bufferRef);         // buffer scope
helix.var.set("scroll-lock", true, windowRef);    // window scope
helix.var.set("collapsed", true, paneRef);        // pane scope
helix.var.set("cwd", "/tmp", contentRef);         // content scope
```

变量名是字符串；值必须能转换成 JSON。函数、循环引用会被拒绝。

## 作用域

| 作用域 | 第二个参数 | 说明 |
|---|---|---|
| `global` | 省略 | 进程内全局，插件卸载时按 owner 清理 |
| `buffer` | buffer ref | 跟随 `Document` 生命周期 |
| `window` | window ref | 跟随 `View` 生命周期 |
| `pane` | pane ref | 跟随布局 leaf/group 生命周期 |
| `content` | content ref | 跟随 `ContentId` 生命周期（隐藏内容保留，关闭后清理） |

`content` ref 来自 `helix.objects.get("content", id)` / `helix.objects.list("content")`。
它是可显示内容（terminal / panel / picker / buffer 视图等）的稳定引用，
适合保存某个内容自己的局部状态，不会随它挂到哪个 pane 而改变。写入前会用
对象注册表校验 ref 的 id 与 generation；内容 id 单调递增，但旧 generation
的 ref 仍会被拒绝。

对象作用域的变量不会立即删除；在对象关闭后第一次 JS 访问时惰性
prune。这样不需要在每帧或关闭路径里跑 JS。

## 读取与写入

```js
helix.var.get("theme-name")
// → "my-theme" | undefined

helix.var.get("folded", bufferRef)
// → true | undefined

const ref = helix.var.set("count", 1);
// → { kind: "var", id: "global/count", gen: 1 }

helix.var.unset("count");
// → true

helix.var.ref("count");
// → HelixObjectRef | null
```

- `var.get` 不存在时返回 `undefined`；
- `var.set` 返回稳定的 var ref；覆盖已有变量时 generation 不变；
- `unset` 后重新设置会分配新的 generation；
- 对象 ref 失效时读写都会抛出带 generation 的错误。

## 列出与描述

```js
helix.var.list()
// → [{ name, scope, value, owner }, ...]   // global

helix.var.list(bufferRef)
// → [{ name, scope: "buffer:7", value, owner }, ...]

helix.var.set("cwd", "/tmp", contentRef);
helix.var.list(contentRef)
// → [{ name: "cwd", scope: "content:10", value: "/tmp", owner }, ...]
```

变量也接入统一对象模型：

```js
const ref = helix.var.ref("folded", bufferRef);
helix.objects.describe(ref);
// → { kind: "var", id: "buffer:7/folded", gen, alive: true,
//     name: "folded", scope: "buffer:7", value: true, owner: "my-plugin" }

helix.objects.list("var");
helix.objects.get("var", "buffer:7/folded");
helix.objects.alive(ref);
```

`objects.relations(varRef)` 返回空的
`{ buffer_ids: [], window_ids: [], pane_ids: [] }`；变量不参与对象图关系。

## 生命周期与 owner

- `owner` 是设置变量时的当前插件；顶层脚本、命令回调、事件回调里的
  当前 owner 由现有权限系统提供。
- `:plugin-unload <name>` 会删除该插件拥有的变量，并在卸载报告里显示
  `var(s)` 数量。
- buffer / window / pane / content 关闭后，对应变量在下一次 JS 访问时被 prune。
  content 从 pane 快照的 `contents` 数组消失即视为关闭。
- global 变量不会因为对象关闭而被 prune，只会在 owner 卸载时清理。

## 限制

- 只支持 JSON 值：字符串、数字、布尔、null、数组、普通对象；
  不支持函数、Symbol、循环引用。
- 不支持把变量变成核心行为（例如不能通过 `helix.var` 改 `Config`）。
- 没有 `object-change` 事件；需要监听对象变化时使用现有的
  `buffer-open` / `buffer-close` / `layout-change` 等事件。
- `var.list()` 只列 global；要列某个对象作用域，必须传对应 ref。

## 示例：按 buffer 记住折叠状态

```js
helix.on("buffer-open", (ev) => {
  const ref = helix.buffer.ref(ev.id);
  const folded = helix.var.get("folded", ref);
  if (folded) helix.fold.close_all();
});

helix.register_command("my-toggle-fold", () => {
  const ref = helix.buffer.current_ref();
  const next = !helix.var.get("folded", ref);
  helix.var.set("folded", next, ref);
  next ? helix.fold.close_all() : helix.fold.open_all();
});
```

## 验收

- `var.set/get/unset/list/ref` 在五层作用域可用；
- 覆盖保留 generation，unset 后重建递增；
- stale 对象 ref 被拒绝；
- `objects.describe/list/get/alive` 支持 var ref；
- buffer/window/pane/content 关闭后变量被 prune；
- 插件卸载删除其 owner 变量；
- `cargo test -p helix-js var`、`cargo xtask api-check`、
  `tsc --noEmit -p plugins/jsconfig.json` 通过。
