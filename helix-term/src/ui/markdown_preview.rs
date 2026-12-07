use crate::compositor::{Component, Context, Event, EventResult};
use crate::{ctrl, key};
use arc_swap::ArcSwap;
use helix_core::syntax;
use helix_view::graphics::{CursorKind, Rect};
use helix_view::keyboard::KeyCode;
use std::sync::Arc;
use tui::buffer::Buffer as Surface;
use tui::text::Span;
use tui::widgets::{Block, BorderType, Widget};

use crate::ui::Markdown;

/// 只读 Markdown 预览：圆角框 + 文件名标题 + 滚动提示。
///
/// 内容复用 [`Markdown`]（标题/列表/代码块/表格等），外层滚动由 `Popup`
/// 的 `cx.scroll` 驱动；`Esc` / `q` 关闭，`PageUp/PageDown`、`C-d/C-u`
/// 由外层 Popup 滚动，其他键吞掉，不落回编辑器。
pub struct MarkdownPreview {
    markdown: Markdown,
    title: String,
}

impl MarkdownPreview {
    pub fn new(title: String, contents: String, loader: Arc<ArcSwap<syntax::Loader>>) -> Self {
        Self {
            markdown: Markdown::new(contents, loader),
            title,
        }
    }
}

impl Component for MarkdownPreview {
    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        let theme = &cx.editor.theme;
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(theme.get("ui.virtual"))
            .title(Span::styled(
                format!(" {} ", self.title),
                theme.get("ui.text"),
            ));
        let inner = block.inner(area);
        Widget::render(block, area, surface);

        // 底边框上的提示（覆盖中间的 ─，左右角保留）。
        if area.height > 0 {
            surface.set_stringn(
                area.x.saturating_add(2),
                area.y + area.height - 1,
                "Esc 关闭 · PgUp/PgDn 滚动",
                area.width.saturating_sub(4) as usize,
                theme.get("ui.text.inactive"),
            );
        }

        self.markdown.render(inner, surface, cx);
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        // 外框占 2 列/行；内容按扣掉边框后的宽度计算换行高度。
        let inner = (viewport.0.saturating_sub(2), viewport.1.saturating_sub(2));
        let (w, h) = self.markdown.required_size(inner)?;
        Some((w.saturating_add(2), h.saturating_add(2)))
    }

    fn handle_event(&mut self, event: &Event, _cx: &mut Context) -> EventResult {
        match event {
            Event::Key(key) => {
                if key!(Esc) == *key || (key.code == KeyCode::Char('q') && key.modifiers.is_empty())
                {
                    return EventResult::Consumed(Some(Box::new(
                        |compositor: &mut crate::compositor::Compositor, _| {
                            compositor.pop();
                        },
                    )));
                }
                match *key {
                    key!(PageDown) | key!(PageUp) | ctrl!('d') | ctrl!('u') => {
                        // 交给外层 Popup 滚动。
                        EventResult::Ignored(None)
                    }
                    _ => EventResult::Consumed(None),
                }
            }
            // 滚轮交给外层 Popup；粘贴/其他事件吞掉。
            Event::Mouse(_) => EventResult::Ignored(None),
            Event::Paste(_) => EventResult::Consumed(None),
            _ => EventResult::Ignored(None),
        }
    }

    fn cursor(
        &self,
        _area: Rect,
        _editor: &helix_view::Editor,
    ) -> (Option<helix_core::Position>, CursorKind) {
        (None, CursorKind::Hidden)
    }
}
