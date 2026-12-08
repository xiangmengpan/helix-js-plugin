# API:核心 keymap（Phase 4）

> 详细参考。总览见 [`docs/plugin-api.md`](../plugin-api.md)。
>
> **状态**：Phase 4 提供核心 keymap 的只读展开快照：`list` / `lookup` /
> `layers`。写绑定仍走 `helix.map`（底层 `UiRequest::MapKey`），本阶段没有
> 新增写接口。

## 和插件作用域键位的区别

`helix.keymap` 命名空间里有两套东西：

- `list` / `lookup` / `layers`：**核心 keymap**，也就是 `:keys` 看到的那张表，
  包含默认键位、用户 `init.js` 的 `setup.keys.*` 覆盖（legacy `[keys.*]`）和插件 `helix.map` 绑定。
- `scope` / `resolve` / `hints` / `scope_entries` / `unregister` / `active_scope`：
  **面板/弹窗的插件作用域键位**，只服务 `open_panel` / `open_popup` 的单键声明。

两套机制不要混用。想查“`g` 前缀下有什么”“`x` 现在绑了什么”用前者；想声明
一个面板自己的单键动作表用后者。

## 快照形状

```js
helix.keymap.list("normal")
// → KeymapEntry[]

helix.keymap.lookup("normal", "x")
// → KeymapEntry | null

helix.keymap.lookup("normal", ["g", "g"])
// → KeymapEntry | null

helix.keymap.layers("normal")
// → KeymapLayer[]
```

`KeymapEntry`：

```ts
{
  mode: "normal" | "select" | "insert";
  keys: string;                 // "gg" / "<space>f"
  kind: "command" | "macro" | "sequence" | "node";
  command?: string;             // kind = command/macro
  commands?: string[];          // kind = sequence
  label?: string;               // kind = node
  doc?: string;
  owner?: string;               // 插件绑定属主
  sticky: boolean;              // 仅 node 可能为 true
}
```

- `kind: "node"` 是前缀节点（例如 `g`），用于 lookup，不是可执行绑定。
- `kind: "macro"` 对应 `MappableCommand::Macro`；`doc` 仍是宏名。
- `no_op` 占位绑定不会出现在快照里。
- `keys` 是核心统一的显示串；`lookup` 也接受 `"g g"` 或 `["g", "g"]`，
  内部会去掉空白后比较。
- `list()` 省略 mode 时返回三个模式的全部条目。

`KeymapLayer`：

```ts
{
  mode: "normal" | "select" | "insert";
  name: string;                 // "base" | "plugin:<owner>"
  source: "native" | "plugin";
  owner: string | null;
  entries: number;              // 该层可执行绑定数量（不含 node）
}
```

`base` 是核心/用户配置层；插件通过 `helix.map` 写入的绑定按 owner 归到
`plugin:<owner>`。同一 owner 覆盖多个键时只出现一个层，`entries` 是数量。

## 示例：查键和诊断覆盖

```js
const x = helix.keymap.lookup("normal", "x");
if (x?.kind === "command") {
  helix.echo(`x → ${x.command}`);
}

const layers = helix.keymap.layers("normal");
for (const layer of layers) {
  helix.echo(`${layer.name}: ${layer.entries}`);
}
```

`lookup` 是只读查询：不改变 pending 键序列，不会触发命令，也不会执行宏。

## 刷新时机

快照由 `helix-term` 在以下时机推给 JS 宿主：

1. `Application::new` 启动时；
2. `:config-reload` 重建 keymap 并重放插件绑定后；
3. `helix.map` / 解绑的 `UiRequest::MapKey` 应用后。

因此 `helix.keymap.*` 读到的是当前运行时表，不是启动时的旧快照。

## 限制

- 只读；绑定/解绑仍用 `helix.map(mode, key, command)`。
- 不暴露 `KeyTrie` / `KeyEvent` 裸对象，只给展开后的字符串与元数据。
- 没有 buffer-local / window-local keymap；核心 keymap 仍是 per-mode 全局表。
- 原生命令的执行不在这里，见 [`commands.md`](./commands.md) 的 Phase 3b 说明。


## 插件作用域结构化查询

```js
helix.keymap.scope_entries("filetree")
// → [{ keys:"g", doc:"跳到顶部", command:null, owner:"filetree" }, ...]
```

- 顺序与 `hints()` 一致：用户 `setup.plugins.<name>.keys`（legacy `[plugins.<name>.keys]`）覆盖在前，插件声明表去重。
- `command` 非空表示该键被用户覆盖成了命令；`action` 形式不在这个字段里。
- `owner` 是 scope 注册者，便于 which-key 分组。
- 仍然只支持单键 scope，不支持 `gg` 这类序列。
