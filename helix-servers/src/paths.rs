//! 受管根布局、归属记录与边界采集（PATH 扫描、二进制探测、版本探测）。
//! 所有路径由参数传入；不读环境变量。

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use anyhow::{anyhow, Context as _, Result};

use crate::manifest::Manifest;
use crate::resolve::EnvSnapshot;
use crate::state::{ManagedRecord, StateSnapshot};
use crate::version::Platform;

pub fn managed_dir(root: &Path, name: &str) -> PathBuf {
    root.join(name)
}

pub fn bin_dir(root: &Path) -> PathBuf {
    root.join("bin")
}

pub fn meta_dir(root: &Path) -> PathBuf {
    root.join(".meta")
}

pub fn meta_file(root: &Path, name: &str) -> PathBuf {
    meta_dir(root).join(format!("{name}.json"))
}

pub fn ignored_file(root: &Path) -> PathBuf {
    root.join("ignored.txt")
}

/// 把相对路径安全地拼到根下（拒绝绝对路径与 `..`）。
pub fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err(anyhow!("受管记录里的路径必须相对: {rel}"));
    }
    for comp in rel_path.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(anyhow!("受管记录里的路径越界: {rel}"));
        }
    }
    Ok(root.join(rel_path))
}

pub fn list_records(root: &Path) -> BTreeMap<String, ManagedRecord> {
    let mut out = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(meta_dir(root)) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(OsStr::to_str) != Some("json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        // 损坏的记录视为未知安装（不删、不挂接），由调用方在状态里体现为缺失记录。
        if let Ok(record) = serde_json::from_str::<ManagedRecord>(&text) {
            out.insert(record.name.clone(), record);
        }
    }
    out
}

pub fn write_record(root: &Path, record: &ManagedRecord) -> Result<()> {
    let dir = meta_dir(root);
    std::fs::create_dir_all(&dir)?;
    let path = meta_file(root, &record.name);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(record)?)?;
    std::fs::rename(&tmp, &path).with_context(|| format!("写入 {}", path.display()))?;
    Ok(())
}

pub fn delete_record(root: &Path, name: &str) -> Result<()> {
    let path = meta_file(root, name);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("删除 {}", path.display())),
    }
}

pub fn read_ignored(root: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(ignored_file(root))
        .map(|t| {
            t.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn write_ignored(root: &Path, set: &BTreeSet<String>) -> Result<()> {
    std::fs::create_dir_all(root)?;
    let body = set.iter().cloned().collect::<Vec<_>>().join("\n");
    std::fs::write(ignored_file(root), format!("{body}\n"))?;
    Ok(())
}

/// 从磁盘装载状态快照；调用方持有并随写操作替换。
pub fn load_state(manifest: Manifest, root: &Path) -> StateSnapshot {
    StateSnapshot {
        manifest,
        records: list_records(root),
        ignored: read_ignored(root),
        latest_versions: BTreeMap::new(),
    }
}

/// 边界采集：扫描 PATH 目录与受管 `bin/`，填充环境快照（版本探测另行注入）。
pub fn collect_env(
    managed_root: &Path,
    path_env: Option<&OsStr>,
    platform: Platform,
) -> EnvSnapshot {
    collect_env_filtered(managed_root, path_env, platform, None)
}

/// 只收集 `names` 中的二进制名（配方 `bin_name` 与 `requires`）。
///
/// PATH 目录里可能有成千上万个与 server-manager 无关的文件（如 WSL 的
/// `/mnt/c/WINDOWS/system32`）；逐个 `stat` 会让启动卡住数秒。调用方若只关心
/// 配方声明的名字，传 `wanted` 可跳过无关条目的磁盘探测。
pub fn collect_env_for_names(
    managed_root: &Path,
    path_env: Option<&OsStr>,
    platform: Platform,
    wanted: &BTreeSet<String>,
) -> EnvSnapshot {
    collect_env_filtered(managed_root, path_env, platform, Some(wanted))
}

type VersionCacheEntry = (Option<SystemTime>, Option<String>);

thread_local! {
    /// PATH 目录条目名缓存（与旧 DIR_CACHE 同语义；每线程独立，避免全局锁与慢挂载重复 read_dir）。
    static PATH_DIR_CACHE: RefCell<HashMap<PathBuf, Arc<HashSet<String>>>> =
        RefCell::new(HashMap::new());
    /// 版本探测缓存：(path → (mtime, version))；mtime 变化自动失效。
    static VERSION_CACHE: RefCell<HashMap<PathBuf, VersionCacheEntry>> =
        RefCell::new(HashMap::new());
}

fn dir_names_cached(dir: &Path) -> Arc<HashSet<String>> {
    if let Some(names) = PATH_DIR_CACHE.with(|cache| {
        cache
            .try_borrow()
            .ok()
            .and_then(|cache| cache.get(dir).cloned())
    }) {
        return names;
    }
    let mut names = HashSet::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if let Some(name) = e.file_name().to_str() {
                names.insert(name.to_string());
            }
        }
    }
    let names = Arc::new(names);
    PATH_DIR_CACHE.with(|cache| {
        if let Ok(mut cache) = cache.try_borrow_mut() {
            cache.insert(dir.to_path_buf(), Arc::clone(&names));
        }
    });
    names
}

fn collect_env_filtered(
    managed_root: &Path,
    path_env: Option<&OsStr>,
    platform: Platform,
    wanted: Option<&BTreeSet<String>>,
) -> EnvSnapshot {
    let managed_bin = bin_dir(managed_root);
    let mut managed_bins = BTreeSet::new();
    if let Ok(entries) = std::fs::read_dir(&managed_bin) {
        for e in entries.flatten() {
            if let Some(name) = e.file_name().to_str() {
                managed_bins.insert(name.to_string());
            }
        }
    }
    let mut path_bins = BTreeMap::new();
    let mut dirs = Vec::new();
    if let Some(path_env) = path_env {
        for dir in std::env::split_paths(path_env) {
            if dir == managed_bin {
                continue;
            }
            dirs.push(dir.clone());
            let names = dir_names_cached(&dir);
            match wanted {
                Some(wanted) => {
                    for name in wanted {
                        if names.contains(name) {
                            let path = dir.join(name);
                            if path.is_file() {
                                path_bins.entry(name.clone()).or_insert(path);
                            }
                        }
                    }
                }
                None => {
                    for name in names.iter() {
                        let path = dir.join(name);
                        if path.is_file() {
                            path_bins.entry(name.clone()).or_insert(path);
                        }
                    }
                }
            }
        }
    }
    EnvSnapshot {
        managed_root: managed_root.to_path_buf(),
        path_dirs: dirs,
        managed_bins,
        path_bins,
        platform,
        probe: BTreeMap::new(),
    }
}

/// 运行 `<bin> --version` 探测版本串（硬性 2 秒总时限，含输出读取；按 path+mtime 缓存）。
pub fn probe_version(bin: &Path) -> Option<String> {
    let mtime = std::fs::metadata(bin).ok().and_then(|m| m.modified().ok());
    if let Some(version) = VERSION_CACHE.with(|cache| {
        cache.try_borrow().ok().and_then(|cache| {
            cache.get(bin).and_then(|(cached_mtime, version)| {
                (*cached_mtime == mtime).then(|| version.clone())
            })
        })
    }) {
        return version;
    }
    let probe = probe_version_uncached(bin);
    VERSION_CACHE.with(|cache| {
        if let Ok(mut cache) = cache.try_borrow_mut() {
            cache.insert(bin.to_path_buf(), (mtime, probe.clone()));
        }
    });
    probe
}

fn probe_version_uncached(bin: &Path) -> Option<String> {
    use std::io::Read as _;
    const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
    let mut child = std::process::Command::new(bin)
        .arg("--version")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel::<(u8, Vec<u8>)>();
    if let Some(mut pipe) = stdout {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            let _ = tx.send((0, buf));
        });
    }
    if let Some(mut pipe) = stderr {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            let _ = tx.send((1, buf));
        });
    }
    drop(tx);

    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Err(_) => return None,
        }
    }

    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut want_readers = 2;
    while want_readers > 0 {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match rx.recv_timeout(remaining) {
            Ok((0, buf)) => {
                out = buf;
                want_readers -= 1;
            }
            Ok((_, buf)) => {
                err = buf;
                want_readers -= 1;
            }
            Err(_) => return None,
        }
    }
    let s = String::from_utf8_lossy(&out);
    let s = if s.trim().is_empty() {
        String::from_utf8_lossy(&err).to_string()
    } else {
        s.to_string()
    };
    let first = s.lines().next().unwrap_or("").trim().to_string();
    if first.is_empty() {
        None
    } else {
        Some(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_join_rejects_escape() {
        let root = Path::new("/tmp/root");
        assert!(safe_join(root, "../x").is_err());
        assert!(safe_join(root, "/etc/passwd").is_err());
        assert_eq!(safe_join(root, "a/b").unwrap(), root.join("a/b"));
    }

    #[test]
    fn records_roundtrip_and_state_loads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let manifest = Manifest::load(
            r#"
            [server-manager.registry.x]
            url = ""
            bin = "x"
        "#,
            None,
            None,
        )
        .unwrap();
        let record = ManagedRecord {
            name: "x".into(),
            bin_name: "x".into(),
            bin_rel: "bin/x".into(),
            version: "1".into(),
            source: "file://x".into(),
            sha256: Some("abc".into()),
            files: vec!["x/bin/x".into(), "bin/x".into()],
        };
        write_record(root, &record).unwrap();
        let mut ignored = BTreeSet::new();
        ignored.insert("y".to_string());
        write_ignored(root, &ignored).unwrap();
        let state = load_state(manifest, root);
        assert_eq!(state.record("x"), Some(&record));
        assert!(state.is_ignored("y"));
    }

    #[test]
    fn collect_env_separates_managed_bin_from_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("managed");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin").join("a"), "x").unwrap();
        let pdir = dir.path().join("p");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(pdir.join("b"), "x").unwrap();
        std::fs::write(pdir.join("a"), "x").unwrap();
        let path = std::env::join_paths([&root.join("bin"), &pdir]).unwrap();
        let env = collect_env(&root, Some(&path), Platform::new("linux", "x86_64"));
        assert!(env.managed_bins.contains("a"));
        assert_eq!(env.path_bins.get("b").unwrap(), &pdir.join("b"));
        // PATH 里的同名 a 仍记录为 local 候选（不与受管 bin 混淆）
        assert_eq!(env.path_bins.get("a").unwrap(), &pdir.join("a"));
    }

    #[test]
    fn collect_env_for_names_skips_unrelated_path_entries() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("managed");
        let pdir = dir.path().join("p");
        std::fs::create_dir_all(&pdir).unwrap();
        std::fs::write(pdir.join("wanted"), "x").unwrap();
        std::fs::write(pdir.join("unrelated"), "x").unwrap();
        let path = std::env::join_paths([&pdir]).unwrap();
        let wanted = BTreeSet::from(["wanted".to_string()]);
        let env = collect_env_for_names(
            &root,
            Some(&path),
            Platform::new("linux", "x86_64"),
            &wanted,
        );
        assert!(env.path_bins.contains_key("wanted"));
        assert!(!env.path_bins.contains_key("unrelated"));
    }
    #[cfg(unix)]
    #[test]
    fn probe_version_is_cached_by_path_and_mtime() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let count = dir.path().join("count.txt");
        let script = dir.path().join("tool");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho run >> {}\necho tool 1.0.0\n",
                count.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(probe_version(&script).as_deref(), Some("tool 1.0.0"));
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(probe_version(&script).as_deref(), Some("tool 1.0.0"));
        let runs = std::fs::read_to_string(&count).unwrap().lines().count();
        assert_eq!(runs, 1, "同一 path+mtime 只应 spawn 一次 --version");
    }

    #[cfg(unix)]
    #[test]
    fn probe_version_deadline_holds_when_descendant_keeps_pipes_open() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("hang");
        std::fs::write(&script, "#!/bin/sh\n(sleep 6) &\necho hang 1.0\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = std::time::Instant::now();
        let _ = probe_version(&script);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(4),
            "探测被后代进程持管道拖死后超时失效: {:?}",
            started.elapsed()
        );
    }
}
