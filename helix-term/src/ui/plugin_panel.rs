use crate::compositor::{Component, Compositor, Context, Event, EventResult};
use crate::ui::displayable::{CloseOutcome, CloseReason, ContentCaps, ContentKind, Displayable};
use crate::ui::plugin_terminal::PluginTerminal;
use helix_js::{StyledLine, SurfaceKeyOutcome};
use helix_view::graphics::Rect;
use tui::buffer::Buffer as Surface;

use super::plugin_popup::key_to_plugin_key;

/// 侧边面板停靠边（与 open_panel 的 side 白名单对应；协议类型在 helix-js）
pub use helix_js::session_runtime::PaneSide as PanelSide;

/// JS 插件侧边面板层：内容由宿主缓存的 keyed `UiNode` 帧绘制，
/// 按键由 surface 输入回调处理（未注册时缺省全 Ignore——事件穿透给编辑器）。
pub struct PluginPanel {
    /// 共享骨架:焦点/可聚焦节点/行缓存/脏格 diff(见 `ui::js_surface`)
    surface: crate::ui::js_surface::JsSurface,
    side: PanelSide,
    /// 节点焦点路由开关（open_panel focusable;未启用零行为变化）
    focusable: bool,
    /// 绑定的键位作用域（B 阶段：徽标 / Esc 兜底）
    scope: Option<String>,
    /// 创建该面板的插件属主（用于隐藏内容描述符关联 provider）。
    owner: Option<String>,
    /// 嵌入的原生终端（`open_terminal({embed: panel_id})`）；多会话可并存。
    terminals: Vec<PluginTerminal>,
    /// 当前显示的终端 view_id；None = 没有或已全部关闭。
    terminal_active: Option<u64>,
    /// 终端是否占据面板正文；false 时 JS 正文照常显示，pty 继续在后台跑。
    terminal_visible: bool,
    /// Session host state used to notify JS on drop (close paths may bypass ui_op).
    host_state: Option<std::rc::Rc<helix_js::host::HostState>>,
}

impl PluginPanel {
    pub fn new(id: u64, side: PanelSide, focusable: bool) -> Self {
        Self {
            surface: crate::ui::js_surface::JsSurface::new(id),
            side,
            focusable,
            scope: None,
            owner: None,
            terminals: Vec::new(),
            terminal_active: None,
            terminal_visible: false,
            host_state: None,
        }
    }

    pub fn with_host_state(
        mut self,
        host_state: Option<std::rc::Rc<helix_js::host::HostState>>,
    ) -> Self {
        self.host_state = host_state;
        self
    }

    /// 把一个原生终端挂进本面板（不创建新布局叶子）。
    pub(crate) fn attach_terminal(&mut self, terminal: PluginTerminal) {
        let view_id = terminal.view_id();
        // 同 view_id 重挂：替换旧组件（Drop 会回收旧 pty）。
        if let Some(slot) = self.terminals.iter_mut().find(|t| t.view_id() == view_id) {
            *slot = terminal;
        } else {
            self.terminals.push(terminal);
        }
        self.terminal_active = Some(view_id);
        self.terminal_visible = true;
        // 终端会覆盖 JS 正文；切回 JS 时 diff 状态必须失效，否则“旧行没变”会把
        // 终端像素留在屏幕上。
        self.surface.reset_render_state();
    }

    /// 按 view_id 找嵌入终端（命中才返回）。
    pub(crate) fn terminal_mut(&mut self, view_id: u64) -> Option<&mut PluginTerminal> {
        self.terminals
            .iter_mut()
            .find(|terminal| terminal.view_id() == view_id)
    }

    /// 当前可见的嵌入终端；切到其它 tab 时返回 None。
    pub(crate) fn visible_terminal_mut(&mut self) -> Option<&mut PluginTerminal> {
        if !self.terminal_visible {
            return None;
        }
        let active = self.terminal_active?;
        self.terminal_mut(active)
    }

    pub(crate) fn has_terminal(&self, view_id: u64) -> bool {
        self.terminals
            .iter()
            .any(|terminal| terminal.view_id() == view_id)
    }

    /// 面板内嵌的全部原生终端（只读枚举，终端选择器用）。
    pub fn terminals(&self) -> &[PluginTerminal] {
        &self.terminals
    }

    /// 标记 pty_id 对应嵌入终端的退出状态。
    pub(crate) fn mark_terminal_exited(&mut self, pty_id: u64, code: i32) {
        for terminal in &mut self.terminals {
            if terminal.pty_id() == pty_id {
                terminal.set_exit_code(code);
            }
        }
    }

    /// 显示/隐藏嵌入终端。显示时把它设为当前终端；隐藏只影响当前终端。
    pub(crate) fn show_terminal(&mut self, view_id: u64, visible: bool) -> bool {
        if !self.has_terminal(view_id) {
            return false;
        }
        let changed = if visible {
            let changed = self.terminal_active != Some(view_id) || !self.terminal_visible;
            self.terminal_active = Some(view_id);
            self.terminal_visible = true;
            changed
        } else {
            let changed = self.terminal_active == Some(view_id) && self.terminal_visible;
            if self.terminal_active == Some(view_id) {
                self.terminal_visible = false;
            }
            changed
        };
        if changed {
            self.surface.reset_render_state();
        }
        true
    }

    /// 这个终端当前是否在面板正文显示。
    pub(crate) fn terminal_visible_for(&self, view_id: u64) -> bool {
        self.terminal_visible && self.terminal_active == Some(view_id)
    }

    /// 从面板摘掉嵌入终端；调用方负责 drop（会 kill pty）。
    pub(crate) fn detach_terminal(&mut self, view_id: u64) -> Option<PluginTerminal> {
        let pos = self
            .terminals
            .iter()
            .position(|terminal| terminal.view_id() == view_id)?;
        let terminal = self.terminals.remove(pos);
        if self.terminal_active == Some(view_id) {
            self.terminal_active = self.terminals.last().map(|t| t.view_id());
            self.terminal_visible = self.terminal_active.is_some() && self.terminal_visible;
        }
        self.surface.reset_render_state();
        Some(terminal)
    }

    /// 绑定键位作用域（`open_panel({scope})`，B 阶段：徽标 / Esc 兜底）
    pub fn with_scope(mut self, scope: Option<String>) -> Self {
        self.scope = scope;
        self
    }

    /// 绑定会话级 JS 表面渲染状态缓存（由 `Editor` 扩展槽持有）。
    pub(crate) fn with_session_cache(mut self, editor: &helix_view::Editor) -> Self {
        self.surface.rebind_session_cache(editor);
        self
    }

    /// 当前是否有可见的嵌入终端。
    pub(crate) fn has_visible_terminal(&self) -> bool {
        self.terminal_visible && self.terminal_active.is_some()
    }

    /// 标记插件属主：只影响内容持久化匹配，不改变面板行为。
    pub fn with_owner(mut self, owner: Option<String>) -> Self {
        self.owner = owner;
        self
    }

    /// 共享层差异:只有 `focusable` 面板才收集焦点、才做焦点失效重置(未启用 = 零行为变化)。
    fn opts(&self) -> crate::ui::js_surface::SurfaceOpts {
        crate::ui::js_surface::SurfaceOpts {
            collect_focusables: self.focusable,
            // 面板不自动抢焦点：面板的焦点是"进/出"语义（Tab 进、Esc 出），
            // 自动抢会把「面板开着但焦点在编辑器」这个常态打掉。
            auto_focus_first: false,
            reset_missing_focus: self.focusable,
            label: "panel",
        }
    }

    /// 清空脏格 diff 状态（测试向不同 surface 渲染时需要重置）
    pub fn reset_render_state(&mut self) {
        self.surface.reset_render_state();
        for terminal in &mut self.terminals {
            terminal.reset_render_state();
        }
    }

    /// 测试/诊断访问器：当前布局行数
    pub fn lines(&self) -> Vec<StyledLine> {
        self.surface.lines()
    }

    /// 面板实例 id（open_panel 分配的 u64，与 render 注册表共用）；
    /// compositor 用它区分并存的多面板层（remove_panel / 排布收集）。
    pub(crate) fn id(&self) -> u64 {
        self.surface.id
    }

    /// Apply a host-pushed keyed UI patch batch; proxy rendering skips JS.
    pub(crate) fn apply_ui_patch_batch(
        &mut self,
        batch: helix_protocol::UiPatchBatch,
    ) -> Result<(), String> {
        let opts = self.opts();
        self.surface.apply_patch_batch(batch, opts)
    }

    /// Route a key through the proxy surface when patch mode is active.
    pub(crate) fn route_ui_key(
        &mut self,
        key: &helix_view::input::KeyEvent,
    ) -> Option<crate::ui::ui_proxy::PatchInputRoute> {
        self.surface.route_patch_key(key)
    }

    /// 移动面板到另一侧（move_panel 请求；side 白名单在 JS 侧已校验）。
    /// compositor 每帧枚举面板重排，改后自动生效。
    pub(crate) fn set_side(&mut self, side: PanelSide) {
        self.side = side;
    }

    /// 面板在 JS 注册表丢失（reload/状态丢失的僵尸）：自动移除自愈，
    /// 否则渲染报错 + 按键穿透 → 面板无法关闭。
    fn zombie_selfheal(&self) -> EventResult {
        let id = self.surface.id;
        EventResult::Consumed(Some(Box::new(
            move |compositor: &mut Compositor, cx: &mut Context| {
                if let Some(st) = cx.session_state() {
                    helix_js::close_panel_state_in(&st, id);
                }
                // popup id ≠ leaf id：按 popup id 找面板 leaf 再移除（remove_panel 只清 layers）
                if let Some(leaf) = compositor
                    .layout_tree()
                    .find_leaf_id::<PluginPanel>(|p| p.id() == id)
                {
                    // rail 面板:取除 rail(remove 对 rail 免疫)
                    if !compositor.close_rail(leaf, cx.js.as_deref_mut()) {
                        compositor.remove_leaf(leaf, cx.js.as_deref_mut());
                    }
                }
                cx.editor.set_error(format!(
                    "面板 {id} 状态丢失，已自动关闭（:plugin-reload 后需重新打开）"
                ));
            },
        )))
    }
}

impl Displayable for PluginPanel {
    fn kind(&self) -> ContentKind {
        ContentKind::Panel
    }

    fn title(&self) -> std::borrow::Cow<'_, str> {
        std::borrow::Cow::Owned(format!("panel {}", self.surface.id))
    }

    fn capabilities(&self) -> ContentCaps {
        ContentCaps::CLOSABLE
    }

    fn owner(&self) -> Option<String> {
        self.owner.clone()
    }

    fn close(&mut self, _reason: CloseReason) -> CloseOutcome {
        CloseOutcome::Destroy
    }
}

impl PluginPanel {
    fn handle_event_with_area(
        &mut self,
        event: &Event,
        area: Option<Rect>,
        cx: &mut Context,
    ) -> EventResult {
        // 嵌入终端在前台时，所有输入先给 pty；终端 Normal 模式下的 Tab/S-Tab 回落到 JS。
        // Insert 模式的 Tab 必须直通 shell（补全），不能被 tab 切换抢走。
        let terminal_area = area;
        if let Some(terminal) = self.visible_terminal_mut() {
            let bubble = match event {
                Event::Key(key) => {
                    use helix_view::input::KeyCode;
                    matches!(key.code, KeyCode::Tab)
                        && cx.editor.mode() != helix_view::document::Mode::Insert
                }
                _ => false,
            };
            if !bubble {
                return match terminal_area {
                    Some(area) => terminal.handle_event_in(event, area, cx),
                    None => terminal.handle_event(event, cx),
                };
            }
        }
        // 鼠标：点击命中节点 → 焦点 + onPress；Moved/Drag → component-event。
        // 放在 insert 模式让路之前：点面板上的按钮/输入框不该被"正在打字"挡住。
        if let Event::Mouse(mouse) = event {
            let Some(area) = area else {
                return EventResult::Ignored(None);
            };
            let opts = self.opts();
            return self
                .surface
                .mouse(mouse, area, cx, opts)
                .unwrap_or(EventResult::Ignored(None));
        }
        // **编辑器在 insert 模式 ⇒ 非模态面板完全让路**（面板没有节点持焦点时）。
        //
        // 面板设计上就是"未映射键穿透给编辑器"（见 `helix.keymap.scope` 的 passthrough），
        // 而 insert 模式下每个键都是正文文本；此前面板仍会把 `Esc` 当成自己的 `esc` 动作
        // （filetree 声明了 `esc: "blur"`）吃掉 ⇒ 编辑器**停在 insert**，
        // 用户接着按 `i` 就真的把 "i" 插进文档 —— 表现为"光标漂移/莫名多出字符"。
        // 节点持焦点时（`el("input")` 等在编辑）仍由面板处理，那是输入框该收的键。
        let node_focused = self.focusable && self.surface.focus.is_some();
        if cx.editor.mode() == helix_view::document::Mode::Insert && !node_focused {
            return EventResult::Ignored(None);
        }
        // 粘贴：焦点在 input → 批量插入整段 + 一次 onChange；否则忽略（冒泡给编辑器正文粘贴）
        if let Event::Paste(contents) = event {
            if self.surface.is_proxy() {
                let Some(target) = self.surface.focus.clone() else {
                    return EventResult::Ignored(None);
                };
                return crate::ui::ui_proxy::proxy_paste_event_result(
                    self.surface.id,
                    target,
                    contents,
                    cx,
                );
            }
            return self
                .surface
                .paste(contents, cx, self.opts())
                .unwrap_or(EventResult::Ignored(None));
        }
        let Event::Key(key_event) = event else {
            return EventResult::Ignored(None);
        };
        if self.surface.is_proxy() {
            if let Some(result) = crate::compositor::dispatch_scene_focus_key(self, event, cx) {
                return result;
            }
            let route = self
                .surface
                .route_patch_key(key_event)
                .unwrap_or(crate::ui::ui_proxy::PatchInputRoute::Ignored);
            return match route {
                crate::ui::ui_proxy::PatchInputRoute::FocusChanged { .. } => {
                    helix_event::request_redraw();
                    EventResult::Consumed(None)
                }
                crate::ui::ui_proxy::PatchInputRoute::Input(event) => {
                    crate::ui::ui_proxy::proxy_key_event_result(
                        crate::ui::ui_proxy::PatchInputRoute::Input(event),
                        cx,
                    )
                }
                crate::ui::ui_proxy::PatchInputRoute::Ignored => EventResult::Ignored(None),
            };
        }
        let key = key_to_plugin_key(key_event);
        // 节点焦点路由（focusable 面板启用）：Tab 移动焦点；焦点在节点时按键直达；
        // Esc 取消焦点回 onKey；无焦点时走 onKey（现状）。未启用 → 走下方既有逻辑。
        if self.focusable && !self.surface.focusables.is_empty() {
            let Some(key) = &key else {
                return EventResult::Ignored(None);
            };
            if let Some(result) = crate::compositor::dispatch_scene_focus_key(self, event, cx) {
                return result;
            }
            if let Some(result) = self.surface.node_key(key, cx) {
                return result;
            }
        }
        // 无 onKey 的面板：缺省全 Ignore，不调 surface_key_dispatch（其缺省 Esc→Close 语义只适用于弹窗）。
        // 面板在 JS 注册表已丢失（reload/状态丢失的僵尸）：自动移除自愈
        // 活性检查必须问**同一个宿主**（`cx.js`）。走隐式解析时若当前没有 active host,
        // 解析会建一个空的新宿主 ⇒ 面板被判成僵尸（真实现象：按 `t` 时面板被自愈关掉）。
        let id = self.surface.id;
        let alive = match cx.session_state() {
            Some(st) => (
                helix_js::panel_has_onkey_in(&st, id),
                helix_js::popup_exists_in(&st, id),
            ),
            None => (false, true),
        };
        if !alive.0 {
            if !alive.1 {
                return self.zombie_selfheal();
            }
            return EventResult::Ignored(None);
        }
        let Some(key) = key else {
            return EventResult::Ignored(None);
        };
        // 构建当前文档快照（面板非模态，文档可编辑；每次按键重新序列化，同 PluginPopup）
        let ctx = crate::ui::js_surface::JsSurface::command_context(cx);
        let result = cx.js_dispatch_surface_key_in(self.surface.id, &key, &ctx);
        // 应用编辑/光标/消息（在 surface_key_dispatch 之后：onKey 入队的编辑在本次按键内同步应用）
        crate::ui::js_surface::JsSurface::drain_after_onkey(cx, self.opts());
        match result {
            Ok(SurfaceKeyOutcome::Close) => {
                let id = self.surface.id;
                // 先通知 JS（触发 onClose，echo 消息入队），再按实例 id 移除层，最后把
                // echo 消息刷成状态栏（与命令路径取消息的约定一致）。
                EventResult::Consumed(Some(Box::new(
                    move |compositor: &mut Compositor, cx: &mut Context| {
                        if let Some(st) = cx.session_state() {
                            let _ = helix_js::close_popup_in(&st, id);
                        }
                        compositor.close_panel_by_id(id, cx.js.as_deref_mut());
                        let msgs = cx
                            .session_state()
                            .map(|st| helix_js::take_messages_in(&st))
                            .unwrap_or_default();
                        if !msgs.is_empty() {
                            cx.editor.set_status(msgs.join(" "));
                        }
                    },
                )))
            }
            Ok(SurfaceKeyOutcome::Handled) => EventResult::Consumed(None),
            // 穿透给编辑器；Err 仅发生在 JS 侧异常时（popup 已不在 JS 注册表——热重载/状态
            // 丢失后的僵尸面板）：自动移除面板自愈，否则渲染报错 + 按键穿透无法关闭
            Ok(SurfaceKeyOutcome::Ignored) => {
                // `unmapped: "consume"` 的面板：JS 没处理的键默认吞掉，不落到编辑器。
                // 例外一：`passthrough`（`:`, `space`, `C-w` …）仍然放行。
                let Some(scope) = self.scope.as_deref() else {
                    return EventResult::Ignored(None);
                };
                let kid = helix_js::keymap_scope::KeyId {
                    name: helix_js::keymap_scope::KeyId::normalize_for(&key.name),
                    ctrl: key.ctrl,
                    alt: key.alt,
                    shift: key.shift,
                };
                let (pass, consume) = cx
                    .with_js(|host| {
                        let st = host.state();
                        (
                            helix_js::keymap_scope::is_passthrough(st, scope, &kid),
                            helix_js::keymap_scope::consumes_unmapped(st, scope),
                        )
                    })
                    .unwrap_or((false, false));
                if pass || !consume {
                    return EventResult::Ignored(None);
                }
                EventResult::Consumed(None)
            }
            // 这里原先一律当"僵尸面板"自愈 —— 但 `js_surface_key` 的 Err 也包含
            // **onKey 自己抛异常**（两层含义不同，混起来会把真错误报成"面板状态丢失"）。
            Err(err) => {
                let id = self.surface.id;
                let registered = cx
                    .session_state()
                    .is_some_and(|st| helix_js::popup_exists_in(&st, id));
                if !registered {
                    self.zombie_selfheal()
                } else {
                    // 面板还活着：把 JS 的真实报错显示出来，层留着（用户还能按 Esc 关）
                    cx.editor.set_error(format!("面板 {id} onKey 出错: {err}"));
                    EventResult::Consumed(None)
                }
            }
        }
    }
}

impl Component for PluginPanel {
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
        self.handle_event_with_area(event, None, cx)
    }

    fn handle_event_in(&mut self, event: &Event, area: Rect, cx: &mut Context) -> EventResult {
        self.handle_event_with_area(event, Some(area), cx)
    }

    fn handle_esc(
        &mut self,
        key_event: &helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> Option<EventResult> {
        if self.surface.is_proxy() {
            if self.surface.focus.is_some() {
                self.surface.release_focus();
                return Some(EventResult::Consumed(None));
            }
            return None;
        }
        if !self.focusable || self.surface.focusables.is_empty() {
            return None;
        }
        let key = key_to_plugin_key(key_event)?;
        if key.name != "Esc" {
            return None;
        }
        // 面板非模态：Esc 只退出节点焦点；无节点焦点时返回 None 走 onKey/scope 兜底。
        if self.surface.focus.is_some() {
            self.surface.release_focus();
            self.surface.sync_focus_to_host(cx);
            Some(EventResult::Consumed(None))
        } else {
            None
        }
    }

    fn handle_tab(
        &mut self,
        key_event: &helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> Option<EventResult> {
        if self.surface.is_proxy() || !self.focusable || self.surface.focusables.is_empty() {
            return None;
        }
        let key = key_to_plugin_key(key_event)?;
        if key.name == "Tab" && self.surface.tab_focus(key.shift) {
            self.surface.sync_focus_to_host(cx);
            Some(EventResult::Consumed(None))
        } else {
            None
        }
    }

    fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
        use helix_view::scene::EscBehavior;
        if self.surface.is_proxy() {
            return if self.surface.focus.is_some() {
                EscBehavior::Consume
            } else {
                EscBehavior::Pass
            };
        }
        if self.focusable && !self.surface.focusables.is_empty() && self.surface.focus.is_some() {
            EscBehavior::Consume
        } else {
            EscBehavior::Pass
        }
    }

    fn key_scope(&self) -> Option<String> {
        // 终端内容自己接管按键（Insert 直通 pty / Normal 终端只读导航），不声明插件 scope。
        if self.has_visible_terminal() {
            None
        } else {
            self.scope.clone()
        }
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        if area.width == 0 || area.height == 0 {
            return;
        }
        // focusable 面板:刷新时传焦点 + 提取可聚焦节点;未启用保持现状(传 None 不提取)
        self.surface
            .refresh(cx, (area.width, area.height), self.opts());
        // 脏格 diff 渲染：只重绘变化格
        self.surface.render_lines(area, surface, &cx.editor.theme);

        // 嵌入终端覆盖整个面板正文。
        let term_area = area;
        if let Some(terminal) = self.visible_terminal_mut() {
            terminal.render(term_area, surface, cx);
        }
    }

    // 无静态 id：多面板下各层需独立标识，移除/排布一律走 u64 实例 id
    //（compositor.remove_panel / layout_panels 收集）。
}

impl Drop for PluginPanel {
    fn drop(&mut self) {
        if let Some(st) = self.host_state.as_deref() {
            helix_js::close_panel_state_in(st, self.surface.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_terminal_attach_show_and_detach() {
        let mut panel = PluginPanel::new(7, PanelSide::Bottom, true);
        panel.attach_terminal(PluginTerminal::new(11, 999, 10));

        assert!(panel.has_terminal(11));
        assert!(panel.visible_terminal_mut().is_some());
        assert!(panel.terminal_mut(11).is_some());
        assert!(panel.terminal_mut(12).is_none());

        // 切走只隐藏，pty 不在这里 drop。
        assert!(panel.show_terminal(11, false));
        assert!(panel.visible_terminal_mut().is_none());
        assert!(panel.has_terminal(11));
        assert!(panel.show_terminal(11, true));
        assert!(panel.visible_terminal_mut().is_some());

        // 多终端：新 attach 的成为 active，show 旧终端只切 active，不丢另一个。
        panel.attach_terminal(PluginTerminal::new(12, 1000, 10));
        assert!(panel.has_terminal(11));
        assert!(panel.has_terminal(12));
        assert!(panel.visible_terminal_mut().is_some());
        assert!(panel.show_terminal(11, true));
        assert!(panel.terminal_visible_for(11));
        assert!(!panel.terminal_visible_for(12));

        // 按 view_id detach：错误 id 不动，正确 id 才摘掉。
        assert!(panel.detach_terminal(99).is_none());
        assert!(panel.detach_terminal(12).is_some());
        assert!(panel.has_terminal(11));
        assert!(panel.detach_terminal(11).is_some());
        assert!(!panel.has_terminal(11));
    }

    #[test]
    fn esc_behavior_declares_focus_consume_or_pass_through() {
        use helix_view::scene::EscBehavior;
        let mut panel = PluginPanel::new(9, PanelSide::Left, true);
        // 无节点焦点/无可聚焦节点：Esc 不消费，由上层插件 scope 兜底。
        assert_eq!(panel.esc_behavior(), EscBehavior::Pass);

        panel.surface.focusables.push("btn".into());
        panel.surface.focus = Some("btn".into());
        assert_eq!(panel.esc_behavior(), EscBehavior::Consume);

        let mut non_focusable = PluginPanel::new(10, PanelSide::Left, false);
        non_focusable.surface.focusables.push("btn".into());
        non_focusable.surface.focus = Some("btn".into());
        assert_eq!(non_focusable.esc_behavior(), EscBehavior::Pass);
    }
}
