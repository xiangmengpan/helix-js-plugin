//! `:server remove` 分支：经 `ServerService` 只删归属记录内文件（后台执行）。

use super::*;

pub(super) fn run(editor: &mut Editor, arg: Option<&str>) -> anyhow::Result<()> {
    let Some(name) = arg else {
        return Err(anyhow!("usage: server remove <name>"));
    };
    let service = service(editor)?;
    let plan = service.plan_remove(name)?;
    let opts = helix_servers::plan::ApplyOptions::default();
    let name_owned = name.to_string();
    editor.set_status(format!("removing '{name}' ..."));
    apply_plans_async(
        editor,
        service,
        vec![plan],
        opts,
        move |results| match results.into_iter().next() {
            Some((_, Ok(_))) => (
                true,
                format!("removed '{name_owned}';若正被 LSP 使用,重启后生效"),
            ),
            Some((_, Err(e))) => (false, format!("server remove: {e}")),
            None => (false, "server remove: 无计划".to_string()),
        },
    );
    Ok(())
}
