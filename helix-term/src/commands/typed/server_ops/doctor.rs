//! `:server doctor [name]` —— 自检：能不能跑、被谁引用、为什么没生效。

use super::*;

/// 一条自检结论。
struct Check {
    ok: bool,
    what: String,
    detail: String,
}

/// 一个语言配置的"引用快照"：谁挂了哪些 server / formatter / debugger。
struct Effective {
    lsp_refs: Vec<(String, String)>,
    fmt_refs: Vec<(String, String)>,
    dap_refs: Vec<(String, String)>,
}

fn effective(editor: &Editor) -> Effective {
    let loader: &helix_core::syntax::Loader = &editor.syn_loader.load();
    let mut out = Effective {
        lsp_refs: Vec::new(),
        fmt_refs: Vec::new(),
        dap_refs: Vec::new(),
    };
    for cfg in loader.language_configs() {
        for ls in &cfg.language_servers {
            out.lsp_refs
                .push((cfg.language_id.clone(), ls.name.clone()));
        }
        if let Some(f) = &cfg.formatter {
            let base = std::path::Path::new(&f.command)
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| f.command.clone());
            out.fmt_refs.push((cfg.language_id.clone(), base));
        }
        if let Some(d) = &cfg.debugger {
            out.dap_refs.push((cfg.language_id.clone(), d.name.clone()));
        }
    }
    out
}

pub(super) fn run(editor: &mut Editor, name: Option<&str>) -> anyhow::Result<()> {
    let service = service(editor)?;
    let snapshot = service.snapshot();
    let effective_tools = service.effective();
    let specs: Vec<helix_servers::manifest::ToolSpec> = match name {
        Some(n) => vec![snapshot
            .spec(n)
            .cloned()
            .ok_or_else(|| anyhow!("unknown server '{n}'（见 :server list）"))?],
        None => snapshot.manifest.specs.clone(),
    };
    if specs.is_empty() {
        editor.set_status("server registry is empty");
        return Ok(());
    }
    let langs_path = read_langs_path();
    let eff = effective(editor);

    // `--version` probes can take up to 2s each; keep them off the UI thread
    // when a Tokio runtime is available and deliver the finished doc via job.
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        editor.set_status("server doctor: checking servers…");
        std::thread::spawn(move || {
            let text = build_doctor_text(&langs_path, &specs, &effective_tools, &eff);
            handle.spawn(async move {
                let _ = crate::job::dispatch(move |editor, _compositor, _js| {
                    apply_doctor_text(editor, &text);
                })
                .await;
            });
        });
        return Ok(());
    }

    let text = build_doctor_text(&langs_path, &specs, &effective_tools, &eff);
    apply_doctor_text(editor, &text);
    Ok(())
}

fn build_doctor_text(
    langs_path: &std::path::Path,
    specs: &[helix_servers::manifest::ToolSpec],
    effective_tools: &helix_servers::resolve::EffectiveTools,
    eff: &Effective,
) -> String {
    let mut lines: Vec<String> = vec![format!(
        "// server doctor —— 语言配置: {} + 运行时挂接",
        langs_path.display()
    )];
    let mut problems = 0usize;
    for spec in specs {
        let status = effective_tools.tool(&spec.name);
        let checks = check_spec(spec, status, eff);
        let bad = checks.iter().filter(|c| !c.ok).count();
        problems += bad;
        lines.push(String::new());
        lines.push(format!(
            "{} ({}){}",
            spec.name,
            kind_name(spec.kind),
            if bad == 0 { "" } else { "  ← 有问题" }
        ));
        for c in &checks {
            lines.push(format!(
                "  {} {:<14} {}",
                if c.ok { "✓" } else { "✗" },
                c.what,
                c.detail
            ));
        }
    }
    lines.push(String::new());
    lines.push(if problems == 0 {
        "// 全部通过".to_string()
    } else {
        format!("// {problems} 项需要处理（✗ 标出的那几行）")
    });
    lines.join("\n") + "\n"
}

fn apply_doctor_text(editor: &mut Editor, text: &str) {
    let reuse = editor
        .server_doctor_doc
        .filter(|id| editor.documents.contains_key(id));
    match reuse {
        Some(id) => editor.switch(id, helix_view::editor::Action::Replace),
        None => {
            editor.new_file(helix_view::editor::Action::Replace);
            let (_, doc) = helix_view::current!(editor);
            editor.server_doctor_doc = Some(doc.id());
        }
    }
    let (view, doc) = helix_view::current!(editor);
    let transaction =
        helix_core::Transaction::change(doc.text(), std::iter::once((0, 0, Some(text.into()))));
    doc.apply(&transaction, view.id);
    doc.mark_saved_now();
    doc.set_selection(view.id, helix_core::Selection::point(0));
}

fn read_langs_path() -> PathBuf {
    helix_loader::lang_config_file()
}

fn kind_name(k: helix_servers::manifest::Kind) -> &'static str {
    helix_servers::manifest::Kind::as_str(k)
}

fn check_spec(
    spec: &helix_servers::manifest::ToolSpec,
    status: Option<&helix_servers::resolve::ToolStatus>,
    eff: &Effective,
) -> Vec<Check> {
    use helix_servers::manifest::Kind;
    use helix_servers::resolve::{Availability, BlockReason};
    let mut out = Vec::new();
    let (bin, avail) = match status.map(|s| &s.availability) {
        Some(Availability::Managed { path, .. }) => {
            (Some(path.clone()), "受管（server-manager 装的）")
        }
        Some(Availability::Local { path, .. }) => (Some(path.clone()), "本机已有（PATH 里）"),
        Some(Availability::Blocked { reason }) => {
            let why = match reason {
                BlockReason::Unverified => "未校验（缺 sha256）",
                BlockReason::MissingRequires => "缺工具链",
                BlockReason::NoSource => "配方未配置下载源",
            };
            (None, why)
        }
        _ => (None, "未安装"),
    };
    out.push(Check {
        ok: bin.is_some(),
        what: "可执行".into(),
        detail: match &bin {
            Some(p) => format!("{}（{avail}）", p.display()),
            None => format!(
                "{avail}{}",
                if spec.is_installable() {
                    format!("；可 :server install {}", spec.name)
                } else {
                    "；配方未配置下载源".to_string()
                }
            ),
        },
    });
    if let Some(p) = &bin {
        let exec = is_executable(p);
        let v = if exec {
            helix_servers::paths::probe_version(p)
        } else {
            None
        };
        out.push(Check {
            ok: exec,
            what: "可执行位".into(),
            detail: if !exec {
                format!("{} 不可执行（perm 0644？挂载 noexec？）", p.display())
            } else if let Some(v) = v {
                format!("`--version` → {v}")
            } else {
                "可执行（它不报版本 —— 服务器类二进制正常，如 lldb-dap）".to_string()
            },
        });
    }
    if !spec.requires.is_empty() {
        let missing: Vec<&str> = status
            .map(|s| s.missing_requires.iter().map(String::as_str).collect())
            .unwrap_or_default();
        out.push(Check {
            ok: missing.is_empty(),
            what: "工具链".into(),
            detail: if missing.is_empty() {
                format!("{} 都在 PATH", spec.requires.join(", "))
            } else {
                format!(
                    "缺 {}（装好后才能 :server install {}）",
                    missing
                        .iter()
                        .map(|t| format!("`{t}`"))
                        .collect::<Vec<_>>()
                        .join(" "),
                    spec.name
                )
            },
        });
    }
    match spec.kind {
        Kind::Lsp => {
            let langs: Vec<&str> = eff
                .lsp_refs
                .iter()
                .filter(|(_, n)| n == &spec.name)
                .map(|(l, _)| l.as_str())
                .collect();
            let referenced = !langs.is_empty();
            out.push(Check {
                ok: referenced,
                what: "被引用".into(),
                detail: if referenced {
                    format!("{} 的 language-servers 里挂了它", langs.join(", "))
                } else {
                    "没有任何语言的 language-servers 指向它 ⇒ 打开文件也不会启动它（:server unmanage 可停用自动挂接）".to_string()
                },
            });
        }
        Kind::Dap => {
            let langs: Vec<&str> = eff
                .dap_refs
                .iter()
                .filter(|(_, n)| n == &spec.name)
                .map(|(l, _)| l.as_str())
                .collect();
            let referenced = !langs.is_empty();
            out.push(Check {
                ok: referenced,
                what: "被引用".into(),
                detail: if referenced {
                    format!("{} 的 debugger 指向它", langs.join(", "))
                } else {
                    "没有语言的 debugger 指向它 ⇒ `:debug-start` 找不到 adapter".into()
                },
            });
        }
        Kind::Formatter => {
            let langs: Vec<&str> = eff
                .fmt_refs
                .iter()
                .filter(|(_, b)| b == &spec.bin_name || b == &spec.name)
                .map(|(l, _)| l.as_str())
                .collect();
            let referenced = !langs.is_empty();
            out.push(Check {
                ok: referenced,
                what: "被引用".into(),
                detail: if referenced {
                    format!("{} 的 formatter 指向它", langs.join(", "))
                } else {
                    "没有语言的 formatter 指向它 ⇒ `:format` 不会用它".into()
                },
            });
        }
        Kind::Linter => out.push(Check {
            ok: false,
            what: "接线方式".into(),
            detail: "请检查 :lint 的 linter 白名单与安装状态".into(),
        }),
    }
    out
}

fn is_executable(p: &std::path::Path) -> bool {
    match std::fs::metadata(p) {
        Ok(m) => {
            if !m.is_file() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                m.permissions().mode() & 0o111 != 0
            }
            #[cfg(not(unix))]
            {
                true
            }
        }
        Err(_) => false,
    }
}
