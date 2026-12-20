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
    js: &mut Option<&mut helix_js::host::JsHost>,
    ServerListRowsReq { id }: ServerListRowsReq,
) -> anyhow::Result<()> {
    // 面板行数据:经 ServerService 快照/有效解析算好回投
    let rows = match crate::server_service::from_loader_with_probes() {
        Ok(service) => {
            let snapshot = service.snapshot();
            let effective = service.effective();
            crate::server_snapshot::rows_for_js(&snapshot, &effective)
        }
        Err(err) => {
            log::error!("server rows service: {err:#}");
            Vec::new()
        }
    };
    if let Some(host) = js.as_mut() {
        if let Err(e) = host.deliver_server_rows(id, rows) {
            log::error!("server rows deliver: {e:#}");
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
