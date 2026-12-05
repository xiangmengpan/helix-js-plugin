//! 统一对象模型的写操作（Phase 1）。
//!
//! 这些操作来自 `helix.buffer.set_selection/save/set_readonly`。JS 侧只入队
//! `UiRequest::ObjectOp`，这里在主线程的 `Editor` 上应用；不把 `Document`
//! 或 `Rope` 暴露给 boa。

use super::*;

use helix_core::{Range, Selection, SmallVec};
use helix_js::ObjectOp;

fn find_document(editor: &Editor, id: u64) -> Option<helix_view::DocumentId> {
    editor
        .documents
        .keys()
        .copied()
        .find(|doc_id| doc_id.as_u64() == id)
}

pub(crate) fn handle_object_op(req: helix_js::ObjectOpReq) -> anyhow::Result<()> {
    job::dispatch_blocking(move |editor, _compositor, _js| match req.op {
        ObjectOp::BufferSetSelection { id, selections } => {
            let Some(doc_id) = find_document(editor, id) else {
                editor.set_error(format!("buffer.set_selection: no buffer with id {id}"));
                return;
            };
            let Some(view_id) = editor
                .tree
                .views()
                .find(|(view, _)| view.doc == doc_id)
                .map(|(view, _)| view.id)
            else {
                editor.set_error(format!(
                    "buffer.set_selection: buffer {id} is not displayed in any window"
                ));
                return;
            };
            let doc = doc_mut!(editor, &doc_id);
            let text = doc.text();
            let mut ranges: SmallVec<[Range; 1]> = selections
                .iter()
                .map(|selection| {
                    let anchor = pos_to_char(text, selection.anchor.0, selection.anchor.1);
                    let head = pos_to_char(text, selection.head.0, selection.head.1);
                    Range::new(anchor, head)
                })
                .collect();
            let selection = if ranges.len() == 1 {
                let range = ranges.pop().expect("one selection range");
                Selection::single(range.anchor, range.head)
            } else {
                ranges.sort_unstable_by_key(Range::from);
                let primary = ranges.len() - 1;
                Selection::new(ranges, primary)
            };
            doc.set_selection(view_id, selection);
        }
        ObjectOp::BufferSave { id } => {
            let Some(doc_id) = find_document(editor, id) else {
                editor.set_error(format!("buffer.save: no buffer with id {id}"));
                return;
            };
            if doc!(editor, &doc_id).readonly_forced {
                editor.set_error("buffer.save: buffer is read-only (`:read-only` 解除)");
                return;
            }
            match editor.save(doc_id, None::<std::path::PathBuf>, false) {
                Ok(()) => crate::handlers::lsp_folds::request_lsp_folds(editor, doc_id),
                Err(err) => editor.set_error(format!("buffer.save: {err}")),
            }
        }
        ObjectOp::BufferSetReadonly { id, on } => {
            let Some(doc_id) = find_document(editor, id) else {
                editor.set_error(format!("buffer.set_readonly: no buffer with id {id}"));
                return;
            };
            doc_mut!(editor, &doc_id).readonly_forced = on;
        }
    });
    Ok(())
}
