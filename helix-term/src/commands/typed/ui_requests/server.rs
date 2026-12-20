//! 服务器管理请求(3 个 arm;`ServerListRows` 是其中最大的一块,85 行)。
//!
//! 从 `typed.rs` 的 `apply_ui_requests` 拆出(G7):每个 arm 变成一个 handler,
//! 顶层只留分派。请求结构体的字段解构写在 handler 签名里,handler 体内是原 arm 的原文。

use super::*;

pub(crate) fn handle_server_op(ServerOpReq { op, arg }: ServerOpReq) -> anyhow::Result<()> {
    job::dispatch_blocking(move |editor, _compositor, mut _js| {
        if let Err(e) = server_op(editor, &op, arg.as_deref(), None) {
            editor.set_error(format!("server: {e}"));
        }
    });
    Ok(())
}

pub(crate) fn handle_server_list_rows(
    _js: &mut Option<&mut helix_js::host::JsHost>,
    ServerListRowsReq { id }: ServerListRowsReq,
) -> anyhow::Result<()> {
    // 面板行数据在后台线程计算（PATH 扫描 / --version 探测 / 快照解析都可能有 IO），
    // 算完再经 job 队列回主线程交付 JS 回调，避免阻塞 UI。
    let handle = tokio::runtime::Handle::try_current().ok();
    match handle {
        Some(handle) => {
            std::thread::spawn(move || {
                let rows = crate::server_snapshot::load_rows_with_probes();
                handle.spawn(async move {
                    let _ = crate::job::dispatch(move |_editor, _compositor, js| {
                        if let Some(host) = js {
                            if let Err(e) = host.deliver_server_rows(id, rows) {
                                log::error!("server rows deliver: {e:#}");
                            }
                        } else {
                            log::warn!("server rows: 没有可用的 JS 宿主");
                        }
                    })
                    .await;
                });
            });
        }
        None => {
            // 无 tokio 上下文（库内单元测试等）：退回同步计算。
            let rows = crate::server_snapshot::load_rows_with_probes();
            if let Some(host) = _js.as_deref_mut() {
                if let Err(e) = host.deliver_server_rows(id, rows) {
                    log::error!("server rows deliver: {e:#}");
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn handle_server_task(
    ServerTaskReq {
        task_id,
        items,
        sender,
    }: ServerTaskReq,
) -> anyhow::Result<()> {
    // 后台任务批次:在 job 边界取会话 service 后入队单 worker(串行)，事件异步回投
    let mapped: Vec<(String, String, Option<String>)> = items
        .into_iter()
        .map(|i| (i.op, i.name, i.version))
        .collect();
    job::dispatch_blocking(move |editor, _compositor, _js| {
        crate::commands::server_tasks::submit_with_service(
            task_id,
            mapped,
            sender,
            editor.server_service.clone(),
        );
    });
    Ok(())
}
