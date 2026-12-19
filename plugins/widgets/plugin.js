// widgets —— 兼容壳：共享 UI 构造器已并入 sdk_prelude 的 `plugin.ui`。
// 新代码直接用 `plugin.ui.{box,list,table,form,tabs,...}`；本库保留 `helix.load("widgets")` 入口。
let PLUGIN = null;
const exports = {
  span: (...a) => PLUGIN.ui.span(...a),
  text: (...a) => PLUGIN.ui.text(...a),
  button: (...a) => PLUGIN.ui.button(...a),
  row: (...a) => PLUGIN.ui.row(...a),
  col: (...a) => PLUGIN.ui.col(...a),
  box: (...a) => PLUGIN.ui.box(...a),
  list: (...a) => PLUGIN.ui.list(...a),
  table: (...a) => PLUGIN.ui.table(...a),
  form: (...a) => PLUGIN.ui.form(...a),
  tabs: (...a) => PLUGIN.ui.tabs(...a),
};
if (typeof definePlugin === "function") {
  PLUGIN = definePlugin({
    name: "widgets",
    deps: [],
    permissions: {},
    exports,
  });
}
