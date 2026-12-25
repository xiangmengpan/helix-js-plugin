use crate::compositor::{Component, Context, Event, EventResult};
use crate::ui::bufferline::{self, BufferlineState};
use crate::ui::displayable::{
    BufferLike, CloseOutcome, CloseReason, ContentCaps, ContentKind, Displayable,
};
use crate::ui::editor::{apply_pending_startup_center, EditorView};
use helix_view::graphics::Rect;
use helix_view::ViewId;
use std::borrow::Cow;
use tui::buffer::Buffer as Surface;

/// 单 view 编辑器叶子：显示指定 view（绑定 buffer）到叶子矩形。
/// view 本体注册在 editor.views（register_flat，可被 core 路由 current! 命中）,
/// 本叶子只持 id;渲染时从 tree 拉取并就地设置 view.area。
/// 按键 Ignored → 事件路由兜底到 leaf 0 的键位处理,按 tree.focus(=活动叶 view)命中正确 doc。
pub struct BufferLeaf {
    pub view_id: ViewId,
    pub bufferline: BufferlineState,
}

impl BufferLeaf {
    pub fn new(view_id: ViewId) -> Self {
        Self {
            view_id,
            bufferline: BufferlineState::default(),
        }
    }
}

impl Component for BufferLeaf {
    fn handle_event(&mut self, _event: &Event, _cx: &mut Context) -> EventResult {
        EventResult::Ignored(None)
    }

    fn handle_event_in(&mut self, event: &Event, _area: Rect, cx: &mut Context) -> EventResult {
        if let Event::Mouse(mouse) = event {
            if let Some(result) = bufferline::handle_bufferline_mouse(
                mouse,
                cx.editor,
                self.view_id,
                &mut self.bufferline,
            ) {
                return result;
            }
        }
        EventResult::Ignored(None)
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        surface.set_style(area, cx.editor.theme.get("ui.background"));
        let vid = self.view_id;
        // view 已被移除(叶子关闭竞态/外部 tree 清理)→ 白屏,不 panic
        if !cx.editor.views.contains(vid) {
            return;
        }

        let show_bufferline = bufferline::should_show_bufferline(cx.editor, vid);
        let editor_area = if show_bufferline {
            area.clip_top(1)
        } else {
            area
        };
        if show_bufferline {
            bufferline::render_bufferline(
                cx.js.as_deref_mut(),
                cx.editor,
                vid,
                area.with_height(1),
                surface,
                &mut self.bufferline,
            );
        } else {
            self.bufferline.hits.clear();
            self.bufferline.y = area.y;
        }

        // 树内 canonical view:就地赋值叶子几何(render_view 依赖 view.area 裁剪)
        let scrolloff = cx.editor.config().scrolloff;
        let (doc_id, resized) = match cx.editor.views.try_get(vid) {
            Some(view) => (view.doc, view.area != editor_area),
            None => return,
        };
        cx.editor.views.get_mut(vid).area = editor_area;
        if resized {
            apply_pending_startup_center(cx.editor, vid);
            let view = cx.editor.views.get(vid);
            if let Some(doc) = cx.editor.documents.get_mut(&doc_id) {
                view.ensure_cursor_in_view(doc, scrolloff);
            }
        }
        let editor = &*cx.editor;
        let view = editor.views.get(vid);
        let Some(doc) = editor.document(view.doc) else {
            return;
        };
        let is_focused = editor.views.focus == vid;
        EditorView::render_view(editor, doc, view, editor_area, surface, is_focused, true);
    }
    fn type_name(&self) -> &'static str {
        "BufferLeaf"
    }
    fn as_displayable(&self) -> Option<&dyn Displayable> {
        Some(self)
    }

    fn as_displayable_mut(&mut self) -> Option<&mut dyn Displayable> {
        Some(self)
    }
    fn as_buffer_like(&self) -> Option<&dyn BufferLike> {
        Some(self)
    }
}

impl BufferLike for BufferLeaf {
    fn view_id(&self) -> Option<ViewId> {
        Some(self.view_id)
    }
}

impl Displayable for BufferLeaf {
    fn kind(&self) -> ContentKind {
        ContentKind::Buffer
    }

    fn title(&self) -> Cow<'_, str> {
        Cow::Owned(format!("buffer {}", self.view_id.as_u64()))
    }

    fn capabilities(&self) -> ContentCaps {
        ContentCaps::EDITABLE | ContentCaps::SPLITTABLE
    }

    fn close(&mut self, _reason: CloseReason) -> CloseOutcome {
        CloseOutcome::Destroy
    }
}
