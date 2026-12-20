//! `:server update` 分支：经 `ServerService` 计划并更新受管安装。

use super::*;

pub(super) fn run(editor: &mut Editor, arg: Option<&str>) -> anyhow::Result<()> {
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
    let (mut updated, mut failed) = (0u32, Vec::new());
    for name in targets {
        let result = service
            .plan_update(&name, None, opts)
            .and_then(|plan| service.apply(&plan, opts, |_, _| {}));
        match result {
            Ok(_) => updated += 1,
            Err(e) => failed.push(format!("{name}: {e:#}")),
        }
    }
    if failed.is_empty() {
        editor.set_status(format!("updated {updated} server(s)"));
    } else {
        editor.set_error(format!(
            "server update: updated {updated}, failed {} ({})",
            failed.len(),
            failed.join(" | ")
        ));
    }
    Ok(())
}
