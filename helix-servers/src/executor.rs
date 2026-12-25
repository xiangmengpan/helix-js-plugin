//! 执行器：把 [`Plan`] 原子地应用到磁盘。外部 IO（下载、子进程）经 trait 注入。
//! 先做门禁检查，再动任何文件；失败回滚到应用前状态。

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context as _, Result};

use crate::archive;
use crate::download::{sha256_hex, Http};
use crate::paths::{bin_dir, delete_record, managed_dir, write_record};
use crate::plan::{ApplyOptions, Plan, PlanAction, PlanKind};
use crate::provider::ProcessRunner;
use crate::resolve::BlockReason;
use crate::state::ManagedRecord;

#[derive(Debug, Clone)]
pub struct Applied {
    pub name: String,
    pub version: Option<String>,
    pub message: String,
}

fn symlink_file(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst)
    }
    #[cfg(not(unix))]
    {
        match std::os::windows::fs::symlink_file(src, dst) {
            Ok(()) => Ok(()),
            Err(_) => std::fs::hard_link(src, dst).or_else(|_| std::fs::copy(src, dst).map(|_| ())),
        }
    }
}

fn walk_relative(base: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            walk_relative(base, &path, out)?;
        } else {
            let rel = path
                .strip_prefix(base)
                .map_err(|e| anyhow!("路径不在根内: {e}"))?;
            let rel = rel
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            out.push(rel);
        }
    }
    Ok(())
}

fn replace_link(root: &Path, bin_name: &str, target: &Path) -> Result<Option<PathBuf>> {
    let dir = bin_dir(root);
    std::fs::create_dir_all(&dir)?;
    let link = dir.join(bin_name);
    let old = std::fs::read_link(&link).ok().or_else(|| {
        if link.exists() {
            Some(link.clone())
        } else {
            None
        }
    });
    let tmp = dir.join(format!(".{bin_name}.tmp"));
    let _ = std::fs::remove_file(&tmp);
    symlink_file(target, &tmp)
        .with_context(|| format!("symlink {} -> {}", tmp.display(), target.display()))?;
    if let Err(err) = std::fs::rename(&tmp, &link) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("replace {}", link.display()));
    }
    Ok(old)
}

fn restore_link(root: &Path, bin_name: &str, old: Option<&Path>) {
    let link = bin_dir(root).join(bin_name);
    let _ = std::fs::remove_file(&link);
    if let Some(old) = old {
        if old != link {
            let _ = symlink_file(old, &link);
        }
    }
}

/// 执行计划。先检查门禁（未校验配方 / 缺工具链），通过后才创建临时文件。
pub fn apply(
    plan: &Plan,
    opts: &ApplyOptions,
    root: &Path,
    http: &dyn Http,
    proc: &dyn ProcessRunner,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<Applied> {
    if let Some(reason) = plan.blocked {
        return Err(match reason {
            BlockReason::Unverified => anyhow!(
                "'{}' 未提供 sha256（未校验来源），拒绝安装；确认来源后显式 allow_unverified",
                plan.name
            ),
            BlockReason::MissingRequires => anyhow!(
                "'{}' 安装需要工具链 {}（不在 PATH）",
                plan.name,
                plan.missing_requires
                    .iter()
                    .map(|t| format!("`{t}`"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
            BlockReason::NoSource => anyhow!("'{}' 下载源未配置", plan.name),
        });
    }

    let mut last = None;
    for action in &plan.actions {
        last = Some(match action {
            PlanAction::InstallArchive {
                name,
                bin_name,
                bin_rel,
                strip,
                url,
                sha256,
                version,
                ..
            } => {
                if sha256.is_none() && !opts.allow_unverified {
                    return Err(anyhow!(
                        "'{name}' 未提供 sha256，拒绝下载（需显式 allow_unverified）"
                    ));
                }
                apply_install_archive(
                    root,
                    name,
                    bin_name,
                    bin_rel,
                    *strip,
                    url,
                    sha256.as_deref(),
                    version,
                    http,
                    progress,
                )?;
                Applied {
                    name: name.clone(),
                    version: Some(version.clone()),
                    message: if plan.kind == PlanKind::Update {
                        format!("updated '{name}' {version}")
                    } else {
                        format!("installed '{name}' {version}")
                    },
                }
            }
            PlanAction::InstallTool {
                name,
                bin_name,
                cmd,
                args,
                version,
                ..
            } => {
                apply_install_tool(root, name, bin_name, cmd, args, version, proc)?;
                Applied {
                    name: name.clone(),
                    version: Some(version.clone()),
                    message: if plan.kind == PlanKind::Update {
                        format!("updated '{name}' {version}")
                    } else {
                        format!("installed '{name}' {version}")
                    },
                }
            }
            PlanAction::Remove {
                name,
                bin_name: _,
                files,
                link,
                dir,
            } => {
                apply_remove(root, name, files, link, dir)?;
                Applied {
                    name: name.clone(),
                    version: None,
                    message: format!("removed '{name}'"),
                }
            }
        });
    }
    Ok(last.unwrap_or(Applied {
        name: plan.name.clone(),
        version: None,
        message: "no-op".to_string(),
    }))
}

#[allow(clippy::too_many_arguments)]
fn apply_install_archive(
    root: &Path,
    name: &str,
    bin_name: &str,
    bin_rel: &str,
    strip: usize,
    url: &str,
    sha256: Option<&str>,
    version: &str,
    http: &dyn Http,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<()> {
    std::fs::create_dir_all(root)?;
    let tmp_archive = root.join(format!(".{name}.download"));
    let tmp_dir = root.join(format!(".{name}.tmp"));
    let _ = std::fs::remove_file(&tmp_archive);
    let _ = std::fs::remove_dir_all(&tmp_dir);

    let result = (|| -> Result<()> {
        http.download(url, &tmp_archive, progress)?;
        if let Some(expected) = sha256 {
            let got = sha256_hex(&tmp_archive)?;
            if !got.eq_ignore_ascii_case(expected) {
                return Err(anyhow!(
                    "sha256 mismatch for {name}: got {got}, expected {expected}"
                ));
            }
        }
        archive::install_payload(&tmp_archive, &tmp_dir, strip, bin_rel)
            .with_context(|| format!("extract {name}"))?;
        let bin_in_tmp = tmp_dir.join(bin_rel);
        if !bin_in_tmp.is_file() {
            return Err(anyhow!(
                "release 中找不到可执行 '{bin_rel}'（{name} 安装失败）"
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&bin_in_tmp, std::fs::Permissions::from_mode(0o755))?;
        }
        let dest = managed_dir(root, name);
        let bak = root.join(format!(".{name}.bak"));
        let _ = std::fs::remove_dir_all(&bak);
        let had_old = dest.exists();
        if had_old {
            std::fs::rename(&dest, &bak)?;
        }
        if let Err(err) = std::fs::rename(&tmp_dir, &dest) {
            if had_old {
                let _ = std::fs::rename(&bak, &dest);
            }
            return Err(err).with_context(|| format!("finalize {name}"));
        }
        let target = dest.join(bin_rel);
        let old_link = match replace_link(root, bin_name, &target) {
            Ok(old) => old,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&dest);
                if had_old {
                    let _ = std::fs::rename(&bak, &dest);
                }
                return Err(err);
            }
        };
        let mut owned = Vec::new();
        walk_relative(root, &dest, &mut owned)?;
        owned.push(format!("bin/{bin_name}"));
        owned.sort();
        let record = ManagedRecord {
            name: name.to_string(),
            bin_name: bin_name.to_string(),
            bin_rel: bin_rel.to_string(),
            version: version.to_string(),
            source: url.to_string(),
            sha256: sha256.map(str::to_string),
            files: owned,
        };
        if let Err(err) = write_record(root, &record) {
            // 回滚：删新目录、恢复旧目录与旧链接
            let _ = std::fs::remove_dir_all(&dest);
            if had_old {
                let _ = std::fs::rename(&bak, &dest);
            }
            restore_link(root, bin_name, old_link.as_deref());
            return Err(err);
        }
        let _ = std::fs::remove_dir_all(&bak);
        Ok(())
    })();

    let _ = std::fs::remove_file(&tmp_archive);
    match result {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            Err(err)
        }
    }
}

fn apply_install_tool(
    root: &Path,
    name: &str,
    bin_name: &str,
    cmd: &str,
    args: &[String],
    version: &str,
    proc: &dyn ProcessRunner,
) -> Result<()> {
    std::fs::create_dir_all(root)?;
    let dest = managed_dir(root, name);
    let bak = root.join(format!(".{name}.bak"));
    let _ = std::fs::remove_dir_all(&bak);
    let had_old = dest.exists();
    if had_old {
        std::fs::rename(&dest, &bak)?;
    }
    std::fs::create_dir_all(&dest)?;

    let rollback = |err: anyhow::Error| -> anyhow::Error {
        let _ = std::fs::remove_dir_all(&dest);
        if had_old {
            let _ = std::fs::rename(&bak, &dest);
        }
        err
    };

    let shell_cmd = cmd == "sh"
        || cmd == "bash"
        || cmd.ends_with("/sh")
        || cmd.ends_with("/bash")
        || cmd.ends_with("\\sh.exe")
        || cmd.ends_with("\\bash.exe");
    let quote_shell = |value: &str| -> String {
        if shell_cmd {
            format!("'{}'", value.replace('\'', "'\\''"))
        } else {
            value.to_string()
        }
    };
    let prefix_value = quote_shell(&dest.to_string_lossy());
    let version_value = quote_shell(version);
    let expanded: Vec<String> = args
        .iter()
        .map(|a| {
            a.replace("{prefix}", &prefix_value)
                .replace("{version}", &version_value)
        })
        .collect();
    let out = proc
        .run(cmd, &expanded, &dest)
        .map_err(|e| rollback(anyhow!("run '{cmd}' for {name}: {e}")))?;
    if !out.success {
        let lines: Vec<&str> = out.stderr.lines().collect();
        let tail = lines
            .iter()
            .rev()
            .take(5)
            .rev()
            .copied()
            .collect::<Vec<_>>()
            .join("\n");
        if out.code == Some(127) {
            return Err(rollback(anyhow!(
                "tool '{name}' 安装失败：命令 '{cmd}' 找不到（PATH 里没有需要的程序）\n  底层输出：{tail}"
            )));
        }
        return Err(rollback(anyhow!(
            "tool '{name}' 安装失败（exit {:?}）:\n{tail}",
            out.code
        )));
    }
    let bin_in = dest.join("bin").join(bin_name);
    if !bin_in.is_file() {
        return Err(rollback(anyhow!(
            "tool '{name}' 未生成 {}（cmd 退出 0 但无产物）",
            bin_in.display()
        )));
    }
    let old_link = replace_link(root, bin_name, &bin_in).map_err(&rollback)?;
    let mut owned = Vec::new();
    walk_relative(root, &dest, &mut owned)?;
    owned.push(format!("bin/{bin_name}"));
    owned.sort();
    let record = ManagedRecord {
        name: name.to_string(),
        bin_name: bin_name.to_string(),
        bin_rel: format!("bin/{bin_name}"),
        version: version.to_string(),
        source: format!("tool:{cmd}"),
        sha256: None,
        files: owned,
    };
    if let Err(err) = write_record(root, &record) {
        let _ = std::fs::remove_dir_all(&dest);
        if had_old {
            let _ = std::fs::rename(&bak, &dest);
        }
        restore_link(root, bin_name, old_link.as_deref());
        return Err(err);
    }
    let _ = std::fs::remove_dir_all(&bak);
    Ok(())
}

fn apply_remove(root: &Path, name: &str, files: &[PathBuf], link: &Path, dir: &Path) -> Result<()> {
    for file in files {
        if !file.starts_with(root) {
            return Err(anyhow!("拒绝删除根外文件 {}", file.display()));
        }
        if file == link {
            continue;
        }
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            // 记录里若出现目录，只删空目录，不递归。
            Err(_) if file.is_dir() => {
                let _ = std::fs::remove_dir(file);
            }
            Err(e) => return Err(e).with_context(|| format!("删除 {}", file.display())),
        }
    }
    if link.starts_with(root) {
        match std::fs::remove_file(link) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("删除 {}", link.display())),
        }
    }
    delete_record(root, name)?;
    if dir.starts_with(root) && dir.is_dir() {
        // 自底向上删空目录（不递归删未记录文件）
        remove_empty_dirs(dir, root);
        if dir.is_dir() {
            let _ = std::fs::remove_dir(dir);
        }
    }
    Ok(())
}

fn remove_empty_dirs(dir: &Path, stop: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            remove_empty_dirs(&path, stop);
            let _ = std::fs::remove_dir(&path);
        }
    }
    if dir != stop {
        let _ = std::fs::remove_dir(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::download::UreqHttp;
    use crate::manifest::Manifest;
    use crate::plan::{plan_install, plan_remove, plan_update};
    use crate::provider::{ProcessOutput, SystemProcess};
    use crate::resolve::EnvSnapshot;
    use crate::state::StateSnapshot;
    use crate::version::Platform;
    use std::cell::RefCell;

    fn tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        let mut builder = tar::Builder::new(Vec::new());
        for (name, content) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, *name, *content).unwrap();
        }
        let tar = builder.into_inner().unwrap();
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        std::io::Write::write_all(&mut enc, &tar).unwrap();
        enc.finish().unwrap()
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        root: PathBuf,
        url_template: String,
        archive_v1: PathBuf,
        sha_v1: String,
        archive_v2: PathBuf,
        sha_v2: String,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("release");
        std::fs::create_dir_all(base.join("1.0.0")).unwrap();
        std::fs::create_dir_all(base.join("2.0.0")).unwrap();
        let a1 = base.join("1.0.0").join("demo.tar.gz");
        let a2 = base.join("2.0.0").join("demo.tar.gz");
        std::fs::write(&a1, tar_gz(&[("rel/demo", b"#!/bin/sh\necho v1\n")])).unwrap();
        std::fs::write(&a2, tar_gz(&[("rel/demo", b"#!/bin/sh\necho v2\n")])).unwrap();
        let sha1 = sha256_hex(&a1).unwrap();
        let sha2 = sha256_hex(&a2).unwrap();
        Fixture {
            url_template: format!("file://{}/{{version}}/demo.tar.gz", base.display()),
            sha_v1: sha1,
            sha_v2: sha2,
            archive_v1: a1,
            archive_v2: a2,
            root: dir.path().join("managed"),
            _dir: dir,
        }
    }

    fn manifest(url_template: &str, sha: &str, version: &str) -> Manifest {
        let text = format!(
            r#"
            [server-manager.registry.demo]
            url = "{url_template}"
            version = "{version}"
            sha256 = "{sha}"
            strip = 1
            bin = "demo"
            bin-name = "demo"
            languages = ["rust"]
            "#
        );
        Manifest::load(&text, None, None).unwrap()
    }

    fn env(root: &Path) -> EnvSnapshot {
        EnvSnapshot {
            managed_root: root.to_path_buf(),
            platform: Platform::current(),
            ..Default::default()
        }
    }

    struct CountingHttp {
        calls: RefCell<usize>,
    }

    impl Http for CountingHttp {
        fn download(
            &self,
            _url: &str,
            _dest: &Path,
            _p: &mut dyn FnMut(u64, Option<u64>),
        ) -> Result<()> {
            *self.calls.borrow_mut() += 1;
            Err(anyhow!("should not be called"))
        }
    }

    #[test]
    fn install_apply_update_remove_flow() {
        let fx = fixture();
        let m = manifest(&fx.url_template, &fx.sha_v1, "1.0.0");
        let state = StateSnapshot {
            manifest: m,
            ..Default::default()
        };
        let e = env(&fx.root);
        let opts = ApplyOptions::default();
        let plan = plan_install(&state, &e, "demo", None, &opts).unwrap();
        let http = UreqHttp::new(None);
        let mut progress_calls = 0;
        let applied = apply(
            &plan,
            &opts,
            &fx.root,
            &http,
            &SystemProcess,
            &mut |_, _| progress_calls += 1,
        )
        .unwrap();
        assert_eq!(applied.name, "demo");
        assert_eq!(progress_calls, 1);
        let dest_bin = fx.root.join("demo/demo");
        assert_eq!(
            std::fs::read_to_string(&dest_bin).unwrap(),
            "#!/bin/sh\necho v1\n"
        );
        assert!(fx.root.join(".meta/demo.json").is_file());
        assert_eq!(
            std::fs::read_link(fx.root.join("bin/demo")).unwrap(),
            dest_bin
        );
        let record = crate::paths::list_records(&fx.root).remove("demo").unwrap();
        assert_eq!(record.version, "1.0.0");
        assert!(record.files.contains(&"demo/demo".to_string()));
        assert!(record.files.contains(&"bin/demo".to_string()));

        // 刷新环境快照后再次 install 被拒绝
        let mut e_managed = env(&fx.root);
        e_managed.managed_bins.insert("demo".to_string());
        assert!(plan_install(&state, &e_managed, "demo", None, &opts).is_err());

        // 失败更新：v2 文件但期望 v1 校验值 ⇒ 拒绝且旧版仍可用
        let state_v2_wrong = StateSnapshot {
            manifest: manifest(&fx.url_template, &fx.sha_v1, "2.0.0"),
            records: crate::paths::list_records(&fx.root),
            ..Default::default()
        };
        let plan = plan_update(&state_v2_wrong, &e_managed, "demo", None, &opts).unwrap();
        let err = apply(
            &plan,
            &opts,
            &fx.root,
            &http,
            &SystemProcess,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("sha256 mismatch"), "{err:#}");
        assert_eq!(
            std::fs::read_to_string(&dest_bin).unwrap(),
            "#!/bin/sh\necho v1\n"
        );
        assert_eq!(
            crate::paths::list_records(&fx.root)["demo"].version,
            "1.0.0"
        );

        // 正确更新 v2
        let state_v2 = StateSnapshot {
            manifest: manifest(&fx.url_template, &fx.sha_v2, "2.0.0"),
            records: crate::paths::list_records(&fx.root),
            ..Default::default()
        };
        let plan = plan_update(&state_v2, &e_managed, "demo", None, &opts).unwrap();
        apply(
            &plan,
            &opts,
            &fx.root,
            &http,
            &SystemProcess,
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&dest_bin).unwrap(),
            "#!/bin/sh\necho v2\n"
        );
        assert_eq!(
            crate::paths::list_records(&fx.root)["demo"].version,
            "2.0.0"
        );

        // remove：未记录文件保留，记录内文件与链接删除
        std::fs::write(fx.root.join("demo/extra.txt"), "keep").unwrap();
        let state = StateSnapshot {
            manifest: manifest(&fx.url_template, &fx.sha_v2, "2.0.0"),
            records: crate::paths::list_records(&fx.root),
            ..Default::default()
        };
        let plan = plan_remove(&state, &e_managed, "demo").unwrap();
        apply(
            &plan,
            &opts,
            &fx.root,
            &http,
            &SystemProcess,
            &mut |_, _| {},
        )
        .unwrap();
        assert!(!dest_bin.exists());
        assert!(!fx.root.join("bin/demo").exists());
        assert!(!fx.root.join(".meta/demo.json").exists());
        assert_eq!(
            std::fs::read_to_string(fx.root.join("demo/extra.txt")).unwrap(),
            "keep"
        );
    }

    #[test]
    fn sha_mismatch_leaves_no_install() {
        let fx = fixture();
        let m = manifest(&fx.url_template, "deadbeef", "1.0.0");
        let state = StateSnapshot {
            manifest: m,
            ..Default::default()
        };
        let e = env(&fx.root);
        let opts = ApplyOptions::default();
        let plan = plan_install(&state, &e, "demo", None, &opts).unwrap();
        let err = apply(
            &plan,
            &opts,
            &fx.root,
            &UreqHttp::new(None),
            &SystemProcess,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("sha256 mismatch"), "{err:#}");
        assert!(!fx.root.join("demo").exists());
        assert!(!fx.root.join(".meta/demo.json").exists());
        assert!(!fx.root.join("bin/demo").exists());
    }

    #[test]
    fn unverified_blocked_before_any_io() {
        let fx = fixture();
        let m = manifest(&fx.url_template, "", "1.0.0");
        let state = StateSnapshot {
            manifest: m,
            ..Default::default()
        };
        let e = env(&fx.root);
        let opts = ApplyOptions::default();
        let plan = plan_install(&state, &e, "demo", None, &opts).unwrap();
        assert_eq!(plan.blocked, Some(BlockReason::Unverified));
        let http = CountingHttp {
            calls: RefCell::new(0),
        };
        let err = apply(
            &plan,
            &opts,
            &fx.root,
            &http,
            &SystemProcess,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("sha256"), "{err:#}");
        assert_eq!(*http.calls.borrow(), 0);
        assert!(!fx.root.exists());
    }

    #[test]
    fn tool_install_runs_process_and_removes_owned() {
        struct FakeProc;
        impl ProcessRunner for FakeProc {
            fn run(&self, cmd: &str, args: &[String], cwd: &Path) -> Result<ProcessOutput> {
                assert_eq!(cmd, "fake-npm");
                assert_eq!(args, &["install".to_string(), "1.2.3".to_string()]);
                std::fs::create_dir_all(cwd.join("bin"))?;
                std::fs::write(cwd.join("bin/t"), "#!/bin/sh\n")?;
                Ok(ProcessOutput {
                    success: true,
                    code: Some(0),
                    stdout: String::new(),
                    stderr: String::new(),
                })
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("managed");
        let manifest = Manifest::load(
            r#"
            [server-manager.registry.tool]
            cmd = "fake-npm"
            args = ["install", "{version}"]
            bin-name = "t"
            languages = ["js"]
            "#,
            None,
            None,
        )
        .unwrap();
        let state = StateSnapshot {
            manifest,
            ..Default::default()
        };
        let e = env(&root);
        let opts = ApplyOptions::default();
        let plan = plan_install(&state, &e, "tool", Some("1.2.3"), &opts).unwrap();
        apply(
            &plan,
            &opts,
            &root,
            &UreqHttp::new(None),
            &FakeProc,
            &mut |_, _| {},
        )
        .unwrap();
        assert!(root.join("tool/bin/t").is_file());
        assert!(root.join(".meta/tool.json").is_file());
        let mut e_managed = env(&root);
        e_managed.managed_bins.insert("t".to_string());
        let state = StateSnapshot {
            manifest: state.manifest,
            records: crate::paths::list_records(&root),
            ..Default::default()
        };
        let plan = plan_remove(&state, &e_managed, "tool").unwrap();
        apply(
            &plan,
            &opts,
            &root,
            &UreqHttp::new(None),
            &FakeProc,
            &mut |_, _| {},
        )
        .unwrap();
        assert!(!root.join("tool/bin/t").exists());
        assert!(!root.join("bin/t").exists());
    }

    #[test]
    fn remove_rejects_unrecorded_managed_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("managed");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/demo"), "x").unwrap();
        let manifest = Manifest::load(
            r#"
            [server-manager.registry.demo]
            url = ""
            bin = "demo"
            bin-name = "demo"
            "#,
            None,
            None,
        )
        .unwrap();
        let state = StateSnapshot {
            manifest,
            ..Default::default()
        };
        let mut e = env(&root);
        e.managed_bins.insert("demo".to_string());
        assert!(plan_remove(&state, &e, "demo").is_err());
    }

    #[test]
    fn fixture_files_exist() {
        let fx = fixture();
        assert!(fx.archive_v1.is_file());
        assert!(fx.archive_v2.is_file());
    }
}
