//! 同 pane 多终端宿主：普通终端（`:term` / `open_terminal` 非 `embed`）共享一个布局叶子，
//! 由 `TerminalHost` 只渲染/路由活动终端，其余终端保留引擎状态与 pty 在后台运行。

use crate::compositor::{Component, Context, Event, EventResult};
use crate::ui::displayable::{CloseOutcome, CloseReason, ContentCaps, ContentKind, Displayable};
use crate::ui::plugin_terminal::PluginTerminal;
use helix_view::graphics::Rect;
use tui::buffer::Buffer as Surface;

pub struct TerminalHost {
    terminals: Vec<PluginTerminal>,
    /// 当前显示的终端 view_id。
    active: Option<u64>,
}

impl Default for TerminalHost {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalHost {
    pub fn new() -> Self {
        Self {
            terminals: Vec::new(),
            active: None,
        }
    }

    /// 挂入终端并设为当前显示；同 view_id 重挂会替换旧组件（Drop 回收旧 pty）。
    pub(crate) fn attach_terminal(&mut self, terminal: PluginTerminal) {
        let view_id = terminal.view_id();
        if let Some(slot) = self
            .terminals
            .iter_mut()
            .find(|terminal| terminal.view_id() == view_id)
        {
            *slot = terminal;
        } else {
            self.terminals.push(terminal);
        }
        self.active = Some(view_id);
        if let Some(active) = self.active_terminal_mut() {
            active.reset_render_state();
        }
    }

    pub(crate) fn terminal_mut(&mut self, view_id: u64) -> Option<&mut PluginTerminal> {
        self.terminals
            .iter_mut()
            .find(|terminal| terminal.view_id() == view_id)
    }

    pub(crate) fn active_terminal_mut(&mut self) -> Option<&mut PluginTerminal> {
        let active = self.active?;
        self.terminal_mut(active)
    }

    pub(crate) fn active_terminal(&self) -> Option<&PluginTerminal> {
        let active = self.active?;
        self.terminals
            .iter()
            .find(|terminal| terminal.view_id() == active)
    }

    pub fn active_view_id(&self) -> Option<u64> {
        self.active
    }

    pub fn terminals(&self) -> &[PluginTerminal] {
        &self.terminals
    }

    pub(crate) fn has_terminal(&self, view_id: u64) -> bool {
        self.terminals
            .iter()
            .any(|terminal| terminal.view_id() == view_id)
    }

    /// 切换/显示终端。host 本身就是终端 pane，`visible = false` 不隐藏整个 pane，
    /// 由布局层 `C-w x` 承担隐藏语义；因此这里只把 `true` 视为切换 active。
    pub(crate) fn show_terminal(&mut self, view_id: u64, visible: bool) -> bool {
        if !self.has_terminal(view_id) {
            return false;
        }
        if visible && self.active != Some(view_id) {
            self.active = Some(view_id);
            if let Some(active) = self.active_terminal_mut() {
                active.reset_render_state();
            }
        }
        true
    }

    pub(crate) fn terminal_visible_for(&self, view_id: u64) -> bool {
        self.active == Some(view_id)
    }

    /// 摘掉一个子终端；调用方负责 drop（会 kill pty）。若摘掉的是活动终端，
    /// 优先选同位置邻居，否则回退最后一个。
    pub(crate) fn detach_terminal(&mut self, view_id: u64) -> Option<PluginTerminal> {
        let pos = self
            .terminals
            .iter()
            .position(|terminal| terminal.view_id() == view_id)?;
        let terminal = self.terminals.remove(pos);
        if self.active == Some(view_id) {
            let next_pos = pos.min(self.terminals.len().saturating_sub(1));
            self.active = self
                .terminals
                .get(next_pos)
                .map(|terminal| terminal.view_id());
            if let Some(active) = self.active_terminal_mut() {
                active.reset_render_state();
            }
        }
        Some(terminal)
    }

    pub(crate) fn mark_terminal_exited(&mut self, pty_id: u64, code: i32) {
        for terminal in &mut self.terminals {
            if terminal.pty_id() == pty_id {
                terminal.set_exit_code(code);
            }
        }
    }

    pub(crate) fn clear_terminal_reuse_key(&mut self, reuse_key: &str) -> bool {
        let mut cleared = false;
        for terminal in &mut self.terminals {
            if terminal.reuse_key() == Some(reuse_key) {
                terminal.clear_reuse_key();
                cleared = true;
            }
        }
        cleared
    }

    pub(crate) fn reset_render_state(&mut self) {
        for terminal in &mut self.terminals {
            terminal.reset_render_state();
        }
    }
}

impl Displayable for TerminalHost {
    fn kind(&self) -> ContentKind {
        ContentKind::Terminal
    }

    fn title(&self) -> std::borrow::Cow<'_, str> {
        match self.active_terminal() {
            Some(terminal) => Displayable::title(terminal),
            None => std::borrow::Cow::Borrowed(""),
        }
    }

    fn capabilities(&self) -> ContentCaps {
        match self.active_terminal() {
            Some(terminal) => Displayable::capabilities(terminal),
            None => ContentCaps::SCROLLABLE | ContentCaps::CLOSABLE,
        }
    }

    fn owner(&self) -> Option<String> {
        self.active_terminal().and_then(Displayable::owner)
    }

    fn on_focus(&mut self, cx: &mut Context) {
        if let Some(terminal) = self.active_terminal_mut() {
            Displayable::on_focus(terminal, cx);
        }
    }

    fn on_blur(&mut self, cx: &mut Context) {
        if let Some(terminal) = self.active_terminal_mut() {
            Displayable::on_blur(terminal, cx);
        }
    }

    fn close(&mut self, _reason: CloseReason) -> CloseOutcome {
        CloseOutcome::Destroy
    }
}

impl Component for TerminalHost {
    fn as_displayable(&self) -> Option<&dyn Displayable> {
        Some(self)
    }

    fn as_displayable_mut(&mut self) -> Option<&mut dyn Displayable> {
        Some(self)
    }

    fn is_input_layer(&self) -> bool {
        false
    }

    fn handle_event(&mut self, event: &Event, cx: &mut Context) -> EventResult {
        match self.active_terminal_mut() {
            Some(terminal) => terminal.handle_event(event, cx),
            None => EventResult::Ignored(None),
        }
    }

    fn handle_event_in(&mut self, event: &Event, area: Rect, cx: &mut Context) -> EventResult {
        match self.active_terminal_mut() {
            Some(terminal) => terminal.handle_event_in(event, area, cx),
            None => EventResult::Ignored(None),
        }
    }

    fn handle_esc(
        &mut self,
        key: &helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> Option<EventResult> {
        self.active_terminal_mut()?.handle_esc(key, cx)
    }

    fn handle_tab(
        &mut self,
        key: &helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> Option<EventResult> {
        self.active_terminal_mut()?.handle_tab(key, cx)
    }

    fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
        self.active_terminal()
            .map(|terminal| terminal.esc_behavior())
            .unwrap_or_default()
    }

    fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
        self.active_terminal()
            .map(|terminal| terminal.tab_behavior())
            .unwrap_or_default()
    }

    fn key_scope(&self) -> Option<String> {
        self.active_terminal()
            .and_then(|terminal| terminal.key_scope())
    }

    fn keep_pane_mode(&self) -> bool {
        self.active_terminal()
            .is_some_and(|terminal| terminal.keep_pane_mode())
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        if let Some(terminal) = self.active_terminal_mut() {
            terminal.render(area, surface, cx);
        }
    }

    fn cursor(
        &self,
        area: Rect,
        editor: &helix_view::Editor,
    ) -> (
        Option<helix_core::Position>,
        helix_view::graphics::CursorKind,
    ) {
        match self.active_terminal() {
            Some(terminal) => terminal.cursor(area, editor),
            None => (None, helix_view::graphics::CursorKind::Hidden),
        }
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        self.active_terminal_mut()?.required_size(viewport)
    }

    fn initial_scroll(&mut self, area: Rect) -> Option<usize> {
        self.active_terminal_mut()?.initial_scroll(area)
    }

    fn should_update(&self) -> bool {
        self.active_terminal()
            .map(|terminal| terminal.should_update())
            .unwrap_or(true)
    }

    fn id(&self) -> Option<&'static str> {
        self.active_terminal()?.id()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attach_show_switch_and_detach_keeps_neighbor_active() {
        let mut host = TerminalHost::new();
        host.attach_terminal(PluginTerminal::new(11, 100, 10));
        host.attach_terminal(PluginTerminal::new(12, 101, 10));

        assert_eq!(host.terminals().len(), 2);
        assert_eq!(host.active_view_id(), Some(12));
        assert!(host.terminal_visible_for(12));
        assert!(!host.terminal_visible_for(11));

        assert!(host.show_terminal(11, true));
        assert_eq!(host.active_view_id(), Some(11));
        assert!(host.terminal_mut(12).is_some(), "后台终端仍保留");

        assert!(host.show_terminal(11, false));
        assert_eq!(
            host.active_view_id(),
            Some(11),
            "host 不因 show(false) 清空 pane"
        );

        let detached = host.detach_terminal(11).expect("active child detached");
        assert_eq!(detached.view_id(), 11);
        assert_eq!(host.active_view_id(), Some(12), "摘掉活动子终端后选邻居");
        assert!(!host.has_terminal(11));

        assert!(host.detach_terminal(12).is_some());
        assert_eq!(host.active_view_id(), None);
    }

    #[test]
    fn displayable_title_reflects_active_terminal() {
        let mut first = PluginTerminal::new(21, 200, 10);
        first.feed("\x1b]0;FIRST-TITLE\x1b\\");
        let mut second = PluginTerminal::new(22, 201, 10);
        second.feed("\x1b]0;SECOND-TITLE\x1b\\");

        let mut host = TerminalHost::new();
        host.attach_terminal(first);
        host.attach_terminal(second);
        assert_eq!(Displayable::title(&host), "SECOND-TITLE");
        assert_eq!(Displayable::kind(&host), ContentKind::Terminal);

        assert!(host.show_terminal(21, true));
        assert_eq!(Displayable::title(&host), "FIRST-TITLE");
    }
}
