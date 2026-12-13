// dapui/lib/workspace.js —— 当前工作区路径缓存与包含判断。
(function () {
  function create({ helix }) {
    let WS_CACHE = { cwd: null, at: 0 };

function workspace_root() {
  const now = Date.now();
  if (WS_CACHE.cwd !== null && now - WS_CACHE.at < 2000) return WS_CACHE.cwd;
  let cwd = "";
  try {
    cwd = String(helix.cwd() || "");
  } catch (e) {
    cwd = "";
  }
  WS_CACHE = { cwd, at: now };
  return cwd;
}


function in_workspace(path) {
  const root = workspace_root();
  if (!root || !path) return true; // 判不了就别乱折叠
  const norm = String(path).replace(/\\/g, "/");
  return norm === root || norm.startsWith(root.endsWith("/") ? root : root + "/");
}



    return { workspace_root, in_workspace };
  }
  if (typeof module !== "undefined" && module.exports) module.exports = { create };
  else if (typeof helix !== "undefined" && helix.export) helix.export({ create });
})();
