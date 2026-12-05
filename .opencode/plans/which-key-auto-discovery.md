# which-key 自动发现：从“提示回调”到 Emacs 式 keymap 浏览

> 状态：Phase 0.5 / 1 / 2 / 3 已实现（2026-12-05）；Phase 4 仍是可选。
> 目标：让 which-key 自动展示核心、插件 `helix.map`、插件面板 scope 的键位，不需要每个插件单独配置。  
> 原则：不重写 keymap 模型；不引入插件清单；不在每帧路径跑 JS。

---

## 1. 背景

Emacs 的 which-key 不需要插件配置，因为 Emacs 的 keymap 本身就是可 introspection 的数据：

- 按键序列 → 命令符号 / 子 keymap；
- 命令符号带 docstring、interactive form；
- 当前上下文有 active keymap 栈（global/local/minor/Evil）；
- which-key 只枚举当前前缀的子 keymap。

这个 fork 已经有类似机制，但不是完全统一：

- 正常模式前缀：`KeyTrieNode::hint_info()` → `helix.set_keymap_hint(fn)`；
- 插件面板/弹窗：`helix.keymap.active_scope()` + `helix.keymap.hints(scope)`；
- 全量 keymap 快照：`helix.keymap.list/lookup/layers`。

因此“插件快捷键自动显示”在正常 keymap 上已基本成立；主要问题是：

1. 命令没有 doc 时，多个条目会塌成一行空说明；
2. 前缀节点没有 name 时显示空标题；
3. hint payload 只有 `{keys, doc}`，没有 command/owner/mode/prefix，无法做分组、着色、按插件归类；
4. 正常 keymap 和插件 scope 是两套数据，which-key 只能把 scope 文本追加在后面；
5. 插件 scope 只支持单键，不能像 Emacs 子 keymap 一样表达更深的 keymap 树。

---

## 2. 现状代码路径

### 2.1 正常前缀

`helix-term/src/ui/editor.rs`：

```rust
KeymapResult::Pending(node) => cxt.editor.autoinfo = node.hint_info(),
```

`helix-term/src/keymap.rs`：

```rust
pub fn hint_info(&self) -> Option<Info> {
    match helix_js::keymap_hint(&self.name, &self.entries()) { ... }
}

pub fn entries(&self) -> Vec<(String, String)> {
    // 遍历 self.map 的直接子项
    // MappableCommand -> cmd.doc()
    // Node -> n.name
    // Sequence -> "[Multiple commands]"
    // 按 desc 分组，把同说明的键合并成 "g, G"
}
```

`helix-js/src/popup.rs`：

```rust
pub fn keymap_hint(title: &str, entries: &[(String, String)]) -> Option<KeymapHint> {
    // 构造 { title, entries:[{keys, doc}] } 调 JS 回调
}
```

which-key 插件：

```js
helix.set_keymap_hint(render);
// ctx = { title, entries:[{keys,doc}] }
```

### 2.2 插件 scope

`helix-js/src/keymap_scope.rs`：

- `active_scope()` 当前作用域名；
- `hints(st, name)` 返回格式化文本；
- `section(st, name)` 返回带标题的整段文本。

which-key 的 `scope_section()` 把这段追加到正常前缀表后面。

### 2.3 全量快照

`helix.keymap.list/lookup/layers` 已能读 `serialize_keymaps()` 的扁平条目，包含：

- `mode`
- `keys`
- `kind`
- `command`
- `commands`
- `label`
- `doc`
- `owner`
- `sticky`

但当前 which-key 的**前缀路径没有用它**，而是走 `KeyTrieNode.entries()` 的直接子项。

---

## 3. 目标与非目标

### 目标

- 插件通过 `helix.map` 注册的绑定，自动出现在 which-key，不需要 which-key 配置；
- 没有 doc 的命令至少显示命令名；
- 空前缀节点显示可读标题；
- 前缀提示 payload 带 `command/owner/mode/prefix`，允许 which-key 分组；
- 插件 scope 也提供结构化 entries，和核心 keymap 共享展示模型；
- 保持现有 `helix.set_keymap_hint` 回调兼容；
- 前缀路径仍是 O(当前层子键)，不是每帧全量枚举。

### 非目标

- 不把 Emacs 的 Lisp keymap 模型搬进 Helix；
- 不做 content-local keymap；
- 不做任意 JS 自定义 keymap 树；
- 不要求每个插件注册 which-key 元数据；
- 不重写 plugin scope 的 `extends/passthrough/esc` 语义。

---

## 4. 设计

### Phase 0.5：让 `helix.map` 真正携带说明（P0，已实现）

当前 `helix.map` 把命令名转成 `MappableCommand::Typable` 时把 `doc` 置空：

```rust
MappableCommand::Typable {
    name: command.to_string(),
    args: String::new(),
    doc: String::new(), // ← 丢描述
}
```

因此即使插件写了 `register_command(..., "说明")`，which-key 也拿不到。

改动：

- `MapKeyReq` 增加 `doc: Option<String>`；
- `helix.map` 第 4 个 options 支持 `{ doc?: string, unbind?: boolean }`；
- 字符串命令：从 `helix_js::command_doc(command)` 取 doc；options.doc 可覆盖；
- inline 函数：把 options.doc 写进隐藏命令 `__mapped_N` 的 `command_docs`；
- `parse_plugin_binding` 接收 doc 并填入 `MappableCommand::Typable.doc`；
- 解绑请求 `doc: None`；
- 前缀节点标题不再统一叫 `plugin-map`：有 owner 时用 owner，否则用空名（由 Phase 1 fallback 显示 `[prefix]`）。

测试：

- `register_command(name, fn, "说明")` + `helix.map` 后，核心绑定 doc 为“说明”；
- inline + `{doc}` 后，隐藏命令 doc 为指定文本；
- 无 doc 时仍保留命令名；
- 解绑路径不回归；
- `helix.map` options 参数校验（doc 非字符串时 throw）。

### Phase 1：修复条目质量（P0，已实现）

在 Phase 0.5 之后，改 `KeyTrieNode::entries()`：

```rust
let desc = match trie {
    KeyTrie::MappableCommand(cmd) => {
        if cmd.name() == "no_op" {
            continue;
        }
        let doc = cmd.doc();
        if doc.trim().is_empty() { cmd.name() } else { doc }
    }
    KeyTrie::Node(n) => {
        if n.name.trim().is_empty() { "[prefix]" } else { &n.name }
    }
    KeyTrie::Sequence(_) => "[Multiple commands]",
};
```

效果：

- 无 doc 的插件命令显示命令名；
- 两个无 doc 命令不再因为空字符串被合并；
- 空前缀节点显示 `[prefix]`；
- which-key 的现有 `CN` 翻译表仍可作为可选美化，未命中时回退引擎 doc。

测试：

- `KeyTrieNode::entries` 单测：无 doc 命令显示命令名；两个无 doc 命令不合并；空 node name 显示 `[prefix]`；
- 现有 keymap/which-key 测试不回归。

### Phase 2：结构化 hint payload（P1，已实现）

在不破坏现有 `{keys, doc}` 的前提下，增加字段：

```ts
interface KeymapHintEntry {
  keys: string;
  doc: string;
  command?: string;
  owner?: string | null;
  kind: "command" | "macro" | "sequence" | "node";
}

interface KeymapHintCtx {
  title: string;
  mode: "normal" | "select" | "insert";
  prefix: string;       // 例如 "g" / "space G"
  entries: KeymapHintEntry[];
}
```

Rust 侧：

- 新增 `KeymapHintEntry`（`helix-term/src/keymap.rs` 或 `helix-js` 公共类型）；
- `KeyTrieNode::entries_detailed()`：
  - 遍历直接子项；
  - 每个子项保留 `command` / `kind`；
  - `owner` 由 `Keymaps` 的 `binding_owner(mode, full_sequence)` 查；
  - 仍可按 `(doc, owner, command)` 合并同说明的键，避免刷屏；
- `EditorView` 在 `KeymapResult::Pending(node)` 时拿到：
  - `mode = editor.mode()`
  - `prefix = self.keymaps.pending()`
  - 调用 `self.keymaps.hint_info_for(mode, prefix, node)`；
- `Keymaps::hint_info_for` 负责查 owner，再调用 `helix_js::keymap_hint_ctx(...)`；
- 保留旧 `keymap_hint(title, entries)` 作为兼容包装，或让它内部转成新结构。

JS 侧：

- `keymap_hint` 构造 `ctx` 时加入 `mode/prefix` 和每项 `command/owner/kind`；
- which-key 的 `render(ctx)` 可用 `owner` 做分组/排序，但不强依赖；
- 旧插件只读 `keys/doc` 不受影响。

为什么需要 owner：

- 正常 keymap 是合并后的 trie，同一前缀下可能同时有核心、多个插件的键；
- owner 让 which-key 能显示“这是 filetree 的键”或按插件分组；
- `helix.keymap.layers` 已有 owner 概念，这里只是把同一信息带到前缀提示。

性能：

- owner 查询只对当前层子键做，O(children)；
- 不遍历全量 keymap；
- 只在 pending 前缀时调用一次 JS。

### Phase 3：结构化 scope entries（P2，已实现）

现在 scope 只有格式化文本：

```rust
pub fn hints(st: &HostState, name: &str) -> Option<String>
```

新增只读 API：

```js
helix.keymap.scope_entries(name?): {
  keys: string;
  doc: string;
  command?: string;
  owner?: string | null;
}[]
```

不传 name 时用 `active_scope()`。

Rust：

- `keymap_scope::entries(st, name) -> Vec<ScopeEntry>`；
- 保留 `hints()` 作为兼容格式化输出；
- 覆盖项优先，声明项去重，与现有 `hints()` 同一顺序；
- owner 取 scope 注册者。

which-key：

- 优先用 `scope_entries()` 渲染结构化段；
- 没有新 API 时回退 `hints()` 文本；
- scope 段仍追加在正常前缀表后，不替换，因为面板未绑定键会 passthrough。

限制：

- scope 仍然只支持单键；
- `extends` 只做展示合并，不改变输入语义；
- 嵌套序列 scope 不在本阶段。

### Phase 4（可选）：统一 pending 查询

如果外部插件也需要“当前 pending 前缀”而不只是 `set_keymap_hint`：

```js
helix.keymap.pending(): {
  mode: string;
  keys: string;
  title: string;
  entries: KeymapHintEntry[];
} | null
```

由 `EditorView` 在 pending 时缓存，不清空 keymap 状态。  
这一层不是 which-key 必需；Phase 2 的 hint payload 已足够。

---

## 5. 文件级改动

### Phase 1

- `helix-term/src/keymap.rs`
  - `KeyTrieNode::entries()` fallback；
  - 单测。
- `plugins/which-key/plugin.js`
  - 不需要改；现有 `show_docs` 回退已能显示命令名。
- `docs/api/keymap.md` / `docs/plugin-api.md`
  - 记录无 doc 时显示命令名的行为。

### Phase 2

- `helix-term/src/keymap.rs`
  - `KeymapHintEntry`；
  - `entries_detailed()`；
  - `hint_info_for`；
  - owner 查询。
- `helix-term/src/ui/editor.rs`
  - `KeymapResult::Pending` 使用新 hint。
- `helix-js/src/popup.rs`
  - `keymap_hint` 构造新 ctx；
  - 兼容旧签名。
- `helix-term/src/keymap.rs` / `helix-js/src/api.rs` / `plugins/helix.d.ts`
  - 如需暴露 pending 或新类型，补 API 表/d.ts。
- `plugins/which-key/plugin.js`
  - 使用 owner 分组（可选）。
- `docs/api/keymap.md`、`docs/api/ui.md`
  - 更新 hint ctx 字段。
- 测试：
  - `helix-term/src/keymap.rs` 单测 owner/prefix；
  - `helix-js/src/tests/popup_panel.rs` 或 `keymap_model.rs` 检查 ctx 字段；
  - integration：插件 `helix.map` 绑定 + which-key 输出含 command/owner。

### Phase 3

- `helix-js/src/keymap_scope.rs`
  - `ScopeEntry` / `entries()`。
- `helix-js/src/api.rs`
  - `keymap.scope_entries`。
- `plugins/helix.d.ts`
  - 新类型/方法。
- `plugins/which-key/plugin.js`
  - 优先结构化 scope。
- `docs/api/keymap.md`
- 测试：
  - scope 覆盖/去重/owner；
  - which-key 面板作用域输出。

---

## 6. 性能

当前路径：

- 前缀键 → trie 查找到节点；
- `entries()` 只遍历当前层子键；
- 一次 JS `set_keymap_hint`；
- 结果写入 `autoinfo`，Rust 渲染；
- 不在每帧路径。

估算：

| 操作 | 规模 | 成本 |
|---|---|---|
| 当前层 entries | 10–60 子键 | 远小于 1ms |
| owner 查询 | 当前层子键 | O(children)，可忽略 |
| JS hint 回调 | 每前缀一次 | 约 0.1–0.5ms |
| 全量 `helix.keymap.list` | 500–1000 条 | debug 约 1–3ms，release 通常 <1ms |

约束：

- 禁止在 `render` 回调里每帧枚举全量 keymap；
- `helix.keymap.list` 只在 `:keys`/搜索/显式查询时用；
- 前缀提示只传当前层；
- owner 查询不要 clone 整棵 keymap；
- scope entries 只遍历当前 scope。

---

## 7. 风险

| 风险 | 处理 |
|---|---|
| 旧 which-key 只读 `{keys,doc}` | 新字段纯增量，旧字段保持 |
| owner 查询需要完整前缀 | 用 `Keymaps.pending()` + mode；不污染 pending 状态 |
| 配置重载/`MapKey` 后 owner 过期 | owner 来自实时 `Keymaps`，提示时查询，不缓存 |
| 大量同 doc 键被合并 | 按 `(doc, owner, command)` 合并，保留区分 |
| scope 与核心 keymap 语义不同 | 仍追加展示，不合并输入路由 |
| 空 doc 命令仍有英文/命令名 | 可接受；翻译表是可选美化，不是发现机制 |
| 动态 keymap 不可见 | 明确限制；需要插件用标准 scope/`helix.map` |
| JS 回调异常导致提示消失 | 保持现有 `keymap_hint` 的 fail-soft：出错回退内置 Info |

---

## 8. 验收标准

Phase 1：

- 插件用 `helix.map` 绑定一个没有 doc 的命令，前缀提示显示命令名；
- 两个无 doc 命令不会合并成一行；
- 空前缀节点显示 `[prefix]`；
- 现有 keymap/which-key 测试全绿。

Phase 2：

- hint ctx 含 `mode/prefix`，entries 含 `command/owner/kind`；
- which-key 能按 owner 分组，但旧插件不感知新字段也能工作；
- 不在每帧路径调用 JS；
- api-check/tsc 通过。

Phase 3：

- `scope_entries(active_scope())` 返回与 `hints()` 一致的键/说明/owner；
- which-key 面板作用域不回归；
- 单键 scope 语义不变。

最终：

- 插件无需配置 which-key 即可显示绑定；
- 没有 doc 也至少可读；
- 前缀提示延迟无可感知退化；
- 不修改 `CHANGELOG.md` 或已安装 runtime 副本（除 `cargo xtask sync-runtime`）。

---

## 9. 建议执行顺序

1. Phase 1（P0）：entries fallback + 单测；风险最低，先落地。
2. Phase 2（P1）：结构化 hint payload + owner；这是“像 Emacs”的主要提升。
3. Phase 3（P2）：结构化 scope；按实际插件需求决定是否做。
4. Phase 4：仅在有外部消费者时做 `keymap.pending()`。

---

## 10. 结论

这个 fork 不需要再造一个 Emacs。它已经有：

- 可遍历的核心 keymap；
- 合并后的插件 `helix.map` 绑定；
- 前缀 pending 节点；
- JS hint 回调；
- 插件 scope 表。

缺的只是把“条目质量”和“元数据”补齐。  
因此 which-key 自动发现的正确做法是：

> 继续用现有 `set_keymap_hint` 链路，丰富它的输入；不要引入插件配置，也不要每帧全量扫描 keymap。


---

## 11. 实际实现记录（2026-12-05）

- `helix.map` 第 4 参数支持 `{ doc?, unbind? }`；字符串命令从
  `helix_js::command_doc()` 取 doc，inline 函数把 doc 写进隐藏命令的
  `command_docs`。
- `MapKeyReq.doc` 传递单条绑定说明；`parse_plugin_binding` 依次使用
  override → JS command doc → 原生命令表 → 命令名。
- 插件前缀节点不再统一叫 `plugin-map`：有 owner 用 owner，无 owner 为空并由
  提示层显示 `[prefix]`。
- `KeyTrieNode::entries()`：空 doc 回退命令名，空节点名回退 `[prefix]`。
- `Keymaps::hint_info_for()`：pending 时构造带 `mode/prefix/owner/command/kind`
  的 `KeymapHintEntry`，只遍历当前层子键。
- `set_keymap_hint` ctx 增加 `mode/prefix`，entries 增加
  `command/owner/kind`；旧 `keys/doc` 字段保持。
- `helix.keymap.scope_entries(scope)` 结构化返回 scope 键位。
- which-key 插件优先使用 `scope_entries()`，缺失时回退 `hints()`。
- 测试：`test::which_key_auto` 覆盖命令 doc、无 doc 回退、inline options.doc、
  mode/prefix/owner；`keymap::tests::entries_fall_back...` 覆盖 fallback 与节点标题。

验证（2026-12-05）：

- workspace lib **1051 passed / 10 ignored**
- `test::which_key_auto` 1 passed
- `cargo test -p helix-js` 312 passed / 8 ignored
- api-check **260 members / 22 namespaces / 36 events**；252 个实现函数
- tsc / fmt / clippy / `git diff --check` 通过
- 完整集成 **518 passed / 4 failed / 522 total**，4 个失败均为已知既存问题

已知限制：

- 前缀节点标题优先用 owner；同一插件创建的多层前缀会重复显示插件名。
- scope 仍是单键，不支持序列。
- 动态 keymap（picker/prompt 自绘层）不在枚举范围。
- 无 doc 的 inline 回调仍只能显示隐藏命令名，推荐用 `{doc}` 或命名命令。
