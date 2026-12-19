use crate::compositor::{Component, Context, Event, EventResult};
use crate::{ctrl, key};
use arc_swap::ArcSwap;
use helix_core::syntax;
use helix_view::graphics::{CursorKind, Margin, Rect};
use helix_view::input::KeyEvent;
use helix_view::keyboard::{KeyCode, KeyModifiers};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use tui::buffer::Buffer as Surface;
use tui::text::Span;
use tui::widgets::{Block, BorderType, Paragraph, Widget, Wrap};

use crate::ui::Markdown;

/// 会话级 Markdown 预览派生测量缓存：挂在 `Editor` 扩展槽里，组件只持句柄；
/// 整篇 wrap 尺寸与锚点前缀高度按 `(preview cache_id, 宽度[, 锚点行])` 记忆化，
/// 避免每帧重排整篇文档，同时组件不保存布局/渲染结果。
#[derive(Clone, Default)]
pub(crate) struct MarkdownMeasureCache {
    inner: Rc<RefCell<MarkdownMeasureCacheInner>>,
}

#[derive(Default)]
struct MarkdownMeasureCacheInner {
    next_id: u64,
    entries: HashMap<u64, CachedPreviewLayout>,
    order: VecDeque<u64>,
}

#[derive(Default)]
struct CachedPreviewLayout {
    size: Option<(u16, (u16, u16))>,
    anchor: Option<(usize, u16, usize)>,
}

const MAX_CACHED_PREVIEWS: usize = 16;

impl MarkdownMeasureCache {
    fn alloc_id(&self) -> u64 {
        let mut inner = self.inner.borrow_mut();
        inner.next_id = inner.next_id.saturating_add(1).max(1);
        inner.next_id
    }

    fn touch(inner: &mut MarkdownMeasureCacheInner, id: u64) -> &mut CachedPreviewLayout {
        if !inner.entries.contains_key(&id) {
            inner.order.push_back(id);
            let mut evicted = Vec::new();
            while inner.order.len() > MAX_CACHED_PREVIEWS {
                if let Some(old) = inner.order.pop_front() {
                    evicted.push(old);
                }
            }
            for old in evicted {
                inner.entries.remove(&old);
            }
            inner.entries.entry(id).or_default();
        }
        inner.entries.get_mut(&id).expect("preview cache entry")
    }

    fn get_size(&self, id: u64, width: u16) -> Option<(u16, u16)> {
        let inner = self.inner.borrow();
        inner
            .entries
            .get(&id)
            .and_then(|entry| entry.size)
            .filter(|(cached_width, _)| *cached_width == width)
            .map(|(_, size)| size)
    }

    fn put_size(&self, id: u64, width: u16, size: (u16, u16)) {
        let mut inner = self.inner.borrow_mut();
        Self::touch(&mut inner, id).size = Some((width, size));
    }

    fn get_anchor(&self, id: u64, line: usize, width: u16) -> Option<usize> {
        let inner = self.inner.borrow();
        inner
            .entries
            .get(&id)
            .and_then(|entry| entry.anchor)
            .filter(|(cached_line, cached_width, _)| *cached_line == line && *cached_width == width)
            .map(|(_, _, scroll)| scroll)
    }

    fn put_anchor(&self, id: u64, line: usize, width: u16, scroll: usize) {
        let mut inner = self.inner.borrow_mut();
        Self::touch(&mut inner, id).anchor = Some((line, width, scroll));
    }
}

fn measure_cache(editor: &helix_view::Editor) -> MarkdownMeasureCache {
    editor.with_extension::<MarkdownMeasureCache, _>(|cache| cache.clone())
}

/// 会话级 Markdown 预览解析内容：挂在 `Editor` 扩展槽里；按预览实例 id 保存解析后的
/// 渲染文本、源 offset 映射与光标锚点行，组件只持共享句柄与 id，不保存解析结果。
/// 条目随实例分配并在 `MarkdownPreview` Drop 时移除，只保留存活预览的内容。
#[derive(Clone, Default)]
pub(crate) struct MarkdownContentCache {
    inner: Rc<RefCell<MarkdownContentCacheInner>>,
}

#[derive(Default)]
struct MarkdownContentCacheInner {
    next_id: u64,
    entries: HashMap<u64, ParsedMarkdown>,
}

struct ParsedMarkdown {
    text: tui::text::Text<'static>,
    /// `(源 byte offset, 渲染后逻辑行)`，按源 offset 升序。
    source_map: Vec<(usize, usize)>,
    /// 光标所在块对应的渲染逻辑行。
    anchor_line: Option<usize>,
}

impl MarkdownContentCache {
    fn insert(&self, content: ParsedMarkdown) -> u64 {
        let mut inner = self.inner.borrow_mut();
        inner.next_id = inner.next_id.saturating_add(1).max(1);
        let id = inner.next_id;
        inner.entries.insert(id, content);
        id
    }

    fn take(&self, id: u64) -> Option<ParsedMarkdown> {
        self.inner.borrow_mut().entries.remove(&id)
    }

    fn remove(&self, id: u64) {
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            inner.entries.remove(&id);
        }
    }

    fn with<R>(&self, id: u64, f: impl FnOnce(&ParsedMarkdown) -> R) -> R {
        let inner = self.inner.borrow();
        f(inner
            .entries
            .get(&id)
            .expect("live markdown preview content exists"))
    }

    fn with_mut<R>(&self, id: u64, f: impl FnOnce(&mut ParsedMarkdown) -> R) -> R {
        let mut inner = self.inner.borrow_mut();
        f(inner
            .entries
            .get_mut(&id)
            .expect("live markdown preview content exists"))
    }
}

/// 只读 Markdown 预览：圆角框 + 文件名标题 + 底部提示。
///
/// 整篇渲染文本与源映射保存在会话级内容缓存；光标位置只决定滚动锚点：
/// - float：首帧由外层 `Popup` 通过 `initial_scroll` 应用一次；
/// - pane：`internal_scroll = true`，每次渲染按光标块重新定位。
pub struct MarkdownPreview {
    title: String,
    footer: String,
    /// pane 自行滚动；float 保持 `false`，把滚动交给 `Popup`。
    internal_scroll: bool,
    measure_cache: MarkdownMeasureCache,
    cache_id: u64,
    /// 会话级解析内容句柄与实例 id（内容本身不在组件里）。
    content_cache: MarkdownContentCache,
    content_id: u64,
}

impl Drop for MarkdownPreview {
    fn drop(&mut self) {
        self.content_cache.remove(self.content_id);
    }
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
        let content_cache = MarkdownContentCache::default();
        let content_id = content_cache.insert(ParsedMarkdown {
            text,
            source_map,
            anchor_line: None,
        });
        Self {
            title,
            footer: footer.into(),
            internal_scroll: false,
            measure_cache: MarkdownMeasureCache::default(),
            cache_id: 0,
            content_cache,
            content_id,
        }
    }

    pub fn with_internal_scroll(mut self) -> Self {
        self.internal_scroll = true;
        self
    }

    /// 绑定会话级派生内容/测量缓存（由 `Editor` 扩展槽持有；组件不保存解析/布局结果）。
    pub(crate) fn with_session_cache(self, editor: &helix_view::Editor) -> Self {
        let content_cache = editor.with_extension::<MarkdownContentCache, _>(|cache| cache.clone());
        self.with_caches(content_cache, measure_cache(editor))
    }

    fn with_caches(
        mut self,
        content_cache: MarkdownContentCache,
        measure_cache: MarkdownMeasureCache,
    ) -> Self {
        let content = self
            .content_cache
            .take(self.content_id)
            .expect("preview content entry exists before binding cache");
        self.content_cache = content_cache;
        self.content_id = self.content_cache.insert(content);
        self.measure_cache = measure_cache;
        self.cache_id = 0;
        self
    }

    fn ensure_cache_id(&mut self) -> u64 {
        if self.cache_id == 0 {
            self.cache_id = self.measure_cache.alloc_id();
        }
        self.cache_id
    }

    /// 把光标源 offset 映射到光标所在块的渲染逻辑行。
    pub fn scroll_to_source(&mut self, byte: usize) {
        self.content_cache.with_mut(self.content_id, |content| {
            let index = content
                .source_map
                .partition_point(|(source, _)| *source <= byte);
            let line = index
                .checked_sub(1)
                .map(|i| content.source_map[i].1)
                .unwrap_or(0)
                .min(content.text.lines.len().saturating_sub(1));
            if content.anchor_line != Some(line) {
                content.anchor_line = Some(line);
            }
        });
    }

    fn anchored_scroll(&mut self, width: u16) -> Option<usize> {
        let line = self.content_cache.with(self.content_id, |content| {
            content
                .anchor_line
                .map(|line| line.min(content.text.lines.len()))
        })?;
        let id = self.ensure_cache_id();
        if let Some(scroll) = self.measure_cache.get_anchor(id, line, width) {
            return Some(scroll);
        }
        let prefix = self
            .content_cache
            .with(self.content_id, |content| tui::text::Text {
                lines: content.text.lines[..line].to_vec(),
            });
        let scroll = wrapped_height(&prefix, width);
        self.measure_cache.put_anchor(id, line, width, scroll);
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
    fn handle_esc(&mut self, key: &KeyEvent, _cx: &mut Context) -> Option<EventResult> {
        if key.modifiers != KeyModifiers::NONE {
            return None;
        }
        Some(EventResult::Consumed(Some(Box::new(
            |compositor: &mut crate::compositor::Compositor, _| {
                compositor.pop();
            },
        ))))
    }

    fn handle_tab(&mut self, _key: &KeyEvent, _cx: &mut Context) -> Option<EventResult> {
        Some(EventResult::Consumed(None))
    }

    fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
        helix_view::scene::EscBehavior::Close
    }

    fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
        helix_view::scene::TabBehavior::Consume
    }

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
        self.content_cache.with(self.content_id, |content| {
            let par = Paragraph::new(&content.text)
                .wrap(Wrap { trim: false })
                .scroll((scroll, 0));
            par.render(content_area, surface);
        });
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        // 外框 2 + Markdown margin 2。
        let max_text_width = viewport.0.saturating_sub(4).min(120);
        let id = self.ensure_cache_id();
        let (w, h) = match self.measure_cache.get_size(id, max_text_width) {
            Some(size) => size,
            None => {
                let size = self.content_cache.with(self.content_id, |content| {
                    wrapped_size(&content.text, max_text_width)
                });
                self.measure_cache.put_size(id, max_text_width, size);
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

    fn handle_event(&mut self, event: &Event, cx: &mut Context) -> EventResult {
        if let Some(result) = crate::compositor::dispatch_scene_focus_key(self, event, cx) {
            return result;
        }
        match event {
            Event::Key(key) => {
                if key.code == KeyCode::Char('q') && key.modifiers.is_empty() {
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

/// 会话级 Markdown 预览 pane 派生状态缓存：挂在 `Editor` 扩展槽里；按面板
/// 实例 id 以有界 LRU（8 项）保存按文档版本/主题/标题重建的预览状态，
/// 组件只持 cache id，不保存预览状态。
#[derive(Default)]
pub(crate) struct MarkdownPanelCache {
    next_id: u64,
    entries: HashMap<u64, Rc<RefCell<PanelState>>>,
    order: VecDeque<u64>,
}

const MAX_CACHED_PANELS: usize = 8;

impl MarkdownPanelCache {
    fn alloc_id(&mut self) -> u64 {
        self.next_id = self.next_id.saturating_add(1).max(1);
        self.next_id
    }

    fn touch(&mut self, id: u64) {
        if let Some(pos) = self.order.iter().position(|&old| old == id) {
            self.order.remove(pos);
        }
        self.order.push_back(id);
        while self.order.len() > MAX_CACHED_PANELS {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
    }

    fn get(&mut self, id: u64) -> Option<Rc<RefCell<PanelState>>> {
        let slot = self.entries.get(&id).cloned();
        if slot.is_some() {
            self.touch(id);
        }
        slot
    }

    fn put(&mut self, id: u64, state: PanelState) -> Rc<RefCell<PanelState>> {
        self.touch(id);
        let slot = Rc::new(RefCell::new(state));
        self.entries.insert(id, Rc::clone(&slot));
        slot
    }
}

/// 右侧实时预览 pane：整篇解析，跟随当前焦点 buffer 的光标滚动到对应块。
pub struct MarkdownPreviewPanel {
    cache_id: u64,
}

struct PanelState {
    doc_id: helix_view::DocumentId,
    version: i32,
    theme: String,
    title: String,
    preview: MarkdownPreview,
}

impl Default for MarkdownPreviewPanel {
    fn default() -> Self {
        Self::new()
    }
}

impl MarkdownPreviewPanel {
    pub fn new() -> Self {
        Self { cache_id: 0 }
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
        let (doc_id, version, byte, title, theme_name) = {
            let view_id = cx.editor.views.focus;
            let Some(view) = cx.editor.views.try_get(view_id) else {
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
            (doc_id, version, byte, title, theme_name)
        };

        if self.cache_id == 0 {
            self.cache_id = cx
                .editor
                .with_extension::<MarkdownPanelCache, _>(|cache| cache.alloc_id());
        }
        let slot = cx
            .editor
            .with_extension::<MarkdownPanelCache, _>(|cache| cache.get(self.cache_id));
        let need_preview = slot.as_ref().is_none_or(|slot| {
            let state = slot.borrow();
            state.doc_id != doc_id
                || state.version != version
                || state.theme != theme_name
                || state.title != title
        });
        let slot = if need_preview {
            let text = {
                let Some(doc) = cx.editor.documents.get(&doc_id) else {
                    return self.render_placeholder(area, surface, cx.editor);
                };
                doc.text().to_string()
            };
            let preview = MarkdownPreview::new(
                title.clone(),
                text,
                cx.editor.syn_loader.clone(),
                &cx.editor.theme,
                "跟随光标",
            )
            .with_internal_scroll()
            .with_session_cache(cx.editor);
            cx.editor.with_extension::<MarkdownPanelCache, _>(|cache| {
                cache.put(
                    self.cache_id,
                    PanelState {
                        doc_id,
                        version,
                        theme: theme_name,
                        title,
                        preview,
                    },
                )
            })
        } else {
            slot.expect("preview slot exists when not rebuilding")
        };

        let mut state = slot.borrow_mut();
        state.preview.scroll_to_source(byte);
        state.preview.render(area, surface, cx);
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
    use super::{
        wrapped_height, MarkdownContentCache, MarkdownMeasureCache, MarkdownPanelCache,
        MarkdownPreview, PanelState, MAX_CACHED_PANELS, MAX_CACHED_PREVIEWS,
    };
    use arc_swap::ArcSwap;
    use std::sync::Arc;

    fn test_preview(content: &str) -> MarkdownPreview {
        let loader = Arc::new(ArcSwap::from_pointee(
            helix_core::config::default_lang_loader(),
        ));
        let theme_loader = helix_view::theme::Loader::new(&[]);
        let theme = theme_loader.default();
        MarkdownPreview::new("t".into(), content.into(), loader, &theme, "footer")
    }

    fn rendered_line(preview: &MarkdownPreview, line: usize) -> String {
        preview.content_cache.with(preview.content_id, |content| {
            content.text.lines[line]
                .0
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
    }

    fn test_panel_state() -> PanelState {
        PanelState {
            doc_id: helix_view::DocumentId::default(),
            version: 0,
            theme: "default".into(),
            title: "t".into(),
            preview: test_preview("hello"),
        }
    }

    #[test]
    fn content_cache_reuses_bound_preview_state_and_maps_anchor() {
        let cache = MarkdownContentCache::default();
        let source = "# Top\n\nbody\n";
        let preview = test_preview(source);
        let local_cache = preview.content_cache.clone();
        assert_eq!(local_cache.inner.borrow().entries.len(), 1);

        let mut preview = preview.with_caches(cache.clone(), MarkdownMeasureCache::default());
        let content_id = preview.content_id;
        assert!(local_cache.inner.borrow().entries.is_empty());
        assert_eq!(cache.inner.borrow().entries.len(), 1);

        preview.scroll_to_source(source.find("body").unwrap());
        let line = cache
            .with(content_id, |content| content.anchor_line)
            .expect("anchor line stored in session content");
        assert_eq!(rendered_line(&preview, line), "body");
        assert_eq!(preview.anchored_scroll(20), Some(line));
        assert_eq!(preview.content_id, content_id);
        assert_eq!(cache.inner.borrow().entries.len(), 1);
    }

    #[test]
    fn content_cache_isolates_new_preview_and_cleans_up_on_drop() {
        let cache = MarkdownContentCache::default();
        let first =
            test_preview("# One\n").with_caches(cache.clone(), MarkdownMeasureCache::default());
        let first_id = first.content_id;
        let second =
            test_preview("# Two\n").with_caches(cache.clone(), MarkdownMeasureCache::default());
        let second_id = second.content_id;
        assert_ne!(first_id, second_id);
        assert_eq!(cache.inner.borrow().entries.len(), 2);
        assert!(rendered_line(&first, 0).contains("One"));
        assert!(rendered_line(&second, 0).contains("Two"));

        drop(first);
        assert!(!cache.inner.borrow().entries.contains_key(&first_id));
        assert!(cache.inner.borrow().entries.contains_key(&second_id));
        drop(second);
        assert!(cache.inner.borrow().entries.is_empty());
    }

    #[test]
    fn panel_cache_keys_tracks_lru_and_evicts_entries() {
        let mut cache = MarkdownPanelCache::default();
        let first = cache.alloc_id();
        assert!(cache.get(first).is_none());
        let _ = cache.put(first, test_panel_state());
        assert!(cache.get(first).is_some());

        let others: Vec<u64> = (0..MAX_CACHED_PANELS - 1)
            .map(|_| {
                let id = cache.alloc_id();
                let _ = cache.put(id, test_panel_state());
                id
            })
            .collect();
        // get(first) 刷新最近使用；淘汰最旧 others[0]，保留 first。
        assert!(cache.get(first).is_some());
        let newest = cache.alloc_id();
        let _ = cache.put(newest, test_panel_state());
        assert_eq!(cache.entries.len(), MAX_CACHED_PANELS);
        assert!(cache.entries.contains_key(&first));
        assert!(!cache.entries.contains_key(&others[0]));
        assert!(cache.entries.contains_key(&newest));
    }

    #[test]
    fn measure_cache_keys_size_by_width_and_anchor_by_line() {
        let cache = MarkdownMeasureCache::default();
        let id = cache.alloc_id();
        assert_eq!(cache.get_size(id, 10), None);
        cache.put_size(id, 10, (4, 3));
        assert_eq!(cache.get_size(id, 10), Some((4, 3)));
        assert_eq!(cache.get_size(id, 11), None);

        cache.put_anchor(id, 2, 10, 7);
        assert_eq!(cache.get_anchor(id, 2, 10), Some(7));
        assert_eq!(cache.get_anchor(id, 3, 10), None);
        assert_eq!(cache.get_anchor(id, 2, 11), None);
    }

    #[test]
    fn measure_cache_evicts_oldest_preview_entries() {
        let cache = MarkdownMeasureCache::default();
        let mut ids = Vec::new();
        for i in 0..=MAX_CACHED_PREVIEWS {
            let id = cache.alloc_id();
            ids.push(id);
            cache.put_size(id, 10, (i as u16, 1));
        }
        assert_eq!(cache.get_size(ids[0], 10), None);
        assert_eq!(
            cache.get_size(ids[MAX_CACHED_PREVIEWS], 10),
            Some((MAX_CACHED_PREVIEWS as u16, 1))
        );
    }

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
