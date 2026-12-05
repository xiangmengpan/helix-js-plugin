//! 内容协议 Phase C：`pane.set_content` / `content.close` 的受控写入。
//!
//! JS 只发 `UiRequest::ContentOp`；这里在主线程拿到 `Compositor` 与 `Editor` 后
//! 调用布局/内容表的既有语义。失败只设置状态栏错误，不 panic。

use super::*;

use crate::ui::content::ContentId;
use helix_js::{ContentOp, ContentOpReq, SetPaneBufferReq};

/// `helix.pane.set_buffer(pane, buffer)`：同一 `Document` 在目标 pane 开新 View。
///
/// 引用 id → `DocumentId` 的映射在主线程做（JS 不持有 `Document`），随后交给
/// `Compositor::set_pane_buffer` 处理旧内容回收与焦点同步。
pub(crate) fn handle_set_pane_buffer(req: SetPaneBufferReq) -> anyhow::Result<()> {
    job::dispatch_blocking(move |editor, compositor, js| {
        let Some(doc_id) = editor
            .documents
            .keys()
            .copied()
            .find(|doc_id| doc_id.as_u64() == req.buffer)
        else {
            editor.set_error(format!(
                "pane.set_buffer: buffer {} 不存在（可能已关闭）",
                req.buffer
            ));
            return;
        };
        if let Err(err) = compositor.set_pane_buffer(req.pane, doc_id, editor, js) {
            editor.set_error(err);
        }
    });
    Ok(())
}

pub(crate) fn handle_content_op(req: ContentOpReq) -> anyhow::Result<()> {
    job::dispatch_blocking(move |editor, compositor, js| match req.op {
        ContentOp::SetPaneContent { pane, content } => {
            match compositor.set_pane_content(pane, ContentId::from_u64(content), editor, js) {
                Ok(()) => {}
                Err(err) => editor.set_error(err),
            }
        }
        ContentOp::CloseContent { content } => {
            match compositor.close_content_by_id(ContentId::from_u64(content), editor, js) {
                Ok(()) => {}
                Err(err) => editor.set_error(err),
            }
        }
    });
    Ok(())
}
