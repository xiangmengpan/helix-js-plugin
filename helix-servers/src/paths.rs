//! 受管根布局、归属记录与边界采集（PATH 扫描、二进制探测、版本探测）。
//! 所有路径由参数传入；不读环境变量。

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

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
        if matches!(comp, Component::ParentDir | Component::RootDir | Component::Prefix(_)) {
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
pub fn collect_env(managed_root: &Path, path_env: Option<&OsStr>, platform: Platform) -> EnvSnapshot {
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
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten() {
                let Some(name) = e.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                if wanted.is_some_and(|wanted| !wanted.contains(&name)) {
                    continue;
                }
                let path = e.path();
                if !path.is_file() {
                    continue;
                }
                path_bins.entry(name).or_insert(path);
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

/// 运行 `<bin> --version` 探测版本串（2 秒超时）；边界函数，测试可注入结果而不调用。
pub fn probe_version(bin: &Path) -> Option<String> {
    const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
    let mut child = std::process::Command::new(bin)
        .arg("--version")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .ok()?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() <= TIMEOUT => {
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
    let out = child.wait_with_output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    let s = if s.trim().is_empty() {
        String::from_utf8_lossy(&out.stderr).to_string()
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
}
