//! 纯解析器：给定状态快照与环境快照，算出每个工具的可用性、语言挂接与选择依据。
//! 本模块不做 IO、不启动进程、不读环境。

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::manifest::{Kind, Settings, ToolSpec};
use crate::state::{ManagedRecord, StateSnapshot};
use crate::version::{pick_asset, Platform};

/// 由边界一次性采集的环境快照。
#[derive(Debug, Clone, Default)]
pub struct EnvSnapshot {
    pub managed_root: PathBuf,
    pub path_dirs: Vec<PathBuf>,
    /// 受管 `bin/` 下存在的文件名。
    pub managed_bins: BTreeSet<String>,
    /// PATH 中（排除受管 bin 目录）首个同名文件。
    pub path_bins: BTreeMap<String, PathBuf>,
    pub platform: Platform,
    /// 版本探测结果（键 = 二进制路径）。
    pub probe: BTreeMap<PathBuf, Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    Managed {
        path: PathBuf,
        version: Option<String>,
    },
    Local {
        path: PathBuf,
        version: Option<String>,
    },
    Missing,
    Blocked {
        reason: BlockReason,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockReason {
    Unverified,
    MissingRequires,
    NoSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolStatus {
    pub name: String,
    pub kind: Kind,
    pub languages: Vec<String>,
    pub availability: Availability,
    pub version: Option<String>,
    pub recorded_version: Option<String>,
    pub source: Option<String>,
    pub description: String,
    pub homepage: Option<String>,
    pub install_hint: Option<String>,
    pub installable: bool,
    pub unverified: bool,
    pub requires: Vec<String>,
    pub missing_requires: Vec<String>,
    pub needs_version: bool,
    pub upgradable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Managed,
    Local,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub kind: Kind,
    pub language: String,
    pub command: PathBuf,
    pub source: Source,
    pub dap_cmd: Option<Vec<String>>,
    pub format_args: Vec<String>,
    pub lint_cmd: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanguageTools {
    pub lsp: Vec<Attachment>,
    pub debugger: Option<Attachment>,
    pub formatter: Option<Attachment>,
    pub linters: Vec<Attachment>,
}

#[derive(Debug, Clone, Default)]
pub struct EffectiveTools {
    pub tools: Vec<ToolStatus>,
    pub languages: BTreeMap<String, LanguageTools>,
}

impl EffectiveTools {
    pub fn tool(&self, name: &str) -> Option<&ToolStatus> {
        self.tools.iter().find(|t| t.name == name)
    }
}

fn probe_of(env: &EnvSnapshot, path: &PathBuf) -> Option<String> {
    env.probe.get(path).cloned().flatten()
}

fn availability_of(
    spec: &ToolSpec,
    record: Option<&ManagedRecord>,
    env: &EnvSnapshot,
    missing_requires: &[String],
) -> Availability {
    let managed_path = env.managed_root.join("bin").join(&spec.bin_name);
    if env.managed_bins.contains(&spec.bin_name) {
        return Availability::Managed {
            version: probe_of(env, &managed_path),
            path: managed_path,
        };
    }
    if let Some(path) = env.path_bins.get(&spec.bin_name) {
        return Availability::Local {
            version: probe_of(env, path),
            path: path.clone(),
        };
    }
    if !spec.is_installable() {
        return Availability::Blocked {
            reason: BlockReason::NoSource,
        };
    }
    if !missing_requires.is_empty() {
        return Availability::Blocked {
            reason: BlockReason::MissingRequires,
        };
    }
    if spec.is_unverified() {
        return Availability::Blocked {
            reason: BlockReason::Unverified,
        };
    }
    let _ = record;
    Availability::Missing
}

fn is_upgradable(
    spec: &ToolSpec,
    record: Option<&ManagedRecord>,
    detected: &Option<String>,
    latest: Option<&String>,
) -> bool {
    let have = detected
        .clone()
        .or_else(|| record.map(|r| r.version.clone()));
    match spec.version.as_deref() {
        Some(want) => have.is_some_and(|v| !v.contains(want)),
        None => {
            let Some(latest) = latest else {
                return false;
            };
            match have {
                Some(v) => !v.contains(latest) && latest != &v,
                None => false,
            }
        }
    }
}

/// 解析状态为有效工具与语言挂接。
pub fn resolve(state: &StateSnapshot, env: &EnvSnapshot) -> EffectiveTools {
    let settings = &state.manifest.settings;
    let mut tools = Vec::with_capacity(state.manifest.specs.len());
    let mut languages: BTreeMap<String, LanguageTools> = BTreeMap::new();

    for spec in &state.manifest.specs {
        let record = state.records.get(&spec.name);
        let missing_requires: Vec<String> = spec
            .requires
            .iter()
            .filter(|t| !env.path_bins.contains_key(t.as_str()))
            .cloned()
            .collect();
        let availability = availability_of(spec, record, env, &missing_requires);
        let (version, detected) = match &availability {
            Availability::Managed { version, .. } | Availability::Local { version, .. } => {
                (version.clone(), version.clone())
            }
            _ => (None, None),
        };
        let upgradable = matches!(availability, Availability::Managed { .. })
            && is_upgradable(
                spec,
                record,
                &detected,
                state.latest_versions.get(&spec.name),
            );
        let status = ToolStatus {
            name: spec.name.clone(),
            kind: spec.kind,
            languages: spec.languages.clone(),
            availability: availability.clone(),
            version,
            recorded_version: record.map(|r| r.version.clone()),
            source: spec.source_display(),
            description: spec.description.clone(),
            homepage: spec.homepage.clone(),
            install_hint: spec.install_hint.clone(),
            installable: spec.is_installable(),
            unverified: spec.is_unverified(),
            requires: spec.requires.clone(),
            missing_requires,
            needs_version: spec.needs_version(),
            upgradable,
        };
        add_attachments(spec, &status, settings, state, &mut languages);
        tools.push(status);
    }

    EffectiveTools { tools, languages }
}

fn add_attachments(
    spec: &ToolSpec,
    status: &ToolStatus,
    settings: &Settings,
    state: &StateSnapshot,
    languages: &mut BTreeMap<String, LanguageTools>,
) {
    if state.is_ignored(&spec.name) {
        return;
    }
    let (command, source) = match &status.availability {
        Availability::Managed { path, .. } => (path.clone(), Source::Managed),
        Availability::Local { path, .. } => {
            if spec.kind != Kind::Linter && !settings.attach_local {
                return;
            }
            (path.clone(), Source::Local)
        }
        _ => return,
    };

    let make = |language: &str| Attachment {
        name: spec.name.clone(),
        kind: spec.kind,
        language: language.to_string(),
        command: command.clone(),
        source,
        dap_cmd: spec.dap_cmd.clone(),
        format_args: spec.format_args.clone(),
        lint_cmd: spec.lint_cmd.clone(),
    };

    if spec.kind == Kind::Linter {
        for language in &spec.languages {
            if language == "any" {
                continue;
            }
            if let Some(prefer) = settings.prefer.get(language) {
                if let Some(list) = &prefer.linters {
                    if !list.iter().any(|n| n == &spec.name) {
                        continue;
                    }
                }
            }
            languages
                .entry(language.clone())
                .or_default()
                .linters
                .push(make(language));
        }
        return;
    }

    for language in &spec.languages {
        let entry = languages.entry(language.clone()).or_default();
        match spec.kind {
            Kind::Lsp => entry.lsp.push(make(language)),
            Kind::Dap => {
                let want = settings.prefer.get(language).and_then(|p| p.dap.as_deref());
                choose_single(&mut entry.debugger, want, make(language));
            }
            Kind::Formatter => {
                let want = settings
                    .prefer
                    .get(language)
                    .and_then(|p| p.formatter.as_deref());
                choose_single(&mut entry.formatter, want, make(language));
            }
            Kind::Linter => unreachable!(),
        }
    }
}

/// 单槽（DAP / formatter）：`prefer` 指定时只认该名；未指定取首个候选。
/// prefer 指定但候选里没有它时留空，不静默换别的。
fn choose_single(slot: &mut Option<Attachment>, want: Option<&str>, candidate: Attachment) {
    match want {
        Some(name) => {
            if candidate.name == name {
                *slot = Some(candidate);
            }
        }
        None => {
            if slot.is_none() {
                *slot = Some(candidate);
            }
        }
    }
}

/// 从配方挑出实际要用的下载资产（平台匹配优先，回落单模板）。
pub fn pick_download(spec: &ToolSpec, env: &EnvSnapshot) -> Option<(String, String, String)> {
    // (url_template, bin_rel, sha256)
    match &spec.install {
        crate::manifest::Install::Archive {
            url_template,
            assets,
            sha256,
            bin_rel,
            ..
        } => {
            if let Some(asset) = pick_asset(assets, &env.platform) {
                let bin = if asset.bin_rel.is_empty() {
                    bin_rel.clone()
                } else {
                    asset.bin_rel.clone()
                };
                Some((asset.url.clone(), bin, sha256.clone()))
            } else {
                Some((url_template.clone(), bin_rel.clone(), sha256.clone()))
            }
        }
        crate::manifest::Install::Tool { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;
    use crate::state::{ManagedRecord, StateSnapshot};
    use crate::version::Platform;

    const SPECS: &str = r#"
        [server-manager.registry.ra]
        url = "https://x/{version}/ra.gz"
        version = "1.0.0"
        sha256 = "abc"
        bin = "rust-analyzer"
        bin-name = "rust-analyzer"
        languages = ["rust"]

        [server-manager.registry.pyright]
        url = "https://x/py.gz"
        sha256 = "def"
        bin = "pyright-langserver"
        bin-name = "pyright-langserver"
        kind = "lsp"
        languages = ["python"]

        [server-manager.registry.ruff-fmt]
        url = "https://x/ruff"
        sha256 = "x"
        bin = "ruff"
        bin-name = "ruff"
        kind = "formatter"
        languages = ["python"]

        [server-manager.registry.black]
        url = "https://x/black"
        sha256 = "y"
        bin = "black"
        bin-name = "black"
        kind = "formatter"
        languages = ["python"]

        [server-manager.registry.ruff-lint]
        url = "https://x/ruff"
        sha256 = "x"
        bin = "ruff"
        bin-name = "ruff"
        kind = "linter"
        lint-cmd = "ruff check"
        languages = ["python"]

        [server-manager.registry.dap-py]
        url = "https://x/dap"
        sha256 = "z"
        bin = "debugpy"
        bin-name = "debugpy"
        kind = "dap"
        dap-cmd = ["python3", "-m", "debugpy.adapter"]
        languages = ["python"]

        [server-manager.registry.lazy]
        url = ""
        bin = "lazy"
        languages = ["rust"]

        [server-manager.registry.unverified]
        url = "https://x/{version}/u"
        version = "2"
        bin = "u"
        bin-name = "u"
        languages = ["go"]

        [server-manager.registry.gopls]
        url = "https://x/gopls"
        sha256 = "g"
        bin = "gopls"
        bin-name = "gopls"
        requires = ["go"]
        languages = ["go"]
    "#;

    fn env(root: &str) -> EnvSnapshot {
        EnvSnapshot {
            managed_root: PathBuf::from(root),
            path_dirs: vec![PathBuf::from("/usr/bin")],
            managed_bins: BTreeSet::new(),
            path_bins: BTreeMap::new(),
            platform: Platform::new("linux", "x86_64"),
            probe: BTreeMap::new(),
        }
    }

    #[test]
    fn missing_states_distinguish_block_reasons() {
        let manifest = Manifest::load(SPECS, None, None).unwrap();
        let state = StateSnapshot {
            manifest,
            ..Default::default()
        };
        let mut e = env("/m");
        e.path_bins
            .insert("python3".to_string(), PathBuf::from("/usr/bin/python3"));
        let eff = resolve(&state, &e);
        assert!(matches!(
            eff.tool("ra").unwrap().availability,
            Availability::Missing
        ));
        assert_eq!(
            eff.tool("lazy").unwrap().availability,
            Availability::Blocked {
                reason: BlockReason::NoSource
            }
        );
        assert_eq!(
            eff.tool("unverified").unwrap().availability,
            Availability::Blocked {
                reason: BlockReason::Unverified
            }
        );
        assert_eq!(
            eff.tool("gopls").unwrap().availability,
            Availability::Blocked {
                reason: BlockReason::MissingRequires
            }
        );
        e.path_bins
            .insert("go".to_string(), PathBuf::from("/usr/bin/go"));
        let eff = resolve(&state, &e);
        assert!(matches!(
            eff.tool("gopls").unwrap().availability,
            Availability::Missing
        ));
    }

    #[test]
    fn managed_local_and_attach_local_rules() {
        let manifest = Manifest::load(SPECS, None, None).unwrap();
        let mut state = StateSnapshot {
            manifest,
            ..Default::default()
        };
        let mut e = env("/m");
        e.managed_bins.insert("ruff".to_string());
        e.path_bins
            .insert("black".to_string(), PathBuf::from("/usr/bin/black"));
        let eff = resolve(&state, &e);
        assert!(matches!(
            eff.tool("ruff-lint").unwrap().availability,
            Availability::Managed { .. }
        ));
        assert!(matches!(
            eff.tool("black").unwrap().availability,
            Availability::Local { .. }
        ));
        // attach_local 默认关闭：local 的 formatter 不挂接；managed 的 linter 挂接
        let py = eff.languages.get("python").unwrap();
        assert_eq!(py.formatter.as_ref().unwrap().name, "ruff-fmt");
        assert_eq!(py.linters.len(), 1);

        // attach_local 打开后 local 的 black 也进入候选；prefer 指定 black 则胜出
        state.manifest.settings.attach_local = true;
        state.manifest.settings.prefer.insert(
            "python".to_string(),
            crate::manifest::Prefer {
                formatter: Some("black".to_string()),
                dap: None,
                linters: None,
            },
        );
        let eff = resolve(&state, &e);
        assert_eq!(
            eff.languages["python"].formatter.as_ref().unwrap().name,
            "black"
        );

        // prefer 指定未安装的 formatter ⇒ 槽位留空
        state
            .manifest
            .settings
            .prefer
            .get_mut("python")
            .unwrap()
            .formatter = Some("missing-fmt".to_string());
        let eff = resolve(&state, &e);
        assert!(eff.languages["python"].formatter.is_none());
    }

    #[test]
    fn ignored_suppresses_attachment_not_availability() {
        let manifest = Manifest::load(SPECS, None, None).unwrap();
        let mut state = StateSnapshot {
            manifest,
            ..Default::default()
        };
        state.ignored.insert("ruff-fmt".to_string());
        state.ignored.insert("ruff-lint".to_string());
        state.ignored.insert("dap-py".to_string());
        let mut e = env("/m");
        e.managed_bins.insert("ruff".to_string());
        e.managed_bins.insert("debugpy".to_string());
        e.path_bins
            .insert("python3".to_string(), PathBuf::from("/usr/bin/python3"));
        let eff = resolve(&state, &e);
        assert!(matches!(
            eff.tool("ruff-fmt").unwrap().availability,
            Availability::Managed { .. }
        ));
        let empty = LanguageTools::default();
        let py = eff.languages.get("python").unwrap_or(&empty);
        assert!(py.formatter.is_none());
        assert!(py.linters.is_empty());
        assert!(py.debugger.is_none());
    }

    #[test]
    fn linter_whitelist_and_recorded_upgradable() {
        let manifest = Manifest::load(SPECS, None, None).unwrap();
        let mut state = StateSnapshot {
            manifest,
            ..Default::default()
        };
        state.manifest.settings.prefer.insert(
            "python".to_string(),
            crate::manifest::Prefer {
                formatter: None,
                dap: None,
                linters: Some(vec!["not-ruff".to_string()]),
            },
        );
        let mut e = env("/m");
        e.managed_bins.insert("ruff".to_string());
        e.probe.insert(
            PathBuf::from("/m/bin/rust-analyzer"),
            Some("rust-analyzer 0.9.0".to_string()),
        );
        e.managed_bins.insert("rust-analyzer".to_string());
        state.records.insert(
            "ra".to_string(),
            ManagedRecord {
                name: "ra".into(),
                bin_name: "rust-analyzer".into(),
                bin_rel: "bin/rust-analyzer".into(),
                version: "1.0.0".into(),
                source: "file://ra".into(),
                sha256: Some("abc".into()),
                files: vec![],
            },
        );
        let eff = resolve(&state, &e);
        assert!(eff.languages["python"].linters.is_empty());
        assert!(eff.tool("ra").unwrap().upgradable);
        assert_eq!(
            eff.tool("ra").unwrap().availability,
            Availability::Managed {
                path: PathBuf::from("/m/bin/rust-analyzer"),
                version: Some("rust-analyzer 0.9.0".to_string()),
            }
        );
    }
}
