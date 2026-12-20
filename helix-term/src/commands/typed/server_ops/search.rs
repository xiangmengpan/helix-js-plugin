//! `:server search` 分支：读 `ServerService` 的有效解析结果。

use super::*;

pub(super) fn run(editor: &mut Editor, arg: Option<&str>) -> anyhow::Result<()> {
    let Some(kw) = arg else {
        return Err(anyhow!("usage: server search <keyword>"));
    };
    let kw = kw.to_lowercase();
    let service = service(editor)?;
    let eff = service.effective();
    let hits: Vec<String> = eff
        .tools
        .iter()
        .filter(|t| {
            t.name.to_lowercase().contains(&kw)
                || t.languages.iter().any(|l| l.to_lowercase().contains(&kw))
        })
        .map(|t| {
            let mark = match &t.availability {
                helix_servers::resolve::Availability::Managed { .. } => "已装(受管)",
                helix_servers::resolve::Availability::Local { .. } => "本机已有",
                _ => "未装",
            };
            let hint = t
                .install_hint
                .as_deref()
                .map(|h| format!("；安装: {h}"))
                .unwrap_or_default();
            format!("{} ({mark}) langs={}{hint}", t.name, t.languages.join(","))
        })
        .collect();
    if hits.is_empty() {
        editor.set_status(format!("no server matches '{kw}'"));
    } else {
        editor.set_status(format!("matches: {}", hits.join("  ")));
    }
    Ok(())
}
