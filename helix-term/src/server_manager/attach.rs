//! 注册表驱动的语言挂接（方案 B）。
//!
//! 把「已装/可用」的工具**纯内存**地叠加到 [`Configuration`] 上，不再生成
//! `managed/languages.toml`。挂接发生在 `Loader::new` 之前，启动、`:config-reload`
//! 与 `hx --health` 共用同一份逻辑。
//!
//! - LSP：新增 `[language-server.*]` 或把同名**裸命令**换成绝对路径；
//! - DAP / formatter：目标语言没有配置时才补（用户优先）；
//! - linter：不挂接，`:lint` 直接跑注册表配方。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use helix_core::syntax::config::{
    Configuration, DebugAdapterConfig, DebugTemplate, FormatterConfiguration,
    LanguageServerConfiguration, LanguageServerFeatures,
};

use super::install::availability_of;
use super::recipes::{abs_bin, apply_merged_server_config, is_ignored, settings, PreferMap};
use super::registry::{self, Kind};
use super::Availability;

/// 挂接来源（用于展示与 debug，不参与 `apply()` 的决策）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    Managed,
    Local,
}

/// 一条「配方 × 语言」的挂接请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Attachment {
    pub name: String,
    pub kind: Kind,
    pub language: String,
    pub command: PathBuf,
    pub source: Source,
    pub dap_cmd: Option<Vec<String>>,
    pub format_args: Vec<String>,
}

/// `apply()` 的结果。
#[derive(Debug, Default)]
pub(crate) struct Report {
    /// 实际生效的挂接（含「本来就已经在配置里」的条目，供 reconciler 做 diff）。
    pub attached: Vec<Attachment>,
    /// 被跳过/冲突的条目（只用于提示，不参与 diff）。
    pub skipped: Vec<Skip>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Skip {
    /// 目标语言不在 `Configuration` 里（不能生成半截条目）。
    UnknownLanguage { recipe: String, language: String },
    /// 用户已显式配置（绝对路径 command / 已有 debugger / 已有 formatter）。
    UserDefined { recipe: String, language: String },
}

static DIRTY: AtomicBool = AtomicBool::new(false);

/// 安装/卸载/禁用后由写操作调用；下一帧 reconcile 会读取并清零。
pub(crate) fn mark_dirty() {
    DIRTY.store(true, Ordering::Release);
}

pub(crate) fn take_dirty() -> bool {
    DIRTY.swap(false, Ordering::AcqRel)
}

/// 集成测试默认不挂接：`SM_MANAGED_DIR` / `SM_SERVER_CONFIG` 是进程级 env，
/// 并行用例会互相污染。需要端到端验证时显式设 `SM_TEST_ATTACH=1`。
pub(crate) fn enabled() -> bool {
    !cfg!(feature = "integration") || std::env::var_os("SM_TEST_ATTACH").is_some()
}

/// 旧版本把受管挂接写进 `managed/languages.toml`；方案 B 不再读取它。
///
/// 启动时改名备份（不删数据）；挂接信息由注册表 + 已装状态重建。
pub(crate) fn migrate_legacy_generated_file() {
    let path = helix_loader::managed_lang_config_file();
    if !path.is_file() {
        return;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let backup = path.with_file_name(format!("languages.toml.bak.{stamp}"));
    match std::fs::rename(&path, &backup) {
        Ok(()) => log::info!(
            "server-manager: migrated {} -> {}",
            path.display(),
            backup.display()
        ),
        Err(err) => log::warn!("server-manager: cannot migrate {}: {err}", path.display()),
    }
}

/// 读取注册表与可用性，生成「期望挂接集合」。
///
/// 默认只收受管安装（`Managed`）；`[server-manager] attach-local = true` 时才收
/// PATH 里已有的 `Local` 工具。`ignored.txt` 对两者都生效。
pub(crate) fn desired() -> Vec<Attachment> {
    // 启动/health 也可能调用；先载入 config.toml + recipes 的扩展配方与 mirror。
    let _ = apply_merged_server_config();
    let settings = settings();
    let attach_local = settings.attach_local;

    let mut candidates = Vec::new();
    for spec in registry::all() {
        if spec.kind == Kind::Linter || is_ignored(&spec.name) {
            continue;
        }
        let (command, source) = if attach_local {
            match availability_of(&spec) {
                Availability::Managed => (abs_bin(&spec.bin_path()), Source::Managed),
                Availability::Local(path) => (abs_bin(&path), Source::Local),
                Availability::Missing => continue,
            }
        } else {
            // 默认不挂接 PATH 里的本地工具；此时只需看受管安装，别为每个配方
            // 去 read_dir 整条 PATH（WSL 上含 /mnt/c 时会阻塞上百毫秒）。
            let managed = spec.bin_path();
            if !managed.exists() {
                continue;
            }
            (abs_bin(&managed), Source::Managed)
        };
        for language in &spec.languages {
            candidates.push(Attachment {
                name: spec.name.clone(),
                kind: spec.kind,
                language: language.clone(),
                command: command.clone(),
                source,
                dap_cmd: spec.dap_cmd.clone(),
                format_args: spec.format_args.clone(),
            });
        }
    }
    select_attachments(candidates, &settings.prefer)
}

/// formatter/DAP 是单槽：按 prefer → 配方顺序 → 名字选一个；linter 不走这里。
fn select_attachments(atts: Vec<Attachment>, prefer: &PreferMap) -> Vec<Attachment> {
    use std::collections::BTreeMap;

    // 第一遍：给每个 (kind, language) 定一个名字（保持配方顺序 = 第一候选）。
    let mut chosen: BTreeMap<(Kind, String), String> = BTreeMap::new();
    for att in &atts {
        let want = match att.kind {
            Kind::Formatter => prefer
                .get(&att.language)
                .and_then(|p| p.formatter.as_deref()),
            Kind::Dap => prefer.get(&att.language).and_then(|p| p.dap.as_deref()),
            _ => continue,
        };
        let key = (att.kind, att.language.clone());
        match want {
            // 显式偏好：只认这个名字；没装就留空，不静默换别的。
            Some(name) => {
                if att.name == name {
                    chosen.insert(key, att.name.clone());
                }
            }
            None => {
                chosen.entry(key).or_insert_with(|| att.name.clone());
            }
        }
    }

    // 第二遍：按原顺序过滤，保证输出顺序稳定。
    atts.into_iter()
        .filter(|att| match att.kind {
            Kind::Formatter | Kind::Dap => chosen
                .get(&(att.kind, att.language.clone()))
                .is_some_and(|name| name == &att.name),
            _ => true,
        })
        .collect()
}

/// 把挂接写进 `Configuration`。纯函数：不碰磁盘、不做 UI。
pub(crate) fn apply(conf: &mut Configuration, atts: &[Attachment]) -> Report {
    let mut report = Report::default();

    for att in atts {
        let Some(lang) = conf
            .language
            .iter_mut()
            .find(|language| language.language_id == att.language)
        else {
            report.skipped.push(Skip::UnknownLanguage {
                recipe: att.name.clone(),
                language: att.language.clone(),
            });
            continue;
        };

        match att.kind {
            Kind::Lsp => {
                let expected = bare_name(&att.command);
                match conf.language_server.get_mut(&att.name) {
                    Some(existing) => {
                        // 只有「裸命令名与配方 bin 名一致」时才补路径；用户写了绝对路径
                        // 或别的命令 ⇒ 用户优先。
                        if existing.command != expected {
                            report.skipped.push(Skip::UserDefined {
                                recipe: att.name.clone(),
                                language: att.language.clone(),
                            });
                            continue;
                        }
                        existing.command = att.command.to_string_lossy().into_owned();
                    }
                    None => {
                        conf.language_server.insert(
                            att.name.clone(),
                            LanguageServerConfiguration {
                                command: att.command.to_string_lossy().into_owned(),
                                args: Vec::new(),
                                environment: Default::default(),
                                config: None,
                                timeout: 20,
                                required_root_patterns: None,
                            },
                        );
                    }
                }
                if !lang
                    .language_servers
                    .iter()
                    .any(|server| server.name == att.name)
                {
                    lang.language_servers.push(LanguageServerFeatures {
                        name: att.name.clone(),
                        only: Default::default(),
                        excluded: Default::default(),
                    });
                }
            }
            Kind::Dap => {
                if lang.debugger.is_some() {
                    report.skipped.push(Skip::UserDefined {
                        recipe: att.name.clone(),
                        language: att.language.clone(),
                    });
                    continue;
                }
                let (command, args) = match att.dap_cmd.as_deref() {
                    Some([first, rest @ ..]) if !first.is_empty() => (first.clone(), rest.to_vec()),
                    _ => (att.command.to_string_lossy().into_owned(), Vec::new()),
                };
                lang.debugger = Some(DebugAdapterConfig {
                    name: att.name.clone(),
                    transport: "stdio".to_string(),
                    command,
                    args,
                    port_arg: None,
                    default_console: None,
                    templates: vec![DebugTemplate {
                        name: "launch".to_string(),
                        request: "launch".to_string(),
                        completion: Vec::new(),
                        args: Default::default(),
                    }],
                    quirks: Default::default(),
                });
            }
            Kind::Formatter => {
                if lang.formatter.is_some() {
                    report.skipped.push(Skip::UserDefined {
                        recipe: att.name.clone(),
                        language: att.language.clone(),
                    });
                    continue;
                }
                lang.formatter = Some(FormatterConfiguration {
                    command: att.command.to_string_lossy().into_owned(),
                    args: att.format_args.clone(),
                });
            }
            // `desired()` 已过滤；手动构造时忽略。
            Kind::Linter => continue,
        }

        report.attached.push(att.clone());
    }

    report
}

fn bare_name(path: &std::path::Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn conf(toml: &str) -> Configuration {
        toml::from_str(toml).unwrap()
    }

    fn lsp(name: &str, language: &str, command: &str) -> Attachment {
        Attachment {
            name: name.to_string(),
            kind: Kind::Lsp,
            language: language.to_string(),
            command: PathBuf::from(command),
            source: Source::Managed,
            dap_cmd: None,
            format_args: Vec::new(),
        }
    }

    fn tool(name: &str, kind: Kind, language: &str) -> Attachment {
        Attachment {
            name: name.to_string(),
            kind,
            language: language.to_string(),
            command: PathBuf::from(format!("/bin/{name}")),
            source: Source::Managed,
            dap_cmd: None,
            format_args: Vec::new(),
        }
    }

    const RUST: &str = r#"
        [[language]]
        name = "rust"
        scope = "source.rust"
        file-types = ["rs"]
        language-servers = ["ra"]

        [language-server.ra]
        command = "ra"
    "#;

    #[test]
    fn inserts_new_server_and_appends_language_attachment() {
        let mut conf = conf(RUST);
        let report = apply(&mut conf, &[lsp("pyright", "rust", "/managed/bin/pyright")]);

        assert!(conf.language_server.contains_key("pyright"));
        let rust = &conf.language[0];
        assert!(rust
            .language_servers
            .iter()
            .any(|server| server.name == "pyright"));
        assert_eq!(report.attached.len(), 1);
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn append_does_not_replace_existing_servers() {
        let mut conf = conf(
            r#"
            [[language]]
            name = "python"
            scope = "source.python"
            file-types = ["py"]
            language-servers = ["ty", "ruff", "jedi", "pylsp", "zuban"]
            "#,
        );
        apply(
            &mut conf,
            &[lsp("pyright", "python", "/managed/bin/pyright")],
        );
        let names: Vec<_> = conf.language[0]
            .language_servers
            .iter()
            .map(|server| server.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["ty", "ruff", "jedi", "pylsp", "zuban", "pyright"]
        );
    }

    #[test]
    fn absolute_user_command_is_not_overridden() {
        let mut conf = conf(
            r#"
            [[language]]
            name = "c"
            scope = "source.c"
            file-types = ["c"]
            language-servers = ["clangd"]

            [language-server.clangd]
            command = "/opt/llvm/bin/clangd"
            "#,
        );
        let report = apply(&mut conf, &[lsp("clangd", "c", "/managed/bin/clangd")]);
        assert_eq!(
            conf.language_server["clangd"].command,
            "/opt/llvm/bin/clangd"
        );
        assert_eq!(report.skipped.len(), 1);
        assert!(matches!(report.skipped[0], Skip::UserDefined { .. }));
        assert!(report.attached.is_empty());
    }

    #[test]
    fn bare_command_gets_managed_absolute_path() {
        let mut conf = conf(
            r#"
            [[language]]
            name = "c"
            scope = "source.c"
            file-types = ["c"]
            language-servers = ["clangd"]

            [language-server.clangd]
            command = "clangd"
            "#,
        );
        apply(&mut conf, &[lsp("clangd", "c", "/managed/bin/clangd")]);
        assert_eq!(
            conf.language_server["clangd"].command,
            "/managed/bin/clangd"
        );
        // 不重复追加
        assert_eq!(conf.language[0].language_servers.len(), 1);
    }

    #[test]
    fn already_attached_is_still_reported_for_diff_stability() {
        let mut conf = conf(
            r#"
            [[language]]
            name = "rust"
            scope = "source.rust"
            file-types = ["rs"]
            language-servers = ["ra"]

            [language-server.ra]
            command = "ra"
            "#,
        );
        let report = apply(&mut conf, &[lsp("ra", "rust", "/managed/bin/ra")]);
        assert_eq!(report.attached.len(), 1);
        assert!(report.skipped.is_empty());
        assert_eq!(conf.language_server["ra"].command, "/managed/bin/ra");
    }

    #[test]
    fn prefer_selects_one_formatter_and_dap() {
        use crate::server_manager::recipes::Prefer;

        let atts = || {
            vec![
                lsp("ra", "python", "/bin/ra"),
                tool("ruff-format", Kind::Formatter, "python"),
                tool("black", Kind::Formatter, "python"),
                tool("debugpy", Kind::Dap, "python"),
                tool("debugpy2", Kind::Dap, "python"),
            ]
        };

        // 未配置 prefer：第一个候选赢（配方顺序）。
        let got = select_attachments(atts(), &PreferMap::new());
        let names: Vec<_> = got.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["ra", "ruff-format", "debugpy"]);

        // 显式 prefer：只选 black + debugpy2。
        let mut prefer = PreferMap::new();
        prefer.insert(
            "python".to_string(),
            Prefer {
                formatter: Some("black".to_string()),
                dap: Some("debugpy2".to_string()),
                linters: None,
            },
        );
        let got = select_attachments(atts(), &prefer);
        let names: Vec<_> = got.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["ra", "black", "debugpy2"]);

        // prefer 写了但没装：该槽位留空，不静默回退。
        prefer.get_mut("python").unwrap().formatter = Some("missing".to_string());
        let got = select_attachments(atts(), &prefer);
        assert!(!got
            .iter()
            .any(|a| a.kind == Kind::Formatter && a.language == "python"));
        assert!(got
            .iter()
            .any(|a| a.kind == Kind::Dap && a.language == "python"));
    }

    #[test]
    fn dap_and_formatter_only_fill_missing_values() {
        let mut conf = conf(
            r#"
            [[language]]
            name = "python"
            scope = "source.python"
            file-types = ["py"]
            formatter = { command = "black" }

            [language.debugger]
            name = "debugpy"
            transport = "stdio"
            command = "python3"
            args = ["-m", "debugpy.adapter"]
            templates = []
            "#,
        );
        let atts = vec![
            Attachment {
                name: "debugpy".into(),
                kind: Kind::Dap,
                language: "python".into(),
                command: "/managed/bin/debugpy".into(),
                source: Source::Managed,
                dap_cmd: Some(vec![
                    "python3".into(),
                    "-m".into(),
                    "debugpy.adapter".into(),
                ]),
                format_args: Vec::new(),
            },
            Attachment {
                name: "ruff-format".into(),
                kind: Kind::Formatter,
                language: "python".into(),
                command: "/managed/bin/ruff".into(),
                source: Source::Managed,
                dap_cmd: None,
                format_args: vec!["format".into()],
            },
        ];
        let report = apply(&mut conf, &atts);
        assert_eq!(conf.language[0].debugger.as_ref().unwrap().name, "debugpy");
        assert_eq!(
            conf.language[0].formatter.as_ref().unwrap().command,
            "black"
        );
        assert_eq!(report.attached.len(), 0);
        assert_eq!(report.skipped.len(), 2);
    }

    #[test]
    fn missing_dap_and_formatter_are_filled() {
        let mut conf = conf(
            r#"
            [[language]]
            name = "swift"
            scope = "source.swift"
            file-types = ["swift"]
            "#,
        );
        let atts = vec![
            Attachment {
                name: "lldb-dap".into(),
                kind: Kind::Dap,
                language: "swift".into(),
                command: "/managed/bin/lldb-dap".into(),
                source: Source::Managed,
                dap_cmd: None,
                format_args: Vec::new(),
            },
            Attachment {
                name: "swift-format".into(),
                kind: Kind::Formatter,
                language: "swift".into(),
                command: "/managed/bin/swift-format".into(),
                source: Source::Managed,
                dap_cmd: None,
                format_args: Vec::new(),
            },
        ];
        let report = apply(&mut conf, &atts);
        assert_eq!(conf.language[0].debugger.as_ref().unwrap().name, "lldb-dap");
        assert_eq!(
            conf.language[0].formatter.as_ref().unwrap().command,
            "/managed/bin/swift-format"
        );
        assert_eq!(report.attached.len(), 2);
    }

    #[test]
    fn unknown_language_is_skipped() {
        let mut conf = conf(RUST);
        let report = apply(&mut conf, &[lsp("ra", "not-a-language", "/bin/ra")]);
        assert!(report.attached.is_empty());
        assert_eq!(
            report.skipped,
            vec![Skip::UnknownLanguage {
                recipe: "ra".into(),
                language: "not-a-language".into()
            }]
        );
    }

    #[test]
    fn apply_server_config_shape_is_still_valid() {
        // 防止测试夹具里的 language-server 结构漂移（apply 依赖这些字段）。
        let conf = conf(RUST);
        assert_eq!(
            serde_json::to_value(&conf.language_server["ra"]).unwrap()["command"],
            json!("ra")
        );
    }
}
