use crate::compositor::{Component, Context, Event, EventResult};
use crate::{ctrl, key};
use arc_swap::ArcSwap;
use helix_core::syntax;
use helix_view::graphics::{CursorKind, Margin, Rect};
use helix_view::input::KeyEvent;
use helix_view::keyboard::{KeyCode, KeyModifiers};
use std::sync::Arc;
use tui::buffer::Buffer as Surface;
use tui::text::Span;
use tui::widgets::{Block, BorderType, Paragraph, Widget, Wrap};

use crate::ui::Markdown;

/// 只读 Markdown 预览：圆角框 + 文件名标题 + 底部提示。
///
/// `scroll = None` 时使用外层 `cx.scroll`（float 的 Popup 管理滚动）；
/// `scroll = Some(n)` 时用本地滚动（pane 跟随光标，固定 0）。
pub struct MarkdownPreview {
    title: String,
    text: tui::text::Text<'static>,
    footer: String,
    scroll: Option<usize>,
}

impl MarkdownPreview {
    pub fn new(
        title: String,
        contents: String,
        loader: Arc<ArcSwap<syntax::Loader>>,
        theme: &helix_view::Theme,
        footer: impl Into<String>,
    ) -> Self {
        let text = Markdown::new(contents, loader).parse(Some(theme));
        Self {
            title,
            text,
            footer: footer.into(),
            scroll: None,
        }
    }

    pub fn set_scroll(&mut self, line: usize) {
        self.scroll = Some(line);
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

        if area.height > 0 {
            surface.set_stringn(
                area.x.saturating_add(2),
                area.y + area.height - 1,
                &self.footer,
                area.width.saturating_sub(4) as usize,
                theme.get("ui.text.inactive"),
            );
        }

        let content_area = inner.inner(Margin::all(1));
        let scroll = self.scroll.unwrap_or_else(|| cx.scroll.unwrap_or_default()) as u16;
        let par = Paragraph::new(&self.text)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0));
        par.render(content_area, surface);
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        // 外框 2 + Markdown margin 2。
        let max_text_width = viewport.0.saturating_sub(4).min(120);
        let (w, h) = crate::ui::text::required_size(&self.text, max_text_width);
        Some((w.saturating_add(4), h.saturating_add(4)))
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
                // 交给外层 Popup 滚动（仅 float；pane 不会被聚焦）。
                match *key {
                    key!(PageDown)
                    | key!(PageUp)
                    | key!(Down)
                    | key!(Up)
                    | key!(Home)
                    | key!(End)
                    | ctrl!('d')
                    | ctrl!('u')
                    | ctrl!('e')
                    | ctrl!('y') => EventResult::Ignored(None),
                    KeyEvent {
                        code: KeyCode::Char('j' | 'k' | 'g' | 'G'),
                        modifiers: KeyModifiers::NONE,
                    } => EventResult::Ignored(None),
                    _ => EventResult::Consumed(None),
                }
            }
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

/// 右侧实时预览 pane：跟随当前焦点 buffer 的光标，从光标所在块开始渲染。
pub struct MarkdownPreviewPanel {
    block_cache: Option<BlockCache>,
    state: Option<PanelState>,
}

struct BlockCache {
    doc_id: helix_view::DocumentId,
    version: i32,
    text: String,
    starts: Vec<usize>,
}

struct PanelState {
    doc_id: helix_view::DocumentId,
    version: i32,
    start: usize,
    theme: String,
    title: String,
    preview: MarkdownPreview,
}

impl MarkdownPreviewPanel {
    pub fn new() -> Self {
        Self {
            block_cache: None,
            state: None,
        }
    }

    fn title_for(doc: &helix_view::Document) -> String {
        doc.path()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "[scratch]".into())
    }

    fn render_placeholder(&self, area: Rect, surface: &mut Surface, editor: &helix_view::Editor) {
        let theme = &editor.theme;
        surface.clear_with(area, theme.get("ui.background"));
        if area.width > 4 && area.height > 2 {
            surface.set_stringn(
                area.x + 2,
                area.y + 1,
                "Markdown preview: no focused buffer",
                area.width.saturating_sub(4) as usize,
                theme.get("ui.text.inactive"),
            );
        }
    }
}

impl Component for MarkdownPreviewPanel {
    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        let meta = {
            let view_id = cx.editor.tree.focus;
            let Some(view) = cx.editor.tree.try_get(view_id) else {
                return self.render_placeholder(area, surface, cx.editor);
            };
            let doc_id = view.doc;
            let Some(doc) = cx.editor.documents.get(&doc_id) else {
                return self.render_placeholder(area, surface, cx.editor);
            };
            let text = doc.text();
            let pos = doc.selection(view_id).primary().cursor(text.slice(..));
            let byte = text.char_to_byte(pos);
            (
                doc_id,
                doc.version(),
                byte,
                Self::title_for(doc),
                cx.editor.theme.name().to_string(),
            )
        };
        let (doc_id, version, byte, title, theme_name) = meta;

        let need_text = self
            .block_cache
            .as_ref()
            .is_none_or(|c| c.doc_id != doc_id || c.version != version);
        if need_text {
            let Some(doc) = cx.editor.documents.get(&doc_id) else {
                return self.render_placeholder(area, surface, cx.editor);
            };
            let text = doc.text().to_string();
            let starts = Markdown::block_starts(&text);
            self.block_cache = Some(BlockCache {
                doc_id,
                version,
                text,
                starts,
            });
        }

        let (start, slice) = {
            let Some(cache) = self.block_cache.as_ref() else {
                return;
            };
            let start = cache
                .starts
                .iter()
                .rev()
                .find(|&&s| s <= byte)
                .copied()
                .unwrap_or(0);
            let slice = cache.text[start.min(cache.text.len())..].to_string();
            (start, slice)
        };

        let need_preview = self.state.as_ref().is_none_or(|s| {
            s.doc_id != doc_id
                || s.version != version
                || s.start != start
                || s.theme != theme_name
                || s.title != title
        });
        if need_preview {
            let mut preview = MarkdownPreview::new(
                title.clone(),
                slice,
                cx.editor.syn_loader.clone(),
                &cx.editor.theme,
                "跟随光标",
            );
            preview.set_scroll(0);
            self.state = Some(PanelState {
                doc_id,
                version,
                start,
                theme: theme_name,
                title,
                preview,
            });
        }

        if let Some(state) = self.state.as_mut() {
            state.preview.render(area, surface, cx);
        }
    }

    fn required_size(&mut self, _viewport: (u16, u16)) -> Option<(u16, u16)> {
        None
    }

    fn handle_event(&mut self, _event: &Event, _cx: &mut Context) -> EventResult {
        EventResult::Ignored(None)
    }

    fn cursor(
        &self,
        _area: Rect,
        _editor: &helix_view::Editor,
    ) -> (Option<helix_core::Position>, CursorKind) {
        (None, CursorKind::Hidden)
    }
}
