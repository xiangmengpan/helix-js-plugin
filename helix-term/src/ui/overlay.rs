use helix_core::Position;
use helix_view::{
    graphics::{CursorKind, Rect},
    Editor,
};
use tui::buffer::Buffer;

use crate::compositor::{Component, Context, Event, EventResult};

/// Contains a component placed in the center of the parent component
pub struct Overlay<T> {
    /// Child component
    pub content: T,
    /// Function to compute the size and position of the child component
    pub calc_child_size: Box<dyn Fn(Rect) -> Rect>,
}

/// 裁掉底部状态栏，把剩余区域交给组件自己决定尺寸/位置。
pub fn overlaid<T>(content: T) -> Overlay<T> {
    Overlay {
        content,
        // 尺寸由具体组件自己决定（picker 现在自己算 80% × 70% 居中浮层）；
        // 这一层只负责裁掉底部状态栏，避免浮层压住它。
        calc_child_size: Box::new(|rect: Rect| rect.clip_bottom(2)),
    }
}

impl<T: Component + 'static> Component for Overlay<T> {
    fn render(&mut self, area: Rect, frame: &mut Buffer, ctx: &mut Context) {
        let dimensions = (self.calc_child_size)(area);
        self.content.render(dimensions, frame, ctx)
    }

    fn render_overlay(
        &mut self,
        area: Rect,
        frame: &mut Buffer,
        ctx: &mut Context,
    ) -> Option<helix_view::scene::OverlayFrame> {
        let dimensions = (self.calc_child_size)(area);
        self.content.render_overlay(dimensions, frame, ctx).or(Some(
            helix_view::scene::OverlayFrame {
                outer: dimensions,
                inner: dimensions,
            },
        ))
    }

    fn required_size(&mut self, (width, height): (u16, u16)) -> Option<(u16, u16)> {
        let area = Rect {
            x: 0,
            y: 0,
            width,
            height,
        };
        let dimensions = (self.calc_child_size)(area);
        let viewport = (dimensions.width, dimensions.height);
        let _ = self.content.required_size(viewport)?;
        Some((width, height))
    }

    fn handle_event(&mut self, event: &Event, ctx: &mut Context) -> EventResult {
        self.content.handle_event(event, ctx)
    }

    fn handle_event_in(&mut self, event: &Event, area: Rect, ctx: &mut Context) -> EventResult {
        let dimensions = (self.calc_child_size)(area);
        self.content.handle_event_in(event, dimensions, ctx)
    }

    fn handle_event_overlay(
        &mut self,
        event: &Event,
        area: Rect,
        frame: Option<helix_view::scene::OverlayFrame>,
        ctx: &mut Context,
    ) -> EventResult {
        let dimensions = (self.calc_child_size)(area);
        self.content
            .handle_event_overlay(event, dimensions, frame, ctx)
    }

    fn cursor(&self, area: Rect, ctx: &Editor) -> (Option<Position>, CursorKind) {
        let dimensions = (self.calc_child_size)(area);
        self.content.cursor(dimensions, ctx)
    }

    fn id(&self) -> Option<&'static str> {
        self.content.id()
    }

    fn key_scope(&self) -> Option<String> {
        self.content.key_scope()
    }

    fn keep_pane_mode(&self) -> bool {
        self.content.keep_pane_mode()
    }

    fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
        self.content.esc_behavior()
    }

    fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
        self.content.tab_behavior()
    }

    fn is_input_layer(&self) -> bool {
        self.content.is_input_layer()
    }

    fn is_bottom_ui(&self) -> bool {
        self.content.is_bottom_ui()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct PolicyProbe;

    impl Component for PolicyProbe {
        fn render(&mut self, _area: Rect, _frame: &mut Buffer, _ctx: &mut Context) {}
        fn key_scope(&self) -> Option<String> {
            Some("probe".into())
        }
        fn keep_pane_mode(&self) -> bool {
            true
        }
        fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
            helix_view::scene::EscBehavior::Pass
        }
        fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
            helix_view::scene::TabBehavior::FocusNext
        }
    }

    #[test]
    fn overlay_delegates_scene_metadata_to_content() {
        let overlay = overlaid(PolicyProbe);
        assert_eq!(overlay.key_scope().as_deref(), Some("probe"));
        assert!(overlay.keep_pane_mode());
        assert_eq!(overlay.esc_behavior(), helix_view::scene::EscBehavior::Pass);
        assert_eq!(
            overlay.tab_behavior(),
            helix_view::scene::TabBehavior::FocusNext
        );
    }
}
