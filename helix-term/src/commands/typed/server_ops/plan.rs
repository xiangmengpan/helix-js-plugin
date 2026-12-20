//! `:server plan <install|update|remove> <name>` —— 只计算并展示计划，不改磁盘。

use super::*;

pub(super) fn run(
    editor: &mut Editor,
    op: Option<&str>,
    name: Option<&str>,
) -> anyhow::Result<()> {
    let (Some(op), Some(name)) = (op, name) else {
        return Err(anyhow!("usage: server plan <install|update|remove> <name>"));
    };
    let service = service(editor)?;
    let snapshot = service.snapshot();
    let opts = helix_servers::plan::ApplyOptions {
        allow_unverified: snapshot.manifest.settings.allow_unverified,
        allow_project_changes: false,
    };
    let plan = match op {
        "install" => service.plan_install(name, None, opts)?,
        "update" => service.plan_update(name, None, opts)?,
        "remove" => service.plan_remove(name)?,
        other => {
            return Err(anyhow!(
                "unknown plan op '{other}'（install|update|remove）"
            ))
        }
    };
    let mut parts = vec![plan.summary()];
    if plan.unverified {
        parts.push(if opts.allow_unverified {
            "unverified（allow-unverified 已开）".to_string()
        } else {
            "未校验：缺 sha256，apply 会被拒绝（需 allow-unverified）".to_string()
        });
    }
    if let Some(reason) = plan.blocked {
        parts.push(format!("blocked: {reason:?}"));
    }
    if !plan.missing_requires.is_empty() {
        parts.push(format!("缺工具链: {}", plan.missing_requires.join(", ")));
    }
    for action in &plan.actions {
        match action {
            helix_servers::plan::PlanAction::InstallArchive {
                url, sha256, dest, ..
            } => parts.push(format!(
                "archive url={url} sha256={} dest={}",
                sha256.as_deref().unwrap_or("<none>"),
                dest.display()
            )),
            helix_servers::plan::PlanAction::InstallTool { cmd, args, .. } => {
                parts.push(format!("tool cmd={cmd} args={args:?}"))
            }
            helix_servers::plan::PlanAction::Remove { files, link, .. } => parts.push(format!(
                "remove {} file(s) + link {}",
                files.len(),
                link.display()
            )),
        }
    }
    editor.set_status(format!("plan: {}", parts.join(" · ")));
    Ok(())
}
