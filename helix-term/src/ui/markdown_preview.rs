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
/// 始终持有整篇文档；光标位置只决定滚动锚点：
/// - float：首帧由外层 `Popup` 通过 `initial_scroll` 应用一次；
/// - pane：`internal_scroll = true`，每次渲染按光标块重新定位。
pub struct MarkdownPreview {
    title: String,
    text: tui::text::Text<'static>,
    /// `(源 byte offset, 渲染后逻辑行)`，按源 offset 升序。
    source_map: Vec<(usize, usize)>,
    footer: String,
    /// 光标所在块对应的渲染逻辑行。
    anchor_line: Option<usize>,
    /// `(内容宽度, 该锚点行之前的视觉行数)` 缓存。
    anchor_scroll: Option<(u16, usize)>,
    /// `(内容宽度, 整篇文本的 wrap 尺寸)` 缓存，避免每帧重新排版整篇文档。
    size_cache: Option<(u16, (u16, u16))>,
    /// pane 自行滚动；float 保持 `false`，把滚动交给 `Popup`。
    internal_scroll: bool,
}

impl MarkdownPreview {
    pub fn new(
        title: String,
        contents: String,
        loader: Arc<ArcSwap<syntax::Loader>>,
        theme: &helix_view::Theme,
        footer: impl Into<String>,
    ) -> Self {
        let (text, source_map) = Markdown::new(contents, loader).parse_with_source_map(Some(theme));
        Self {
            title,
            text,
            source_map,
            footer: footer.into(),
            anchor_line: None,
            anchor_scroll: None,
            size_cache: None,
            internal_scroll: false,
        }
    }

    pub fn with_internal_scroll(mut self) -> Self {
        self.internal_scroll = true;
        self
    }

    /// 把光标源 offset 映射到光标所在块的渲染逻辑行。
    pub fn scroll_to_source(&mut self, byte: usize) {
        let index = self
            .source_map
            .partition_point(|(source, _)| *source <= byte);
        let line = index
            .checked_sub(1)
            .map(|i| self.source_map[i].1)
            .unwrap_or(0)
            .min(self.text.lines.len().saturating_sub(1));
        if self.anchor_line != Some(line) {
            self.anchor_line = Some(line);
            self.anchor_scroll = None;
        }
    }

    fn anchored_scroll(&mut self, width: u16) -> Option<usize> {
        let line = self.anchor_line?;
        if let Some((cached_width, scroll)) = self.anchor_scroll {
            if cached_width == width {
                return Some(scroll);
            }
        }
        let line = line.min(self.text.lines.len());
        let prefix = tui::text::Text {
            lines: self.text.lines[..line].to_vec(),
        };
        let scroll = wrapped_height(&prefix, width);
        self.anchor_scroll = Some((width, scroll));
        Some(scroll)
    }
}

fn wrapped_height(text: &tui::text::Text, width: u16) -> usize {
    wrapped_size(text, width).1 as usize
}

fn wrapped_size(text: &tui::text::Text, width: u16) -> (u16, u16) {
    if width == 0 {
        return (0, 0);
    }
    Paragraph::new(text)
        .wrap(Wrap { trim: false })
        .required_size(width)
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
        let content_width = content_area.width;
        let scroll = if self.internal_scroll {
            self.anchored_scroll(content_width).unwrap_or_default()
        } else {
            cx.scroll.unwrap_or_default()
        } as u16;
        let par = Paragraph::new(&self.text)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0));
        par.render(content_area, surface);
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        // 外框 2 + Markdown margin 2。
        let max_text_width = viewport.0.saturating_sub(4).min(120);
        let (w, h) = match self.size_cache {
            Some((width, size)) if width == max_text_width => size,
            _ => {
                let size = wrapped_size(&self.text, max_text_width);
                self.size_cache = Some((max_text_width, size));
                size
            }
        };
        let mut height = h as usize;
        if !self.internal_scroll {
            // 光标在文末附近时，留出足够尾部空白，让锚点块仍能滚到视口第一行。
            if let Some(anchor) = self.anchored_scroll(max_text_width) {
                let content_height = viewport.1.saturating_sub(4) as usize;
                height = height.max(anchor.saturating_add(content_height));
            }
        }
        Some((
            w.saturating_add(4),
            u16::try_from(height.saturating_add(4)).unwrap_or(u16::MAX),
        ))
    }

    fn initial_scroll(&mut self, area: Rect) -> Option<usize> {
        if self.internal_scroll {
            return None;
        }
        self.anchored_scroll(area.width.saturating_sub(4))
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

/// 右侧实时预览 pane：整篇解析，跟随当前焦点 buffer 的光标滚动到对应块。
pub struct MarkdownPreviewPanel {
    state: Option<PanelState>,
}

struct PanelState {
    doc_id: helix_view::DocumentId,
    version: i32,
    theme: String,
    title: String,
    preview: MarkdownPreview,
}

impl MarkdownPreviewPanel {
    pub fn new() -> Self {
        Self { state: None }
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
        let (doc_id, version, byte, title, theme_name, text) = {
            let view_id = cx.editor.tree.focus;
            let Some(view) = cx.editor.tree.try_get(view_id) else {
                return self.render_placeholder(area, surface, cx.editor);
            };
            let doc_id = view.doc;
            let Some(doc) = cx.editor.documents.get(&doc_id) else {
                return self.render_placeholder(area, surface, cx.editor);
            };
            let doc_text = doc.text();
            let pos = doc.selection(view_id).primary().cursor(doc_text.slice(..));
            let byte = doc_text.char_to_byte(pos);
            let version = doc.version();
            let title = Self::title_for(doc);
            let theme_name = cx.editor.theme.name().to_string();
            let need_preview = self.state.as_ref().is_none_or(|s| {
                s.doc_id != doc_id
                    || s.version != version
                    || s.theme != theme_name
                    || s.title != title
            });
            let text = need_preview.then(|| doc_text.to_string());
            (doc_id, version, byte, title, theme_name, text)
        };

        if let Some(text) = text {
            let preview = MarkdownPreview::new(
                title.clone(),
                text,
                cx.editor.syn_loader.clone(),
                &cx.editor.theme,
                "跟随光标",
            )
            .with_internal_scroll();
            self.state = Some(PanelState {
                doc_id,
                version,
                theme: theme_name,
                title,
                preview,
            });
        }

        if let Some(state) = self.state.as_mut() {
            state.preview.scroll_to_source(byte);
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

#[cfg(test)]
mod tests {
    use super::wrapped_height;

    #[test]
    fn wrapped_height_matches_paragraph_wrap_for_ascii() {
        let text = tui::text::Text::from("abcdefghij");
        assert_eq!(wrapped_height(&text, 4), 3);
    }

    #[test]
    fn wrapped_height_accounts_for_cjk_width() {
        let text = tui::text::Text::from("中".repeat(10));
        assert!(
            wrapped_height(&text, 4) >= 5,
            "10 个全角字符在 4 列宽下应至少 5 行"
        );
    }
}
