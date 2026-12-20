//! `:server install` 分支：经 `ServerService` 计划并原子应用。

use super::*;

pub(super) fn run(
    editor: &mut Editor,
    arg: Option<&str>,
    arg2: Option<&str>,
) -> anyhow::Result<()> {
    let Some(name) = arg else {
        return Err(anyhow!("usage: server install <name> [version]"));
    };
    let service = service(editor)?;
    let snapshot = service.snapshot();
    let effective = service.effective();
    let Some(spec) = snapshot.spec(name).cloned() else {
        return Err(anyhow!("unknown server '{name}'(见 server list)"));
    };
    let tool = effective.tool(name);
    if let Some(t) = tool {
        match &t.availability {
            helix_servers::resolve::Availability::Managed { version, .. } => {
                let v = version
                    .as_deref()
                    .map(|s| format!(" v{s}"))
                    .unwrap_or_default();
                return Err(anyhow!(
                    "server '{name}' 已安装({v});升级用 server update {name}"
                ));
            }
            helix_servers::resolve::Availability::Local { path, version } => {
                let v = version
                    .as_deref()
                    .map(|s| format!(" v{s}"))
                    .unwrap_or_default();
                editor.set_status(format!(
                    "server '{name}' 本地已可用({}){},无需安装;卸载本地工具不受 server manager 管",
                    path.display(),
                    v
                ));
                return Ok(());
            }
            _ => {}
        }
    }
    if !spec.is_installable() {
        return Err(anyhow!(
            "server '{name}': 下载源未配置;内置配方待录,或配 [server-manager.registry.{name}] url/version"
        ));
    }
    let opts = helix_servers::plan::ApplyOptions {
        allow_unverified: snapshot.manifest.settings.allow_unverified,
        allow_project_changes: false,
    };
    let plan = service.plan_install(name, arg2, opts)?;
    let path = service
        .env()
        .managed_root
        .join("bin")
        .join(&spec.bin_name);
    editor.set_status(format!("installing '{name}' ..."));
    let path_str = path.display().to_string();
    apply_plans_async(editor, service, vec![plan], opts, move |results| {
        match results.into_iter().next() {
            Some((_, Ok(applied))) => (true, format!("{} -> {}", applied.message, path_str)),
            Some((_, Err(e))) => (false, format!("server install: {e}")),
            None => (false, "server install: 无计划".to_string()),
        }
    });
    Ok(())
}
