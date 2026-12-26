//! `helix.buffer.text`：主线程 Rope 快照，异步兑现 Promise。

use helix_js::AsyncEvent;
use helix_js::BufferTextReq;

use crate::job;

fn char_at(doc: &helix_view::Document, (row, col): (usize, usize)) -> Result<usize, String> {
    let text = doc.text();
    if row >= text.len_lines() {
        return Err(format!(
            "row {row} out of range (lines={})",
            text.len_lines()
        ));
    }
    let line = text.line(row);
    let col = col.min(line.len_chars());
    Ok(text.line_to_char(row) + col)
}

pub(crate) fn snapshot_text(
    editor: &helix_view::Editor,
    req: &BufferTextReq,
) -> Result<String, String> {
    let doc = editor
        .documents()
        .find(|doc| doc.id().as_u64() == req.id)
        .ok_or_else(|| format!("no buffer with id {}", req.id))?;
    let text = doc.text();
    let start = match req.start {
        Some(pos) => char_at(doc, pos)?,
        None => 0,
    };
    let end = match req.end {
        Some(pos) => char_at(doc, pos)?,
        None => text.len_chars(),
    };
    if start > end {
        return Err(format!("range start {start} > end {end}"));
    }
    Ok(text.slice(start..end).to_string())
}

pub(crate) fn handle_buffer_text(req: BufferTextReq) -> anyhow::Result<()> {
    job::dispatch_blocking(move |editor, _compositor, js| {
        let result = snapshot_text(editor, &req);
        if let Some(host) = js {
            let _ =
                host.resolve_async_event(req.promise, AsyncEvent::BufferText(req.promise, result));
        }
    });
    Ok(())
}
