//! 内容协议 Phase C：`pane.set_content` / `content.close` 的受控写入。
//!
//! JS 只发 `UiRequest::ContentOp`；这里在主线程拿到 `Compositor` 与 `Editor` 后
//! 调用布局/内容表的既有语义。失败只设置状态栏错误，不 panic。

use super::*;

use crate::ui::content::ContentId;
use helix_js::{ContentOp, ContentOpReq};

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
