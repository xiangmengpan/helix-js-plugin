//! 对象模型写操作：`helix.buffer.*` / `helix.window.*` 的受控写入。
//!
//! JS 只能发 `UiRequest::ObjectOp`，这里在主线程的 `Editor` 上应用；不把 `Document`
//! 或 `Rope` 暴露给 boa。
//!
//! 所有命令都先校验引用/目标是否存在，再调用 `Editor` 的既有语义；失败只设置状态栏
//! 错误，不 panic。

use super::*;

use helix_core::{Range, Selection, SmallVec};
use helix_js::{BufferSelection, ObjectOp};
use helix_view::editor::Action;
use helix_view::ViewId;

fn find_document(editor: &Editor, id: u64) -> Option<helix_view::DocumentId> {
    editor
        .documents
        .keys()
        .copied()
        .find(|doc_id| doc_id.as_u64() == id)
}

fn find_view(editor: &Editor, id: u64) -> Option<ViewId> {
    editor
        .views
        .views()
        .find(|(view, _)| view.id.as_u64() == id)
        .map(|(view, _)| view.id)
}

fn build_selection(
    text: &helix_core::Rope,
    selections: &[BufferSelection],
) -> anyhow::Result<Selection> {
    if selections.is_empty() {
        anyhow::bail!("selections must not be empty");
    }
    let mut ranges: SmallVec<[Range; 1]> = selections
        .iter()
        .map(|selection| {
            let anchor = pos_to_char(text, selection.anchor.0, selection.anchor.1);
            let head = pos_to_char(text, selection.head.0, selection.head.1);
            Range::new(anchor, head)
        })
        .collect();
    if ranges.len() == 1 {
        let range = ranges.pop().expect("one selection range");
        Ok(Selection::single(range.anchor, range.head))
    } else {
        ranges.sort_unstable_by_key(Range::from);
        let primary = ranges.len() - 1;
        Ok(Selection::new(ranges, primary))
    }
}

fn apply_selection(
    editor: &mut Editor,
    view_id: ViewId,
    selections: &[BufferSelection],
) -> anyhow::Result<()> {
    let Some(view) = editor.views.try_get(view_id) else {
        anyhow::bail!("no window with id {}", view_id.as_u64());
    };
    let doc_id = view.doc;
    let selection = build_selection(doc_mut!(editor, &doc_id).text(), selections)?;
    let doc = doc_mut!(editor, &doc_id);
    doc.set_selection(view_id, selection);
    Ok(())
}

pub(crate) fn handle_object_op(req: helix_js::ObjectOpReq) -> anyhow::Result<()> {
    job::dispatch_blocking(move |editor, _compositor, _js| match req.op {
        ObjectOp::BufferSetSelection { id, selections } => {
            let Some(doc_id) = find_document(editor, id) else {
                editor.set_error(format!("buffer.set_selection: no buffer with id {id}"));
                return;
            };
            let Some(view_id) = editor
                .views
                .views()
                .find(|(view, _)| view.doc == doc_id)
                .map(|(view, _)| view.id)
            else {
                editor.set_error(format!(
                    "buffer.set_selection: buffer {id} is not displayed in any window"
                ));
                return;
            };
            if let Err(err) = apply_selection(editor, view_id, &selections) {
                editor.set_error(format!("buffer.set_selection: {err}"));
            }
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
        ObjectOp::WindowFocus { id } => {
            let Some(view_id) = find_view(editor, id) else {
                editor.set_error(format!("window.focus: no window with id {id}"));
                return;
            };
            editor.focus(view_id);
        }
        ObjectOp::WindowSetBuffer { id, buffer_id } => {
            let Some(view_id) = find_view(editor, id) else {
                editor.set_error(format!("window.set_buffer: no window with id {id}"));
                return;
            };
            let Some(doc_id) = find_document(editor, buffer_id) else {
                editor.set_error(format!("window.set_buffer: no buffer with id {buffer_id}"));
                return;
            };
            editor.focus(view_id);
            editor.switch(doc_id, Action::Replace);
        }
        ObjectOp::WindowSetSelection { id, selections } => {
            let Some(view_id) = find_view(editor, id) else {
                editor.set_error(format!("window.set_selection: no window with id {id}"));
                return;
            };
            if let Err(err) = apply_selection(editor, view_id, &selections) {
                editor.set_error(format!("window.set_selection: {err}"));
            }
        }
    });
    Ok(())
}
