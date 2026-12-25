//! Per-pane bufferline rendering and mouse handling.
//!
//! 每个可编辑 pane（leaf 0 的代表 view / BufferLeaf）按自己 `View.pane_buffers`
//! 的顺序渲染；active 高亮取该 view 的 `doc`，命中与拖拽状态 per-pane 保存。

use crate::compositor::EventResult;
use helix_view::document::SCRATCH_BUFFER_NAME;
use helix_view::editor::{Action, BufferLine};
use helix_view::graphics::Rect;
use helix_view::input::{MouseButton, MouseEvent, MouseEventKind};
use helix_view::{DocumentId, Editor, ViewId};
use std::path::PathBuf;
use tui::buffer::Buffer as Surface;

#[derive(Default)]
pub struct BufferlineState {
    /// 最近一帧本 pane 的标签命中范围（绝对屏幕列）。
    pub hits: Vec<BufferlineHit>,
    /// 最近一帧本 pane bufferline 所在屏幕行。
    pub y: u16,
    /// 按住本 pane 标签时的拖动状态。
    pub drag: Option<BufferlineDrag>,
}

#[derive(Clone, Copy, Debug)]
pub struct BufferlineHit {
    pub doc_id: DocumentId,
    pub x0: u16,
    pub x1: u16,
}

#[derive(Clone, Copy, Debug)]
pub struct BufferlineDrag {
    pub doc_id: DocumentId,
    pub start_column: u16,
}

/// 本 pane 是否应显示 bufferline：
/// `Multiple` 按本 pane 列表长度判断；空列表不显示。
pub fn should_show_bufferline(editor: &Editor, view_id: ViewId) -> bool {
    let Some(view) = editor.views.try_get(view_id) else {
        return false;
    };
    if view.pane_buffers.is_empty() {
        return false;
    }
    match editor.config().bufferline {
        BufferLine::Always => true,
        BufferLine::Multiple => view.pane_buffers.len() > 1,
        BufferLine::Never => false,
    }
}

/// 按 `view.pane_buffers` 顺序在 `viewport` 行内渲染，更新 `state.hits/y`。
pub fn render_bufferline(
    js: Option<&mut helix_js::host::JsHost>,
    editor: &Editor,
    view_id: ViewId,
    viewport: Rect,
    surface: &mut Surface,
    state: &mut BufferlineState,
) {
    state.hits.clear();
    state.y = viewport.y;

    let Some(view) = editor.views.try_get(view_id) else {
        return;
    };
    let current_doc = view.doc;
    let ids = view.pane_buffers.clone();
    let scratch = PathBuf::from(SCRATCH_BUFFER_NAME);

    surface.clear_with(
        viewport,
        editor
            .theme
            .try_get("ui.bufferline.background")
            .unwrap_or_else(|| editor.theme.get("ui.statusline")),
    );

    let bufferline_active = editor
        .theme
        .try_get("ui.bufferline.active")
        .unwrap_or_else(|| editor.theme.get("ui.statusline.active"));
    let bufferline_inactive = editor
        .theme
        .try_get("ui.bufferline")
        .unwrap_or_else(|| editor.theme.get("ui.statusline.inactive"));

    // 宿主状态每帧/每 pane 只取一次，避免每个文档重复 clone。
    let host_state = js
        .as_deref()
        .map(|h| h.state_rc().clone())
        .or_else(|| crate::session_host::get(editor));

    let mut x = viewport.x;
    for doc_id in ids {
        let Some(doc) = editor.document(doc_id) else {
            continue;
        };
        let fname = doc
            .path()
            .unwrap_or(&scratch)
            .file_name()
            .unwrap_or_default()
            .to_str()
            .unwrap_or_default();
        let style = if current_doc == doc_id {
            bufferline_active
        } else {
            bufferline_inactive
        };

        // JS 插件图标钩子：返回非空图标则拼到文件名前；没有钩子时用核心默认表。
        let icon_path = doc.path().map(|p| p.to_str().unwrap_or_default());
        let icon = host_state
            .as_deref()
            .and_then(|st| helix_js::bufferline_icon(st, icon_path))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                icon_path.and_then(|path| {
                    host_state
                        .as_deref()
                        .map(|st| helix_js::icon_file_in(st, path))
                        .filter(|s| !s.is_empty())
                })
            });
        let fname = match icon {
            Some(icon) if !icon.is_empty() => format!("{icon} {fname}"),
            _ => fname.to_string(),
        };

        let text = format!(" {}{} ", fname, if doc.is_modified() { "[+]" } else { "" });
        let rem_width = viewport.right().saturating_sub(x);
        let start_x = x;
        x = surface
            .set_stringn(x, viewport.y, &text, rem_width as usize, style)
            .0;
        if x > start_x {
            state.hits.push(BufferlineHit {
                doc_id,
                x0: start_x,
                x1: x,
            });
        }
        if x >= viewport.right() {
            break;
        }
    }
}

/// 处理本 pane 的 bufferline 鼠标事件；命中/拖动态返回 `Consumed`。
pub fn handle_bufferline_mouse(
    event: &MouseEvent,
    editor: &mut Editor,
    view_id: ViewId,
    state: &mut BufferlineState,
) -> Option<EventResult> {
    if editor.views.try_get(view_id).is_none() {
        state.drag = None;
        return None;
    }

    if let MouseEventKind::Up(MouseButton::Left) = event.kind {
        let drag = state.drag.take()?;
        if event.row == state.y {
            let to = drop_index(editor, view_id, &state.hits, event.column)
                .or_else(|| {
                    editor
                        .views
                        .try_get(view_id)
                        .and_then(|view| view.pane_buffers.iter().position(|&id| id == drag.doc_id))
                })
                .unwrap_or(0);
            if event.column != drag.start_column && editor.document(drag.doc_id).is_some() {
                editor.move_in_view_list(view_id, drag.doc_id, to);
            }
        }
        return Some(EventResult::Consumed(None));
    }

    if let MouseEventKind::Down(MouseButton::Left) = event.kind {
        if state.hits.is_empty() || event.row != state.y {
            state.drag = None;
            return None;
        }
        let hit = state
            .hits
            .iter()
            .find(|hit| event.column >= hit.x0 && event.column < hit.x1)
            .copied()?;
        if editor.views.focus != view_id {
            editor.focus(view_id);
        }
        let view = editor.views.try_get(view_id)?;
        let current_doc = view.doc;
        if current_doc != hit.doc_id && editor.document(hit.doc_id).is_some() {
            editor.switch_in_view(view_id, hit.doc_id, Action::Replace);
        }
        state.drag = Some(BufferlineDrag {
            doc_id: hit.doc_id,
            start_column: event.column,
        });
        return Some(EventResult::Consumed(None));
    }

    if let MouseEventKind::Drag(MouseButton::Left) = event.kind {
        return state.drag.is_some().then_some(EventResult::Consumed(None));
    }

    None
}

fn drop_index(
    editor: &Editor,
    view_id: ViewId,
    hits: &[BufferlineHit],
    column: u16,
) -> Option<usize> {
    let view = editor.views.try_get(view_id)?;
    let target_id = if let Some(hit) = hits
        .iter()
        .find(|hit| column >= hit.x0 && column < hit.x1 && editor.document(hit.doc_id).is_some())
    {
        hit.doc_id
    } else if let Some(first) = hits.first() {
        if column < first.x0 {
            first.doc_id
        } else {
            hits.iter()
                .rev()
                .find(|hit| editor.document(hit.doc_id).is_some())
                .map(|hit| hit.doc_id)?
        }
    } else {
        return None;
    };
    view.pane_buffers.iter().position(|&id| id == target_id)
}
