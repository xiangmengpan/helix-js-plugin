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

## 局部键位（filetype / buffer）

```js
helix.map("normal", "K", "rust-doc", { filetype: "rust" });
helix.map("normal", "gd", "my-goto", { buffer: "/abs/path/main.rs" });
helix.map("normal", "gd", "my-goto", { buffer: 12 });       // doc id
helix.map("normal", "K", "", { filetype: "rust", unbind: true });
```

- 优先级：`buffer` > `filetype` > 全局；局部层只覆盖它声明的键，其余键仍回落到全局。
- `filetype` 匹配 `doc.language_name()`（如 `rust` / `toml`），不是扩展名。
- `buffer` 接受绝对路径或数字 doc id；buffer 关闭后该层自动回收。
- `filetype` 与 `buffer` 互斥（同一次调用）。
- 多键前缀仍按"起手那一层"解析：局部 `gd` 不会吞掉全局 `gg`。

## 限制

- `helix.keymap.list/lookup/layers` 只展开**全局**表（局部层暂不列入快照）。
- 不暴露 `KeyTrie` / `KeyEvent` 裸对象，只给展开后的字符串与元数据。
- 原生命令的执行见 [`commands.md`](./commands.md)。


## 插件作用域结构化查询

```js
helix.keymap.scope_entries("filetree")
// → [{ keys:"g", doc:"跳到顶部", command:null, owner:"filetree" }, ...]
```

- 顺序与 `hints()` 一致：用户 `setup.plugins.<name>.keys`（legacy `[plugins.<name>.keys]`）覆盖在前，插件声明表去重。
- `command` 非空表示该键被用户覆盖成了命令；`action` 形式不在这个字段里。
- `owner` 是 scope 注册者，便于 which-key 分组。
- 仍然只支持单键 scope，不支持 `gg` 这类序列。
