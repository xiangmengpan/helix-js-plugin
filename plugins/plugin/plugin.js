// plugin/plugin.js — 插件管理器(`:plugin`)的 **JS 侧实现,第 1 步**。
//
// ## 为什么命令名暂时叫 `plugin-js`
// `:plugin` 是**一个命令名** —— JS 注册 `plugin` 会**遮挡** Rust 的同名命令。
// 而 Rust 侧的 `install`/`remove`/`status` 还没迁完 → 现在抢占会让那些子命令**直接失效**。
// 所以先挂临时名验证行为,等子命令补齐后**一次性改名**(见 docs/plugin-layout.md §12.2)。
//
// ## 本步覆盖(只用**现有** API,不新增接口)
//   `list`   —— 列出 **manifest 里已安装**的插件(注意:与 Rust 的 `list`(=已**加载**)语义不同,见下)
//   `status` —— 报告插件目录与 manifest 状态
//   `reload` —— **委派**给 Rust 的 `:plugin-reload`(独立命令,零新增)
//
// ## 已勘明的缺口(如实标注,不假装完整)
//   1. ~~子命令只覆盖 5 个~~ → **已覆盖全部 8 个**(`list|install|remove|reload|status|update|pin|unpin`)。
//      注:Rust 的 usage 文案只写了 5 个(实现 > 文档),所以清单是**读 dispatcher** 得到的。
//   2. ~~list 语义只能给"已安装"~~ → **缺口已关闭**:新增 `helix.loaded_plugins()` 后,
//      数据源与 Rust `:plugin list` **完全相同**(都是 `loaded_scripts()`),所以 `list` 语义天然一致;
//      "已安装"(manifest)作为**附加**一行给出,不混淆两者。
//   3. ~~`install` 被挡住~~ → **已解锁**:新增限域接口 `helix.write_plugin_file(rel, text)`
//      (父目录按需创建;只相对路径、拒 `..`)后,本地文件/目录安装可在 JS 侧完成;
//      git 源走 `helix.run(["git","clone", …])`（argv 形态，不经 shell ⇒ 跨平台、免转义）。
//   5. **缺同步写 API**:`helix-js` 只有 `write_file_async` ✗ ⇒ **写路径**(install/remove/pin/update)
//      仍须 `await`。**读路径已全程同步**(`helix.read_file`,本轮新增)⇒ 只读流程(`list`/`status`)
//      不再产生续体,**构造性地**避开 §14 的引擎重入 ✓。要彻底解决,需再加同步 `write_file`。
//   4. **布局不一致(实测)**:Rust `install_target` 装进 `plugins/**features**/<name>`(旧路径),
//      而当前仓库布局是 `plugins/<name>/`。搬迁时应统一到现有布局,别把旧路径带过去。
// 插件管理器:装/更新/移除插件 ⇒ 需要 git(process)与读写插件文件(fs_read/fs_write)
helix.plugin("plugin-manager", {
  deps: [],
  version: "0.1",
  schema_version: 1,
  permissions: { process: true, fs_read: true, fs_write: true },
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

/// 读 manifest:缺文件/坏 JSON → **空表**(与 Rust 侧 `read_manifest` 的"不崩"语义一致)
/// **同步**读 manifest —— 用 `helix.read_file`(同步,与 `read_dir` 对称)。
/// 为什么强调同步:命令处理函数里跑异步会撞**引擎重入**(`with_engine_slot` 的 `borrow_mut`,
/// 见 docs/plugin-layout.md §14)。**读路径全程同步 ⇒ 不产生续体 ⇒ 构造性地避开那一类** ✓
/// (写路径仍需 `write_file_async` —— 因为**没有同步写 API** ✗,见文件头缺口 5)
function readManifest() {
  const p = manifestPath();
  if (!p) return null;
  let raw;
  try {
    raw = helix.read_file(p);
  } catch (e) {
    return {}; // 缺文件
  }
  if (!raw) return {};
  try {
    const m = JSON.parse(raw);
    return m && typeof m === "object" ? m : {};
  } catch (e) {
    return {}; // 坏 JSON → 空(对齐 Rust)
  }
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
      helix.write_plugin_file(stem + "/" + r, helix.read_file(helix.path_join(dir, name)));
      files.push(stem + "/" + r);
    }
  }
}

/// 命令体抽成**独立函数** —— 命令与 `helix.plugin.*` **兼容层**共用同一实现(§13)。
/// `args = [sub, arg]` 让下方 switch 里既有的 `args[1]` 用法**一行都不用改** ✓
function runOp(sub, arg) {
  const args = [sub, arg];
  const mp = manifestPath();
  if (!mp) {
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
      const m = (readManifest()) || {};
      const e = m[name];
      if (!e) {
        // **同步路径,直接抛错** ⇒ 立即上屏 ✓(异步时 throw 会变 rejected promise,上不了 ✗)
        // 文案对齐 Rust 的 `failed to remove`(集成用例断言的就是它)
        throw new Error("failed to remove '" + name + "': not installed");
      }
      // 逐个删 manifest 记录的文件(**限域**:remove_plugin_file 只接受相对路径、拒 `..`)
      let n = 0;
      for (const rel of e.files || []) {
        try {
          if (helix.remove_plugin_file(rel)) n++;
        } catch (err) {
          /* 单个失败不中断(与 Rust 的 remove_files 一致:尽力而为) */
        }
      }
      // 等价于 Rust 的 remove_orphan:整棵目录也删掉(同样限域)
      try {
        helix.remove_plugin_file(name);
      } catch (err) {}
      delete m[name];
      try {
        helix.write_file(manifestPath(), JSON.stringify(m, null, 2));
      } catch (err) {
        helix.echo("plugin remove: manifest 写入失败: " + err);
        break;
      }
      helix.echo("已移除 '" + name + "'(" + n + " 个文件;manifest 已更新)");
      break;
    }
    case "install": {
      const arg = args[1];
      if (!arg) {
        helix.echo("usage: plugin install <path|git-url>");
        break;
      }
      const m = (readManifest()) || {};
      const now = new Date().toISOString();
      const isGit = /^[a-z+]+:\/\//i.test(arg) || arg.endsWith(".git");

      if (isGit) {
        if (!hasProcess()) {
          helix.echo(noProcessMsg("install"));
          break;
        }
        // git 源:名字取 URL 末段(去掉 .git),clone 到 <plugins>/<name>
        // 末段用 path_name：`arg.split("/").pop()` 在 Windows 上切不开 `C:\a\b`
        const base = (helix.path_name(arg) || arg).replace(/\.git$/, "");
        const dest = helix.path_join(mp, base);
        try {
          // argv 形态：不经 shell ⇒ 路径里有空格/引号/`%` 都不用转义，Windows 同样成立
          helix.run(["git", "clone", "--depth", "1", arg, dest]);
        } catch (e) {
          helix.echo("plugin install: git clone 失败: " + e);
          break;
        }
        m[base] = { source: arg, kind: "git", installed_at: now, pinned: false, files: [base] };
      } else {
        // 本地路径:文件 → <name>/plugin.js;目录 → 递归复制其内容
        const base = helix.path_name(arg) || arg;
        const stem = base.replace(/\.[^.]+$/, "");
        let entries;
        try {
          entries = helix.read_dir(arg); // 同步;**文件 → []**、目录 → 子项、非法路径 → throw
        } catch (e) {
          // **逐字对齐 Rust**:`plugin install: invalid path or git url '{arg}'`
          // (集成测试断言状态里含 "invalid")
          helix.echo("plugin install: invalid path or git url '" + arg + "'");
          break;
        }
        // 单文件 → `<stem>/plugin.js`；目录 → **递归**整棵树。
        // `files` 同时是 manifest 的卸载清单与**失败回滚**的依据 ⇒ 写一个记一个。
        const files = [];
        try {
          if (entries.length === 0) {
            const txt = helix.read_file(arg);
            helix.write_plugin_file(stem + "/plugin.js", txt);
            files.push(stem + "/plugin.js");
          } else {
            copyTree(arg, stem, "", files);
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
      }
      const installed = Object.keys(m).pop();
      helix.echo("installed '" + installed + "', 请 :plugin-reload 生效");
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
      const m = (readManifest()) || {};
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
      const m = (readManifest()) || {};
      const targets = only ? [only] : Object.keys(m);
      let n = 0;
      for (const t of targets) {
        const e = m[t];
        if (!e) {
          helix.echo("plugin update: '" + t + "' not installed");
          continue;
        }
        if (e.kind !== "git" || e.pinned) continue;
        if (!hasProcess()) {
          helix.echo(noProcessMsg("update"));
          break;
        }
        const dir = helix.path_join(mp, t);
        try {
          // `&&` 串联换成两条 argv：不经 shell，失败语义仍由各自 throw 表达
          helix.run(["git", "-C", dir, "fetch", "--quiet"]);
          helix.run(["git", "-C", dir, "merge", "--ff-only", "--quiet", "FETCH_HEAD"]);
          const head = helix.run(["git", "-C", dir, "rev-parse", "HEAD"]);
          e.commit = (head || "").trim();
          n++;
        } catch (err) {
          helix.echo("plugin update: " + t + " 失败: " + err);
        }
      }
      try {
        helix.write_file(manifestPath(), JSON.stringify(m, null, 2));
      } catch (err) {
        helix.echo("plugin update: manifest 写入失败: " + err);
        break;
      }
      helix.echo("updated " + n + " plugin(s)");
      break;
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
      for (const m of manifests) {
        if (!m || !m.has_manifest) continue;
        if (m.error) {
          problems.push(m.name + ": manifest 非法（" + m.error + "）");
          continue;
        }
        for (const c of m.commands || []) {
          if (!cmdOwners.has(c)) cmdOwners.set(c, []);
          cmdOwners.get(c).push(m.name);
        }
        for (const km of m.keymaps || []) {
          const slot = km.mode + ":" + km.key;
          if (!kmOwners.has(slot)) kmOwners.set(slot, []);
          kmOwners.get(slot).push(m.name + "→" + km.command);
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
        "plugin-js: 已实现 list|status|install|remove|update|pin|unpin|reload|doctor(9/9,见 §12.2)"
      );
  }
}

// ── 命令壳:从键入参数取 sub/arg,交给共享实现 ──
// (命令名仍为临时名 `plugin-js`;正式改名与删 Rust 是**一次原子改动**,见 §12.2/§15)
helix.register_command("plugin", () => {
  const a = helix.command_args();
  runOp(a[0] || "status", a[1]);
}, '插件管理面板（加载/卸载/重载）');

// ── 兼容层(§13;探测已证:原生 `helix.plugin` 对象可挂、也可覆盖既有属性)──
// 迁移后由 JS 侧提供这三个入口 ⇒ **公开 API `helix.plugin.*` 不变更** ✓
// `__hx_shim` 供测试断言"走的确实是 JS 兼容层"(否则分不清新旧实现)。
helix.plugin.install = (arg) => runOp("install", arg);
helix.plugin.update = (name) => runOp("update", name);
helix.plugin.remove = (name) => runOp("remove", name);
helix.plugin.install.__hx_shim = true;
