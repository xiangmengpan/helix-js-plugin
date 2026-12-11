//! 内容占位组件：`restore_hidden_content` 在新建 pane 时先放一个空占位，
//! 随后立即 `replace_content` 成真实内容。

use helix_view::graphics::Rect;
use tui::buffer::Buffer as Surface;

use crate::compositor::{Component, Context, Event, EventResult};

pub(crate) struct ContentPlaceholder;

impl Component for ContentPlaceholder {
    fn handle_event(&mut self, _event: &Event, _cx: &mut Context) -> EventResult {
        EventResult::Ignored(None)
    }

    fn render(&mut self, _area: Rect, _surface: &mut Surface, _cx: &mut Context) {}

    fn type_name(&self) -> &'static str {
        "ContentPlaceholder"
    }
}
