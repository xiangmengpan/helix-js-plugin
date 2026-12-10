# widgets

基于 `helix.el` 的**组件树构造器**库（不自动开面板、不注册命令）。适合快速拼列表、表格、表单和标签页。

```js
const w = helix.load("widgets");
```

## 列表

```js
helix.open_panel({
  side: "left",
  size: 40,
  render: () =>
    w.list(items, {
      label: (it) => it.name,
      idOf: (it) => "item-" + it.id,
      onSelect: (it) => helix.echo("pick " + it.name),
    }),
});
```

选项：`label(item, i)` · `idOf(item, i)` · `onSelect(item, i)` · `prefix` / `suffix` · `gap`。

## 表格

```js
const node = w.table(rows, ["name", "status"], {
  title: "Servers",
  width: 60,
  onSelect: (row, i) => helix.echo("row " + i),
});
```

`rows` 可以是数组的数组，也可以是对象数组（按 `columns` 取字段）。整行是一个 `button`，
点击/Enter 都能触发 `onSelect`。

## 表单

```js
const node = w.form(
  [
    { id: "name", label: "Name", value: "" },
    { id: "cmd", label: "Command", value: "rust-analyzer" },
  ],
  {
    title: "Add server",
    onChange: (id, value) => helix.log(`${id} = ${value}`),
    onSubmit: (values) => helix.echo(JSON.stringify(values)),
  },
);
```

## 标签页

```js
const node = w.tabs(pages, activeIndex, {
  label: (p) => p.title,
  onSelect: (p, i) => setActive(i),
});
```

## 底层构造器

`w.text` / `w.button` / `w.row` / `w.col` / `w.box` 只是 `helix.el` 的薄封装，
需要更自由的布局时直接用 `helix.el`。

## 局限

- `list` / `table` 是普通 `col`，不是虚拟滚动；大列表请配合 `scroll` 的 `offset` 或分页。
- `flex` / 超长换行的鼠标命中几何是近似值（`Col`/`Row`/`Box`/`Button`/`Input`/`Text` 的常规情况精确）。

完整 API 与 `el` 节点说明见 [`docs/plugin-api.md`](../../docs/plugin-api.md) 的 §4.8。
