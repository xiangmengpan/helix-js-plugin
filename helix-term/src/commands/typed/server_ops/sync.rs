//! `:server sync [check] [prune]` —— 按 `.helix/servers.toml` 经 `ServerService` 对齐环境。

use super::*;

pub(super) fn run(
    editor: &mut Editor,
    arg: Option<&str>,
    arg2: Option<&str>,
) -> anyhow::Result<()> {
    let mut check_only = false;
    let mut prune = false;
    for a in [arg, arg2].into_iter().flatten() {
        match a {
            "check" => check_only = true,
            "prune" => prune = true,
            other => {
                return Err(anyhow!(
                    "server sync: 未知参数 '{other}'（用法: :server sync [check] [prune]）"
                ))
            }
        }
    }
    let manifest_path = server_manager::project::config_path();
    let Some(desired) = server_manager::project::desired()? else {
        editor.set_status(format!(
            "没有 {} —— 在项目里写 `server = [\"rust-analyzer\", …]` 再 sync",
            manifest_path.display()
        ));
        return Ok(());
    };
    let manifest_text = std::fs::read_to_string(&manifest_path)?;
    let project_root = manifest_path
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let trust_path = helix_servers::project::trust_store_path(&helix_loader::data_dir());
    let trust_store = helix_servers::project::TrustStore::load(&trust_path)?;
    let trust_decision = trust_store.decide(&project_root, &manifest_text);
    let service = service(editor)?;
    let snapshot = service.snapshot();
    let effective = service.effective();
    let env = service.env();
    let opts = helix_servers::plan::ApplyOptions {
        allow_unverified: snapshot.manifest.settings.allow_unverified,
        allow_project_changes: false,
    };

    let mut wanted: std::collections::BTreeMap<String, Option<String>> = desired
        .servers
        .iter()
        .map(|name| (name.clone(), desired.versions.get(name).cloned()))
        .collect();
    let mut report: Vec<String> = Vec::new();
    for name in &desired.servers {
        match snapshot.spec(name) {
            None => report.push(format!(
                "✗ {name}: 配方里没有这个名字（:server search {name}）"
            )),
            Some(_) => match effective.tool(name).map(|t| &t.availability) {
                Some(helix_servers::resolve::Availability::Managed { .. }) => {
                    report.push(format!("✓ {name}: 已安装"));
                }
                Some(helix_servers::resolve::Availability::Local { path, .. }) => {
                    report.push(format!("✓ {name}: 本机已有（{}），无需装", path.display()));
                }
                _ => report.push(format!("＋ {name}: 待对齐")),
            },
        }
    }
    if !prune {
        // 默认不卸载清单外的受管项：把它们并入期望集合，避免 plan_sync 生成 remove。
        for record in snapshot.records.values() {
            if !wanted.contains_key(&record.name)
                && env.managed_bins.contains(&record.bin_name)
            {
                report.push(format!(
                    "· {}: 已装但清单没有（要卸加 prune）",
                    record.name
                ));
                wanted.insert(record.name.clone(), Some(record.version.clone()));
            }
        }
    } else {
        for record in snapshot.records.values() {
            if !desired.servers.contains(&record.name)
                && env.managed_bins.contains(&record.bin_name)
            {
                report.push(format!("－ {}: 待卸载（清单里没有）", record.name));
            }
        }
    }

    // 未知名会让 plan_sync 报错；先过滤掉并在上面已记入报告。
    let wanted: std::collections::BTreeMap<_, _> = wanted
        .into_iter()
        .filter(|(name, _)| snapshot.spec(name).is_some())
        .collect();
    let plans = helix_servers::plan::plan_sync(&snapshot, &env, &wanted, &opts)?;
    let head = if check_only {
        "server sync --check"
    } else {
        "server sync"
    };
    for plan in &plans {
        match plan.kind {
            helix_servers::plan::PlanKind::Install => {
                report.push(format!("＋ {}: 待安装", plan.name))
            }
            helix_servers::plan::PlanKind::Update => report.push(format!(
                "↑ {}: 待更新 {} -> {}",
                plan.name,
                plan.replace_version.as_deref().unwrap_or("?"),
                plan.actions
                    .first()
                    .and_then(|a| match a {
                        helix_servers::plan::PlanAction::InstallArchive { version, .. } => {
                            Some(version.clone())
                        }
                        helix_servers::plan::PlanAction::InstallTool { version, .. } => {
                            Some(version.clone())
                        }
                        _ => None,
                    })
                    .unwrap_or_default()
            )),
            helix_servers::plan::PlanKind::Remove => {
                report.push(format!("－ {}: 待卸载", plan.name))
            }
        }
    }
    if trust_decision != helix_servers::project::TrustDecision::Trusted {
        let why = match trust_decision {
            helix_servers::project::TrustDecision::Untrusted => "项目清单未信任",
            helix_servers::project::TrustDecision::Changed => "项目清单内容已变化，信任失效",
            helix_servers::project::TrustDecision::Trusted => unreachable!(),
        };
        report.push(format!("! {why}；确认后运行 :server trust，再执行 :server sync"));
        editor.set_status(format!("{head}: {why}（未执行，未下载）"));
        show(editor, head, &report, true)?;
        return Ok(());
    }
    if check_only || plans.is_empty() {
        editor.set_status(format!(
            "{head}: {} 项；{}",
            report.len(),
            if plans.is_empty() {
                "已对齐"
            } else {
                "有差异（去掉 check 执行）"
            }
        ));
        show(editor, head, &report, true)?;
        return Ok(());
    }

    for plan in &plans {
        match service.apply(plan, opts, |_, _| {}) {
            Ok(applied) => report.push(format!("✓ {}", applied.message)),
            Err(e) => report.push(format!("✗ {}: {e:#}", plan.name)),
        }
    }
    report.push("✓ 运行时挂接已刷新".to_string());
    editor.set_status(format!("{head}: 完成（{} 项，详见 buffer）", report.len()));
    show(editor, head, &report, false)?;
    Ok(())
}

fn show(editor: &mut Editor, head: &str, lines: &[String], check: bool) -> anyhow::Result<()> {
    let reuse = editor
        .server_sync_doc
        .filter(|id| editor.documents.contains_key(id));
    match reuse {
        Some(id) => editor.switch(id, helix_view::editor::Action::Replace),
        None => {
            editor.new_file(helix_view::editor::Action::Replace);
            let (_, doc) = helix_view::current!(editor);
            editor.server_sync_doc = Some(doc.id());
        }
    }
    let (view, doc) = helix_view::current!(editor);
    let body = format!(
        "// {head} —— 清单：{}{}\n\n{}\n",
        server_manager::project::config_path().display(),
        if check {
            "（check：没有改动磁盘）"
        } else {
            ""
        },
        lines.join("\n")
    );
    let transaction = helix_core::Transaction::change(
        doc.text(),
        std::iter::once((0, 0, Some(body.as_str().into()))),
    );
    doc.apply(&transaction, view.id);
    doc.mark_saved_now();
    doc.set_selection(view.id, helix_core::Selection::point(0));
    Ok(())
}
