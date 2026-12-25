//! `:server update` 分支：经 `ServerService` 计划并更新受管安装。

use super::*;

pub(super) fn run(
    editor: &mut Editor,
    arg: Option<&str>,
    version: Option<&str>,
) -> anyhow::Result<()> {
    let service = service(editor)?;
    let snapshot = service.snapshot();
    let effective = service.effective();
    let targets: Vec<String> = match arg {
        Some(name) => {
            if snapshot.spec(name).is_none() {
                return Err(anyhow!("unknown server '{name}'"));
            }
            let avail = effective.tool(name).map(|t| &t.availability);
            match avail {
                Some(helix_servers::resolve::Availability::Managed { .. }) => {
                    vec![name.to_string()]
                }
                Some(helix_servers::resolve::Availability::Local { path, .. }) => {
                    return Err(anyhow!(
                        "server '{name}' 由本地提供({}),不走 server manager 升级(受管安装才可 update)",
                        path.display()
                    ));
                }
                _ => return Err(anyhow!("server '{name}' 未安装,用 install")),
            }
        }
        None => effective
            .tools
            .iter()
            .filter(|t| {
                matches!(
                    t.availability,
                    helix_servers::resolve::Availability::Managed { .. }
                ) && t.installable
            })
            .map(|t| t.name.clone())
            .collect(),
    };
    if targets.is_empty() {
        editor.set_status("nothing to update");
        return Ok(());
    }
    let opts = helix_servers::plan::ApplyOptions {
        allow_unverified: snapshot.manifest.settings.allow_unverified,
        allow_project_changes: false,
    };
    let mut plans = Vec::new();
    let mut pre_failed: Vec<String> = Vec::new();
    let single_target = targets.len() == 1;
    for name in targets {
        let version = if single_target { version } else { None };
        match service.plan_update(&name, version, opts) {
            Ok(plan) => plans.push(plan),
            Err(e) => pre_failed.push(format!("{name}: {e:#}")),
        }
    }
    if plans.is_empty() {
        editor.set_error(format!(
            "server update: updated 0, failed {} ({})",
            pre_failed.len(),
            pre_failed.join(" | ")
        ));
        return Ok(());
    }
    editor.set_status(format!("updating {} server(s) ...", plans.len()));
    apply_plans_async(editor, service, plans, opts, move |results| {
        let mut updated = 0u32;
        let mut failed = pre_failed;
        for (name, result) in results {
            match result {
                Ok(_) => updated += 1,
                Err(e) => failed.push(format!("{name}: {e}")),
            }
        }
        if failed.is_empty() {
            (true, format!("updated {updated} server(s)"))
        } else {
            (
                false,
                format!(
                    "server update: updated {updated}, failed {} ({})",
                    failed.len(),
                    failed.join(" | ")
                ),
            )
        }
    });
    Ok(())
}
