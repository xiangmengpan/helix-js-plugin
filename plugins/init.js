// helix 插件入口（启动文件，helix 自动加载 ~/.config/helix/init.js）：
// 只列功能插件,**全部按名字点名**(裸名 → <name>/plugin.js,见 docs/plugin-layout.md §3.3)。
// 内置插件约定：plugins/<name>/plugin.js（详见 docs/plugin-layout.md）。
// ── 插件加载包装:单个插件失败**不应**拖垮整个 init.js ──
// (实测事故:某条 load 抛错 → init.js 整体失败 → 下面所有插件都不加载,
//  于是一次版本错配变成"插件全灭"。Neovim 也不会因一个插件报错就让其余全不加载。)
// 报错到状态栏,然后继续。
function safe_load(p) {
  try {
    return helix.load(p);   // 内部必须用原生 helix.load(否则自己调自己 → 栈溢出)
  } catch (e) {
    helix.echo("插件 " + p + " 加载失败: " + (e && e.message ? e.message : e));
    return null;
  }
}

safe_load("tutor");
safe_load("plugin-manager");
safe_load("dashboard"); // 启动屏(LazyVim 风格,buffer 式)—— 已验证"离开即解绑" ✓
safe_load("picker"); // 内置 picker 的统一渲染层(核心原生 picker 保留为 fallback)
safe_load("commandline"); // 内置命令行统一渲染层(核心原生 Prompt 保留为 fallback)
safe_load("statusline"); // 内置状态栏统一外观(核心默认状态栏保留为 fallback)
safe_load("which-key"); // 内置键位提示(核心原生 Info 提示保留为 fallback)
safe_load("filetree");

// 方案 3 可选：状态栏 mode 图标（整行替换默认状态栏，默认不启用）
// definePlugin({ name: "my-status", templates: { statusline: ({ mode, path }) => {
//   const name = path ? path.split("/").pop() : "";
//   return (helix.icons.mode(mode) + " " + name).trim();
// });

// 可选键位绑定（默认不绑，避免与既有键位冲突）
// helix.map("normal", "C-e", "filetree");
// helix.map("normal", "space-t", "term");       // 底部终端（核心 :term）

// picker 插件已默认加载；如需把默认键改成插件源（可选）：
// helix.map("normal", "space-f", () => helix.picker.run("files"));
// helix.map("normal", "space-g", () => helix.picker.run("grep"));
