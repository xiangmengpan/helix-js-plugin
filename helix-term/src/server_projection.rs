//! 把 `helix-servers` 的 [`EffectiveTools`] 投影到编辑器 `Configuration`。
//! 纯函数：不碰磁盘、不做 UI；语言选择规则已在 `resolve` 中完成。

use helix_core::syntax::config::{
    Configuration, DebugAdapterConfig, DebugTemplate, FormatterConfiguration,
    LanguageServerConfiguration, LanguageServerFeatures,
};
use helix_servers::manifest::Kind;
use helix_servers::resolve::{Attachment, EffectiveTools, Source};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Skip {
    /// 目标语言不在 `Configuration` 里（不能生成半截条目）。
    UnknownLanguage { recipe: String, language: String },
    /// 用户已显式配置（绝对路径 command / 已有 debugger / 已有 formatter）。
    UserDefined { recipe: String, language: String },
}

#[derive(Debug, Default)]
pub(crate) struct Report {
    pub attached: Vec<Attachment>,
    pub skipped: Vec<Skip>,
}

pub(crate) fn kind_str(kind: Kind) -> &'static str {
    match kind {
        Kind::Lsp => "lsp",
        Kind::Dap => "dap",
        Kind::Linter => "linter",
        Kind::Formatter => "formatter",
    }
}

/// 取有效工具里需要挂接的附件（LSP 全量、DAP/formatter 单槽；linter 不挂接）。
pub(crate) fn attachments(eff: &EffectiveTools) -> Vec<Attachment> {
    let mut out = Vec::new();
    for (lang, tools) in &eff.languages {
        for att in &tools.lsp {
            out.push(att.clone());
        }
        if let Some(att) = &tools.debugger {
            out.push(att.clone());
        }
        if let Some(att) = &tools.formatter {
            out.push(att.clone());
        }
        let _ = lang;
    }
    out.sort_by(|a, b| {
        (a.language.as_str(), a.kind, a.name.as_str()).cmp(&(
            b.language.as_str(),
            b.kind,
            b.name.as_str(),
        ))
    });
    out
}

fn bare_name(path: &std::path::Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
}

/// 把挂接写入 `Configuration`（纯函数）。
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
                    Some([first, rest @ ..]) if !first.is_empty() => {
                        // Managed installs live outside the editor PATH; resolve a
                        // bare dap-cmd name to the managed/local binary path.
                        let resolved = if att.command.file_stem().and_then(|s| s.to_str())
                            == Some(first.as_str())
                            || att.command.to_string_lossy() == *first
                        {
                            att.command.to_string_lossy().into_owned()
                        } else {
                            first.clone()
                        };
                        (resolved, rest.to_vec())
                    }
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
            Kind::Linter => continue,
        }
        report.attached.push(att.clone());
    }
    report
}

/// 调试/展示用来源名。
pub(crate) fn source_label(source: Source) -> &'static str {
    match source {
        Source::Managed => "managed",
        Source::Local => "local",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_servers::manifest::{Prefer, Settings};
    use helix_servers::resolve::{resolve, EnvSnapshot};
    use helix_servers::state::StateSnapshot;
    use helix_servers::version::Platform;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn conf(toml: &str) -> Configuration {
        toml::from_str(toml).unwrap()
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

    fn att(kind: Kind, name: &str, lang: &str, cmd: &str) -> Attachment {
        Attachment {
            name: name.to_string(),
            kind,
            language: lang.to_string(),
            command: PathBuf::from(cmd),
            source: Source::Managed,
            dap_cmd: None,
            format_args: Vec::new(),
            lint_cmd: None,
        }
    }

    #[test]
    fn inserts_new_server_and_appends_language_attachment() {
        let mut c = conf(RUST);
        let report = apply(
            &mut c,
            &[att(Kind::Lsp, "pyright", "rust", "/m/bin/pyright")],
        );
        assert!(c.language_server.contains_key("pyright"));
        assert!(c.language[0]
            .language_servers
            .iter()
            .any(|s| s.name == "pyright"));
        assert_eq!(report.attached.len(), 1);
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn resolves_bare_command_to_absolute_managed_path() {
        let mut c = conf(RUST);
        let report = apply(&mut c, &[att(Kind::Lsp, "ra", "rust", "/m/bin/ra")]);
        assert_eq!(c.language_server["ra"].command, "/m/bin/ra");
        assert_eq!(report.attached.len(), 1);
    }

    #[test]
    fn user_defined_command_and_debugger_are_preserved() {
        let mut c = conf(RUST);
        c.language_server.get_mut("ra").unwrap().command = "/custom/ra".into();
        c.language[0].debugger = Some(DebugAdapterConfig {
            name: "lldb".into(),
            transport: "stdio".into(),
            command: "lldb-dap".into(),
            args: vec![],
            port_arg: None,
            default_console: None,
            templates: vec![],
            quirks: Default::default(),
        });
        let report = apply(
            &mut c,
            &[
                att(Kind::Lsp, "ra", "rust", "/m/bin/ra"),
                att(Kind::Dap, "lldb-dap", "rust", "/m/bin/lldb-dap"),
            ],
        );
        assert_eq!(c.language_server["ra"].command, "/custom/ra");
        assert!(report
            .skipped
            .iter()
            .any(|s| matches!(s, Skip::UserDefined { .. })));
        assert_eq!(report.attached.len(), 0);
    }

    #[test]
    fn dap_cmd_and_formatter_are_applied() {
        let mut c = conf(RUST);
        let mut dap = att(Kind::Dap, "debugpy", "rust", "/m/bin/debugpy");
        dap.dap_cmd = Some(vec![
            "python3".into(),
            "-m".into(),
            "debugpy.adapter".into(),
        ]);
        let mut fmt = att(Kind::Formatter, "rustfmt", "rust", "/m/bin/rustfmt");
        fmt.format_args = vec!["--edition".into(), "2021".into()];
        let report = apply(&mut c, &[dap, fmt]);
        assert_eq!(report.attached.len(), 2);
        let dbg = c.language[0].debugger.as_ref().unwrap();
        assert_eq!(dbg.command, "python3");
        assert_eq!(dbg.args, vec!["-m", "debugpy.adapter"]);
        let f = c.language[0].formatter.as_ref().unwrap();
        assert_eq!(f.command, "/m/bin/rustfmt");
        assert_eq!(f.args, vec!["--edition", "2021"]);
    }

    #[test]
    fn attachments_from_effective_tools_follow_prefer() {
        let manifest = helix_servers::manifest::Manifest::load(
            r#"
            [server-manager.registry.ra]
            url = "https://x/{version}/ra.gz"
            version = "1"
            sha256 = "a"
            bin = "rust-analyzer"
            bin-name = "rust-analyzer"
            languages = ["rust"]

            [server-manager.registry.fmt1]
            url = "https://x/f1"
            sha256 = "b"
            bin = "f1"
            bin-name = "f1"
            kind = "formatter"
            languages = ["rust"]

            [server-manager.registry.fmt2]
            url = "https://x/f2"
            sha256 = "c"
            bin = "f2"
            bin-name = "f2"
            kind = "formatter"
            languages = ["rust"]
            "#,
            None,
            None,
        )
        .unwrap();
        let mut manifest = manifest;
        manifest.settings = Settings {
            attach_local: false,
            mirror: None,
            allow_unverified: false,
            prefer: BTreeMap::from([(
                "rust".to_string(),
                Prefer {
                    formatter: Some("fmt2".to_string()),
                    dap: None,
                    linters: None,
                },
            )]),
        };
        let state = StateSnapshot {
            manifest,
            ..Default::default()
        };
        let mut env = EnvSnapshot {
            managed_root: PathBuf::from("/m"),
            platform: Platform::new("linux", "x86_64"),
            ..Default::default()
        };
        env.managed_bins.insert("rust-analyzer".to_string());
        env.managed_bins.insert("f1".to_string());
        env.managed_bins.insert("f2".to_string());
        let eff = resolve(&state, &env);
        let atts = attachments(&eff);
        let names: Vec<_> = atts.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["ra", "fmt2"]);
    }
}
