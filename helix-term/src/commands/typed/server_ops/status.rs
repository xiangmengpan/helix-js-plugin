//! `:server status` 分支：读 `ServerService` 快照与有效解析结果。

use super::*;

pub(super) fn run(editor: &mut Editor) -> anyhow::Result<()> {
    let service = service(editor)?;
    let snapshot = service.snapshot();
    let effective = service.effective();
    let env = service.env();

    let mut managed_rows = Vec::new();
    let mut local_rows = Vec::new();
    for tool in &effective.tools {
        match &tool.availability {
            helix_servers::resolve::Availability::Managed { version, .. } => {
                let v = version
                    .as_deref()
                    .map(|v| format!(" v{v}"))
                    .unwrap_or_default();
                managed_rows.push(format!("{}\u{2713}{}", tool.name, v));
            }
            helix_servers::resolve::Availability::Local { version, .. } => {
                let v = version
                    .as_deref()
                    .map(|v| format!(" v{v}"))
                    .unwrap_or_default();
                local_rows.push(format!("{}⊙{}", tool.name, v));
            }
            _ => {}
        }
    }

    let mut lsp = 0usize;
    let mut dap = 0usize;
    let mut fmt = 0usize;
    for tools in effective.languages.values() {
        lsp += tools.lsp.len();
        if tools.debugger.is_some() {
            dap += 1;
        }
        if tools.formatter.is_some() {
            fmt += 1;
        }
    }
    let ignored: Vec<String> = snapshot.ignored.iter().cloned().collect();
    let unverified: Vec<&str> = effective
        .tools
        .iter()
        .filter(|t| {
            t.unverified
                && !matches!(
                    t.availability,
                    helix_servers::resolve::Availability::Managed { .. }
                )
        })
        .map(|t| t.name.as_str())
        .collect();
    let mut msg = format!(
        "server-manager: {}/{} 受管/配方;本机已有 {};managed dir: {}\n已装(受管): {}\n本机: {}\n运行时挂接: {} 条（LSP {} / DAP {} / fmt {}）;ignored: {}",
        managed_rows.len(),
        effective.tools.len(),
        local_rows.len(),
        env.managed_root.display(),
        if managed_rows.is_empty() {
            "(无)".to_string()
        } else {
            managed_rows.join(", ")
        },
        if local_rows.is_empty() {
            "(无)".to_string()
        } else {
            local_rows.join(", ")
        },
        lsp + dap + fmt,
        lsp,
        dap,
        fmt,
        if ignored.is_empty() {
            "(无)".to_string()
        } else {
            ignored.join(", ")
        },
    );
    if !unverified.is_empty() {
        msg.push_str(&format!(
            "\n未校验配方（缺 sha256，需 allow-unverified）: {}",
            unverified.join(", ")
        ));
    }
    editor.set_status(msg);
    Ok(())
}
