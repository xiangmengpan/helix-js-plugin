// plugin-manager/plugin.js — 插件管理器（`:plugin` 命令）的 JS 实现。
//
// 目录名 = 插件名 = `plugin-manager`；注册的命令是 `plugin`，会覆盖 Rust 的同名旧命令。
// `:plugin-load` / `:plugin-reload` 仍是 Rust 独立命令（自举兜底：管理器自己挂了也能用）。
//
// 只用公开插件 API：loaded_plugins / read_file / write_file / write_plugin_file /
// remove_plugin_file / plugins_dir / run / plugin.manifests。
// 安装/更新/删除的**决策**在 JS，核心只提供文件与进程原语。
//
// 覆盖 9 个操作：list|status|install|remove|update|pin|unpin|reload|doctor。
// 插件管理器:装/更新/移除插件 ⇒ 需要 git(process)与读写插件文件(fs_read/fs_write)
helix.plugin("plugin-manager", {
  deps: [],
  version: "0.1",
  schema_version: 1,
  permissions: { process: true, fs_read: true, fs_write: true },
  onUnload: () => {
    if (typeof restore_plugin_api === "function") restore_plugin_api();
  },
});

/// 能力清单查询(`helix.permissions()`):git 操作需要 `process`。
/// 没声明 `permissions` 的插件(legacy)与内置插件恒为 true;声明了但没要 process
/// (或用户 deny)时为 false ⇒ 调用方**明确报错并跳过**,而不是 spawn 一次再收含混失败。
/// try/catch 兼作老编辑器兼容:没有这个 API 时按"可用"处理。
function hasProcess() {
  try { return !!(helix.permissions && helix.permissions().process); } catch (e) { return true; }
}

/// 统一的"没有 process 时"的提示(两处 git 调用共用,措辞一致)
function noProcessMsg(what) {
  return "plugin " + what + ": 当前能力清单没有 process(在 manifest 声明 permissions.process,或用 :js-permission allow <plugin> process)";
}

/// manifest 路径:`helix.plugins_dir()`(= 用户层插件根,`config_dir/plugins`)
function manifestPath() {
  const dir = helix.plugins_dir();
  return dir ? dir + "/manifest.json" : null;
}

/// 合法的插件名：非空、不是 `.`/`..`、不含路径分隔符/NUL。
function safeName(name) {
  return (
    typeof name === "string" &&
    name.length > 0 &&
    name !== "." &&
    name !== ".." &&
    !/[\/\\\0]/.test(name)
  );
}

/// manifest 的 `files` 条目是否属于该插件目录（而不是别的插件/根）。
function entryOwns(name, rel) {
  return typeof rel === "string" && (rel === name || rel.startsWith(name + "/"));
}

/// 读 manifest 的**带错误**版本：缺文件 = 空表；读/解析失败 = ok:false。
function readManifestEx() {
  const p = manifestPath();
  if (!p) return { ok: false, error: "插件目录不可用(helix.plugins_dir() 返回 null)" };
  let entries;
  try {
    entries = helix.read_dir(helix.plugins_dir());
  } catch (e) {
    // 插件根还没建（首次安装）⇒ 当作空；其它错误留给后续写操作报。
    return { ok: true, m: {} };
  }
  if (!entries.some((e) => e.name === "manifest.json")) return { ok: true, m: {} };
  let raw;
  try {
    raw = helix.read_file(p);
  } catch (e) {
    return { ok: false, error: "读 manifest 失败: " + (e && e.message ? e.message : e) };
  }
  try {
    const m = JSON.parse(raw || "{}");
    if (!m || typeof m !== "object" || Array.isArray(m)) {
      throw new Error("顶层必须是对象");
    }
    return { ok: true, m };
  } catch (e) {
    return { ok: false, error: "manifest.json 解析失败: " + (e && e.message ? e.message : e) };
  }
}

/// 写操作专用：解析失败时**明确拒绝写入**，避免把坏 manifest 覆盖成 `{}`。
function manifestForWrite() {
  const r = readManifestEx();
  if (!r.ok) {
    helix.echo("plugin: " + r.error + "（拒绝写入，先修复 manifest.json）");
    return null;
  }
  return r.m;
}

/// 异步操作完成后再读一次 manifest，只合并自己那一条。
/// 为什么需要：install/update 的 clone/pull 可能跑几秒，期间用户完全可能
/// `:plugin remove` / `pin` 或再装一个插件；用命令开始时的快照回写会丢改动。
function manifestForMerge(what) {
  const r = readManifestEx();
  if (!r.ok) {
    helix.echo("plugin " + what + ": " + r.error + "（拒绝写入，先修复 manifest.json）");
    return null;
  }
  return r.m;
}

/// 读 manifest:缺文件/坏 JSON → **空表**(与 Rust 侧 `read_manifest` 的"不崩"语义一致)
/// **同步**读 manifest —— 用 `helix.read_file`(同步,与 `read_dir` 对称)。
/// 为什么强调同步:命令处理函数里跑异步会撞**引擎重入**(`with_engine_slot` 的 `borrow_mut`,
/// 见 docs/history/plugin-layout-migration.md §14)。**读路径全程同步 ⇒ 不产生续体 ⇒ 构造性地避开那一类** ✓
/// (写路径仍需 `write_file_async` —— 因为**没有同步写 API** ✗,见文件头缺口 5)
function readManifest() {
  const r = readManifestEx();
  if (!r.ok) {
    helix.echo("plugin: " + r.error);
    return {};
  }
  return r.m;
}

/// 递归拷贝目录树到插件根（`<stem>/<rel>`），边写边把相对路径记进 `files`。
///
/// 为什么在 JS 侧：它是**决策**（拷哪些、叫什么），不是能力；核心只提供
/// `read_dir`/`read_file`/`write_plugin_file` 三个原语。
/// 空子目录不会建（没有文件要写）—— 对它没意义，也不影响加载（入口固定是 `plugin.js`）。
function copyTree(dir, stem, rel, files) {
  for (const e of helix.read_dir(dir)) {
    const name = e.name;
    // `rel`/`files` 是**插件目录内的相对键**（manifest 里统一用 `/`，跨平台一致）；
    // 但真正的文件系统路径必须走 `helix.path_join` —— Windows 的分隔符是 `\`。
    const r = rel ? rel + "/" + name : name;
    if (e.is_dir) {
      copyTree(helix.path_join(dir, name), stem, r, files);
    } else {
      const src = helix.path_join(dir, name);
      if (typeof helix.copy_plugin_file === "function") {
        // 字节级复制：图标/图片/二进制资源不会被 UTF-8 lossy 破坏。
        helix.copy_plugin_file(src, stem + "/" + r);
      } else {
        // 旧二进制兜底（只能搬文本）。
        helix.write_plugin_file(stem + "/" + r, helix.read_file(src));
      }
      files.push(stem + "/" + r);
    }
  }
}

/// 命令体抽成**独立函数** —— 命令与 `helix.plugin.*` **兼容层**共用同一实现(§13)。
/// `args = [sub, arg]` 让下方 switch 里既有的 `args[1]` 用法**一行都不用改** ✓
function runOp(sub, arg) {
  const args = [sub, arg];
  const pluginRoot = helix.plugins_dir();
  const mp = manifestPath();
  if (!mp || !pluginRoot) {
    helix.echo("plugin: 插件目录不可用(helix.plugins_dir() 返回 null)");
    return;
  }
  switch (sub) {
    case "list": {
      // 第一行与 Rust `:plugin list` **语义一致**:已**加载**的插件
      // (数据源同为 `loaded_scripts()`,所以不会漂移)
      const loaded = (helix.loaded_plugins() || []).slice().sort();
      helix.echo(loaded.length === 0 ? "no plugins loaded" : "plugins: " + loaded.join(", "));
      // 附加一行:manifest 里**已安装**的(便于对照"装了但没加载")
      const m = readManifest() || {};
      const installed = Object.keys(m).sort();
      // **总是**输出这一行(含 0 条)—— 三个理由:
      // ① 它是 JS 侧独有的(**Rust 的 list 只输出一行**)⇒ 可作 §15 判据的判别标志 ✓
      // ② "装了但没加载"与"没装"都能一眼看出,比只在非空时输出更有用 ✓
      // ③ 判据**不再依赖 manifest 是否存在** ⇒ 测试不受"插件根是进程全局"的顺序影响 ✓
      helix.echo("installed(" + installed.length + "): " + installed.join(", "));
      // 附加一行:静态 manifest(plugin.json) —— 只列真的带 manifest 的插件;
      // 非法 manifest 用 `!` 标出(详细错误留给 `helix.plugin.manifests()`)。
      // 用 typeof 守卫:旧编辑器没有这个 API 时回退为 0 条,而不是整个 list 失败。
      let manifests = [];
      try {
        manifests =
          typeof helix.plugin.manifests === "function" ? helix.plugin.manifests() : [];
      } catch (e) {
        manifests = [];
      }
      const withM = manifests.filter((m) => m && m.has_manifest);
      const detail = withM
        .map(
          (m) =>
            m.name +
            "→" +
            (m.error ? "!" : m.lazy ? "lazy" : m.loaded ? "loaded" : m.main || "plugin.js")
        )
        .join(", ");
      helix.echo("manifests(" + withM.length + "): " + detail);
      break;
    }
    case "status": {
      // **逐字对齐 Rust**:`"{N} plugins loaded from {dir}, {M} installed ({G} git, {P} pinned)"`
      // (集成测试断言状态里含 "loaded" 与 "installed" —— 文案漂移会让测试红)
      const loaded = (helix.loaded_plugins() || []).length;
      const m = readManifest() || {};
      const entries = Object.values(m);
      const git = entries.filter((e) => e && e.kind === "git").length;
      const pinned = entries.filter((e) => e && e.pinned).length;
      helix.echo(
        loaded +
          " plugins loaded from " +
          mp +
          ", " +
          entries.length +
          " installed (" +
          git +
          " git, " +
          pinned +
          " pinned)"
      );
      break;
    }
    case "remove": {
      const name = args[1];
      if (!name) {
        helix.echo("usage: plugin remove <name>");
        break;
      }
      if (!safeName(name)) {
        helix.echo("plugin remove: 非法插件名 " + JSON.stringify(name));
        break;
      }
      const m = manifestForWrite();
      if (!m) break;
      const e = m[name];
      if (!e) {
        // **同步路径,直接抛错** ⇒ 立即上屏 ✓(异步时 throw 会变 rejected promise,上不了 ✗)
        // 文案对齐 Rust 的 `failed to remove`(集成用例断言的就是它)
        throw new Error("failed to remove '" + name + "': not installed");
      }
      // 只允许删**本插件目录内**的条目；坏 manifest/路径穿越直接拒绝。
      const files = [];
      for (const rel of e.files || []) {
        if (!entryOwns(name, rel)) {
          helix.echo("plugin remove: 拒绝越界条目 " + JSON.stringify(rel) + "（不属于 " + name + "）");
          continue;
        }
        files.push(rel);
      }
      // 先写 manifest：写失败 ⇒ 一个文件都不删（避免半删除）。
      delete m[name];
      try {
        helix.write_file(manifestPath(), JSON.stringify(m, null, 2));
      } catch (err) {
        helix.echo("plugin remove: manifest 写入失败: " + err);
        break;
      }
      let n = 0;
      let failed = 0;
      for (const rel of files) {
        try {
          if (helix.remove_plugin_file(rel)) n++;
        } catch (err) {
          failed++;
        }
      }
      // 等价于 Rust 的 remove_orphan:整棵目录也删掉(同样限域)
      try {
        helix.remove_plugin_file(name);
      } catch (err) {
        failed++;
      }
      helix.echo(
        "已移除 '" +
          name +
          "'(" +
          n +
          " 个文件;manifest 已更新" +
          (failed ? ";" + failed + " 个删除失败" : "") +
          ")"
      );
      break;
    }
    case "install": {
      const arg = args[1];
      if (!arg) {
        helix.echo("usage: plugin install <path|git-url>");
        break;
      }
      const m = manifestForWrite();
      if (!m) break;
      const now = new Date().toISOString();
      const isGit = /^[a-z+]+:\/\//i.test(arg) || arg.endsWith(".git");
      let installedName = null;

      if (isGit) {
        if (!hasProcess()) {
          helix.echo(noProcessMsg("install"));
          break;
        }
        // git 源:名字取 URL 末段(去掉 .git),clone 到 <plugins>/<name>
        // 末段用 path_name：`arg.split("/").pop()` 在 Windows 上切不开 `C:\a\b`
        const base = (helix.path_name(arg) || arg).replace(/\.git$/, "");
        if (!safeName(base)) {
          helix.echo("plugin install: 无法从 URL 得到合法插件名 " + JSON.stringify(base));
          break;
        }
        const dest = helix.path_join(pluginRoot, base);
        // clone 可能几秒 ⇒ spawn 异步执行；onExit 的插件 owner 由核心绑定，
        // 因此回调里还能写 manifest（run_async 的 .then 做不到这一点）。
        // argv 形态：不经 shell ⇒ 路径里有空格/引号/`%` 都不用转义，Windows 同样成立。
        helix.echo("plugin install: cloning " + arg + " …");
        helix.spawn({
          cmd: ["git", "clone", "--depth", "1", arg, dest],
          onChunk: () => {},
          onExit: (code) => {
            if (code !== 0) {
              helix.echo("plugin install: git clone 失败 (exit " + code + ")");
              return;
            }
            // clone 期间用户可能改过 manifest ⇒ 完成时重读，只合并本插件条目。
            const fresh = manifestForMerge("install");
            if (!fresh) {
              try {
                helix.remove_plugin_file(base);
              } catch (_) {}
              return;
            }
            fresh[base] = {
              source: arg,
              kind: "git",
              installed_at: now,
              pinned: false,
              files: [base],
            };
            // git 分支也必须落 manifest，否则 list/remove/update 都看不到它。
            try {
              helix.write_file(manifestPath(), JSON.stringify(fresh, null, 2));
            } catch (e) {
              try {
                helix.remove_plugin_file(base);
              } catch (_) {}
              helix.echo("plugin install: manifest 写入失败，已回滚 clone: " + e);
              return;
            }
            helix.echo("installed '" + base + "', 请 :plugin-reload 生效");
          },
        });
        return; // 完成提示在 onExit 里；不要落到下面的同步 installed 行
      } else {
        // 本地路径:文件 → <name>/plugin.js;目录 → 递归复制其内容
        const base = helix.path_name(arg) || arg;
        let entries;
        try {
          entries = helix.read_dir(arg); // 同步;**文件 → []**、目录 → 子项、非法路径 → throw
        } catch (e) {
          // **逐字对齐 Rust**:`plugin install: invalid path or git url '{arg}'`
          // (集成测试断言状态里含 "invalid")
          helix.echo("plugin install: invalid path or git url '" + arg + "'");
          break;
        }
        // 目录保留原名（`foo.bar/` 不能变成 `foo`）；只有单文件才去扩展名。
        const isFile = entries.length === 0;
        let stem = base;
        let fileText = null;
        if (isFile) {
          try {
            fileText = helix.read_file(arg);
            stem = base.replace(/\.[^.]+$/, "");
          } catch (e) {
            helix.echo("plugin install: 不是文件或目录为空 '" + arg + "'");
            break;
          }
        }
        if (!safeName(stem)) {
          helix.echo("plugin install: 派生出的插件名不合法 " + JSON.stringify(stem));
          break;
        }
        // `files` 同时是 manifest 的卸载清单与**失败回滚**的依据 ⇒ 写一个记一个。
        const files = [];
        try {
          if (isFile) {
            helix.write_plugin_file(stem + "/plugin.js", fileText);
            files.push(stem + "/plugin.js");
          } else {
            copyTree(arg, stem, "", files);
            if (files.length === 0) throw new Error("目录里没有可安装的文件");
          }
          m[stem] = { source: arg, kind: "local", installed_at: now, pinned: false, files: files };
          helix.write_file(manifestPath(), JSON.stringify(m, null, 2));
        } catch (e) {
          // 回滚：删掉已写入的文件（`remove_plugin_file` 幂等），不留孤儿目录
          for (const f of files) {
            try { helix.remove_plugin_file(f); } catch (_) {}
          }
          try { helix.remove_plugin_file(stem); } catch (_) {}
          const msg = e && e.message ? e.message : String(e);
          helix.echo("plugin install: 拷贝失败，已回滚: " + msg);
          break;
        }
        installedName = stem;
      }
      helix.echo("installed '" + installedName + "', 请 :plugin-reload 生效");
      break;
    }
    case "pin":
    case "unpin": {
      // 语义照抄 Rust:必须已安装 · **仅 git 插件** · `entry.pinned = (sub == "pin")` · 写 manifest
      const name = args[1];
      if (!name) {
        helix.echo("usage: plugin " + sub + " <name>");
        break;
      }
      const m = manifestForWrite();
      if (!m) break;
      const e = m[name];
      if (!e) {
        helix.echo("plugin " + sub + ": '" + name + "' not installed");
        break;
      }
      if (e.kind !== "git") {
        helix.echo("plugin " + sub + ": only git plugins can be pinned");
        break;
      }
      e.pinned = sub === "pin";
      try {
        helix.write_file(manifestPath(), JSON.stringify(m, null, 2));
      } catch (err) {
        helix.echo("plugin " + sub + ": manifest 写入失败: " + err);
        break;
      }
      helix.echo(sub + "ned '" + name + "'"); // 对齐 Rust 的 "{sub}ned '{name}'"
      break;
    }
    case "update": {
      // 语义照抄 Rust:git 源 → fetch + ff-only 合并,记录新 HEAD;
      // **`pinned` 的跳过**(manifest 注释写明 "pinned: true = update 跳过")
      const only = args[1];
      const m = manifestForWrite();
      if (!m) break;
      const targets = only ? [only] : Object.keys(m);
      const gitTargets = [];
      for (const t of targets) {
        const e = m[t];
        if (!e) {
          helix.echo("plugin update: '" + t + "' not installed");
          continue;
        }
        if (e.kind !== "git" || e.pinned) continue;
        gitTargets.push(t);
      }
      if (gitTargets.length > 0 && !hasProcess()) {
        helix.echo(noProcessMsg("update"));
        break;
      }
      const commits = Object.create(null);
      const finish = () => {
        // pull 期间用户可能 remove/pin/install 过别的插件 ⇒ 重读后只合并 commit。
        const fresh = manifestForMerge("update");
        if (!fresh) return;
        let applied = 0;
        for (const t of Object.keys(commits)) {
          if (fresh[t] && fresh[t].kind === "git") {
            fresh[t].commit = commits[t];
            applied++;
          }
        }
        try {
          helix.write_file(manifestPath(), JSON.stringify(fresh, null, 2));
          helix.echo("updated " + applied + " plugin(s)");
        } catch (err) {
          helix.echo("plugin update: manifest 写入失败: " + err);
        }
      };
      // 一个接一个：`git pull --ff-only` 单命令完成 fetch+merge；spawn 的 onExit
      // 带插件 owner。下一步用 defer 调度，避免在 onExit 里直接再 spawn 造成嵌套回调。
      const step = (i) => {
        if (i >= gitTargets.length) {
          finish();
          return;
        }
        const t = gitTargets[i];
        const dir = helix.path_join(pluginRoot, t);
        const next = () => {
          if (helix.defer) helix.defer(() => step(i + 1), 0);
          else step(i + 1);
        };
        helix.spawn({
          cmd: ["git", "-C", dir, "pull", "--ff-only", "--quiet"],
          onChunk: () => {},
          onExit: (code) => {
            if (code !== 0) {
              helix.echo("plugin update: " + t + " 失败 (exit " + code + ")");
              next();
              return;
            }
            try {
              // rev-parse 是本地的毫秒级操作；放在 onExit 里同步拿 HEAD。
              const head = helix.run(["git", "-C", dir, "rev-parse", "HEAD"]);
              commits[t] = (head || "").trim();
            } catch (err) {
              helix.echo("plugin update: " + t + " 失败: " + err);
            }
            next();
          },
        });
      };
      step(0);
      return;
    }
    case "reload":
      // 委派给 Rust 的独立命令(本步不搬它 —— 自举兜底)
      // 热重载**入队**（核心在命令边界执行），与 `:plugin-reload` 同一实现
      helix.reload_plugins();
      break;
    case "doctor": {
      // 跨插件冲突诊断（只读）：manifest 之间 / manifest 与现有命令表
      const manifests =
        typeof helix.plugin.manifests === "function" ? helix.plugin.manifests() : [];
      const problems = [];
      const cmdOwners = new Map();
      const kmOwners = new Map();
      const kmTargets = [];
      for (const m of manifests) {
        if (!m) continue;
        // 解析失败的 manifest 在快照里 has_manifest=false 且 error 有值：
        // 必须先看 error，否则非法 manifest 会被静默跳过。
        if (m.error) {
          problems.push(m.name + ": manifest 非法（" + m.error + "）");
          continue;
        }
        if (!m.has_manifest) continue;
        for (const c of m.commands || []) {
          if (!cmdOwners.has(c)) cmdOwners.set(c, []);
          cmdOwners.get(c).push(m.name);
        }
        for (const km of m.keymaps || []) {
          const slot = km.mode + ":" + km.key;
          if (!kmOwners.has(slot)) kmOwners.set(slot, []);
          kmOwners.get(slot).push(m.name + "→" + km.command);
          kmTargets.push({ name: m.name, slot, command: km.command });
        }
      }
      for (const [name, owners] of cmdOwners) {
        if (owners.length > 1)
          problems.push("命令 " + name + " 被多个 manifest 声明: " + owners.join(","));
      }
      for (const [slot, owners] of kmOwners) {
        if (owners.length > 1)
          problems.push("键位 " + slot + " 被多个 manifest 声明: " + owners.join(","));
      }
      // 与现有命令表（native + 已注册 JS）比对；老编辑器没有 command.list 就跳过
      try {
        const existing = new Map((helix.command.list() || []).map((c) => [c.name, c]));
        for (const [name, owners] of cmdOwners) {
          const c = existing.get(name);
          if (!c) continue;
          if (c.source === "native")
            problems.push("命令 " + name + " 与 native 命令冲突（" + owners.join(",") + "）");
          else if (c.owner && !owners.includes(c.owner))
            problems.push(
              "命令 " + name + " 归 " + c.owner + "，但 manifest 声明者: " + owners.join(",")
            );
        }
        // manifest 的 keymap 指向一个根本没注册的命令：绑定了也按不出东西
        for (const km of kmTargets) {
          if (!existing.has(km.command)) {
            problems.push(
              "键位 " + km.slot + " 属于 " + km.name + "，但命令 " + km.command + " 未注册"
            );
          }
        }
      } catch (e) {
        /* 旧编辑器无 command.list：只做 manifest 之间的检查 */
      }
      if (problems.length === 0) {
        helix.echo("plugin doctor: no conflicts");
      } else {
        helix.echo("plugin doctor: " + problems.length + " 个问题");
        for (const p of problems) helix.echo("  · " + p);
      }
      break;
    }
    default:
      helix.echo(
        "plugin: 已实现 list|status|install|remove|update|pin|unpin|reload|doctor(9/9)"
      );
  }
}

// ── 命令壳:从键入参数取 sub/arg,交给共享实现 ──
// 命令名是 `plugin`（覆盖 Rust 旧命令）；插件目录/owner 是 `plugin-manager`。
helix.register_command("plugin", () => {
  const a = helix.command_args();
  runOp(a[0] || "status", a[1]);
}, '插件管理面板（加载/卸载/重载）');

// ── 兼容层:原生 `helix.plugin` 对象可挂/可覆盖既有属性 ──
// 迁移后由 JS 侧提供这三个入口 ⇒ **公开 API `helix.plugin.*` 不变更** ✓
// `__hx_shim` 供测试断言"走的确实是 JS 兼容层"(否则分不清新旧实现)。
const PREV_PLUGIN_API = {
  install: helix.plugin.install,
  update: helix.plugin.update,
  remove: helix.plugin.remove,
};
function restore_plugin_api() {
  for (const k of ["install", "update", "remove"]) {
    if (PREV_PLUGIN_API[k] === undefined) {
      try { delete helix.plugin[k]; } catch (e) {}
    } else {
      helix.plugin[k] = PREV_PLUGIN_API[k];
    }
  }
}
helix.plugin.install = (arg) => runOp("install", arg);
helix.plugin.update = (name) => runOp("update", name);
helix.plugin.remove = (name) => runOp("remove", name);
helix.plugin.install.__hx_shim = true;
