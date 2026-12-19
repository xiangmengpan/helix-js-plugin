use std::borrow::Cow;

use helix_view::{graphics::Rect, Editor};
use tui::{
    buffer::Buffer as Surface,
    widgets::{Block, Widget as _},
};

use crate::compositor::{Component, Context, Event, EventResult};

use super::{menu::Item, Menu, PromptEvent, Text};

const BLOCK: Block<'static> = Block::bordered();

pub struct Select<T: Item> {
    message: Text,
    options: Menu<T>,
}

impl<T: Item> Select<T> {
    pub fn new<M, I, F>(message: M, options: I, data: T::Data, callback: F) -> Self
    where
        M: Into<Cow<'static, str>>,
        I: IntoIterator<Item = T>,
        F: Fn(&mut Editor, &T, PromptEvent) + 'static,
    {
        let message = tui::text::Text::from(message.into()).into();
        let options: Vec<_> = options.into_iter().collect();
        assert!(!options.is_empty());
        let mut menu = Menu::new(options, data, move |editor, option, event| {
            // Options are non-empty (asserted above) and an option is selected by default,
            // so `option` must be Some here.
            let option = &option.unwrap();
            callback(editor, option, event)
        })
        .auto_close(true);
        // Select the first option by default.
        menu.move_down();

        Self {
            message,
            options: menu,
        }
    }

    pub(crate) fn with_measure_cache(mut self, cache: super::menu::MenuMeasureCache) -> Self {
        self.options.set_measure_cache(cache);
        self
    }

    /// 由消息区与菜单 `required_size` 派生实际渲染区域；不缓存布局结果。
    fn areas(&mut self, area: Rect) -> (Rect, Rect, Rect, Rect) {
        // +---------------------+
        // | message             |
        // +---------------------+
        //   options menu
        //
        //

        // Limit the text width to 80% of the screen or 80 columns, whichever is
        // smaller.
        let max_width = 80.min(((area.width as u32) * 80u32 / 100) as u16);
        let (message_width, message_height) =
            super::text::required_size(&self.message.contents, max_width);
        let (_, menu_height) = self
            .options
            .required_size((max_width, area.height))
            .unwrap();
        // + 2 for borders and another + 2 for horizontal padding
        let width = message_width + 4;
        let height = message_height + 2 + menu_height;
        let popup_area = Rect {
            x: (area.width / 2) - width / 2,
            y: (area.height / 2) - height / 2,
            width,
            height,
        };

        let message_box = popup_area.with_height(message_height + 2);
        // Add horizontal padding so the message isn't too close to the border.
        let message_area = BLOCK.inner(message_box).clip_left(1).clip_right(1);
        let menu_area = popup_area.clip_top(message_height + 2);
        (popup_area, message_box, message_area, menu_area)
    }

    fn render_areas(
        &mut self,
        message_box: Rect,
        message_area: Rect,
        menu_area: Rect,
        surface: &mut Surface,
        cx: &mut Context,
    ) {
        // Message
        let background = cx.editor.theme.get("ui.background");
        let text = cx.editor.theme.get("ui.text");
        surface.clear_with(message_box, background.patch(text));
        BLOCK.render(message_box, surface);
        self.message.render(message_area, surface, cx);

        // Options menu
        self.options.render(menu_area, surface, cx);
    }
}

impl<T: Item> Component for Select<T> {
    fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
        self.options.esc_behavior()
    }

    fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
        self.options.tab_behavior()
    }

    fn handle_event(&mut self, event: &Event, cx: &mut Context) -> EventResult {
        self.options.handle_event(event, cx)
    }

    fn handle_event_overlay(
        &mut self,
        event: &Event,
        area: Rect,
        frame: Option<helix_view::scene::OverlayFrame>,
        cx: &mut Context,
    ) -> EventResult {
        let menu_area = match frame {
            Some(frame) => frame.inner,
            None => self.areas(area).3,
        };
        self.options.handle_event_in(event, menu_area, cx)
    }

    fn handle_event_in(&mut self, event: &Event, area: Rect, cx: &mut Context) -> EventResult {
        self.handle_event_overlay(event, area, None, cx)
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        let (message_width, message_height) = self.message.required_size(viewport).unwrap();
        let (menu_width, menu_height) = self.options.required_size(viewport).unwrap();
        Some((
            menu_width.max(message_width + 2),
            message_height + menu_height + 2,
        ))
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        let (_, message_box, message_area, menu_area) = self.areas(area);
        self.render_areas(message_box, message_area, menu_area, surface, cx);
    }

    fn render_overlay(
        &mut self,
        area: Rect,
        surface: &mut Surface,
        cx: &mut Context,
    ) -> Option<helix_view::scene::OverlayFrame> {
        let (outer, message_box, message_area, menu_area) = self.areas(area);
        self.render_areas(message_box, message_area, menu_area, surface, cx);
        Some(helix_view::scene::OverlayFrame {
            outer,
            inner: menu_area,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tui::widgets::{Cell, Row};

    struct Dummy(&'static str);

    impl Item for Dummy {
        type Data = ();

        fn format(
            &mut self,
            _data: &Self::Data,
            _host_state: Option<&helix_js::host::HostState>,
        ) -> Row<'static> {
            Row::new(vec![Cell::from(self.0)])
        }
    }

    #[test]
    fn areas_returns_centered_popup_as_outer_frame() {
        let mut select: Select<Dummy> =
            Select::new("hi", [Dummy("abcd"), Dummy("ef")], (), |_, _, _| {});
        let viewport = Rect::new(0, 0, 80, 24);
        let (outer, message_box, message_area, menu_area) = select.areas(viewport);
        let max_width = 80.min(((viewport.width as u32) * 80 / 100) as u16);
        let (message_width, message_height) =
            crate::ui::text::required_size(&select.message.contents, max_width);
        let (_, menu_height) = select
            .options
            .required_size((max_width, viewport.height))
            .unwrap();
        let width = message_width + 4;
        let height = message_height + 2 + menu_height;
        assert_eq!(
            outer,
            Rect {
                x: viewport.width / 2 - width / 2,
                y: viewport.height / 2 - height / 2,
                width,
                height,
            }
        );
        assert_eq!(message_box, outer.with_height(message_height + 2));
        assert_eq!(
            message_area,
            BLOCK.inner(message_box).clip_left(1).clip_right(1)
        );
        assert_eq!(menu_area, outer.clip_top(message_height + 2));
    }

    #[test]
    fn scene_metadata_delegates_to_menu() {
        let select: Select<Dummy> =
            Select::new("hi", [Dummy("abcd"), Dummy("ef")], (), |_, _, _| {});
        assert_eq!(select.esc_behavior(), helix_view::scene::EscBehavior::Close);
        assert_eq!(
            select.tab_behavior(),
            helix_view::scene::TabBehavior::Consume
        );
    }
}
