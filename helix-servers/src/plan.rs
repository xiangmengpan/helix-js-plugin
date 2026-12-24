//! 计划构造与门禁：先算出将做什么，再由执行器应用。计划本身不做任何 IO。

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{anyhow, Result};

use crate::download::mirror_url;
use crate::manifest::{Install, ToolSpec};
use crate::resolve::{pick_download, BlockReason, EnvSnapshot};
use crate::state::StateSnapshot;
use crate::version::expand_template;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ApplyOptions {
    pub allow_unverified: bool,
    pub allow_project_changes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanKind {
    Install,
    Update,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanAction {
    InstallArchive {
        name: String,
        bin_name: String,
        bin_rel: String,
        strip: usize,
        url: String,
        sha256: Option<String>,
        version: String,
        dest: PathBuf,
        link: PathBuf,
    },
    InstallTool {
        name: String,
        bin_name: String,
        cmd: String,
        args: Vec<String>,
        version: String,
        dest: PathBuf,
        link: PathBuf,
    },
    Remove {
        name: String,
        bin_name: String,
        files: Vec<PathBuf>,
        link: PathBuf,
        dir: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub name: String,
    pub kind: PlanKind,
    pub actions: Vec<PlanAction>,
    pub unverified: bool,
    /// 计划自身已判定被阻断（缺工具链 / 未校验未允许），执行器在 IO 前拒绝。
    pub blocked: Option<BlockReason>,
    pub requires: Vec<String>,
    pub missing_requires: Vec<String>,
    /// 将被替换的旧版本（update 时）。
    pub replace_version: Option<String>,
    /// 将被删除的归属文件（remove 时，只读副本供展示）。
    pub removed_files: Vec<String>,
}

impl Plan {
    pub fn summary(&self) -> String {
        match self.kind {
            PlanKind::Install => format!("install '{}'", self.name),
            PlanKind::Update => format!("update '{}'", self.name),
            PlanKind::Remove => format!("remove '{}'", self.name),
        }
    }
}

fn resolve_version(spec: &ToolSpec, explicit: Option<&str>) -> Result<String> {
    if let Some(v) = explicit {
        return Ok(v.to_string());
    }
    if let Some(v) = &spec.version {
        return Ok(v.clone());
    }
    if !spec.needs_version() {
        return Ok(String::new());
    }
    Err(anyhow!(
        "server '{}': 配方未给固定 version；用 install <name> <version> 或配方加 version",
        spec.name
    ))
}

fn build_install_plan(
    state: &StateSnapshot,
    env: &EnvSnapshot,
    spec: &ToolSpec,
    version: Option<&str>,
    opts: &ApplyOptions,
    kind: PlanKind,
) -> Result<Plan> {
    let missing_requires: Vec<String> = spec
        .requires
        .iter()
        .filter(|t| !env.path_bins.contains_key(t.as_str()))
        .cloned()
        .collect();
    let ver = resolve_version(spec, version)?;
    let root = &env.managed_root;
    let dest = root.join(&spec.name);
    let link = root.join("bin").join(&spec.bin_name);
    let unverified = spec.is_unverified();
    let replace_version = state.records.get(&spec.name).map(|r| r.version.clone());

    if !spec.is_installable() {
        if let Some(hint) = &spec.install_hint {
            return Err(anyhow!("server '{}' 需要外部安装：{hint}", spec.name));
        }
        return Err(anyhow!("server '{}': 下载源未配置", spec.name));
    }

    let action = match &spec.install {
        Install::Archive { strip, .. } => {
            let Some((raw_url, bin_rel, sha)) = pick_download(spec, env) else {
                return Err(anyhow!("server '{}': 下载源未配置", spec.name));
            };
            if raw_url.is_empty() {
                return Err(anyhow!("server '{}': 下载源未配置", spec.name));
            }
            let url = expand_template(&raw_url, &ver, &env.platform);
            if url.contains('{') {
                return Err(anyhow!(
                    "server '{}': url 模板有未支持占位，展开失败 -> {url}（支持 {{version}}/{{os}}/{{arch}}/{{triple}}）",
                    spec.name
                ));
            }
            let url = mirror_url(&url, state.manifest.settings.mirror.as_deref());
            let bin_rel = expand_template(&bin_rel, &ver, &env.platform);
            PlanAction::InstallArchive {
                name: spec.name.clone(),
                bin_name: spec.bin_name.clone(),
                bin_rel,
                strip: *strip,
                url,
                sha256: Some(sha).filter(|s| !s.trim().is_empty()),
                version: ver.clone(),
                dest,
                link,
            }
        }
        Install::Tool { cmd, args } => {
            if cmd.is_empty() {
                return Err(anyhow!("server '{}': 下载源未配置", spec.name));
            }
            PlanAction::InstallTool {
                name: spec.name.clone(),
                bin_name: spec.bin_name.clone(),
                cmd: cmd.clone(),
                args: args
                    .iter()
                    .map(|a| {
                        expand_template(a, &ver, &env.platform)
                            .replace("{prefix}", &dest.to_string_lossy())
                    })
                    .collect(),
                version: ver.clone(),
                dest,
                link,
            }
        }
    };

    let blocked = if !missing_requires.is_empty() {
        Some(BlockReason::MissingRequires)
    } else if unverified && !opts.allow_unverified {
        Some(BlockReason::Unverified)
    } else {
        None
    };

    Ok(Plan {
        name: spec.name.clone(),
        kind,
        actions: vec![action],
        unverified,
        blocked,
        requires: spec.requires.clone(),
        missing_requires,
        replace_version,
        removed_files: Vec::new(),
    })
}

pub fn plan_install(
    state: &StateSnapshot,
    env: &EnvSnapshot,
    name: &str,
    version: Option<&str>,
    opts: &ApplyOptions,
) -> Result<Plan> {
    let spec = state
        .spec(name)
        .ok_or_else(|| anyhow!("unknown server '{name}'"))?;
    if env.managed_bins.contains(&spec.bin_name) {
        return Err(anyhow!("'{name}' 已安装，用 update"));
    }
    if let Some(path) = env.path_bins.get(&spec.bin_name) {
        return Err(anyhow!(
            "'{name}' 本地已可用（{}），无需安装",
            path.display()
        ));
    }
    build_install_plan(state, env, spec, version, opts, PlanKind::Install)
}

pub fn plan_update(
    state: &StateSnapshot,
    env: &EnvSnapshot,
    name: &str,
    version: Option<&str>,
    opts: &ApplyOptions,
) -> Result<Plan> {
    let spec = state
        .spec(name)
        .ok_or_else(|| anyhow!("unknown server '{name}'"))?;
    if !env.managed_bins.contains(&spec.bin_name) {
        if let Some(path) = env.path_bins.get(&spec.bin_name) {
            return Err(anyhow!(
                "'{name}' 由本地提供（{}），不走 server manager 升级（受管安装才可 update）",
                path.display()
            ));
        }
        return Err(anyhow!("'{name}' 未安装，用 install"));
    }
    build_install_plan(state, env, spec, version, opts, PlanKind::Update)
}

pub fn plan_remove(state: &StateSnapshot, env: &EnvSnapshot, name: &str) -> Result<Plan> {
    let spec = state
        .spec(name)
        .ok_or_else(|| anyhow!("unknown server '{name}'"))?;
    if !env.managed_bins.contains(&spec.bin_name) {
        if let Some(path) = env.path_bins.get(&spec.bin_name) {
            return Err(anyhow!(
                "'{name}' 是本地工具（{}），不能卸载；如需停用自动挂接用 unmanage",
                path.display()
            ));
        }
        return Err(anyhow!("'{name}' 未安装"));
    }
    let root = &env.managed_root;
    let record = state.records.get(name).ok_or_else(|| {
        anyhow!(
            "'{name}' 是未归属的受管安装（缺 .meta/{name}.json），拒绝删除；先显式 adopt 或手工处理"
        )
    })?;
    let mut files = Vec::new();
    for rel in &record.files {
        files.push(crate::paths::safe_join(root, rel)?);
    }
    let link = root.join("bin").join(&spec.bin_name);
    let dir = root.join(name);
    Ok(Plan {
        name: name.to_string(),
        kind: PlanKind::Remove,
        actions: vec![PlanAction::Remove {
            name: name.to_string(),
            bin_name: spec.bin_name.clone(),
            files,
            link,
            dir,
        }],
        unverified: false,
        blocked: None,
        requires: Vec::new(),
        missing_requires: Vec::new(),
        replace_version: Some(record.version.clone()),
        removed_files: record.files.clone(),
    })
}

/// 项目/用户期望状态对齐：为每个期望项生成 install/update，愿望之外的受管项生成 remove。
/// `desired` = 服务器名 → 钉住版本（None = 配方版本）。
pub fn plan_sync(
    state: &StateSnapshot,
    env: &EnvSnapshot,
    desired: &BTreeMap<String, Option<String>>,
    opts: &ApplyOptions,
) -> Result<Vec<Plan>> {
    let mut plans = Vec::new();
    for (name, version) in desired {
        let spec = state
            .spec(name)
            .ok_or_else(|| anyhow!("unknown server '{name}'"))?;
        let managed = env.managed_bins.contains(&spec.bin_name);
        if !managed {
            if env.path_bins.contains_key(&spec.bin_name) {
                continue; // 本机已有：不改动
            }
            plans.push(plan_install(state, env, name, version.as_deref(), opts)?);
            continue;
        }
        let want = version
            .clone()
            .or_else(|| spec.version.clone())
            .unwrap_or_default();
        let have = state
            .records
            .get(name)
            .map(|r| r.version.clone())
            .unwrap_or_default();
        if !want.is_empty() && want != have {
            plans.push(plan_update(state, env, name, Some(&want), opts)?);
        }
    }
    for record in state.records.values() {
        if desired.contains_key(&record.name) {
            continue;
        }
        if env.managed_bins.contains(&record.bin_name) {
            plans.push(plan_remove(state, env, &record.name)?);
        }
    }
    Ok(plans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;
    use crate::resolve::EnvSnapshot;
    use crate::state::{ManagedRecord, StateSnapshot};
    use crate::version::Platform;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    const SPECS: &str = r#"
        [server-manager.registry.ra]
        url = "https://example/{version}/ra.tar.gz"
        version = "1.0.0"
        sha256 = "abc123"
        strip = 1
        bin = "rust-analyzer"
        bin-name = "rust-analyzer"
        languages = ["rust"]

        [server-manager.registry.uns]
        url = "https://example/{version}/u.tar.gz"
        version = "1.0.0"
        strip = 1
        bin = "u"
        bin-name = "u"
        languages = ["go"]

        [server-manager.registry.tool]
        cmd = "npm"
        args = ["install", "{prefix}", "{version}"]
        bin-name = "t"
        languages = ["js"]
    "#;

    fn fixture(root: &str) -> (StateSnapshot, EnvSnapshot) {
        let mut manifest = Manifest::load(SPECS, None, None).unwrap();
        manifest
            .settings
            .mirror
            .replace("https://mirror.example/".to_string());
        let state = StateSnapshot {
            manifest,
            ..Default::default()
        };
        let env = EnvSnapshot {
            managed_root: PathBuf::from(root),
            platform: Platform::new("linux", "x86_64"),
            ..Default::default()
        };
        (state, env)
    }

    #[test]
    fn install_plan_expands_mirror_and_blocks_unverified() {
        let (state, env) = fixture("/m");
        let opts = ApplyOptions::default();
        let plan = plan_install(&state, &env, "ra", Some("1.2.3"), &opts).unwrap();
        match &plan.actions[0] {
            PlanAction::InstallArchive {
                url, sha256, dest, ..
            } => {
                assert_eq!(
                    url,
                    "https://mirror.example/https://example/1.2.3/ra.tar.gz"
                );
                assert_eq!(sha256.as_deref(), Some("abc123"));
                assert_eq!(dest, &PathBuf::from("/m/ra"));
            }
            other => panic!("unexpected action {other:?}"),
        }
        let plan = plan_install(&state, &env, "uns", None, &opts).unwrap();
        assert!(plan.unverified);
        assert_eq!(plan.blocked, Some(BlockReason::Unverified));
        let allow = ApplyOptions {
            allow_unverified: true,
            ..Default::default()
        };
        let plan = plan_install(&state, &env, "uns", None, &allow).unwrap();
        assert!(plan.unverified);
        assert_eq!(plan.blocked, None);
    }

    #[test]
    fn install_refuses_local_and_managed_and_unknown() {
        let (state, env) = fixture("/m");
        let mut env = env;
        env.path_bins.insert(
            "rust-analyzer".to_string(),
            PathBuf::from("/bin/rust-analyzer"),
        );
        assert!(
            plan_install(&state, &env, "ra", Some("1"), &Default::default())
                .unwrap_err()
                .to_string()
                .contains("本地已可用")
        );
        env.managed_bins.insert("rust-analyzer".to_string());
        assert!(
            plan_install(&state, &env, "ra", Some("1"), &Default::default())
                .unwrap_err()
                .to_string()
                .contains("已安装")
        );
        assert!(plan_install(&state, &env, "nope", None, &Default::default()).is_err());
    }

    #[test]
    fn tool_plan_expands_prefix_and_version() {
        let (state, env) = fixture("/m");
        let plan = plan_install(&state, &env, "tool", Some("2.0"), &Default::default()).unwrap();
        match &plan.actions[0] {
            PlanAction::InstallTool { args, dest, .. } => {
                assert_eq!(
                    args,
                    &vec![
                        "install".to_string(),
                        "/m/tool".to_string(),
                        "2.0".to_string()
                    ]
                );
                assert_eq!(dest, &PathBuf::from("/m/tool"));
            }
            other => panic!("unexpected action {other:?}"),
        }
    }

    #[test]
    fn remove_requires_record_and_lists_owned_files() {
        let (mut state, env) = fixture("/m");
        let mut env = env;
        env.managed_bins.insert("rust-analyzer".to_string());
        assert!(plan_remove(&state, &env, "ra")
            .unwrap_err()
            .to_string()
            .contains("未归属"));
        state.records.insert(
            "ra".to_string(),
            ManagedRecord {
                name: "ra".into(),
                bin_name: "rust-analyzer".into(),
                bin_rel: "bin/rust-analyzer".into(),
                version: "1".into(),
                source: "file://x".into(),
                sha256: Some("abc".into()),
                files: vec!["ra/bin/rust-analyzer".into(), "bin/rust-analyzer".into()],
            },
        );
        let plan = plan_remove(&state, &env, "ra").unwrap();
        assert_eq!(
            plan.removed_files,
            vec![
                "ra/bin/rust-analyzer".to_string(),
                "bin/rust-analyzer".to_string()
            ]
        );
        match &plan.actions[0] {
            PlanAction::Remove { files, .. } => assert_eq!(files.len(), 2),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn sync_plans_installs_updates_and_removes() {
        let (mut state, mut env) = fixture("/m");
        env.managed_bins.insert("rust-analyzer".to_string());
        env.managed_bins.insert("u".to_string());
        state.records.insert(
            "ra".to_string(),
            ManagedRecord {
                name: "ra".into(),
                bin_name: "rust-analyzer".into(),
                bin_rel: "bin/rust-analyzer".into(),
                version: "1.0.0".into(),
                source: "x".into(),
                sha256: Some("abc123".into()),
                files: vec![],
            },
        );
        state.records.insert(
            "uns".to_string(),
            ManagedRecord {
                name: "uns".into(),
                bin_name: "u".into(),
                bin_rel: "u".into(),
                version: "1.0.0".into(),
                source: "x".into(),
                sha256: None,
                files: vec![],
            },
        );
        let desired = BTreeMap::from([("ra".to_string(), Some("2.0.0".to_string()))]);
        let plans = plan_sync(&state, &env, &desired, &Default::default()).unwrap();
        let kinds: Vec<_> = plans.iter().map(|p| (p.name.as_str(), p.kind)).collect();
        assert!(kinds.contains(&("ra", PlanKind::Update)));
        assert!(kinds.contains(&("uns", PlanKind::Remove)));
        assert_eq!(plans.len(), 2);
        assert!(plans.iter().all(|p| p.kind != PlanKind::Install));
    }
}
