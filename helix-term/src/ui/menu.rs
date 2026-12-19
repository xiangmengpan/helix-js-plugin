use crate::{
    compositor::{Callback, Component, Compositor, Context, Event, EventResult},
    ctrl, key, shift,
};
use helix_core::unicode::segmentation::UnicodeSegmentation;
use tui::{buffer::Buffer as Surface, widgets::Table};

pub use tui::widgets::{Cell, Row};

use helix_view::{
    editor::SmartTabConfig,
    graphics::{Rect, UnderlineStyle},
    theme::Style,
    Editor,
};
use tui::layout::Constraint;
use tui::text::Span;

pub trait Item: Sync + Send + 'static {
    /// Additional editor state that is used for label calculation.
    type Data: Sync + Send + 'static;

    /// 渲染行。返回 owned row(`'static`),允许实现者完全自定义渲染(如 JS 行渲染钩子)
    /// 时调整自身状态(如清空 match_indices),渲染层据此跳过匹配高亮 patch。
    ///
    /// 行宽按 `Menu` 内容版本缓存在会话级 `MenuMeasureCache`：格式化结果对同一
    /// 内容版本须稳定；选项内容或外部格式化钩子/图标变化时，调用方必须经
    /// `update_options`/`replace_option`（或重建菜单）推进版本以失效列宽缓存。
    fn format(
        &mut self,
        data: &Self::Data,
        host_state: Option<&helix_js::host::HostState>,
    ) -> Row<'static>;

    /// 匹配高亮位置(grapheme index);None/空 = 不高亮
    fn match_indices(&self) -> Option<&[u32]> {
        None
    }
}

/// 按 grapheme 位置 patch Row 第一列的匹配段样式(参照 picker.rs 高亮遍历)。
pub fn highlight_row(row: &mut Row, indices: &[u32], style: Style) {
    let Some(cell) = row.cells.first_mut() else {
        return;
    };
    let Some(spans) = cell.content.lines.first_mut() else {
        return;
    };
    let mut span_list = Vec::new();
    let mut current = String::new();
    let mut current_style = Style::default();
    let mut grapheme_idx = 0u32;
    let mut iter = indices.iter();
    let mut next = iter.next().copied().unwrap_or(u32::MAX);
    for span in &spans.0 {
        for grapheme in span.content.graphemes(true) {
            let s = if grapheme_idx == next {
                next = iter.next().copied().unwrap_or(u32::MAX);
                span.style.patch(style)
            } else {
                span.style
            };
            if s != current_style {
                if !current.is_empty() {
                    span_list.push(Span::styled(std::mem::take(&mut current), current_style));
                }
                current_style = s;
            }
            current.push_str(grapheme);
            grapheme_idx += 1;
        }
    }
    if !current.is_empty() {
        span_list.push(Span::styled(current, current_style));
    }
    spans.0 = span_list;
}

pub type MenuCallback<T> = Box<dyn Fn(&mut Editor, Option<&T>, MenuEvent)>;

/// 会话级 Menu 列宽派生缓存：挂在 `Editor` 扩展槽里，组件只持句柄与内容版本；
/// 宽度只在内容变化或首次布局时测量一次，不随每帧重算。
///
/// 缓存键是 `(menu cache_id, content_revision)`；`Item::format` 的宿主钩子/图标等
/// 外部输入变化时须推进内容版本（见 `Item::format` 文档），否则列宽保持上次测量值。
#[derive(Clone, Default)]
pub(crate) struct MenuMeasureCache {
    inner: std::rc::Rc<std::cell::RefCell<MenuMeasureCacheInner>>,
}

#[derive(Default)]
struct MenuMeasureCacheInner {
    next_id: u64,
    entries: std::collections::HashMap<u64, CachedMenuWidths>,
    order: std::collections::VecDeque<u64>,
}

struct CachedMenuWidths {
    revision: u64,
    widths: Vec<usize>,
}

const MAX_CACHED_MENUS: usize = 16;

impl MenuMeasureCache {
    fn alloc_id(&self) -> u64 {
        let mut inner = self.inner.borrow_mut();
        inner.next_id = inner.next_id.saturating_add(1).max(1);
        let id = inner.next_id;
        inner.order.push_back(id);
        while inner.order.len() > MAX_CACHED_MENUS {
            if let Some(old) = inner.order.pop_front() {
                inner.entries.remove(&old);
            }
        }
        id
    }

    fn get(&self, id: u64, revision: u64) -> Option<Vec<usize>> {
        let inner = self.inner.borrow();
        inner
            .entries
            .get(&id)
            .filter(|entry| entry.revision == revision)
            .map(|entry| entry.widths.clone())
    }

    fn put(&self, id: u64, revision: u64, widths: Vec<usize>) {
        let mut inner = self.inner.borrow_mut();
        if !inner.entries.contains_key(&id) {
            inner.order.push_back(id);
            while inner.order.len() > MAX_CACHED_MENUS {
                if let Some(old) = inner.order.pop_front() {
                    inner.entries.remove(&old);
                }
            }
        }
        inner
            .entries
            .insert(id, CachedMenuWidths { revision, widths });
    }
}

pub(crate) fn measure_cache(editor: &Editor) -> MenuMeasureCache {
    editor.with_extension::<MenuMeasureCache, _>(|cache| cache.clone())
}

pub struct Menu<T: Item> {
    options: Vec<T>,
    editor_data: T::Data,
    host_state: Option<std::rc::Rc<helix_js::host::HostState>>,

    cursor: Option<usize>,

    /// (index, score)
    matches: Vec<(u32, u32)>,

    callback_fn: MenuCallback<T>,

    scroll: usize,
    auto_close: bool,
    measure_cache: MenuMeasureCache,
    cache_id: u64,
    content_revision: u64,
}

impl<T: Item> Menu<T> {
    const LEFT_PADDING: usize = 1;

    // TODO: it's like a slimmed down picker, share code? (picker = menu + prompt with different
    // rendering)
    pub fn new(
        options: Vec<T>,
        editor_data: <T as Item>::Data,
        callback_fn: impl Fn(&mut Editor, Option<&T>, MenuEvent) + 'static,
    ) -> Self {
        let matches = (0..options.len() as u32).map(|i| (i, 0)).collect();
        Self {
            options,
            editor_data,
            host_state: None,
            matches,
            cursor: None,
            callback_fn: Box::new(callback_fn),
            scroll: 0,
            auto_close: false,
            measure_cache: MenuMeasureCache::default(),
            cache_id: 0,
            content_revision: 0,
        }
    }

    /// 绑定本会话宿主态句柄（无 Context 的 `required_size` 也显式访问同一会话宿主）
    pub fn with_host_state(mut self, st: Option<std::rc::Rc<helix_js::host::HostState>>) -> Self {
        self.host_state = st;
        self
    }

    /// 绑定会话级列宽派生缓存（由 `Editor` 扩展槽持有；组件不保存布局结果）
    pub(crate) fn with_measure_cache(mut self, cache: MenuMeasureCache) -> Self {
        self.set_measure_cache(cache);
        self
    }

    pub(crate) fn set_measure_cache(&mut self, cache: MenuMeasureCache) {
        self.measure_cache = cache;
        self.cache_id = 0;
    }

    pub fn reset_cursor(&mut self) {
        self.cursor = None;
        self.scroll = 0;
    }

    pub fn update_options(&mut self) -> (&mut Vec<(u32, u32)>, &mut Vec<T>) {
        self.content_revision = self.content_revision.wrapping_add(1);
        (&mut self.matches, &mut self.options)
    }

    pub fn ensure_cursor_in_bounds(&mut self) {
        if self.matches.is_empty() {
            self.cursor = None;
            self.scroll = 0;
        } else {
            self.scroll = 0;
            if let Some(cursor) = &mut self.cursor {
                *cursor = (*cursor).min(self.matches.len() - 1)
            }
        }
    }

    pub fn clear(&mut self) {
        self.matches.clear();

        // reset cursor position
        self.cursor = None;
        self.scroll = 0;
    }

    fn fallback_window_height(&self) -> usize {
        self.matches.len().min(10)
    }

    pub fn move_up(&mut self) {
        let height = self.fallback_window_height();
        self.move_up_for(height);
    }

    fn move_up_for(&mut self, win_height: usize) {
        let len = self.matches.len();
        let max_index = len.saturating_sub(1);
        let pos = self.cursor.map_or(max_index, |i| (i + max_index) % len) % len;
        self.cursor = Some(pos);
        self.adjust_scroll_for(win_height);
    }

    pub fn move_half_page_up(&mut self) {
        let height = self.fallback_window_height();
        self.move_half_page_up_for(height);
    }

    fn move_half_page_up_for(&mut self, win_height: usize) {
        let len = self.matches.len();
        let max_index = len.saturating_sub((win_height / 2).max(1));
        let pos = self.cursor.map_or(max_index, |i| (i + max_index) % len) % len;
        self.cursor = Some(pos);
        self.adjust_scroll_for(win_height);
    }

    pub fn move_down(&mut self) {
        let height = self.fallback_window_height();
        self.move_down_for(height);
    }

    fn move_down_for(&mut self, win_height: usize) {
        let len = self.matches.len();
        let pos = self.cursor.map_or(0, |i| i + 1) % len;
        self.cursor = Some(pos);
        self.adjust_scroll_for(win_height);
    }

    pub fn move_half_page_down(&mut self) {
        let height = self.fallback_window_height();
        self.move_half_page_down_for(height);
    }

    fn move_half_page_down_for(&mut self, win_height: usize) {
        let len = self.matches.len();
        let pos = self.cursor.map_or(0, |i| i + (win_height / 2).max(1)) % len;
        self.cursor = Some(pos);
        self.adjust_scroll_for(win_height);
    }

    pub fn auto_close(mut self, auto_close: bool) -> Self {
        self.auto_close = auto_close;
        self
    }

    fn measure_widths(&mut self) -> Vec<usize> {
        if self.cache_id == 0 {
            self.cache_id = self.measure_cache.alloc_id();
        }
        if let Some(widths) = self.measure_cache.get(self.cache_id, self.content_revision) {
            return widths;
        }
        let widths = self.compute_widths();
        self.measure_cache
            .put(self.cache_id, self.content_revision, widths.clone());
        widths
    }

    fn compute_widths(&mut self) -> Vec<usize> {
        let n = self
            .options
            .first_mut()
            .map(|option| {
                let host = self.host_state.clone();
                option
                    .format(&self.editor_data, host.as_deref())
                    .cells
                    .len()
            })
            .unwrap_or_default();
        let max_lens = self.options.iter_mut().fold(vec![0; n], |mut acc, option| {
            let host = self.host_state.clone();
            let row = option.format(&self.editor_data, host.as_deref());
            // maintain max for each column
            for (acc, cell) in acc.iter_mut().zip(row.cells.iter()) {
                let width = cell.content.width();
                if width > *acc {
                    *acc = width;
                }
            }

            acc
        });
        max_lens
    }

    fn size_for(&self, viewport: (u16, u16), widths: &[usize]) -> (u16, u16) {
        let n = widths.len();
        let height = self.matches.len().min(10).min(viewport.1 as usize);
        // do all the matches fit on a single screen?
        let fits = self.matches.len() <= height;

        let mut len = widths.iter().sum::<usize>() + n;
        if !fits {
            len += 1; // +1: reserve some space for scrollbar
        }
        len += Self::LEFT_PADDING;
        let width = len.min(viewport.0 as usize);

        (width as u16, height as u16)
    }

    fn adjust_scroll_for(&mut self, win_height: usize) {
        if let Some(cursor) = self.cursor {
            let mut scroll = self.scroll;
            if cursor > (win_height + scroll).saturating_sub(1) {
                // scroll down
                scroll += cursor - (win_height + scroll).saturating_sub(1)
            } else if cursor < scroll {
                // scroll up
                scroll = cursor
            }
            self.scroll = scroll;
        }
    }

    pub fn selection(&self) -> Option<&T> {
        self.cursor.and_then(|cursor| {
            self.matches
                .get(cursor)
                .map(|(index, _score)| &self.options[*index as usize])
        })
    }

    pub fn selection_mut(&mut self) -> Option<&mut T> {
        self.cursor.and_then(|cursor| {
            self.matches
                .get(cursor)
                .map(|(index, _score)| &mut self.options[*index as usize])
        })
    }

    pub fn is_empty(&self) -> bool {
        self.matches.is_empty()
    }

    pub fn len(&self) -> usize {
        self.matches.len()
    }
}

impl<T: Item + PartialEq> Menu<T> {
    pub fn replace_option(&mut self, old_option: &impl PartialEq<T>, new_option: T) {
        for option in &mut self.options {
            if old_option == option {
                *option = new_option;
                self.content_revision = self.content_revision.wrapping_add(1);
                break;
            }
        }
    }
}

use super::PromptEvent as MenuEvent;

impl<T: Item + 'static> Menu<T> {
    fn handle_tab_with_height(
        &mut self,
        backward: bool,
        win_height: usize,
        cx: &mut Context,
    ) -> EventResult {
        // Ignore tab key when supertab is turned on in order not to interfere
        // with it. (Is there a better way to do this?)
        if cx.editor.config().auto_completion
            && matches!(
                cx.editor.config().smart_tab,
                Some(SmartTabConfig {
                    enable: true,
                    supersede_menu: true,
                })
            )
        {
            return EventResult::Ignored(None);
        }
        if backward {
            self.move_up_for(win_height);
        } else {
            self.move_down_for(win_height);
        }
        (self.callback_fn)(cx.editor, self.selection(), MenuEvent::Update);
        EventResult::Consumed(None)
    }

    fn handle_event_with_height(
        &mut self,
        event: &Event,
        win_height: usize,
        cx: &mut Context,
    ) -> EventResult {
        let raw_event = event;
        let event = match event {
            Event::Key(event) => *event,
            // Menu is a modal and should consume mouse events so clicks don't fall
            // through to the editor underneath
            Event::Mouse(_) => return EventResult::Consumed(None),
            _ => return EventResult::Ignored(None),
        };

        if event == key!(Tab) || event == shift!(Tab) {
            let backward = event == shift!(Tab);
            return self.handle_tab_with_height(backward, win_height, cx);
        }
        if let Some(result) = crate::compositor::dispatch_scene_focus_key(self, raw_event, cx) {
            return result;
        }

        let close_fn: Option<Callback> = Some(Box::new(|compositor: &mut Compositor, _| {
            // remove the layer
            compositor.pop();
        }));

        match event {
            // ctrl-c aborts the completion and closes the menu
            ctrl!('c') => {
                (self.callback_fn)(cx.editor, self.selection(), MenuEvent::Abort);
                return EventResult::Consumed(close_fn);
            }
            // arrow up/ctrl-p prev completion choice (including updating the doc)
            key!(Up) | ctrl!('p') => {
                self.move_up_for(win_height);
                (self.callback_fn)(cx.editor, self.selection(), MenuEvent::Update);
                return EventResult::Consumed(None);
            }
            // arrow down/ctrl-n advances completion choice (including updating the doc)
            key!(Down) | ctrl!('n') => {
                self.move_down_for(win_height);
                (self.callback_fn)(cx.editor, self.selection(), MenuEvent::Update);
                return EventResult::Consumed(None);
            }
            key!(PageUp) | ctrl!('u') => {
                // page up moves back in the completion choice (including updating the doc)
                self.move_half_page_up_for(win_height);
                (self.callback_fn)(cx.editor, self.selection(), MenuEvent::Update);
                return EventResult::Consumed(None);
            }
            key!(PageDown) | ctrl!('d') => {
                // page down advances completion choice (including updating the doc)
                self.move_half_page_down_for(win_height);
                (self.callback_fn)(cx.editor, self.selection(), MenuEvent::Update);
                return EventResult::Consumed(None);
            }
            key!(Enter) => {
                if let Some(selection) = self.selection() {
                    (self.callback_fn)(cx.editor, Some(selection), MenuEvent::Validate);
                    return EventResult::Consumed(close_fn);
                } else {
                    return EventResult::Ignored(close_fn);
                }
            }
            // KeyEvent {
            //     code: KeyCode::Char(c),
            //     modifiers: KeyModifiers::NONE,
            // } => {
            //     self.insert_char(c);
            //     (self.callback_fn)(cx.editor, &self.line, MenuEvent::Update);
            // }

            // / -> edit_filter?
            //
            // enter confirms the match and closes the menu
            // typing filters the menu
            // if we run out of options the menu closes itself
            _ if self.auto_close => {
                (self.callback_fn)(cx.editor, self.selection(), MenuEvent::Abort);
                return EventResult::Ignored(close_fn);
            }
            _ => (),
        }
        // for some events, we want to process them but send ignore, specifically all input except
        // tab/enter/ctrl-k or whatever will confirm the selection/ ctrl-n/ctrl-p for scroll.
        // EventResult::Consumed(None)
        EventResult::Ignored(None)
    }
}

impl<T: Item + 'static> Component for Menu<T> {
    fn handle_esc(
        &mut self,
        key: &helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> Option<EventResult> {
        if key.modifiers != helix_view::input::KeyModifiers::NONE {
            return None;
        }
        (self.callback_fn)(cx.editor, self.selection(), MenuEvent::Abort);
        Some(EventResult::Consumed(Some(Box::new(
            |compositor: &mut Compositor, _| {
                compositor.pop();
            },
        ))))
    }

    fn handle_tab(
        &mut self,
        key: &helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> Option<EventResult> {
        let backward = match key.modifiers {
            helix_view::input::KeyModifiers::NONE => false,
            helix_view::input::KeyModifiers::SHIFT => true,
            _ => return None,
        };
        let height = self.fallback_window_height();
        Some(self.handle_tab_with_height(backward, height, cx))
    }

    fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
        helix_view::scene::EscBehavior::Close
    }

    fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
        helix_view::scene::TabBehavior::Consume
    }

    fn handle_event(&mut self, event: &Event, cx: &mut Context) -> EventResult {
        let height = self.fallback_window_height();
        self.handle_event_with_height(event, height, cx)
    }

    fn handle_event_in(&mut self, event: &Event, area: Rect, cx: &mut Context) -> EventResult {
        self.handle_event_with_height(event, area.height as usize, cx)
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        let widths = self.measure_widths();
        let size = self.size_for(viewport, &widths);
        self.adjust_scroll_for(size.1 as usize);
        Some(size)
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        let theme = &cx.editor.theme;
        let style = theme
            .try_get("ui.menu")
            .unwrap_or_else(|| theme.get("ui.text"));
        let selected = theme.get("ui.menu.selected");

        surface.clear_with(area, style);

        let scroll = self.scroll;
        let len = self.matches.len();
        let win_height = area.height as usize;
        let widths: Vec<Constraint> = self
            .measure_widths()
            .into_iter()
            .map(|len| Constraint::Length(len as u16))
            .collect();

        // 行借用 item(&mut format)→ 用循环而非闭包 collect(闭包无法返回对捕获的 &mut 借用)
        let rows = {
            let mut rows = Vec::with_capacity(len);
            for (index, _score) in &self.matches {
                let option = &mut self.options[*index as usize]; // get_unchecked
                let host = self.host_state.clone();
                let mut row = option.format(&self.editor_data, host.as_deref());
                if let Some(indices) = option.match_indices() {
                    if !indices.is_empty() {
                        // 主题缺 key(非 base16 主题)时回退 underline——高亮是功能,不依赖主题文件
                        let style = theme.try_get("ui.completion.match").unwrap_or_else(|| {
                            Style::default().underline_style(UnderlineStyle::Line)
                        });
                        highlight_row(&mut row, indices, style);
                    }
                }
                rows.push(row);
            }
            rows
        };
        let table = Table::new(rows)
            .style(style)
            .highlight_style(selected)
            .column_spacing(1)
            .widths(&widths);

        use tui::widgets::TableState;

        table.render_table(
            area.clip_left(Self::LEFT_PADDING as u16).clip_right(1),
            surface,
            &mut TableState {
                offset: scroll,
                selected: self.cursor,
            },
            false,
        );

        let render_borders = cx.editor.menu_border();

        if !render_borders {
            if let Some(cursor) = self.cursor {
                let offset_from_top = cursor - scroll;
                let left = &mut surface[(area.left(), area.y + offset_from_top as u16)];
                left.set_style(selected);
                let right = &mut surface[(
                    area.right().saturating_sub(1),
                    area.y + offset_from_top as u16,
                )];
                right.set_style(selected);
            }
        }

        let fits = len <= win_height;

        let scroll_style = theme.get("ui.menu.scroll");
        if !fits {
            let scroll_height = win_height.pow(2).div_ceil(len).min(win_height);
            let scroll_line = (win_height - scroll_height) * scroll
                / std::cmp::max(1, len.saturating_sub(win_height));

            let mut cell;
            for i in 0..win_height {
                cell = &mut surface[(area.right() - 1, area.top() + i as u16)];

                let half_block = if render_borders { "▌" } else { "▐" };

                if scroll_line <= i && i < scroll_line + scroll_height {
                    // Draw scroll thumb
                    cell.set_symbol(half_block);
                    cell.set_fg(scroll_style.fg.unwrap_or(helix_view::theme::Color::Reset));
                } else if !render_borders {
                    // Draw scroll track
                    cell.set_symbol(half_block);
                    cell.set_fg(scroll_style.bg.unwrap_or(helix_view::theme::Color::Reset));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_view::graphics::UnderlineStyle;
    use helix_view::theme::Style;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct CountingItem {
        width: usize,
        formats: Arc<AtomicUsize>,
    }

    impl PartialEq for CountingItem {
        fn eq(&self, other: &Self) -> bool {
            self.width == other.width
        }
    }

    impl Item for CountingItem {
        type Data = ();

        fn format(
            &mut self,
            _data: &Self::Data,
            _host_state: Option<&helix_js::host::HostState>,
        ) -> Row<'static> {
            self.formats.fetch_add(1, Ordering::SeqCst);
            Row::new(vec![Cell::from("x".repeat(self.width))])
        }
    }

    fn counting_menu(count: usize, width: usize, formats: Arc<AtomicUsize>) -> Menu<CountingItem> {
        let items = (0..count)
            .map(|_| CountingItem {
                width,
                formats: formats.clone(),
            })
            .collect();
        Menu::new(items, (), |_, _, _| {})
    }

    #[test]
    fn measure_cache_reuses_widths_until_content_revision_changes() {
        let cache = MenuMeasureCache::default();
        let formats = Arc::new(AtomicUsize::new(0));
        let mut menu = counting_menu(3, 5, formats.clone()).with_measure_cache(cache.clone());

        assert_eq!(menu.required_size((40, 10)), Some((7, 3)));
        assert_eq!(formats.load(Ordering::SeqCst), 4);

        assert_eq!(menu.required_size((40, 10)), Some((7, 3)));
        assert_eq!(formats.load(Ordering::SeqCst), 4);

        let (_, options) = menu.update_options();
        options[0].width = 10;
        assert_eq!(menu.required_size((40, 10)), Some((12, 3)));
        assert_eq!(formats.load(Ordering::SeqCst), 8);
    }

    #[test]
    fn replace_option_invalidates_cached_widths() {
        let formats = Arc::new(AtomicUsize::new(0));
        let mut menu = counting_menu(2, 5, formats.clone());
        assert_eq!(menu.required_size((40, 10)), Some((7, 2)));
        let before = formats.load(Ordering::SeqCst);
        let old = CountingItem {
            width: 5,
            formats: formats.clone(),
        };
        menu.replace_option(
            &old,
            CountingItem {
                width: 9,
                formats: formats.clone(),
            },
        );
        assert_eq!(menu.required_size((40, 10)), Some((11, 2)));
        assert!(formats.load(Ordering::SeqCst) > before);
    }

    #[test]
    fn measure_cache_evicts_oldest_menu_entries() {
        let cache = MenuMeasureCache::default();
        let formats = Arc::new(AtomicUsize::new(0));
        let mut first = counting_menu(1, 5, formats.clone()).with_measure_cache(cache.clone());
        assert_eq!(first.required_size((40, 10)), Some((7, 1)));
        let before = formats.load(Ordering::SeqCst);
        for _ in 0..MAX_CACHED_MENUS {
            let mut menu = counting_menu(1, 3, Arc::new(AtomicUsize::new(0)))
                .with_measure_cache(cache.clone());
            let _ = menu.required_size((40, 10));
        }
        let _ = first.required_size((40, 10));
        assert!(formats.load(Ordering::SeqCst) > before);
    }

    #[test]
    fn required_size_clamps_to_viewport_and_reserves_scrollbar() {
        let formats = Arc::new(AtomicUsize::new(0));
        let mut menu = counting_menu(20, 5, formats);
        assert_eq!(menu.required_size((40, 4)), Some((8, 4)));
        assert_eq!(menu.required_size((6, 4)), Some((6, 4)));
    }

    #[test]
    fn half_page_moves_and_scroll_use_event_height() {
        let formats = Arc::new(AtomicUsize::new(0));
        let mut menu = counting_menu(20, 5, formats);
        menu.move_half_page_down_for(4);
        assert_eq!(menu.cursor, Some(0));
        menu.move_half_page_down_for(4);
        assert_eq!(menu.cursor, Some(2));
        menu.move_half_page_down_for(4);
        assert_eq!(menu.cursor, Some(4));
        menu.move_half_page_up_for(4);
        assert_eq!(menu.cursor, Some(2));

        menu.cursor = Some(5);
        menu.scroll = 0;
        menu.adjust_scroll_for(4);
        assert_eq!(menu.scroll, 2);
    }

    #[test]
    fn highlight_row_splits_matched_graphemes() {
        let mut row = Row::new(vec![Cell::from("formatName"), Cell::from("word")]);
        let style = Style::default().underline_style(UnderlineStyle::Line);
        highlight_row(&mut row, &[0, 1, 2], style);
        let spans = &row.cells[0].content.lines[0].0;
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].content.as_ref(), "for");
        assert_eq!(spans[0].style, style);
        assert_eq!(spans[1].content.as_ref(), "matName");
        assert_eq!(spans[1].style, Style::default());
    }
}
