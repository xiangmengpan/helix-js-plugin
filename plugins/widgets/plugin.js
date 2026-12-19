// widgets —— 可复用的 `helix.el` 组件树构造器（库插件，不自动开面板/不注册命令）。
//
// 用法：
//   const w = helix.load("widgets");
//   helix.open_panel({
//     side: "left", size: 40,
//     render: () => w.list(items, {
//       label: (it) => it.name,
//       onSelect: (it) => helix.echo("pick " + it.name),
//     }),
//   });
//
// 说明：这些函数只负责**拼树**；焦点/点击由核心的 `button` 节点路由
// （Tab 循环、鼠标点击、Enter/Space → onPress）。

let PLUGIN = null;

function span(text, style) {
  return { text: String(text ?? ""), style: style ?? null };
}

function text(value, style) {
  return PLUGIN.el("text", [span(value, style)]);
}

function button(id, label, onPress, opts) {
  const o = opts || {};
  return PLUGIN.el("button", label, {
    id: id,
    onPress: onPress,
    style: o.style ?? null,
    width: o.width,
    flex: o.flex,
  });
}

function row(children, opts) {
  return PLUGIN.el("row", children, {
    gap: (opts && opts.gap) || 0,
    flex: opts && opts.flex,
  });
}

function col(children, opts) {
  return PLUGIN.el("col", children, {
    gap: (opts && opts.gap) || 0,
    flex: opts && opts.flex,
  });
}

function box(children, opts) {
  const o = opts || {};
  return PLUGIN.el("box", children, {
    border: o.border || "round",
    title: o.title || "",
    style: o.style ?? null,
    width: o.width,
    height: o.height,
  });
}

/// 竖排列表：每项一个 button（点击/Enter 触发 onSelect）。
function list(items, opts) {
  const o = opts || {};
  const label = o.label || ((it) => String(it));
  const idOf = o.idOf || ((_, i) => "list-" + i);
  const prefix = o.prefix || "";
  const suffix = o.suffix || "";
  const rows = (items || []).map((item, i) =>
    button(
      idOf(item, i),
      prefix + label(item, i) + suffix,
      () => o.onSelect && o.onSelect(item, i),
      { style: o.styleOf ? o.styleOf(item, i) : null },
    ),
  );
  return col(rows, { gap: o.gap || 0 });
}

/// 表格：表头 + 每行一个 button（整行可点）。`columns` 是列名数组。
function table(rows, columns, opts) {
  const o = opts || {};
  const sep = o.separator || "  ";
  const idOf = o.idOf || ((_, i) => "row-" + i);
  const cell = (r, c) => {
    const v = Array.isArray(r) ? r[c] : r[columns[c]];
    return String(v ?? "");
  };
  const header = PLUGIN.el(
    "text",
    columns.map((c) => span(c, o.headerStyle || "ui.text.directory")),
  );
  const body = (rows || []).map((r, i) =>
    button(
      idOf(r, i),
      columns.map((_, c) => span(cell(r, c), o.cellStyle ?? null)),
      () => o.onSelect && o.onSelect(r, i),
    ),
  );
  return box([col([header].concat(body), { gap: o.gap || 0 })], {
    title: o.title || "",
    width: o.width,
    height: o.height,
    border: o.border || "round",
  });
}

/// 表单：`fields = [{id, label, value?}]` + 提交按钮。
/// `onChange(id, value)` 由 input 的 onChange 触发；`onSubmit(values)` 由按钮触发。
function form(fields, opts) {
  const o = opts || {};
  const state = {};
  const rows = (fields || []).map((f) => {
    state[f.id] = f.value ?? "";
    return row(
      [
        text(f.label || f.id, o.labelStyle || null),
        PLUGIN.el("input", {
          id: "form-" + f.id,
          value: state[f.id],
          width: f.width || o.inputWidth || 24,
          onChange: (v) => {
            state[f.id] = v;
            o.onChange && o.onChange(f.id, v);
          },
        }),
      ],
      { gap: 1 },
    );
  });
  rows.push(
    button(
      "form-submit",
      o.submitLabel || "Submit",
      () => o.onSubmit && o.onSubmit(Object.assign({}, state)),
      { style: o.submitStyle || null },
    ),
  );
  return box([col(rows, { gap: o.gap ?? 1 })], {
    title: o.title || "Form",
    width: o.width,
    height: o.height,
    border: o.border || "round",
  });
}

/// 标签页：每个 tab 一个 button；`active` 用于样式。
function tabs(items, active, opts) {
  const o = opts || {};
  const label = o.label || ((it) => String(it));
  const idOf = o.idOf || ((_, i) => "tab-" + i);
  return row(
    (items || []).map((item, i) =>
      button(
        idOf(item, i),
        " " + label(item, i) + " ",
        () => o.onSelect && o.onSelect(item, i),
        { style: i === active ? o.activeStyle || "ui.selection" : o.style || null },
      ),
    ),
    { gap: o.gap ?? 1 },
  );
}

if (typeof definePlugin === "function") {
  PLUGIN = definePlugin({
    name: "widgets",
    deps: [],
    permissions: {},
    exports: {
      span,
      text,
      button,
      row,
      col,
      box,
      list,
      table,
      form,
      tabs,
    },
  });
}
