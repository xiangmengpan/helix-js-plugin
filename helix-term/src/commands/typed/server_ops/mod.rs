//! `:server` 子命令与 JS `helix.server.<op>` 的实现(S2:从 282 行的 `server_op` 拆出)。
//!
//! 拆法与 G7 的 `apply_ui_requests` 同构:**一个子命令一个文件**,arm 体逐行搬过去,
//! 顶层只留「重读配置 → 分派」。原始分支体没有改任何判断条件。
//!
//! 两个共用小工具(`resolve_version` / `ver_path`)原本是 `server_op` 里的闭包,搬成模块级
//! 函数 —— 它们本来就不捕获任何东西。

use super::*;


mod doctor;
mod install;
mod list;
mod log;
mod plan;
mod remove;
mod search;
mod status;
mod sync;
mod trust;
mod unmanage;
mod update;

/// 取会话持有的 ServerService（没有则按 loader 环境构造一次）。
pub(super) fn service(
    editor: &Editor,
) -> anyhow::Result<std::sync::Arc<crate::server_service::ServerService>> {
    editor
        .server_service
        .clone()
        .or_else(|| crate::server_service::from_loader().ok())
        .ok_or_else(|| anyhow!("server service 不可用"))
}

/// 在后台线程顺序执行计划，完成后经 job 队列回主线程更新状态/错误。
pub(super) fn apply_plans_async(
    editor: &mut Editor,
    service: std::sync::Arc<crate::server_service::ServerService>,
    plans: Vec<helix_servers::plan::Plan>,
    opts: helix_servers::plan::ApplyOptions,
    on_done: impl FnOnce(
            Vec<(String, Result<helix_servers::executor::Applied, String>)>,
        ) -> (bool, String)
        + Send
        + 'static,
) {
    match tokio::runtime::Handle::try_current().ok() {
        Some(handle) => {
            std::thread::spawn(move || {
                let mut results = Vec::new();
                for plan in plans {
                    let name = plan.name.clone();
                    let r = service
                        .apply(&plan, opts, |_, _| {})
                        .map_err(|e| format!("{e:#}"));
                    results.push((name, r));
                }
                let (ok, msg) = on_done(results);
                handle.spawn(async move {
                    let _ = crate::job::dispatch(move |editor, _compositor, _js| {
                        if ok {
                            editor.set_status(msg);
                        } else {
                            editor.set_error(msg);
                        }
                    })
                    .await;
                });
            });
        }
        None => {
            let mut results = Vec::new();
            for plan in plans {
                let name = plan.name.clone();
                let r = service
                    .apply(&plan, opts, |_, _| {})
                    .map_err(|e| format!("{e:#}"));
                results.push((name, r));
            }
            let (ok, msg) = on_done(results);
            if ok {
                editor.set_status(msg);
            } else {
                editor.set_error(msg);
            }
        }
    }
}

/// server 操作核心(`:server` 命令与 JS API `helix.server.<op>` 共用)。
pub(crate) fn server_op(
    editor: &mut Editor,
    sub: &str,
    arg: Option<&str>,
    arg2: Option<&str>,
) -> anyhow::Result<()> {
    match sub {
        "list" => list::run(editor),
        "search" => search::run(editor, arg),
        "install" => install::run(editor, arg, arg2),
        "update" => update::run(editor, arg),
        "remove" => remove::run(editor, arg),
        "unmanage" | "ignore" => unmanage::run(editor, arg),
        "status" => status::run(editor),
        "plan" => plan::run(editor, arg, arg2),
        "doctor" => doctor::run(editor, arg),
        "log" => log::run(editor, arg, arg2),
        "sync" => sync::run(editor, arg, arg2),
        "trust" => trust::run(editor, false),
        "untrust" => trust::run(editor, true),
        other => Err(anyhow!(
            "unknown server subcommand '{other}'(list|search|install|update|remove|unmanage|status|doctor|log|sync)"
        )),
    }
}
