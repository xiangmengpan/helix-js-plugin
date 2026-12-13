// dapui/lib/commands.js —— 命令注册入口。
// 现在只做集中注册与元数据记录；后续可把命令实现按功能域迁出，
// plugin.js 不需要再直接依赖 helix.register_command。
(function () {
  function create(helix) {
    const docs = new Map();
    function register(name, fn, doc) {
      docs.set(name, doc || "");
      helix.register_command(name, fn, doc);
    }
    function names() {
      return Array.from(docs.keys());
    }
    return { register, names, docs };
  }
  const API = { create };
  if (typeof module !== "undefined" && module.exports) module.exports = API;
  else if (typeof helix !== "undefined" && helix.export) helix.export(API);
})();
