//! `:server list` 分支：读 `ServerService` 的有效解析结果。

use super::*;

pub(super) fn run(editor: &mut Editor) -> anyhow::Result<()> {
    let service = service(editor)?;
    let eff = service.effective();
    let mut parts = Vec::new();
    for tool in &eff.tools {
        let mark = match &tool.availability {
            helix_servers::resolve::Availability::Managed { version, .. } => {
                let v = version
                    .as_deref()
                    .map(|s| format!("@{s}"))
                    .unwrap_or_default();
                format!("\u{2713}{}{v}", tool.name)
            }
            helix_servers::resolve::Availability::Local { version, .. } => {
                let v = version
                    .as_deref()
                    .map(|s| format!(" v{s}"))
                    .unwrap_or_default();
                format!("{}⊙(本机{})", tool.name, v)
            }
            _ if tool.installable => format!("{}-（可装）", tool.name),
            _ => format!("{}-（无源）", tool.name),
        };
        parts.push(mark);
    }
    editor.set_status(format!(
        "servers[{}]: {}",
        eff.tools.len(),
        parts.join("  ")
    ));
    Ok(())
}
