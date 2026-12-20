//! `:server remove` 分支：经 `ServerService` 只删归属记录内文件。

use super::*;

pub(super) fn run(editor: &mut Editor, arg: Option<&str>) -> anyhow::Result<()> {
    let Some(name) = arg else {
        return Err(anyhow!("usage: server remove <name>"));
    };
    let service = service(editor)?;
    let plan = service.plan_remove(name)?;
    let opts = helix_servers::plan::ApplyOptions::default();
    service.apply(&plan, opts, |_, _| {})?;
    editor.set_status(format!("removed '{name}';若正被 LSP 使用,重启后生效"));
    Ok(())
}
