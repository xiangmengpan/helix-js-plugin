use crate::{
    commands::Open,
    compositor::{Callback, Component, Context, Event, EventResult},
    ctrl, key,
};
use tui::{
    buffer::Buffer as Surface,
    widgets::{Block, Widget},
};

use helix_core::Position;
use helix_view::{
    graphics::{Margin, Rect},
    input::{KeyEvent, MouseEvent, MouseEventKind},
    keyboard::{KeyCode, KeyModifiers},
    Editor,
};

const MIN_HEIGHT: u16 = 6;
const MAX_HEIGHT: u16 = 26;
const MAX_WIDTH: u16 = 120;

struct RenderInfo {
    area: Rect,
    child_height: u16,
    render_borders: bool,
    is_menu: bool,
}

/// 弹窗在屏幕上的布局方式。
/// Anchor = 既有锚点式(参照光标/position,按内容自适应尺寸);
/// Float = 居中浮层:无视 cursor/内容尺寸,按视口算固定矩形。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum PopupLayout {
    #[default]
    Anchor,
    Float {
        /// 视口百分比尺寸(78 → 视口宽 78%);两轴成对由 JS 侧保证
        width_pct: Option<u16>,
        height_pct: Option<u16>,
        /// 固定 px 尺寸(pct 优先)
        width_px: Option<u16>,
        height_px: Option<u16>,
    },
    /// 贴底浮层：横跨/居中到视口底部，预留 statusline 一行。
    /// 与 Float 的区别只在 y 坐标和缺省尺寸；不进入 LayoutTree。
    Bottom {
        width_pct: Option<u16>,
        height_pct: Option<u16>,
        width_px: Option<u16>,
        height_px: Option<u16>,
    },
}

// TODO: share logic with Menu, it's essentially Popup(render_fn), but render fn needs to return
// a width/height hint. maybe Popup(Box<Component>)

pub struct Popup<T: Component> {
    contents: T,
    position: Option<Position>,
    position_bias: Open,
    /// 绝对滚动行（内容坐标）。resize/内容变化时只在 render 里 clamp，
    /// 不再用“半页计数 × 页高”重算（那会被布局预渲染的巨大视口重置）。
    scroll: usize,
    /// 是否已经应用过内容的 `initial_scroll`（只应用第一帧）。
    scroll_initialized: bool,
    auto_close: bool,
    ignore_escape_key: bool,
    id: &'static str,
    has_scrollbar: bool,
    layout: PopupLayout,
    /// 内容未消费的按键直接放行给下层（不执行 Esc 关闭 / PageUp/Down 滚动兜底）。
    /// 底部浮层分页用：所有非翻页键由内容先 close_popup，再交给编辑器。
    delegate_unhandled: bool,
    /// 打开该层时保留 `Pane` 平级模式（which-key 的底部提示层用；默认 false）。
    keep_pane_mode: bool,
    /// floating 布局时用内容的 required_size 计算可滚动高度（默认 false；
    /// 只有 Markdown 预览这类“固定视口 + 长内容”的浮层需要）。
    scrollable: bool,
}

impl<T: Component> Popup<T> {
    pub fn new(id: &'static str, contents: T) -> Self {
        Self {
            contents,
            position: None,
            position_bias: Open::Below,
            scroll: 0,
            scroll_initialized: false,
            auto_close: false,
            ignore_escape_key: false,
            id,
            has_scrollbar: true,
            layout: PopupLayout::Anchor,
            delegate_unhandled: false,
            keep_pane_mode: false,
            scrollable: false,
        }
    }

    /// 居中浮层模式:跳过锚点/内容自适应,按视口算固定居中矩形。
    /// 每维分辨率:width_pct/height_pct(视口百分比,优先)→ width_px/height_px(固定 px,
    /// 超视口钳到视口)→ 缺省 80%(约定:center 且无任何尺寸 = 80%×80%)。
    /// 边框在矩形内绘制(沿用 Anchor 的 border 绘制路径),不改变外框尺寸。
    pub fn floating(
        mut self,
        width: Option<u16>,
        height: Option<u16>,
        pct: Option<(u16, u16)>,
    ) -> Self {
        self.layout = PopupLayout::Float {
            width_pct: pct.map(|(w, _)| w),
            height_pct: pct.map(|(_, h)| h),
            width_px: width,
            height_px: height,
        };
        self
    }

    /// 贴底浮层：width 缺省整宽，height 缺省视口 30%；预留最后一行给 statusline。
    pub fn bottom(
        mut self,
        width: Option<u16>,
        height: Option<u16>,
        pct: Option<(u16, u16)>,
    ) -> Self {
        self.layout = PopupLayout::Bottom {
            width_pct: pct.map(|(w, _)| w),
            height_pct: pct.map(|(_, h)| h),
            width_px: width,
            height_px: height,
        };
        self
    }

    /// 内容未消费的按键直接放行（不执行 Esc 关闭 / PageUp/Down 滚动兜底）。
    /// 底部浮层分页用：非翻页键由插件自己 `close_popup`，然后继续交给编辑器。
    pub fn delegate_unhandled(mut self, delegate: bool) -> Self {
        self.delegate_unhandled = delegate;
        self
    }

    /// 打开该层时不退出 `Pane` 平级模式（which-key 的非模态提示层）。
    pub fn keep_pane_mode(mut self, keep: bool) -> Self {
        self.keep_pane_mode = keep;
        self
    }

    /// Set the anchor position next to which the popup should be drawn.
    ///
    /// Note that this is not the position of the top-left corner of the rendered popup itself,
    /// but rather the screen-space position of the information to which the popup refers.
    pub fn position(mut self, pos: Option<Position>) -> Self {
        self.position = pos;
        self
    }

    pub fn get_position(&self) -> Option<Position> {
        self.position
    }

    /// Set the popup to prefer to render above or below the anchor position.
    ///
    /// This preference will be ignored if the viewport doesn't have enough space in the
    /// chosen direction.
    pub fn position_bias(mut self, bias: Open) -> Self {
        self.position_bias = bias;
        self
    }

    pub fn auto_close(mut self, auto_close: bool) -> Self {
        self.auto_close = auto_close;
        self
    }

    /// Ignores an escape keypress event, letting the outer layer
    /// (usually the editor) handle it. This is useful for popups
    /// in insert mode like completion and signature help where
    /// the popup is closed on the mode change from insert to normal
    /// which is done with the escape key. Otherwise the popup consumes
    /// the escape key event and closes it, and an additional escape
    /// would be required to exit insert mode.
    pub fn ignore_escape_key(mut self, ignore: bool) -> Self {
        self.ignore_escape_key = ignore;
        self
    }

    /// Toggles the Popup's scrollbar.
    /// Consider disabling the scrollbar in case the child
    /// already has its own.
    pub fn with_scrollbar(mut self, enable_scrollbar: bool) -> Self {
        self.has_scrollbar = enable_scrollbar;
        self
    }

    /// floating 浮层：用内容 required_size 的高度计算外层滚动范围。
    /// 默认 false（child_height = 视口高度，不产生滚动）。
    pub fn scrollable(mut self, yes: bool) -> Self {
        self.scrollable = yes;
        self
    }

    pub fn contents(&self) -> &T {
        &self.contents
    }

    pub fn contents_mut(&mut self) -> &mut T {
        &mut self.contents
    }

    pub fn area(&mut self, viewport: Rect, editor: &Editor) -> Rect {
        self.render_info(viewport, editor).area
    }

    fn render_info(&mut self, viewport: Rect, editor: &Editor) -> RenderInfo {
        self.render_info_with(viewport, editor, false)
    }

    /// Mouse hit-testing must use the last rendered anchor position; layout
    /// focus changes triggered by the same mouse event can move the live cursor.
    fn render_info_frozen(&mut self, viewport: Rect, editor: &Editor) -> RenderInfo {
        self.render_info_with(viewport, editor, true)
    }

    fn render_info_with(
        &mut self,
        viewport: Rect,
        editor: &Editor,
        frozen_anchor: bool,
    ) -> RenderInfo {
        match self.layout {
            PopupLayout::Anchor => self.render_info_anchor(viewport, editor, frozen_anchor),
            PopupLayout::Float {
                width_pct,
                height_pct,
                width_px,
                height_px,
            } => {
                self.render_info_float(viewport, editor, width_pct, height_pct, width_px, height_px)
            }
            PopupLayout::Bottom {
                width_pct,
                height_pct,
                width_px,
                height_px,
            } => self
                .render_info_bottom(viewport, editor, width_pct, height_pct, width_px, height_px),
        }
    }

    fn render_info_bottom(
        &mut self,
        viewport: Rect,
        editor: &Editor,
        width_pct: Option<u16>,
        height_pct: Option<u16>,
        width_px: Option<u16>,
        height_px: Option<u16>,
    ) -> RenderInfo {
        let dim = |pct: Option<u16>, px: Option<u16>, total: u16, default_pct: u16| -> u16 {
            match (pct, px) {
                (Some(p), _) => ((total as u32 * p as u32) / 100).min(total as u32) as u16,
                (None, Some(x)) => x.min(total),
                (None, None) => ((total as u32 * default_pct as u32) / 100).max(1) as u16,
            }
        };
        // 底部浮层缺省整宽；高度缺省 30%（which-key 会显式给高度）
        let total_w = dim(width_pct, width_px, viewport.width, 100);
        let total_h = dim(height_pct, height_px, viewport.height, 30);
        let render_borders = editor.popup_border() && total_w > 3 && total_h > 3;
        let border = u16::from(render_borders);
        let inner_h = total_h.saturating_sub(border * 2);
        // 留最后一行给 statusline；y 不足时 saturating。
        let area = Rect::new(
            viewport.width.saturating_sub(total_w) / 2,
            viewport.height.saturating_sub(total_h.saturating_add(1)),
            total_w,
            total_h,
        );
        RenderInfo {
            area,
            child_height: inner_h,
            render_borders,
            is_menu: false,
        }
    }

    /// 居中浮层几何:不读 cursor、不查内容 required_size,按视口算固定居中矩形。
    /// 每维:viewport*pct/100 → px(钳到视口)→ 缺省 80%;边框在框内,外框不变。
    fn render_info_float(
        &mut self,
        viewport: Rect,
        editor: &Editor,
        width_pct: Option<u16>,
        height_pct: Option<u16>,
        width_px: Option<u16>,
        height_px: Option<u16>,
    ) -> RenderInfo {
        let dim = |pct: Option<u16>, px: Option<u16>, total: u16| -> u16 {
            match (pct, px) {
                // 百分比:视口比例,整数除截断(120*78/100=93)
                (Some(p), _) => ((total as u32 * p as u32) / 100).min(total as u32) as u16,
                // 固定 px:超视口钳到视口
                (None, Some(x)) => x.min(total),
                // 约定:center 且该轴无尺寸 → 视口 80%(0 视口防御)
                (None, None) => (total as u32 * 80 / 100).max(1) as u16,
            }
        };
        let total_w = dim(width_pct, width_px, viewport.width);
        let total_h = dim(height_pct, height_px, viewport.height);
        // 边框沿用 Anchor 判定(popup_border 配置);太小不画;画在框内不占外框
        let render_borders = editor.popup_border() && total_w > 3 && total_h > 3;
        let border = u16::from(render_borders);
        let inner_w = total_w.saturating_sub(border * 2);
        let inner_h = total_h.saturating_sub(border * 2);
        let child_height = if self.scrollable {
            self.contents
                .required_size((inner_w, inner_h))
                .map(|(_, h)| h)
                .unwrap_or(inner_h)
        } else {
            inner_h
        };
        // 居中:x=(vw-w)/2(不足时 saturating 防下溢)
        let area = Rect::new(
            viewport.width.saturating_sub(total_w) / 2,
            viewport.height.saturating_sub(total_h) / 2,
            total_w,
            total_h,
        );
        RenderInfo {
            area,
            // 内容区 = 框去边框;scrollable 时 child_height 取内容高度供外层滚动。
            child_height,
            render_borders,
            is_menu: false,
        }
    }

    fn render_info_anchor(
        &mut self,
        viewport: Rect,
        editor: &Editor,
        frozen_anchor: bool,
    ) -> RenderInfo {
        let position = if frozen_anchor {
            self.position
                .unwrap_or_else(|| editor.cursor().0.unwrap_or_default())
        } else {
            let current = editor.cursor().0.unwrap_or_default();
            if let Some(old_position) = self
                .position
                .filter(|old_position| old_position.row == current.row)
            {
                old_position
            } else {
                self.position = Some(current);
                current
            }
        };

        let is_menu = self
            .contents
            .type_name()
            .starts_with("helix_term::ui::menu::Menu");

        let mut render_borders = if is_menu {
            editor.menu_border()
        } else {
            editor.popup_border()
        };

        // -- make sure frame doesn't stick out of bounds
        let mut rel_x = position.col as u16;
        let mut rel_y = position.row as u16;

        // if there's a orientation preference, use that
        // if we're on the top part of the screen, do below
        // if we're on the bottom part, do above
        let can_put_below = viewport.height > rel_y + MIN_HEIGHT;
        let can_put_above = rel_y.checked_sub(MIN_HEIGHT).is_some();
        let final_pos = match self.position_bias {
            Open::Below => match can_put_below {
                true => Open::Below,
                false => Open::Above,
            },
            Open::Above => match can_put_above {
                true => Open::Above,
                false => Open::Below,
            },
        };

        // compute maximum space available for child
        let mut max_height = match final_pos {
            Open::Above => rel_y,
            Open::Below => viewport.height.saturating_sub(1 + rel_y),
        };
        max_height = max_height.min(MAX_HEIGHT);
        let mut max_width = viewport.width.saturating_sub(2).min(MAX_WIDTH);
        render_borders = render_borders && max_height > 3 && max_width > 3;
        if render_borders {
            max_width -= 2;
            max_height -= 2;
        }

        // compute required child size and reclamp
        let (mut width, child_height) = self
            .contents
            .required_size((max_width, max_height))
            .expect("Component needs required_size implemented in order to be embedded in a popup");

        width = width.min(MAX_WIDTH);
        let height = if render_borders {
            (child_height + 2).min(MAX_HEIGHT)
        } else {
            child_height.min(MAX_HEIGHT)
        };
        if render_borders {
            width += 2;
        }
        if viewport.width <= rel_x + width + 2 {
            rel_x = viewport.width.saturating_sub(width + 2);
            width = viewport.width.saturating_sub(rel_x + 2)
        }

        let area = match final_pos {
            Open::Above => {
                rel_y = rel_y.saturating_sub(height);
                Rect::new(rel_x, rel_y, width, position.row as u16 - rel_y)
            }
            Open::Below => {
                rel_y += 1;
                let y_max = viewport.bottom().min(height + rel_y);
                Rect::new(rel_x, rel_y, width, y_max - rel_y)
            }
        };
        RenderInfo {
            area,
            child_height,
            render_borders,
            is_menu,
        }
    }

    fn handle_mouse_event(
        &mut self,
        event: &Event,
        viewport: Rect,
        frame: Option<helix_view::scene::OverlayFrame>,
        cx: &mut Context,
    ) -> EventResult {
        let Event::Mouse(MouseEvent {
            kind,
            column: x,
            row: y,
            ..
        }) = event
        else {
            return EventResult::Ignored(None);
        };
        let (kind, x, y) = (*kind, *x, *y);
        if self.auto_close && matches!(kind, MouseEventKind::Down(_)) {
            let close_fn: Callback = Box::new(|compositor, _| {
                // remove the layer
                compositor.remove(self.id.as_ref());
            });

            return EventResult::Consumed(Some(close_fn));
        }

        let explicit_frame = frame.is_some();
        let frame = frame.unwrap_or_else(|| self.frozen_frame(viewport, cx.editor));
        let area = frame.outer;
        let mouse_is_within_popup =
            x >= area.left() && x < area.right() && y >= area.top() && y < area.bottom();
        if !mouse_is_within_popup {
            return EventResult::Ignored(None);
        }

        let scrollable = (self.has_scrollbar || self.scrollable)
            && matches!(kind, MouseEventKind::ScrollDown | MouseEventKind::ScrollUp);
        if scrollable {
            let page = if explicit_frame || self.scroll_initialized {
                (frame.inner.height as usize / 2).max(1)
            } else {
                1
            };
            match kind {
                MouseEventKind::ScrollDown => {
                    self.scroll = self.scroll.saturating_add(page);
                    return EventResult::Consumed(None);
                }
                MouseEventKind::ScrollUp => {
                    self.scroll = self.scroll.saturating_sub(page);
                    return EventResult::Consumed(None);
                }
                _ => {}
            }
        }

        self.contents.handle_event_in(event, frame.inner, cx)
    }

    fn render_with_info(
        &mut self,
        RenderInfo {
            area,
            child_height,
            render_borders,
            is_menu,
        }: RenderInfo,
        surface: &mut Surface,
        cx: &mut Context,
    ) {
        // clear area
        let background = if is_menu {
            // TODO: consistently style menu
            cx.editor
                .theme
                .try_get("ui.menu")
                .unwrap_or_else(|| cx.editor.theme.get("ui.text"))
        } else {
            cx.editor.theme.get("ui.popup")
        };
        surface.clear_with(area, background);

        let mut inner = area;
        if render_borders {
            inner = area.inner(Margin::all(1));
            Widget::render(Block::bordered(), area, surface);
        }
        let border = usize::from(render_borders);

        if !self.scroll_initialized {
            if let Some(initial) = self.contents.initial_scroll(inner) {
                self.scroll = initial;
            }
            self.scroll_initialized = true;
        }

        let max_offset = child_height.saturating_sub(inner.height) as usize;
        let scroll = self.scroll.min(max_offset);
        self.scroll = scroll;
        cx.scroll = Some(scroll);
        self.contents.render(inner, surface, cx);

        // render scrollbar if contents do not fit
        if self.has_scrollbar {
            let win_height = inner.height as usize;
            let len = child_height as usize;
            let fits = len <= win_height;
            let scroll_style = cx.editor.theme.get("ui.menu.scroll");

            if !fits {
                let scroll_height = win_height.pow(2).div_ceil(len).min(win_height);
                let scroll_line = (win_height - scroll_height) * scroll
                    / std::cmp::max(1, len.saturating_sub(win_height));

                let mut cell;
                for i in 0..win_height {
                    cell =
                        &mut surface[(inner.right() - 1 + border as u16, inner.top() + i as u16)];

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
}

impl<T: Component> Popup<T> {
    /// 缺渲染帧时按当前视口冻结锚点重算一次内区几何（事件兜底，与鼠标路径一致）。
    fn frozen_frame(&mut self, viewport: Rect, editor: &Editor) -> helix_view::scene::OverlayFrame {
        let info = self.render_info_frozen(viewport, editor);
        let inner = if info.render_borders {
            info.area.inner(Margin::all(1))
        } else {
            info.area
        };
        helix_view::scene::OverlayFrame {
            outer: info.area,
            inner,
        }
    }

    /// 把键事件按已渲染内区转发给内容组件（由外层 overlay 帧提供几何）。
    fn forward_to_contents(
        &mut self,
        event: &Event,
        contents_area: Option<Rect>,
        cx: &mut Context,
    ) -> EventResult {
        match contents_area {
            Some(area) => self.contents.handle_event_in(event, area, cx),
            None => self.contents.handle_event(event, cx),
        }
    }

    fn handle_esc_with_geometry(
        &mut self,
        key: &KeyEvent,
        contents_area: Option<Rect>,
        cx: &mut Context,
    ) -> Option<EventResult> {
        if key.code != KeyCode::Esc || key.modifiers != KeyModifiers::NONE {
            return None;
        }
        if self.ignore_escape_key {
            return Some(EventResult::Ignored(None));
        }
        let close_fn: Callback = Box::new(|compositor, _| {
            // remove the layer
            compositor.remove(self.id.as_ref());
        });
        let event = Event::Key(*key);
        match self.forward_to_contents(&event, contents_area, cx) {
            EventResult::Ignored(fn_once) => {
                if self.delegate_unhandled {
                    return Some(EventResult::Ignored(fn_once));
                }
                let _ = self.forward_to_contents(&event, contents_area, cx);
                Some(EventResult::Consumed(Some(close_fn)))
            }
            ev => Some(ev),
        }
    }

    fn handle_event_geometry(
        &mut self,
        event: &Event,
        contents_area: Option<Rect>,
        page_step: Option<usize>,
        cx: &mut Context,
    ) -> EventResult {
        let key = match event {
            Event::Key(event) => *event,
            Event::Mouse(_) => return EventResult::Ignored(None),
            Event::Resize(_, _) => {
                // TODO: calculate inner area, call component's handle_event with that area
                return EventResult::Ignored(None);
            }
            _ => return EventResult::Ignored(None),
        };

        if let Some(result) = self.handle_esc_with_geometry(&key, contents_area, cx) {
            return result;
        }

        let close_fn: Callback = Box::new(|compositor, _| {
            // remove the layer
            compositor.remove(self.id.as_ref());
        });

        // Code completion handles arrows and page up/down itself,
        // but code lens does not. First check whether content knows
        // about the key event. When not, check the default keys.
        match self.forward_to_contents(event, contents_area, cx) {
            EventResult::Ignored(fn_once) => {
                // 底部浮层分页（which-key）：内容已按自己的语义处理/关闭，
                // 未消费的键必须原样交给编辑器 —— 尤其 Esc，外层若吞掉它，
                // keymap 的 pending 前缀不会被取消（`g` `Esc` `l` 仍会执行 `gl`）。
                if self.delegate_unhandled {
                    return EventResult::Ignored(fn_once);
                }
                match key {
                    // ctrl-c aborts the completion and closes the menu
                    ctrl!('c') => {
                        let _ = self.forward_to_contents(event, contents_area, cx);
                        EventResult::Consumed(Some(close_fn))
                    }
                    key!(PageDown) | ctrl!('d') => {
                        let page = page_step.unwrap_or(1).max(1);
                        self.scroll = self.scroll.saturating_add(page);
                        EventResult::Consumed(None)
                    }
                    key!(PageUp) | ctrl!('u') => {
                        let page = page_step.unwrap_or(1).max(1);
                        self.scroll = self.scroll.saturating_sub(page);
                        EventResult::Consumed(None)
                    }
                    key!(Down) if self.scrollable => {
                        self.scroll = self.scroll.saturating_add(1);
                        EventResult::Consumed(None)
                    }
                    key!(Up) if self.scrollable => {
                        self.scroll = self.scroll.saturating_sub(1);
                        EventResult::Consumed(None)
                    }
                    ctrl!('e') if self.scrollable => {
                        self.scroll = self.scroll.saturating_add(1);
                        EventResult::Consumed(None)
                    }
                    ctrl!('y') if self.scrollable => {
                        self.scroll = self.scroll.saturating_sub(1);
                        EventResult::Consumed(None)
                    }
                    KeyEvent {
                        code: KeyCode::Char('j'),
                        modifiers: KeyModifiers::NONE,
                    } if self.scrollable => {
                        self.scroll = self.scroll.saturating_add(1);
                        EventResult::Consumed(None)
                    }
                    KeyEvent {
                        code: KeyCode::Char('k'),
                        modifiers: KeyModifiers::NONE,
                    } if self.scrollable => {
                        self.scroll = self.scroll.saturating_sub(1);
                        EventResult::Consumed(None)
                    }
                    key!(Home)
                    | KeyEvent {
                        code: KeyCode::Char('g'),
                        modifiers: KeyModifiers::NONE,
                    } if self.scrollable => {
                        self.scroll = 0;
                        EventResult::Consumed(None)
                    }
                    key!(End)
                    | KeyEvent {
                        code: KeyCode::Char('G'),
                        modifiers: KeyModifiers::NONE,
                    } if self.scrollable => {
                        self.scroll = usize::MAX;
                        EventResult::Consumed(None)
                    }
                    _ => {
                        // for some events, we want to process them but send ignore, specifically all input except
                        // tab/enter/ctrl-k or whatever will confirm the selection/ ctrl-n/ctrl-p for scroll.

                        if self.auto_close {
                            EventResult::Ignored(Some(close_fn))
                        } else {
                            EventResult::Ignored(fn_once)
                        }
                    }
                }
            }
            ev => ev,
        }
    }
}

impl<T: Component> Component for Popup<T> {
    fn handle_esc(&mut self, key: &KeyEvent, cx: &mut Context) -> Option<EventResult> {
        self.handle_esc_with_geometry(key, None, cx)
    }

    fn keep_pane_mode(&self) -> bool {
        self.keep_pane_mode
    }

    fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
        if self.ignore_escape_key {
            return helix_view::scene::EscBehavior::Pass;
        }
        if self.delegate_unhandled {
            // 未消费键交给内容：内容忽略时透传，内容声明其他语义则沿用；
            // JS 弹窗 onKey 运行期动态决定（close/handled/ignore），静态元数据
            // 只能近似，统一焦点分发接入时需补运行期动作。
            return match self.contents.esc_behavior() {
                helix_view::scene::EscBehavior::Default | helix_view::scene::EscBehavior::Pass => {
                    helix_view::scene::EscBehavior::Pass
                }
                behavior => behavior,
            };
        }
        helix_view::scene::EscBehavior::Close
    }

    fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
        self.contents.tab_behavior()
    }

    fn is_input_layer(&self) -> bool {
        self.contents.is_input_layer()
    }

    fn is_bottom_ui(&self) -> bool {
        self.contents.is_bottom_ui()
    }

    fn handle_event_overlay(
        &mut self,
        event: &Event,
        area: Rect,
        frame: Option<helix_view::scene::OverlayFrame>,
        cx: &mut Context,
    ) -> EventResult {
        if matches!(event, Event::Mouse(_)) {
            return self.handle_mouse_event(event, area, frame, cx);
        }
        let frame = match event {
            Event::Key(_) => Some(frame.unwrap_or_else(|| self.frozen_frame(area, cx.editor))),
            _ => frame,
        };
        let contents_area = frame.map(|frame| frame.inner);
        let page_step = contents_area.map(|inner| (inner.height as usize / 2).max(1));
        self.handle_event_geometry(event, contents_area, page_step, cx)
    }

    fn handle_event_in(&mut self, event: &Event, area: Rect, cx: &mut Context) -> EventResult {
        self.handle_event_overlay(event, area, None, cx)
    }

    fn handle_event(&mut self, event: &Event, cx: &mut Context) -> EventResult {
        self.handle_event_geometry(event, None, None, cx)
    }

    fn render(&mut self, viewport: Rect, surface: &mut Surface, cx: &mut Context) {
        let info = self.render_info(viewport, cx.editor);
        self.render_with_info(info, surface, cx);
    }

    fn render_overlay(
        &mut self,
        viewport: Rect,
        surface: &mut Surface,
        cx: &mut Context,
    ) -> Option<helix_view::scene::OverlayFrame> {
        let info = self.render_info(viewport, cx.editor);
        let inner = if info.render_borders {
            info.area.inner(Margin::all(1))
        } else {
            info.area
        };
        let frame = helix_view::scene::OverlayFrame {
            outer: info.area,
            inner,
        };
        self.render_with_info(info, surface, cx);
        Some(frame)
    }

    fn id(&self) -> Option<&'static str> {
        Some(self.id)
    }

    /// 向外层**转发内层内容**的键位作用域（B 阶段）。
    ///
    /// 为什么必须转发：JS 弹窗在层栈里是 `Popup<PluginPopup>` —— 只看外层的话
    /// `top_plugin_scope()` 永远是 `None`，徽标与 Esc 兜底都不会生效（实测踩过）。
    fn key_scope(&self) -> Option<String> {
        self.contents.key_scope()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_swap::{access::Map, ArcSwap};
    use helix_core::config::default_lang_loader;
    use helix_view::handlers::{completion::CompletionHandler, word_index};
    use helix_view::theme;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    /// 无内容桩组件:浮层几何只算外框/居中,不触内容渲染
    struct Noop;
    impl Component for Noop {
        fn render(&mut self, _area: Rect, _surface: &mut Surface, _cx: &mut Context) {}
    }

    #[derive(Default)]
    struct MouseProbe {
        area: Option<Rect>,
    }
    impl Component for MouseProbe {
        fn render(&mut self, _area: Rect, _surface: &mut Surface, _cx: &mut Context) {}
        fn required_size(&mut self, _viewport: (u16, u16)) -> Option<(u16, u16)> {
            Some((3, 1))
        }
        fn handle_event_in(&mut self, event: &Event, area: Rect, _cx: &mut Context) -> EventResult {
            if matches!(event, Event::Mouse(_)) {
                self.area = Some(area);
                EventResult::Consumed(None)
            } else {
                EventResult::Ignored(None)
            }
        }
    }

    /// 测试 Editor:仿 helix-view editor.rs tests::test_editor——channel 直建 Handlers
    /// (只 spawn word_index),不注册任何 hook。cursor 空树 → None,anchor 分支不受影响。
    fn test_editor(popup_border: helix_view::editor::PopupBorderConfig) -> Editor {
        let theme_loader = Arc::new(theme::Loader::new(&[]));
        let syn_loader = Arc::new(ArcSwap::from_pointee(default_lang_loader()));
        let cfg = helix_view::editor::Config {
            popup_border,
            ..Default::default()
        };
        let config = Arc::new(ArcSwap::from_pointee(cfg));
        let (completions_tx, _) = mpsc::channel(32);
        let (signature_hints, _) = mpsc::channel(32);
        let (auto_save, _) = mpsc::channel(32);
        let (document_colors, _) = mpsc::channel(32);
        let (document_links, _) = mpsc::channel(32);
        let (pull_diagnostics, _) = mpsc::channel(32);
        let (pull_all_documents_diagnostics, _) = mpsc::channel(32);
        let (code_action_hint, _) = mpsc::channel(32);
        let handlers = helix_view::handlers::Handlers {
            completions: CompletionHandler::new(completions_tx),
            signature_hints,
            auto_save,
            document_colors,
            document_links,
            word_index: word_index::Handler::spawn(),
            pull_diagnostics,
            pull_all_documents_diagnostics,
            code_action_hint,
        };
        Editor::new(
            theme_loader,
            syn_loader,
            Arc::new(Map::new(config, |c: &helix_view::editor::Config| c)),
            handlers,
            helix_loader::workspace_trust::WorkspaceTrust::fully_trusted(),
        )
    }

    fn float_popup(w: Option<u16>, h: Option<u16>, pct: Option<(u16, u16)>) -> Popup<Noop> {
        Popup::new("test-layer", Noop).floating(w, h, pct)
    }

    fn bottom_popup(w: Option<u16>, h: Option<u16>, pct: Option<(u16, u16)>) -> Popup<Noop> {
        Popup::new("test-layer", Noop).bottom(w, h, pct)
    }

    /// 浮层 78%×75% 在 120×40 视口 → 居中矩形:
    /// 宽 = 120*78/100 = 93(整数除),高 = 40*75/100 = 30;x = (120-93)/2 = 13,y = (40-30)/2 = 5
    #[tokio::test(flavor = "multi_thread")]
    async fn float_pct_area_centered_and_proportional() {
        let editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let mut p = float_popup(None, None, Some((78, 75)));
        let viewport = Rect::new(0, 0, 120, 40);
        assert_eq!(p.area(viewport, &editor), Rect::new(13, 5, 93, 30));
    }

    /// center 且无任何尺寸 → 约定 80%×80%:120*80/100=96,40*80/100=32;x=(120-96)/2=12,y=4
    #[tokio::test(flavor = "multi_thread")]
    async fn float_no_sizes_defaults_80pct() {
        let editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let mut p = float_popup(None, None, None);
        let viewport = Rect::new(0, 0, 120, 40);
        assert_eq!(p.area(viewport, &editor), Rect::new(12, 4, 96, 32));
    }

    /// px 尺寸超视口 → 钳到视口(0,0 满屏);单轴 px + 另一轴缺省 → 缺省轴 80%
    #[tokio::test(flavor = "multi_thread")]
    async fn float_px_clamps_and_defaults_missing_axis() {
        let editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let viewport = Rect::new(0, 0, 120, 40);
        let mut p = float_popup(Some(300), Some(200), None);
        assert_eq!(p.area(viewport, &editor), Rect::new(0, 0, 120, 40));
        let mut p = float_popup(Some(30), None, None);
        assert_eq!(p.area(viewport, &editor), Rect::new(45, 4, 30, 32));
    }

    /// 底部浮层：x 居中、y 贴底并预留 statusline 一行。
    #[tokio::test(flavor = "multi_thread")]
    async fn bottom_popup_sits_above_statusline() {
        let editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let mut p = bottom_popup(Some(80), Some(10), None);
        let viewport = Rect::new(0, 0, 120, 40);
        assert_eq!(p.area(viewport, &editor), Rect::new(20, 29, 80, 10));

        // 无尺寸：整宽 + 视口 30% 高；40*30/100=12，y=40-12-1=27
        let mut p = bottom_popup(None, None, None);
        assert_eq!(p.area(viewport, &editor), Rect::new(0, 27, 120, 12));
    }

    /// 边框在浮层框内绘制(不改变外框):popup_border=All 时外框仍与无边框一致
    #[tokio::test(flavor = "multi_thread")]
    async fn float_borders_stay_inside_box() {
        let editor = test_editor(helix_view::editor::PopupBorderConfig::All);
        let mut p = float_popup(None, None, Some((78, 75)));
        let viewport = Rect::new(0, 0, 120, 40);
        assert_eq!(p.area(viewport, &editor), Rect::new(13, 5, 93, 30));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mouse_scroll_uses_passed_viewport_geometry() {
        let mut editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let viewport = Rect::new(0, 0, 120, 40);
        let mut p = float_popup(None, None, None);
        let area = p.area(viewport, &editor);
        let mouse = |kind, column, row| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        };
        let mut jobs = crate::job::Jobs::new();
        let mut cx = Context {
            editor: &mut editor,
            scroll: None,
            jobs: &mut jobs,
            js: None,
        };

        let inside = p.handle_event_in(
            &Event::Mouse(mouse(MouseEventKind::ScrollDown, area.x + 1, area.y + 1)),
            viewport,
            &mut cx,
        );
        assert!(matches!(inside, EventResult::Consumed(None)));
        assert_eq!(p.scroll, 1);

        let outside = p.handle_event_in(
            &Event::Mouse(mouse(MouseEventKind::ScrollDown, 0, 0)),
            viewport,
            &mut cx,
        );
        assert!(matches!(outside, EventResult::Ignored(None)));
        assert_eq!(p.scroll, 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mouse_geometry_keeps_last_rendered_anchor_position() {
        let editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let viewport = Rect::new(0, 0, 120, 40);
        let mut p = Popup::new("anchor", crate::ui::Text::new("abc".into()))
            .position(Some(Position::new(5, 10)));
        let frozen = p.render_info_frozen(viewport, &editor);
        assert_eq!(frozen.area, Rect::new(10, 6, 3, 1));
        assert_eq!(p.get_position(), Some(Position::new(5, 10)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn mouse_event_in_forwards_frozen_inner_area() {
        let mut editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let viewport = Rect::new(0, 0, 120, 40);
        let mut p = Popup::new("probe", MouseProbe::default()).position(Some(Position::new(5, 10)));
        let event = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(helix_view::input::MouseButton::Left),
            column: 11,
            row: 6,
            modifiers: KeyModifiers::empty(),
        });
        let mut jobs = crate::job::Jobs::new();
        let mut cx = Context {
            editor: &mut editor,
            scroll: None,
            jobs: &mut jobs,
            js: None,
        };
        let result = p.handle_event_in(&event, viewport, &mut cx);
        assert!(matches!(result, EventResult::Consumed(None)));
        assert_eq!(p.contents().area, Some(Rect::new(10, 6, 3, 1)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn overlay_mouse_uses_stored_frame_instead_of_live_layout() {
        let mut editor = test_editor(helix_view::editor::PopupBorderConfig::All);
        let viewport = Rect::new(0, 0, 120, 40);
        let mut p = Popup::new("probe", MouseProbe::default()).floating(Some(30), Some(10), None);
        let frame = helix_view::scene::OverlayFrame {
            outer: Rect::new(20, 10, 30, 10),
            inner: Rect::new(21, 11, 28, 8),
        };
        let event = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(helix_view::input::MouseButton::Left),
            column: 22,
            row: 12,
            modifiers: KeyModifiers::empty(),
        });
        let mut jobs = crate::job::Jobs::new();
        let mut cx = Context {
            editor: &mut editor,
            scroll: None,
            jobs: &mut jobs,
            js: None,
        };
        let result = p.handle_event_overlay(&event, viewport, Some(frame), &mut cx);
        assert!(matches!(result, EventResult::Consumed(None)));
        assert_eq!(p.contents().area, Some(frame.inner));
    }

    #[derive(Default)]
    struct KeyProbe {
        area: Option<Rect>,
    }
    impl Component for KeyProbe {
        fn render(&mut self, _area: Rect, _surface: &mut Surface, _cx: &mut Context) {}
        fn handle_event(&mut self, _event: &Event, _cx: &mut Context) -> EventResult {
            EventResult::Ignored(None)
        }
        fn handle_event_in(
            &mut self,
            _event: &Event,
            area: Rect,
            _cx: &mut Context,
        ) -> EventResult {
            self.area = Some(area);
            EventResult::Consumed(None)
        }
    }

    struct MetadataProbe;

    impl Component for MetadataProbe {
        fn render(&mut self, _area: Rect, _surface: &mut Surface, _cx: &mut Context) {}
        fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
            helix_view::scene::EscBehavior::Close
        }
        fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
            helix_view::scene::TabBehavior::FocusNext
        }
    }

    #[test]
    fn popup_metadata_delegates_tab_and_respects_esc_flags() {
        let popup = Popup::new("meta", MetadataProbe);
        assert_eq!(
            popup.tab_behavior(),
            helix_view::scene::TabBehavior::FocusNext
        );
        assert_eq!(popup.esc_behavior(), helix_view::scene::EscBehavior::Close);

        let delegated = popup.delegate_unhandled(true);
        assert_eq!(
            delegated.esc_behavior(),
            helix_view::scene::EscBehavior::Close
        );

        let ignored = Popup::new("meta", MetadataProbe).ignore_escape_key(true);
        assert_eq!(ignored.esc_behavior(), helix_view::scene::EscBehavior::Pass);

        let pass_content = Popup::new("meta", KeyProbe::default()).delegate_unhandled(true);
        assert_eq!(
            pass_content.esc_behavior(),
            helix_view::scene::EscBehavior::Pass
        );
    }

    struct ModifierProbe {
        esc_modifiers: Option<KeyModifiers>,
        tab_modifiers: Option<KeyModifiers>,
    }

    impl Component for ModifierProbe {
        fn render(&mut self, _area: Rect, _surface: &mut Surface, _cx: &mut Context) {}
        fn handle_esc(&mut self, key: &KeyEvent, _cx: &mut Context) -> Option<EventResult> {
            self.esc_modifiers = Some(key.modifiers);
            Some(EventResult::Consumed(None))
        }
        fn handle_tab(&mut self, key: &KeyEvent, _cx: &mut Context) -> Option<EventResult> {
            self.tab_modifiers = Some(key.modifiers);
            Some(EventResult::Consumed(None))
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dispatch_scene_focus_key_passes_exact_modifiers() {
        let mut editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let mut probe = ModifierProbe {
            esc_modifiers: None,
            tab_modifiers: None,
        };
        let mut jobs = crate::job::Jobs::new();
        let mut cx = Context {
            editor: &mut editor,
            scroll: None,
            jobs: &mut jobs,
            js: None,
        };
        let esc = Event::Key(KeyEvent {
            code: KeyCode::Esc,
            modifiers: KeyModifiers::CONTROL,
        });
        assert!(matches!(
            crate::compositor::dispatch_scene_focus_key(&mut probe, &esc, &mut cx),
            Some(EventResult::Consumed(None))
        ));
        assert_eq!(probe.esc_modifiers, Some(KeyModifiers::CONTROL));

        let tab = Event::Key(KeyEvent {
            code: KeyCode::Tab,
            modifiers: KeyModifiers::SHIFT,
        });
        assert!(matches!(
            crate::compositor::dispatch_scene_focus_key(&mut probe, &tab, &mut cx),
            Some(EventResult::Consumed(None))
        ));
        assert_eq!(probe.tab_modifiers, Some(KeyModifiers::SHIFT));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn popup_handle_esc_respects_ignore_delegate_and_modifiers() {
        let mut editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let mut jobs = crate::job::Jobs::new();
        let mut cx = Context {
            editor: &mut editor,
            scroll: None,
            jobs: &mut jobs,
            js: None,
        };
        let esc = KeyEvent {
            code: KeyCode::Esc,
            modifiers: KeyModifiers::NONE,
        };

        let mut ignored = Popup::new("esc", Noop).ignore_escape_key(true);
        assert!(matches!(
            ignored.handle_esc(&esc, &mut cx),
            Some(EventResult::Ignored(None))
        ));

        let mut delegated = Popup::new("esc", Noop).delegate_unhandled(true);
        assert!(matches!(
            delegated.handle_esc(&esc, &mut cx),
            Some(EventResult::Ignored(None))
        ));

        let mut close = Popup::new("esc", Noop);
        assert!(matches!(
            close.handle_esc(&esc, &mut cx),
            Some(EventResult::Consumed(Some(_)))
        ));

        let ctrl_esc = KeyEvent {
            code: KeyCode::Esc,
            modifiers: KeyModifiers::CONTROL,
        };
        assert!(close.handle_esc(&ctrl_esc, &mut cx).is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn overlay_key_event_forwards_stored_frame_inner_area() {
        let mut editor = test_editor(helix_view::editor::PopupBorderConfig::All);
        let viewport = Rect::new(0, 0, 120, 40);
        let mut p = Popup::new("keys", KeyProbe::default()).floating(Some(30), Some(10), None);
        let frame = helix_view::scene::OverlayFrame {
            outer: Rect::new(20, 10, 30, 10),
            inner: Rect::new(21, 11, 28, 8),
        };
        let event = Event::Key(KeyEvent {
            code: KeyCode::PageDown,
            modifiers: KeyModifiers::NONE,
        });
        let mut jobs = crate::job::Jobs::new();
        let mut cx = Context {
            editor: &mut editor,
            scroll: None,
            jobs: &mut jobs,
            js: None,
        };
        let result = p.handle_event_overlay(&event, viewport, Some(frame), &mut cx);
        assert!(matches!(result, EventResult::Consumed(None)));
        assert_eq!(p.contents().area, Some(frame.inner));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn key_event_without_frame_uses_frozen_inner_area() {
        let mut editor = test_editor(helix_view::editor::PopupBorderConfig::All);
        let viewport = Rect::new(0, 0, 120, 40);
        let mut p = Popup::new("keys", KeyProbe::default()).floating(Some(30), Some(10), None);
        let event = Event::Key(KeyEvent {
            code: KeyCode::PageDown,
            modifiers: KeyModifiers::NONE,
        });
        let mut jobs = crate::job::Jobs::new();
        let mut cx = Context {
            editor: &mut editor,
            scroll: None,
            jobs: &mut jobs,
            js: None,
        };
        let expected = Rect::new(46, 16, 28, 8);
        let result = p.handle_event_overlay(&event, viewport, None, &mut cx);
        assert!(matches!(result, EventResult::Consumed(None)));
        assert_eq!(p.contents().area, Some(expected));

        p.contents_mut().area = None;
        let result = p.handle_event_in(&event, viewport, &mut cx);
        assert!(matches!(result, EventResult::Consumed(None)));
        assert_eq!(p.contents().area, Some(expected));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn page_keys_scroll_by_frame_half_height_with_fallback() {
        let mut editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let viewport = Rect::new(0, 0, 120, 40);
        let mut p = Popup::new("scroll", Noop).floating(Some(30), Some(10), None);
        let frame = helix_view::scene::OverlayFrame {
            outer: Rect::new(20, 10, 30, 10),
            inner: Rect::new(21, 11, 28, 8),
        };
        let event = Event::Key(KeyEvent {
            code: KeyCode::PageDown,
            modifiers: KeyModifiers::NONE,
        });
        let mut jobs = crate::job::Jobs::new();
        let mut cx = Context {
            editor: &mut editor,
            scroll: None,
            jobs: &mut jobs,
            js: None,
        };
        let result = p.handle_event_overlay(&event, viewport, Some(frame), &mut cx);
        assert!(matches!(result, EventResult::Consumed(None)));
        assert_eq!(p.scroll, 4);

        p.scroll = 0;
        let result = p.handle_event_in(&event, viewport, &mut cx);
        assert!(matches!(result, EventResult::Consumed(None)));
        assert_eq!(p.scroll, 5);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn session_layers_handle_is_attached_to_editor_session() {
        let mut editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let compositor = crate::compositor::Compositor::new(Rect::new(0, 0, 80, 24));
        compositor.bind_session_layers(&mut editor);
        assert!(
            crate::session_layers::attached(&editor).ptr_eq(&compositor.session_layers()),
            "editor session extension must hold the same overlay stack handle"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn auto_close_mouse_down_consumes_click() {
        let mut editor = test_editor(helix_view::editor::PopupBorderConfig::None);
        let viewport = Rect::new(0, 0, 120, 40);
        let mut p = Popup::new("auto", MouseProbe::default())
            .auto_close(true)
            .floating(Some(10), Some(5), None);
        let event = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(helix_view::input::MouseButton::Left),
            column: 0,
            row: 0,
            modifiers: KeyModifiers::empty(),
        });
        let mut jobs = crate::job::Jobs::new();
        let mut cx = Context {
            editor: &mut editor,
            scroll: None,
            jobs: &mut jobs,
            js: None,
        };
        let result = p.handle_event_overlay(&event, viewport, None, &mut cx);
        assert!(matches!(result, EventResult::Consumed(Some(_))));
        assert!(p.contents().area.is_none());
    }
}
