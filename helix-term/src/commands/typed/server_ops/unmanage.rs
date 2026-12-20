//! `:server unmanage` 分支：经 `ServerService` 更新 ignored 名单。

use super::*;

pub(super) fn run(editor: &mut Editor, arg: Option<&str>) -> anyhow::Result<()> {
    let Some(name) = arg else {
        return Err(anyhow!("usage: server unmanage <name>"));
    };
    let service = service(editor)?;
    let snapshot = service.snapshot();
    let effective = service.effective();
    let available = effective
        .tool(name)
        .map(|t| {
            matches!(
                t.availability,
                helix_servers::resolve::Availability::Managed { .. }
                    | helix_servers::resolve::Availability::Local { .. }
            )
        })
        .unwrap_or(false);
    if !available {
        return Err(anyhow!("server '{name}' 未安装/不在 PATH"));
    }
    let on = !snapshot.is_ignored(name);
    service.set_ignored(name, on)?;
    editor.set_status(if on {
        format!("'{name}' 已停用挂接;server unmanage {name} 恢复")
    } else {
        format!("'{name}' 已恢复挂接")
    });
    Ok(())
}
