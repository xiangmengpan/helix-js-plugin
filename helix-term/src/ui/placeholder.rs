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

/// 固定 DAP `terminal` 槽位的占位组件。
///
/// `:debug-layout full` 在尚无 `runInTerminal` 终端时先占住底部唯一槽位；
/// 下一次 `runInTerminal` 通过 `reuse_key = "dap"` 在同一个 leaf 内替换成
/// `PluginTerminal`，保留 leaf id/比例/焦点。detach 清掉 key 后不再被视为 DAP 槽位。
pub(crate) struct DebugTerminalSlot {
    reuse_key: Option<String>,
    title: String,
}

impl DebugTerminalSlot {
    pub(crate) fn dap() -> Self {
        Self {
            reuse_key: Some("dap".to_string()),
            title: "DAP terminal".to_string(),
        }
    }

    pub(crate) fn reuse_key(&self) -> Option<&str> {
        self.reuse_key.as_deref()
    }

    pub(crate) fn clear_reuse_key(&mut self) {
        self.reuse_key = None;
    }
}

impl Component for DebugTerminalSlot {
    fn handle_event(&mut self, _event: &Event, _cx: &mut Context) -> EventResult {
        EventResult::Ignored(None)
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        surface.set_style(area, cx.editor.theme.get("ui.background"));
        let style = cx.editor.theme.get("ui.text.inactive");
        let y = area.y + area.height / 2;
        let x = area.x + 2;
        if area.height > 0 && area.width > 2 {
            surface.set_stringn(
                x,
                y,
                &self.title,
                area.width.saturating_sub(2) as usize,
                style,
            );
        }
    }

    fn type_name(&self) -> &'static str {
        "DebugTerminalSlot"
    }
}
