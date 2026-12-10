//! `:server unmanage` 分支(从 `server_op` 拆出;见 architecture-audit §9 S2)。

use super::*;

pub(super) fn run(editor: &mut Editor, arg: Option<&str>) -> anyhow::Result<()> {
    let Some(name) = arg else {
        return Err(anyhow!("usage: server unmanage <name>"));
    };
    match server_manager::availability(name) {
        Availability::Local(_) | Availability::Managed => {
            let on = !server_manager::ignored_local().contains(&name.to_string());
            // set_ignored 整 op 持写锁；挂接由下一帧 reconcile 摘除/恢复。
            let _op = server_manager::op_lock();
            server_manager::set_ignored(name, on)?;
            server_manager::attach::mark_dirty();
            editor.set_status(if on {
                format!("'{name}' 已停用挂接;server unmanage {name} 恢复")
            } else {
                format!("'{name}' 已恢复挂接")
            });
        }
        Availability::Missing => {
            return Err(anyhow!("server '{name}' 未安装/不在 PATH"));
        }
    }
    Ok(())
}
