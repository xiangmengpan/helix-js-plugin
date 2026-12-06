# 图标主题

图标映射是**核心 provider**：`helix.icons.*`。本目录放可替换的图标主题。

## 选择主题

在 `~/.config/helix/init.js`：

```js
helix.setup({
  icons: {
    theme: "default",     // 本目录里的 <name>.toml
    glyph_set: "nerd",    // nerd | ascii | none
  },
});
```

`config.toml` 已废弃；`init.js` 存在时不再读取它。

## 目录层级

| 层 | 位置 | 说明 |
|---|---|---|
| 用户 | `<config>/runtime/icons/<name>.toml` | 覆盖内置同名主题 |
| 内置 | `<runtime>/icons/<name>.toml` | 随软件分发 |
| 插件 | `<plugin>/icons/<name>.toml` | 加载时注册（后续） |

搜索顺序与 `runtime/themes` 一致：高优先级目录先命中。

## 格式

```toml
name = "my-icons"
font = "nerd"

[files]
"" = ""          # 未知扩展名默认
rs = ""
md = ""

[special]
"package.json" = ""

[dirs]
closed = "▸"
open = "▾"

[modes]
normal = "N"
insert = "I"

[git]
modified = "M"

[completion]
"1" = ""

[diagnostic]
error = "E"
warning = "W"
```

- 只写想覆盖的键，其余继承 `default.toml`。
- 键是**小写**扩展名 / 小写文件名（与核心查找一致）。
- 值为空串表示“不显示图标”。
- 主题名只允许 `[A-Za-z0-9_-]`，防止路径穿越。
