//! `cargo xtask sync-runtime` —— 把**源**（仓库 `plugins/`）镜像到运行时副本。
//!
//! ## 由来（旧脚本的头注释原话）
//!
//! `<runtime>/plugins` 与 `<config>/plugins` 都是**手工拷贝**的副本 ⇒ 改了源却忘同步，
//! 插件行为"没变化"。后来固化成 `plugins/tools/sync_runtime.sh`。现在把它搬进 Rust：
//! 脚本本身是 POSIX，Windows 用户走不了 —— 而这条恰恰是 Windows 最需要的（内置插件里
//! `helix.d.ts` 只影响补全，改了不同步**看不出来**）。
//!
//! ## 语义（与旧脚本逐条对齐，有意保守）
//!
//! 1. **只更新已存在的目标文件，不新建**（同步会跑在用户已配置好的目录上，不该往里塞新东西）；
//! 2. 例外：**已存在**的插件目录下可以新增文件（典型 `<plugin>/tests/*.js`）——
//!    因为 `cargo xtask api-check` 会逐文件比对这些副本；
//! 3. 覆盖范围 = 分发面：根级 `*.js|*.json|*.md|*.d.ts`、`<plugin>/*.js|*.json|*.md`、
//!    `<plugin>/tests/*.js`；跳过 `tools/`、`examples/`（开发用，不分发）；
//! 4. 逐文件比对（旧脚本 `cmp -s`）后才写，输出每条更新 + 计数；
//! 5. **只对内置层（runtime 根）清理源已不存在的顶层插件目录**（跳过点目录、`node_modules`
//!    与源里仍存在的目录）；用户层（`<config>/plugins`）不删任何目录，避免误删用户自己装的插件。
//!    `--dry-run` 只报告待删目录，不落盘。
//!
//! 首次安装请用 `install-plugins`（它建目录、建新文件）。

use std::path::{Path, PathBuf};

use crate::tasks::plugins_fs;
use crate::DynError;

pub fn run(args: Vec<String>) -> Result<(), DynError> {
    let opts = plugins_fs::parse(args)?;
    let src = crate::path::plugins_source();
    if !src.is_dir() {
        return Err(format!("找不到源目录: {}", src.display()).into());
    }

    // 两个根：内置层（runtime）在前、用户层（config）殿后 —— 加载顺序即覆盖顺序。
    // 只清理内置层的过期插件目录：用户层可能有用户自己装的插件，不能按源目录删除。
    let roots = [
        (plugins_fs::runtime_root(&opts), true),
        (plugins_fs::config_root(&opts), false),
    ];
    let files = distribution_files(&src)?;

    for (root, prune_stale) in roots {
        let dst = root.join("plugins");
        sync_root(&src, &dst, &files, prune_stale, opts.dry_run)?;
    }
    Ok(())
}

fn sync_root(
    src: &Path,
    dst: &Path,
    files: &[PathBuf],
    prune_stale: bool,
    dry_run: bool,
) -> Result<(), DynError> {
    if !dst.is_dir() {
        println!("  跳过(不存在): {}", dst.display());
        return Ok(());
    }
    let mut n = 0usize;
    for rel in files {
        let to = dst.join(rel);
        // 顶层（插件目录名或根级文件名）：用来判「这个插件在目标里已经装过了吗」
        let Some(top) = rel.iter().next() else {
            continue;
        };
        let exists = to.exists();
        if !exists && !dst.join(top).exists() {
            continue; // 目标里没有这个插件 ⇒ 不是同步的活（首次安装交给 install-plugins）
        }
        if exists && plugins_fs::same_contents(&src.join(rel), &to) {
            continue;
        }
        plugins_fs::install_file(&src.join(rel), &to, dry_run)?;
        n += 1;
        let verb = if exists { "更新" } else { "新增" };
        let dry = if dry_run {
            "（dry-run，未写入）"
        } else {
            ""
        };
        println!("  {verb} {} → {}{dry}", rel.display(), dst.display());
    }
    let dry = if dry_run { "（dry-run）" } else { "" };
    println!("  {}: 更新 {n} 个文件{dry}", dst.display());
    if prune_stale {
        let removed = prune_stale_plugin_dirs(src, dst, dry_run)?;
        println!("  {}: 清理过期插件目录 {removed} 个{dry}", dst.display());
    }
    Ok(())
}

/// 列出 `<dst>` 下源目录已不存在的顶层插件目录（只认真实目录，跳过点目录与 `node_modules`）。
fn stale_plugin_dirs(src: &Path, dst: &Path) -> Result<Vec<String>, DynError> {
    let mut stale = Vec::new();
    for entry in std::fs::read_dir(dst)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue; // 符号链接/根级文件不属于插件目录镜像
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if src.join(&name).exists() {
            continue;
        }
        stale.push(name);
    }
    stale.sort();
    Ok(stale)
}

fn prune_stale_plugin_dirs(src: &Path, dst: &Path, dry_run: bool) -> Result<usize, DynError> {
    let stale = stale_plugin_dirs(src, dst)?;
    for name in &stale {
        let path = dst.join(name);
        if dry_run {
            println!(
                "  删除(源已不存在) {}: {}（dry-run，未删除）",
                name,
                path.display()
            );
        } else {
            std::fs::remove_dir_all(&path)?;
            println!("  删除(源已不存在) {}: {}", name, path.display());
        }
    }
    Ok(stale.len())
}

/// 枚举「分发面」的相对路径（与旧 `.sh` 的 glob 集合逐条对应）。
///
/// 只收录明确分发的面：根级脚本/声明、`<plugin>/*.js|json|md`、`<plugin>/tests/*.js`
/// 以及 `<plugin>/lib/` 下的私有模块（它们随插件一起加载/重载，必须与源同步）。
/// `tools/`、`examples/` 与任意其它目录仍不自动分发。
fn distribution_files(src: &Path) -> Result<Vec<PathBuf>, DynError> {
    let mut out = Vec::new();
    let root_exts = ["js", "json", "md"];

    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name == "tools" || name == "examples" {
                continue; // 开发用，不随软件分发
            }
            push_with_ext(&mut out, &path, src, &["js", "json", "md"])?;
            // `<plugin>/tests/*.js`（api-check 会比对它们）
            let tests = path.join("tests");
            if tests.is_dir() {
                push_with_ext(&mut out, &tests, src, &["js"])?;
            }
            // `<plugin>/lib/**` 私有模块（入口用 `helix.load("./lib/...")` 加载）
            let lib = path.join("lib");
            if lib.is_dir() {
                push_tree_files(&mut out, &lib, src)?;
            }
        } else if root_exts.iter().any(|e| name.ends_with(&format!(".{e}")))
            || name.ends_with(".d.ts")
        {
            out.push(PathBuf::from(&name));
        }
    }
    out.sort();
    Ok(out)
}

/// 递归推入目录下的全部文件（相对 `root`）。
fn push_tree_files(out: &mut Vec<PathBuf>, dir: &Path, root: &Path) -> Result<(), DynError> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            push_tree_files(out, &path, root)?;
        } else if path.is_file() {
            out.push(path.strip_prefix(root)?.to_path_buf());
        }
    }
    Ok(())
}

/// 把 `dir` 下扩展名属于 `exts` 的**文件**（相对 `root`）推入 `out`。
fn push_with_ext(
    out: &mut Vec<PathBuf>,
    dir: &Path,
    root: &Path,
    exts: &[&str],
) -> Result<(), DynError> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if exts.contains(&ext) {
            out.push(path.strip_prefix(root)?.to_path_buf());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "helix-sync-runtime-{tag}-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: &Path, contents: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    #[test]
    fn stale_plugin_dirs_only_lists_source_absent_top_level_dirs() {
        let root = temp_dir("stale");
        let src = root.join("src");
        let dst = root.join("dst");
        write(&src.join("kept/plugin.js"), "same");
        write(&src.join("tools/tool.js"), "tool");
        write(&dst.join("kept/plugin.js"), "same");
        write(&dst.join("stale/plugin.js"), "old");
        write(&dst.join(".hidden/plugin.js"), "hidden");
        write(&dst.join("node_modules/pkg/index.js"), "dep");
        write(&dst.join("init.js"), "root file");

        let stale = stale_plugin_dirs(&src, &dst).unwrap();
        assert_eq!(stale, vec!["stale".to_string()]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn sync_root_prunes_only_when_enabled_and_honors_dry_run() {
        let root = temp_dir("prune");
        let src = root.join("src");
        let dst = root.join("dest");
        write(&src.join("kept/plugin.js"), "same");
        write(&dst.join("kept/plugin.js"), "same");
        write(&dst.join("stale/nested/plugin.js"), "old");
        write(&dst.join("init.js"), "root file");
        let files = distribution_files(&src).unwrap();

        // 用户层（prune_stale=false）：源缺席的目录保持不动。
        sync_root(&src, &dst, &files, false, false).unwrap();
        assert!(dst.join("stale").is_dir());

        // dry-run：报告但不删除。
        sync_root(&src, &dst, &files, true, true).unwrap();
        assert!(dst.join("stale").is_dir());

        // 内置层正式同步：删源缺席目录，保留源存在目录与根文件。
        sync_root(&src, &dst, &files, true, false).unwrap();
        assert!(!dst.join("stale").exists());
        assert!(dst.join("kept/plugin.js").is_file());
        assert!(dst.join("init.js").is_file());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
