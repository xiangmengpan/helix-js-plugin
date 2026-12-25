//! ibuffer 风格的内容管理器：buffer + 可见/隐藏的非 buffer 内容。
//!
//! 不是 Picker：需要的分组、标记、批量操作和过滤输入都放在这个组件里。
//! provider 不进入列表（见 `space p`）。

use std::collections::HashSet;

use grep_matcher::Matcher;
use grep_regex::RegexMatcherBuilder;
use helix_core::unicode::width::{UnicodeWidthChar, UnicodeWidthStr};
use helix_view::{
    graphics::{CursorKind, Rect},
    input::{KeyCode, KeyModifiers},
    DocumentId,
};
use tui::{
    buffer::Buffer as Surface,
    text::Span,
    widgets::{Block, BorderType, Widget},
};

use crate::compositor::{Component, Context, Event, EventResult};
use crate::ui::content::ContentId;
use crate::ui::displayable::ContentKind;

/// 稳定行标识：buffer 用 DocumentId，内容用 ContentId。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IbufferKey {
    Buffer(DocumentId),
    Content(ContentId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IbufferGroup {
    Buffers,
    Terminals,
    Panels,
    Other,
}

impl IbufferGroup {
    const ALL: [IbufferGroup; 4] = [
        IbufferGroup::Buffers,
        IbufferGroup::Terminals,
        IbufferGroup::Panels,
        IbufferGroup::Other,
    ];

    fn rank(self) -> u8 {
        match self {
            IbufferGroup::Buffers => 0,
            IbufferGroup::Terminals => 1,
            IbufferGroup::Panels => 2,
            IbufferGroup::Other => 3,
        }
    }

    fn title(self) -> &'static str {
        match self {
            IbufferGroup::Buffers => "Buffers",
            IbufferGroup::Terminals => "Terminals",
            IbufferGroup::Panels => "Panels",
            IbufferGroup::Other => "Other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IbufferSort {
    #[default]
    Recent,
    Name,
    Kind,
    Size,
}

#[derive(Debug, Clone)]
pub struct IbufferItem {
    pub key: IbufferKey,
    pub name: String,
    pub kind: ContentKind,
    pub info: String,
    pub modified: bool,
    pub visible: bool,
    pub current: bool,
    /// 越小越新：buffer 用 focused_at.elapsed()，内容用 MAX - ContentId。
    pub recent: u64,
    pub size: usize,
    pub group: IbufferGroup,
}

impl IbufferItem {
    fn search_text(&self) -> String {
        format!("{} {} {}", self.name, self.info, self.kind.as_str())
    }

    fn is_buffer(&self) -> bool {
        matches!(self.key, IbufferKey::Buffer(_))
    }
}

#[derive(Debug, Clone, Default)]
pub struct IbufferState {
    pub sort: IbufferSort,
    pub filter: String,
    pub collapsed: HashSet<IbufferGroup>,
    pub marks: HashSet<IbufferKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IbufferOpenMode {
    Replace,
    HorizontalSplit,
    VerticalSplit,
}

#[derive(Debug, Clone)]
pub enum IbufferAction {
    Open {
        key: IbufferKey,
        mode: IbufferOpenMode,
    },
    Kill {
        key: IbufferKey,
        force: bool,
    },
    Execute {
        force: bool,
        keys: Vec<IbufferKey>,
    },
    Refresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputMode {
    None,
    Filter,
    MarkRegex { unmark: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prefix {
    Mark,
    Sort,
}

#[derive(Clone, Copy)]
enum Row {
    Header(IbufferGroup, usize),
    Item(usize),
}

pub struct Ibuffer {
    items: Vec<IbufferItem>,
    state: IbufferState,
    cursor: usize,
    scroll: usize,
    input: InputMode,
    mark_text: String,
    prefix: Option<Prefix>,
}

impl Ibuffer {
    pub fn new(mut items: Vec<IbufferItem>, mut state: IbufferState) -> Self {
        sort_items(&mut items, state.sort);
        let alive: HashSet<IbufferKey> = items.iter().map(|item| item.key).collect();
        state.marks.retain(|key| alive.contains(key));
        Self {
            items,
            state,
            cursor: 0,
            scroll: 0,
            input: InputMode::None,
            mark_text: String::new(),
            prefix: None,
        }
    }

    fn filter_active(&self) -> bool {
        !self.state.filter.is_empty()
    }

    fn item_matches(&self, item: &IbufferItem) -> bool {
        if self.state.filter.is_empty() {
            return true;
        }
        let needle = self.state.filter.to_lowercase();
        item.search_text().to_lowercase().contains(&needle)
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for group in IbufferGroup::ALL {
            let matching: Vec<usize> = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| item.group == group && self.item_matches(item))
                .map(|(index, _)| index)
                .collect();
            if matching.is_empty() {
                continue;
            }
            rows.push(Row::Header(group, matching.len()));
            if self.filter_active() || !self.state.collapsed.contains(&group) {
                rows.extend(matching.into_iter().map(Row::Item));
            }
        }
        rows
    }

    fn visible_items(&self) -> Vec<usize> {
        self.rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Item(index) => Some(index),
                Row::Header(..) => None,
            })
            .collect()
    }

    fn selected_item(&self) -> Option<&IbufferItem> {
        let index = *self.visible_items().get(self.cursor)?;
        self.items.get(index)
    }

    fn selected_group(&self) -> Option<IbufferGroup> {
        self.selected_item().map(|item| item.group)
    }

    fn clamp_cursor(&mut self) {
        let len = self.visible_items().len();
        if len == 0 {
            self.cursor = 0;
            self.scroll = 0;
        } else if self.cursor >= len {
            self.cursor = len - 1;
        }
    }

    fn move_by(&mut self, delta: isize) {
        self.clamp_cursor();
        let len = self.visible_items().len();
        if len == 0 {
            return;
        }
        let next = (self.cursor as isize + delta).clamp(0, len as isize - 1) as usize;
        self.cursor = next;
    }

    fn toggle_mark(&mut self) {
        let Some(key) = self.selected_item().map(|item| item.key) else {
            return;
        };
        if !self.state.marks.remove(&key) {
            self.state.marks.insert(key);
        }
    }

    fn unmark(&mut self) {
        if let Some(key) = self.selected_item().map(|item| item.key) {
            self.state.marks.remove(&key);
        }
    }

    fn clear_marks(&mut self) {
        self.state.marks.clear();
    }

    fn mark_group(&mut self) {
        let Some(group) = self.selected_group() else {
            return;
        };
        for item in &self.items {
            if item.group == group {
                self.state.marks.insert(item.key);
            }
        }
    }

    fn apply_mark_regex(&mut self, unmark: bool, ctx: &mut Context) {
        let pattern = std::mem::take(&mut self.mark_text);
        let matcher = match RegexMatcherBuilder::new()
            .case_insensitive(true)
            .build(&pattern)
        {
            Ok(matcher) => matcher,
            Err(err) => {
                ctx.editor.set_error(format!("Invalid regex: {err}"));
                return;
            }
        };
        for item in &self.items {
            let text = item.search_text();
            if matcher.is_match(text.as_bytes()).unwrap_or(false) {
                if unmark {
                    self.state.marks.remove(&item.key);
                } else {
                    self.state.marks.insert(item.key);
                }
            }
        }
    }

    fn sort_by(&mut self, sort: IbufferSort) {
        self.state.sort = sort;
        sort_items(&mut self.items, sort);
        self.cursor = 0;
        self.scroll = 0;
    }

    fn close(&self) -> EventResult {
        EventResult::Consumed(Some(Box::new(|compositor, _cx| {
            compositor.pop();
        })))
    }

    fn action(&self, action: IbufferAction) -> EventResult {
        let state = self.state.clone();
        EventResult::Consumed(Some(Box::new(move |compositor, cx| {
            compositor.pop();
            compositor.run_ibuffer_action(action, state, cx.editor, cx.js.as_deref_mut());
        })))
    }

    fn open_selected(&self, mode: IbufferOpenMode) -> EventResult {
        let Some(key) = self.selected_item().map(|item| item.key) else {
            return EventResult::Consumed(None);
        };
        self.action(IbufferAction::Open { key, mode })
    }

    fn kill_selected(&self, force: bool) -> EventResult {
        let Some(key) = self.selected_item().map(|item| item.key) else {
            return EventResult::Consumed(None);
        };
        self.action(IbufferAction::Kill { key, force })
    }

    fn execute_marks(&self, force: bool) -> EventResult {
        if self.state.marks.is_empty() {
            return EventResult::Consumed(None);
        }
        let keys = self.state.marks.iter().copied().collect();
        self.action(IbufferAction::Execute { force, keys })
    }

    fn collapse_selected(&mut self) {
        if let Some(group) = self.selected_group() {
            if !self.state.collapsed.remove(&group) {
                self.state.collapsed.insert(group);
            }
            self.cursor = 0;
            self.scroll = 0;
        }
    }

    fn handle_input(
        &mut self,
        key: &helix_view::input::KeyEvent,
        ctx: &mut Context,
    ) -> EventResult {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return EventResult::Consumed(None);
        }
        match (self.input, key.code) {
            (InputMode::Filter, KeyCode::Enter) => {
                self.input = InputMode::None;
                self.cursor = 0;
                self.scroll = 0;
            }
            (InputMode::Filter, KeyCode::Backspace) => {
                self.state.filter.pop();
                self.cursor = 0;
                self.scroll = 0;
            }
            (InputMode::Filter, KeyCode::Char(c)) => {
                self.state.filter.push(c);
                self.cursor = 0;
                self.scroll = 0;
            }
            (InputMode::MarkRegex { unmark }, KeyCode::Enter) => {
                self.input = InputMode::None;
                self.apply_mark_regex(unmark, ctx);
            }
            (InputMode::MarkRegex { .. }, KeyCode::Backspace) => {
                self.mark_text.pop();
            }
            (InputMode::MarkRegex { .. }, KeyCode::Char(c)) => {
                self.mark_text.push(c);
            }
            _ => {}
        }
        EventResult::Consumed(None)
    }

    fn handle_prefix(
        &mut self,
        prefix: Prefix,
        key: &helix_view::input::KeyEvent,
        ctx: &mut Context,
    ) -> EventResult {
        let ch = match key.code {
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                c
            }
            _ => return EventResult::Consumed(None),
        };
        match prefix {
            Prefix::Sort => match ch {
                'n' => self.sort_by(IbufferSort::Name),
                'r' => self.sort_by(IbufferSort::Recent),
                'k' => self.sort_by(IbufferSort::Kind),
                's' => self.sort_by(IbufferSort::Size),
                _ => ctx
                    .editor
                    .set_status("Sort: n name / r recent / k kind / s size"),
            },
            Prefix::Mark => match ch {
                'm' => self.mark_group(),
                'n' => {
                    self.mark_text.clear();
                    self.input = InputMode::MarkRegex { unmark: false };
                }
                'u' => {
                    self.mark_text.clear();
                    self.input = InputMode::MarkRegex { unmark: true };
                }
                _ => ctx
                    .editor
                    .set_status("Mark: m group / n regex mark / u regex unmark"),
            },
        }
        EventResult::Consumed(None)
    }

    fn handle_normal(&mut self, key: &helix_view::input::KeyEvent) -> EventResult {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('q') if !ctrl => self.close(),
            KeyCode::Char('c') if ctrl => self.close(),
            KeyCode::Char('n') | KeyCode::Down if !ctrl => {
                self.move_by(1);
                EventResult::Consumed(None)
            }
            KeyCode::Char('p') | KeyCode::Up if !ctrl => {
                self.move_by(-1);
                EventResult::Consumed(None)
            }
            KeyCode::Char('n') if ctrl => {
                self.move_by(1);
                EventResult::Consumed(None)
            }
            KeyCode::Char('p') if ctrl => {
                self.move_by(-1);
                EventResult::Consumed(None)
            }
            KeyCode::Char('d') if ctrl => {
                self.move_by(10);
                EventResult::Consumed(None)
            }
            KeyCode::Char('u') if ctrl => {
                self.move_by(-10);
                EventResult::Consumed(None)
            }
            KeyCode::Home => {
                self.move_by(isize::MIN / 2);
                EventResult::Consumed(None)
            }
            KeyCode::End => {
                self.move_by(isize::MAX / 2);
                EventResult::Consumed(None)
            }
            KeyCode::PageDown => {
                self.move_by(10);
                EventResult::Consumed(None)
            }
            KeyCode::PageUp => {
                self.move_by(-10);
                EventResult::Consumed(None)
            }
            KeyCode::Enter => self.open_selected(IbufferOpenMode::Replace),
            KeyCode::Char('s') if ctrl => self.open_selected(IbufferOpenMode::HorizontalSplit),
            KeyCode::Char('v') if ctrl => self.open_selected(IbufferOpenMode::VerticalSplit),
            KeyCode::Char('k') if !ctrl => self.kill_selected(false),
            KeyCode::Char('K') if !ctrl => self.kill_selected(true),
            KeyCode::Char('d') | KeyCode::Char('m') | KeyCode::Char('t') if !ctrl => {
                self.toggle_mark();
                EventResult::Consumed(None)
            }
            KeyCode::Char('u') if !ctrl => {
                self.unmark();
                EventResult::Consumed(None)
            }
            KeyCode::Char('T') if !ctrl => {
                self.collapse_selected();
                EventResult::Consumed(None)
            }
            KeyCode::Char('U') if !ctrl => {
                self.clear_marks();
                EventResult::Consumed(None)
            }
            KeyCode::Char('x') if !ctrl => self.execute_marks(false),
            KeyCode::Char('X') if !ctrl => self.execute_marks(true),
            KeyCode::Char('%') if !ctrl => {
                self.prefix = Some(Prefix::Mark);
                EventResult::Consumed(None)
            }
            KeyCode::Char('s') if !ctrl => {
                self.prefix = Some(Prefix::Sort);
                EventResult::Consumed(None)
            }
            KeyCode::Char('/') if !ctrl => {
                self.input = InputMode::Filter;
                EventResult::Consumed(None)
            }
            KeyCode::Char('g') if !ctrl => self.action(IbufferAction::Refresh),
            _ => EventResult::Consumed(None),
        }
    }

    fn footer_stats(&self) -> String {
        let buffers = self.items.iter().filter(|item| item.is_buffer()).count();
        let hidden = self
            .items
            .iter()
            .filter(|item| !item.is_buffer() && !item.visible)
            .count();
        let visible = self
            .items
            .iter()
            .filter(|item| !item.is_buffer() && item.visible)
            .count();
        format!(
            "{buffers} buffers · {hidden} hidden · {visible} visible · {} marked",
            self.state.marks.len()
        )
    }

    fn template_state(
        &self,
        rows: &[Row],
        body_height: usize,
    ) -> helix_js::picker_template::PickerTemplateState {
        use helix_js::picker_template::{
            PickerHint, PickerRowKind, PickerRowMeta, PickerTemplateKind, PickerTemplateState,
        };

        let offset = self.scroll.min(rows.len());
        let end = offset.saturating_add(body_height).min(rows.len());
        let selected_item = self.visible_items().get(self.cursor).copied();
        let mut cells = Vec::with_capacity(end.saturating_sub(offset));
        let mut rows_meta = Vec::with_capacity(end.saturating_sub(offset));
        for row in &rows[offset..end] {
            match *row {
                Row::Header(group, count) => {
                    let collapsed = self.state.collapsed.contains(&group) && !self.filter_active();
                    let marker = if collapsed { "▶" } else { "▼" };
                    cells.push(vec![format!("{marker} {} ({count})", group.title())]);
                    rows_meta.push(PickerRowMeta {
                        kind: PickerRowKind::Group,
                        group: group.title().to_string(),
                        collapsed,
                        ..Default::default()
                    });
                }
                Row::Item(index) => {
                    let item = &self.items[index];
                    cells.push(vec![
                        item.name.clone(),
                        item.kind.as_str().to_string(),
                        item.info.clone(),
                    ]);
                    rows_meta.push(PickerRowMeta {
                        kind: PickerRowKind::Item,
                        group: item.group.title().to_string(),
                        selected: selected_item == Some(index),
                        marked: self.state.marks.contains(&item.key),
                        current: item.current,
                        visible: item.visible,
                        modified: item.modified,
                        collapsed: false,
                    });
                }
            }
        }
        let query = match self.input {
            InputMode::Filter => self.state.filter.clone(),
            InputMode::MarkRegex { unmark } => {
                format!("% {} {}", if unmark { "u" } else { "n" }, self.mark_text)
            }
            InputMode::None => self.state.filter.clone(),
        };
        let prompt_cursor = UnicodeWidthStr::width(query.as_str()) as u16;
        PickerTemplateState {
            kind: PickerTemplateKind::Ibuffer,
            title: "ibuffer".to_string(),
            query,
            prompt_cursor,
            matched: self.visible_items().len(),
            total: self.items.len(),
            cursor: self.cursor,
            offset,
            running: false,
            preview: false,
            rows: cells,
            columns: vec!["Name".into(), "Kind".into(), "Path / Title".into()],
            rows_meta,
            footer_left: self.footer_stats(),
            hints: IBUFFER_HINTS
                .iter()
                .map(|(keys, label)| PickerHint {
                    keys: (*keys).to_string(),
                    label: (*label).to_string(),
                })
                .collect(),
        }
    }

    fn render_template(
        &self,
        popup: Rect,
        rows: &[Row],
        body_height: usize,
        surface: &mut Surface,
        cx: &mut Context,
    ) -> bool {
        let host_state = cx.session_state();
        let use_template = host_state
            .as_deref()
            .is_some_and(helix_js::picker_template::has_picker_render_in)
            || crate::plugin_protocol::with_protocol_plugins(cx.editor, |plugins| {
                plugins.has_picker_render()
            });
        if !use_template {
            return false;
        }
        let state = self.template_state(rows, body_height);
        let content = crate::plugin_protocol::with_protocol_plugins(cx.editor, |plugins| {
            plugins.picker_template(host_state.as_deref(), &state, popup.width, popup.height)
        });
        let Some(content) = content else {
            return false;
        };
        let background = cx.editor.theme.get("ui.background");
        surface.clear_with(popup, background);
        let lines = crate::ui::comp_layout::layout(&content, (popup.width, popup.height));
        let mut renderer = crate::ui::comp_layout::DiffRenderer;
        renderer.render(&lines, popup, surface, &cx.editor.theme);
        true
    }
}

impl Component for Ibuffer {
    fn handle_esc(
        &mut self,
        key: &helix_view::input::KeyEvent,
        _cx: &mut Context,
    ) -> Option<EventResult> {
        if self.input != InputMode::None
            && key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return Some(EventResult::Consumed(None));
        }
        let result = match self.input {
            InputMode::Filter => {
                self.state.filter.clear();
                self.input = InputMode::None;
                self.cursor = 0;
                self.scroll = 0;
                EventResult::Consumed(None)
            }
            InputMode::MarkRegex { .. } => {
                self.input = InputMode::None;
                self.mark_text.clear();
                EventResult::Consumed(None)
            }
            InputMode::None => {
                if self.prefix.take().is_some() {
                    EventResult::Consumed(None)
                } else {
                    self.close()
                }
            }
        };
        Some(result)
    }

    fn handle_tab(
        &mut self,
        key: &helix_view::input::KeyEvent,
        _cx: &mut Context,
    ) -> Option<EventResult> {
        if self.input != InputMode::None {
            return Some(EventResult::Consumed(None));
        }
        if self.prefix.take().is_some() {
            return Some(EventResult::Consumed(None));
        }
        let backward = key.modifiers.contains(KeyModifiers::SHIFT);
        self.move_by(if backward { -1 } else { 1 });
        Some(EventResult::Consumed(None))
    }

    fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
        if self.input != InputMode::None || self.prefix.is_some() {
            helix_view::scene::EscBehavior::Cancel
        } else {
            helix_view::scene::EscBehavior::Close
        }
    }

    fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
        helix_view::scene::TabBehavior::Consume
    }

    fn handle_event(&mut self, event: &Event, ctx: &mut Context) -> EventResult {
        if let Some(result) = crate::compositor::dispatch_scene_focus_key(self, event, ctx) {
            return result;
        }
        let key = match event {
            Event::Key(key) => *key,
            Event::Paste(text) => {
                if self.input == InputMode::Filter {
                    self.state.filter.push_str(&text.replace(['\n', '\r'], " "));
                    self.cursor = 0;
                    self.scroll = 0;
                    return EventResult::Consumed(None);
                }
                if matches!(self.input, InputMode::MarkRegex { .. }) {
                    self.mark_text.push_str(&text.replace(['\n', '\r'], " "));
                    return EventResult::Consumed(None);
                }
                return EventResult::Consumed(None);
            }
            Event::Mouse(_) | Event::Resize(..) => return EventResult::Consumed(None),
            _ => return EventResult::Ignored(None),
        };

        if self.input != InputMode::None {
            return self.handle_input(&key, ctx);
        }
        if let Some(prefix) = self.prefix.take() {
            return self.handle_prefix(prefix, &key, ctx);
        }
        self.handle_normal(&key)
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        Some(viewport)
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        let popup = popup_area(area);
        if popup.width < 24 || popup.height < 6 {
            return;
        }

        let rows = self.rows();
        let selected_item = self.visible_items().get(self.cursor).copied();
        let selected_row = selected_item.and_then(|index| {
            rows.iter()
                .position(|row| matches!(row, Row::Item(i) if *i == index))
        });
        let body_height = popup.height.saturating_sub(6) as usize;
        if let Some(row) = selected_row {
            if row < self.scroll {
                self.scroll = row;
            } else if body_height > 0 && row >= self.scroll + body_height {
                self.scroll = row + 1 - body_height;
            }
        }
        if rows.len() <= body_height {
            self.scroll = 0;
        } else if self.scroll + body_height > rows.len() {
            self.scroll = rows.len() - body_height;
        }

        if self.render_template(popup, &rows, body_height, surface, cx) {
            return;
        }

        let theme = &cx.editor.theme;
        let bg = theme.get("ui.background");
        let text = theme.get("ui.text");
        let dim = theme.get("ui.text.inactive");
        let selected = theme.get("ui.text.focus");
        let popup_style = theme.get("ui.popup");
        let sep_style = theme.get("ui.background.separator");
        let header_style = theme.get("ui.picker.header");
        let group_style = theme.get("ui.picker.header");
        let marked_style = theme.get("special");
        let modified_style = theme.get("diff.delta");
        let cursor_style = theme.get("ui.selection");

        surface.clear_with(popup, bg);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(popup_style)
            .style(popup_style)
            .title(Span::styled(" ibuffer ", text));
        let inner = block.inner(popup);
        block.render(popup, surface);
        if inner.width < 10 || inner.height < 5 {
            return;
        }

        let footer_y = inner.bottom().saturating_sub(1);
        let body_top = inner.y + 3;
        let x0 = inner.x + 1;
        let usable_w = inner.width.saturating_sub(2) as usize;

        // query line
        let (prefix, body, body_style, show_cursor) = match self.input {
            InputMode::Filter => ("> ", self.state.filter.clone(), text, true),
            InputMode::MarkRegex { unmark } => (
                if unmark { "% u " } else { "% n " },
                self.mark_text.clone(),
                text,
                true,
            ),
            InputMode::None if self.state.filter.is_empty() => {
                ("> ", "/ filter".to_string(), dim, false)
            }
            InputMode::None => ("> ", self.state.filter.clone(), text, false),
        };
        let prefix_w = UnicodeWidthStr::width(prefix) as u16;
        surface.set_stringn(x0, inner.y, prefix, usable_w, dim);
        let body_x = x0.saturating_add(prefix_w);
        let body_avail = usable_w.saturating_sub(prefix_w as usize);
        let body_limit = body_avail.saturating_sub(usize::from(show_cursor));
        let shown = take_width(&body, body_limit);
        surface.set_stringn(body_x, inner.y, shown, body_avail, body_style);
        if show_cursor {
            let cursor_x = body_x.saturating_add(UnicodeWidthStr::width(shown) as u16);
            if cursor_x < inner.right() {
                surface.set_stringn(cursor_x, inner.y, "▏", 1, cursor_style);
            }
        }

        // separator
        let line = BorderType::line_symbols(BorderType::Plain).horizontal;
        for x in inner.left()..inner.right() {
            if let Some(cell) = surface.get_mut(x, inner.y + 1) {
                cell.set_symbol(line).set_style(sep_style);
            }
        }

        // column widths
        let marker_w = 2usize;
        let kind_w = 9usize.min(usable_w / 5).max(6);
        let name_w =
            ((usable_w * 30 / 100).max(12)).min(usable_w.saturating_sub(marker_w + kind_w + 6));
        let info_w = usable_w
            .saturating_sub(marker_w + name_w + kind_w + 5)
            .max(4);
        let name_x = x0 + marker_w as u16;
        let kind_x = name_x + name_w as u16 + 1;
        let info_x = kind_x + kind_w as u16 + 1;

        let header_line = format!(
            "{:<marker_w$}{} {} {}",
            "",
            pad("Name", name_w),
            pad("Kind", kind_w),
            truncate("Path / Title", info_w),
            marker_w = marker_w
        );
        surface.set_stringn(x0, inner.y + 2, &header_line, usable_w, header_style);

        let body_rows = &rows[self.scroll.min(rows.len())..];
        for (offset, row) in body_rows.iter().take(body_height).enumerate() {
            let y = body_top + offset as u16;
            match *row {
                Row::Header(group, count) => {
                    let collapsed = self.state.collapsed.contains(&group) && !self.filter_active();
                    let marker = if collapsed { "▶" } else { "▼" };
                    let line = pad(&format!("{marker} {} ({count})", group.title()), usable_w);
                    surface.set_stringn(x0, y, &line, usable_w, group_style);
                }
                Row::Item(index) => {
                    let item = &self.items[index];
                    let is_selected = selected_item == Some(index);
                    let row_style = if is_selected { selected } else { text };
                    let marked = self.state.marks.contains(&item.key);
                    let (marker, marker_style) = if marked {
                        ("*", marked_style)
                    } else if item.current || item.visible {
                        ("▸", text)
                    } else if item.is_buffer() {
                        (" ", text)
                    } else {
                        ("◌", dim)
                    };
                    let marker_style = if is_selected { selected } else { marker_style };
                    let dot_style = if is_selected {
                        selected
                    } else {
                        modified_style
                    };
                    if is_selected {
                        surface.set_style(Rect::new(inner.x, y, inner.width, 1), selected);
                    }
                    surface.set_stringn(x0, y, marker, marker_w, marker_style);
                    let name_limit = name_w.saturating_sub(if item.modified { 2 } else { 0 });
                    let name = truncate(&item.name, name_limit);
                    surface.set_stringn(name_x, y, &name, name_w, row_style);
                    if item.modified {
                        let dot_x =
                            name_x.saturating_add(UnicodeWidthStr::width(name.as_str()) as u16);
                        surface.set_stringn(dot_x, y, " ●", 2, dot_style);
                    }
                    let kind = truncate(item.kind.as_str(), kind_w);
                    surface.set_stringn(kind_x, y, &kind, kind_w, row_style);
                    let info = truncate(&item.info, info_w);
                    surface.set_stringn(info_x, y, &info, info_w, row_style);
                }
            }
        }

        let matched = self.visible_items().len();
        let hints = IBUFFER_HINTS
            .iter()
            .map(|(keys, label)| format!("{keys} {label}"))
            .collect::<Vec<_>>()
            .join(" · ");
        let footer = format!(
            "[{matched}/{}]  {}  {}",
            self.items.len(),
            self.footer_stats(),
            hints
        );
        surface.set_stringn(x0, footer_y, &truncate(&footer, usable_w), usable_w, dim);
    }

    fn cursor(
        &self,
        _area: Rect,
        _editor: &helix_view::Editor,
    ) -> (Option<helix_core::Position>, CursorKind) {
        (None, CursorKind::Hidden)
    }

    fn type_name(&self) -> &'static str {
        "Ibuffer"
    }
}

const IBUFFER_HINTS: &[(&str, &str)] = &[
    ("Enter", "open"),
    ("C-s", "split"),
    ("k", "close"),
    ("d", "mark"),
    ("x", "execute"),
    ("/", "filter"),
    ("q", "quit"),
];

fn take_width(s: &str, width: usize) -> &str {
    let mut used = 0usize;
    for (idx, ch) in s.char_indices() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > width {
            return &s[..idx];
        }
        used += cw;
    }
    s
}

fn popup_area(area: Rect) -> Rect {
    let width = ((area.width as u32 * 80 / 100) as u16)
        .max(40)
        .min(area.width);
    let height = ((area.height as u32 * 70 / 100) as u16)
        .max(10)
        .min(area.height);
    Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

fn sort_items(items: &mut [IbufferItem], sort: IbufferSort) {
    items.sort_by(|a, b| {
        a.group
            .rank()
            .cmp(&b.group.rank())
            .then_with(|| match sort {
                IbufferSort::Recent => a.recent.cmp(&b.recent),
                IbufferSort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                IbufferSort::Kind => a.kind.as_str().cmp(b.kind.as_str()),
                IbufferSort::Size => b.size.cmp(&a.size),
            })
            .then_with(|| a.name.cmp(&b.name))
    });
}

fn truncate(s: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(s) <= width {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + cw > width.saturating_sub(1) {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

fn pad(s: &str, width: usize) -> String {
    let mut out = truncate(s, width);
    let used = UnicodeWidthStr::width(out.as_str());
    out.push_str(&" ".repeat(width.saturating_sub(used)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, name: &str, group: IbufferGroup, kind: ContentKind) -> IbufferItem {
        IbufferItem {
            key: IbufferKey::Content(ContentId::from_u64(id)),
            name: name.to_string(),
            kind,
            info: String::new(),
            modified: false,
            visible: false,
            current: false,
            recent: u64::MAX - id,
            size: 0,
            group,
        }
    }

    #[test]
    fn filter_matches_name_info_and_kind() {
        let items = vec![
            item(1, "zsh", IbufferGroup::Terminals, ContentKind::Terminal),
            item(2, "文件树", IbufferGroup::Panels, ContentKind::Panel),
        ];
        let mut ib = Ibuffer::new(items, IbufferState::default());
        assert_eq!(ib.visible_items().len(), 2);
        ib.state.filter = "zsh".into();
        assert_eq!(ib.visible_items().len(), 1);
        ib.state.filter = "panel".into();
        assert_eq!(ib.visible_items().len(), 1);
        ib.state.filter = "nope".into();
        assert!(ib.visible_items().is_empty());
    }

    #[test]
    fn sort_by_name_within_groups() {
        let items = vec![
            item(2, "b", IbufferGroup::Terminals, ContentKind::Terminal),
            item(1, "a", IbufferGroup::Terminals, ContentKind::Terminal),
            item(3, "panel", IbufferGroup::Panels, ContentKind::Panel),
        ];
        let ib = Ibuffer::new(
            items,
            IbufferState {
                sort: IbufferSort::Name,
                ..Default::default()
            },
        );
        let names: Vec<_> = ib
            .visible_items()
            .into_iter()
            .map(|index| ib.items[index].name.as_str())
            .collect();
        assert_eq!(names, vec!["a", "b", "panel"]);
    }

    #[test]
    fn template_state_and_footer_are_picker_metadata() {
        use helix_js::picker_template::{PickerRowKind, PickerTemplateKind};

        let hidden_term = item(1, "zsh", IbufferGroup::Terminals, ContentKind::Terminal);
        let mut visible_term = item(2, "logs", IbufferGroup::Terminals, ContentKind::Terminal);
        visible_term.visible = true;
        visible_term.current = true;
        let buf = IbufferItem {
            key: IbufferKey::Buffer(DocumentId::default()),
            name: "main.rs".into(),
            kind: ContentKind::Buffer,
            info: "src/main.rs".into(),
            modified: true,
            visible: true,
            current: false,
            recent: 0,
            size: 1,
            group: IbufferGroup::Buffers,
        };
        let mut ib = Ibuffer::new(
            vec![hidden_term, visible_term, buf],
            IbufferState::default(),
        );
        ib.state
            .marks
            .insert(IbufferKey::Content(ContentId::from_u64(1)));
        let rows = ib.rows();
        let state = ib.template_state(&rows, 10);
        assert_eq!(state.kind, PickerTemplateKind::Ibuffer);
        assert_eq!(state.title, "ibuffer");
        assert_eq!(state.columns, vec!["Name", "Kind", "Path / Title"]);
        assert_eq!(
            state.footer_left,
            "1 buffers · 1 hidden · 1 visible · 1 marked"
        );
        assert_eq!(state.rows[0], vec!["▼ Buffers (1)"]);
        assert_eq!(state.rows_meta[0].kind, PickerRowKind::Group);
        assert_eq!(state.rows[1], vec!["main.rs", "buffer", "src/main.rs"]);
        assert!(state.rows_meta[1].modified);
        assert!(state.rows_meta.iter().any(|meta| meta.selected));
        assert!(state.hints.iter().any(|hint| hint.keys == "Enter"));
    }

    #[test]
    fn collapsed_group_hides_items_but_keeps_header() {
        let items = vec![
            item(1, "zsh", IbufferGroup::Terminals, ContentKind::Terminal),
            item(2, "panel", IbufferGroup::Panels, ContentKind::Panel),
        ];
        let mut state = IbufferState::default();
        state.collapsed.insert(IbufferGroup::Terminals);
        let ib = Ibuffer::new(items, state);
        let rows = ib.rows();
        assert!(matches!(rows[0], Row::Header(IbufferGroup::Terminals, 1)));
        let visible = ib.visible_items();
        assert_eq!(visible.len(), 1);
        assert_eq!(ib.items[visible[0]].name, "panel");
    }
}
