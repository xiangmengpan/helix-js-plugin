use crate::compositor::{Component, Compositor, Context, Event, EventResult};
use helix_js::{PluginKey, StyledLine, SurfaceKeyOutcome};
use helix_view::graphics::Rect;
use helix_view::input::KeyEvent;
use helix_view::keyboard::{KeyCode, KeyModifiers};
use tui::buffer::Buffer as Surface;

/// JS 插件弹窗的内容组件：内容由 JS `render` 回调绘制，按键由 JS `onKey` 回调处理。
/// 作为 `ui::Popup` 的内容使用；图层弹出/边框/滚动由外层 Popup 负责。
pub struct PluginPopup {
    /// 共享骨架:焦点/可聚焦节点/行缓存/脏格 diff(见 `ui::js_surface`)
    surface: crate::ui::js_surface::JsSurface,
    /// 本会话宿主态句柄（布局期 `required_size` 无 Context 时显式取用）
    host_state: Option<std::rc::Rc<helix_js::host::HostState>>,
    /// popup surface 的 width/height 尺寸上限(两者都提供时才生效)
    size_hint: Option<(u16, u16)>,
    /// 本弹窗所在图层名(popup surface layer;None = 直构/单测,Close 时回退 pop)
    layer: Option<&'static str>,
    /// 绑定的键位作用域（B 阶段：状态栏徽标与 Esc 兜底）—— 由 `OpenPopupReq.scope` 带下来，
    /// **不**在渲染期反查宿主（多宿主下会查错表，实测踩过）
    scope: Option<String>,
    /// **核心弹窗**（`helix.dialog.*`）：布局期跳过 JS 预渲染（render 是 undefined）
    native: bool,
    /// Last viewport used to lay out the popup contents.
    last_viewport: (u16, u16),
}

/// 弹窗的共享层差异:恒收集可聚焦节点;**不做**焦点失效重置(与面板不同,保持原行为)。
const OPTS: crate::ui::js_surface::SurfaceOpts = crate::ui::js_surface::SurfaceOpts {
    collect_focusables: true,
    reset_missing_focus: false,
    // 弹窗：第一个 input/button 自动拿焦点 ⇒ `el("input")` 开箱能用（不然要先按 Tab）
    auto_focus_first: true,
    label: "popup",
};

impl Drop for PluginPopup {
    fn drop(&mut self) {
        if let Some(st) = self.host_state.as_deref() {
            let _ = helix_js::close_popup_in(st, self.surface.id);
        }
    }
}

impl PluginPopup {
    pub fn new(id: u64, size_hint: Option<(u16, u16)>) -> Self {
        Self {
            surface: crate::ui::js_surface::JsSurface::new(id),
            host_state: None,
            size_hint,
            scope: None,
            native: false,
            layer: None,
            last_viewport: (0, 0),
        }
    }

    /// 绑定本会话宿主态句柄（布局期无 Context 的渲染需要）。
    pub fn with_host_state(mut self, st: Option<std::rc::Rc<helix_js::host::HostState>>) -> Self {
        self.host_state = st;
        self
    }

    /// 绑定会话级 JS 表面渲染状态缓存（由 `Editor` 扩展槽持有）。
    pub(crate) fn with_session_cache(mut self, editor: &helix_view::Editor) -> Self {
        self.surface.rebind_session_cache(editor);
        self
    }

    /// 绑定键位作用域（popup surface `scope`）
    pub fn with_scope(mut self, scope: Option<String>) -> Self {
        self.scope = scope;
        self
    }

    /// 记录本弹窗图层名:JS onKey 返回 "close" 时按层名移除自身
    /// (异层并存场景顶层不一定是本弹窗,pop 会误伤)。
    pub fn with_layer(mut self, layer: &'static str) -> Self {
        self.layer = Some(layer);
        self
    }

    /// 标记为**核心弹窗**（`helix.dialog.*`）：布局期不预渲染 JS render。
    pub fn with_native(mut self, native: bool) -> Self {
        self.native = native;
        self
    }

    /// 弹层实例 id(surface open 返回的那个)—— compositor 按它移除层。
    pub(crate) fn id(&self) -> u64 {
        self.surface.id
    }

    /// Apply a host-pushed keyed UI patch batch; proxy rendering skips JS.
    pub(crate) fn apply_ui_patch_batch(
        &mut self,
        batch: helix_protocol::UiPatchBatch,
    ) -> Result<(), String> {
        self.surface.apply_patch_batch(batch, OPTS)
    }

    /// Route a key through the proxy surface when patch mode is active.
    pub(crate) fn route_ui_key(
        &mut self,
        key: &helix_view::input::KeyEvent,
    ) -> Option<crate::ui::ui_proxy::PatchInputRoute> {
        self.surface.route_patch_key(key)
    }

    /// 核心弹窗的 Esc/Enter：调回调 → 关层（与 `SurfaceKeyOutcome::Close` 同一路径）。
    fn native_dialog_key(
        &mut self,
        key: &helix_js::PluginKey,
        cx: &mut Context,
    ) -> Option<EventResult> {
        let id = self.surface.id;
        let (action, submit, cancel) = cx
            .with_js(|h| helix_js::native_dialog_key(h.state(), id, key))
            .flatten()?;
        // 列表里移动游标/勾选：只消费按键，下一帧重绘（不关层）
        if matches!(action, helix_js::DialogKey::Nav) {
            helix_event::request_redraw();
            return Some(EventResult::Consumed(None));
        }
        let cb = match &action {
            helix_js::DialogKey::Cancel => cancel,
            _ => submit,
        };
        if let Some(cb) = cb {
            // **在该弹层的属主作用域里调**：`on_submit` 里常要碰受保护 API
            // （filetree 新建文件 = `helix.read_dir`/`write_file`），而按键路径上执行期属主
            // 本来就是 `None` ⇒ 不切回来就 fail-closed（症状："filetree: undefined"）。
            let host_state = cx.session_state();
            if let Some(st) = host_state.as_deref() {
                let res = helix_js::with_popup_owner(st, id, || match &action {
                    helix_js::DialogKey::Submit(v) => {
                        helix_js::dialog::call_dialog_callback_in(st, &cb, v)
                    }
                    helix_js::DialogKey::SubmitMany(vs) | helix_js::DialogKey::Pick(vs) => {
                        helix_js::dialog::call_dialog_callback_values_in(st, &cb, vs)
                    }
                    // 取消：回调不带参数（插件侧签名是 `on_cancel: () => …`）
                    helix_js::DialogKey::Cancel => {
                        helix_js::dialog::call_dialog_callback_in(st, &cb, "")
                    }
                    helix_js::DialogKey::Nav => Ok(()),
                });
                if let Err(e) = res {
                    cx.editor.set_error(e);
                }
            }
        }
        // `Pick`：执行动作但保留当前层（arsenal 主窗 / 安装进度），只触发重绘。
        if matches!(action, helix_js::DialogKey::Pick(_)) {
            helix_event::request_redraw();
            return Some(EventResult::Consumed(None));
        }
        // 与 onKey 返回 "close" 完全一致：先通知 JS，再移除层，最后刷状态栏
        let layer = self.layer;
        Some(EventResult::Consumed(Some(Box::new(
            move |compositor: &mut Compositor, cx: &mut Context| {
                if let Some(st) = cx.session_state() {
                    let _ = helix_js::close_popup_in(&st, id);
                }
                if let Some(layer) = layer {
                    compositor.remove(layer);
                } else {
                    compositor.pop();
                }
                let msgs = cx
                    .session_state()
                    .map(|st| helix_js::take_messages_in(&st))
                    .unwrap_or_default();
                if !msgs.is_empty() {
                    cx.editor.set_status(msgs.join(" "));
                }
            },
        ))))
    }

    /// 清空脏格 diff 状态(测试向不同 surface 渲染时需要重置)
    pub fn reset_render_state(&mut self) {
        self.surface.reset_render_state();
    }

    /// 测试/调试访问器:当前布局行
    pub fn lines(&self) -> Vec<StyledLine> {
        self.surface.lines()
    }

    /// 无 `Context` 的预布局路径(`Component::required_size` 在布局期被调用)。
    fn refresh(&mut self, viewport: (u16, u16)) {
        if self.surface.is_proxy() {
            self.surface.refresh_global(None, viewport, OPTS);
            return;
        }
        let Some(st) = self.host_state.as_deref() else {
            return;
        };
        if !helix_js::popup_exists_in(st, self.surface.id) {
            return;
        }
        self.surface.refresh_global(Some(st), viewport, OPTS);
    }
}

impl Component for PluginPopup {
    fn handle_esc(
        &mut self,
        key_event: &helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> Option<EventResult> {
        if self.surface.is_proxy() {
            return None;
        }
        let key = key_to_plugin_key(key_event)?;
        if key.name != "Esc" {
            return None;
        }
        self.native_dialog_key(&key, cx)
    }

    fn handle_tab(
        &mut self,
        key_event: &helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> Option<EventResult> {
        if self.surface.is_proxy() {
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
        if self.native {
            helix_view::scene::EscBehavior::Close
        } else {
            helix_view::scene::EscBehavior::Default
        }
    }

    fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
        helix_view::scene::TabBehavior::FocusNext
    }

    fn handle_event_in(&mut self, event: &Event, area: Rect, cx: &mut Context) -> EventResult {
        if let Event::Mouse(mouse) = event {
            return self
                .surface
                .mouse(mouse, area, cx, OPTS)
                .unwrap_or(EventResult::Ignored(None));
        }
        self.handle_event(event, cx)
    }

    fn handle_event(&mut self, event: &Event, cx: &mut Context) -> EventResult {
        if let Some(result) = crate::compositor::dispatch_scene_focus_key(self, event, cx) {
            return result;
        }
        // 鼠标：点击命中节点 → 焦点 + onPress；Moved/Drag → component-event
        if let Event::Mouse(_) = event {
            return EventResult::Ignored(None);
        }
        // 粘贴:焦点在 input → 批量插入整段 + 一次 onChange;否则忽略(冒泡给编辑器正文粘贴)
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
                .paste(contents, cx, OPTS)
                .unwrap_or(EventResult::Ignored(None));
        }
        let Event::Key(key_event) = event else {
            return EventResult::Ignored(None);
        };
        if self.surface.is_proxy() {
            let route = self
                .surface
                .route_patch_key(key_event)
                .unwrap_or(crate::ui::ui_proxy::PatchInputRoute::Ignored);
            return crate::ui::ui_proxy::proxy_key_event_result(route, cx);
        }
        let Some(key) = key_to_plugin_key(key_event) else {
            return EventResult::Ignored(None);
        };
        // 节点焦点路由:焦点在 button/input 时按键直接路由,不经过弹窗级 onKey。
        // 核心弹窗：Enter 在这里判（**必须在节点路由之前** —— 焦点在单行 input 时
        // 核心会把 Enter 交给该节点的 onKey，弹窗的 onKey 根本收不到）；
        // Esc 已由入口 distributed handle_esc 处理（非原生对话框返回 None 后继续
        // 走节点/JS onKey 路由，保持原行为）。
        if key.name != "Esc" {
            if let Some(result) = self.native_dialog_key(&key, cx) {
                return result;
            }
        }
        if !self.surface.focusables.is_empty() {
            if let Some(result) = self.surface.node_key(&key, cx) {
                return result;
            }
        }
        // 构建当前文档快照(弹窗是模态层,打开期间文档不变;每次按键重新序列化)
        let ctx = crate::ui::js_surface::JsSurface::command_context(cx);
        let result = cx.js_dispatch_surface_key_in(self.surface.id, &key, &ctx);
        // 应用编辑/光标/消息(在 surface_key_dispatch 之后:onKey 入队的编辑在本次按键内同步应用)
        crate::ui::js_surface::JsSurface::drain_after_onkey(cx, OPTS);
        match result {
            Ok(SurfaceKeyOutcome::Close) => {
                let id = self.surface.id;
                let layer = self.layer;
                // 先通知 JS(触发 onClose,echo 消息入队),再弹掉图层,最后把
                // echo 消息刷成状态栏(与命令路径取消息的约定一致)。
                EventResult::Consumed(Some(Box::new(
                    move |compositor: &mut Compositor, cx: &mut Context| {
                        if let Some(st) = cx.session_state() {
                            let _ = helix_js::close_popup_in(&st, id);
                        }
                        // 按 layer 名移除自身:同层替换/异层并存下顶层不一定是本弹窗;
                        // 直构(单测)无层名时回退 pop。
                        if let Some(layer) = layer {
                            compositor.remove(layer);
                        } else {
                            compositor.pop();
                        }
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
            // 穿透给编辑器;Err 仅发生在 JS 侧异常时,同样放行
            Ok(SurfaceKeyOutcome::Ignored) | Err(_) => EventResult::Ignored(None),
        }
    }

    fn key_scope(&self) -> Option<String> {
        self.scope.clone()
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        if !self.surface.is_proxy() {
            let id = self.surface.id;
            // `helix.close_popup(id)` 会先摘 JS 注册表，再把 compositor 图层移除排到 job 队列。
            // 两者之间可能还有一帧：此时图层还在，但缓存已无帧 —— 重绘上一帧内容，等 job 摘层。
            let exists = cx
                .session_state()
                .is_some_and(|st| helix_js::popup_exists_in(&st, id));
            if !exists {
                self.surface.reset_render_state();
                self.surface.render_lines(area, surface, &cx.editor.theme);
                return;
            }
        }
        self.surface.refresh(cx, (area.width, area.height), OPTS);
        // 脏格 diff 渲染:只重绘变化格
        self.surface.render_lines(area, surface, &cx.editor.theme);
    }

    fn required_size(&mut self, viewport: (u16, u16)) -> Option<(u16, u16)> {
        // 首帧 lines 为空时预布局(树内容需真实 viewport 才能算出尺寸;
        // 否则 Popup 先按 required_size 得到 0×0,树布局永远被裁成空)。
        // 已被 close_popup 摘掉注册表的层不要刷新 —— 否则又会把 "popup not open" 当首帧内容。
        use unicode_width::UnicodeWidthStr;
        let exists = self
            .host_state
            .as_deref()
            .is_some_and(|st| helix_js::popup_exists_in(st, self.surface.id));
        if self.surface.with_lines(|lines| lines.is_empty()) {
            if self.surface.is_proxy() || exists {
                self.refresh(viewport);
                self.last_viewport = viewport;
            }
        } else if self.surface.is_proxy() {
            // A pushed tree may have grown past the previous content area;
            // re-measure against the screen viewport before deriving size.
            if self.surface.viewport() != viewport {
                self.refresh(viewport);
                self.last_viewport = viewport;
            }
        } else if exists && self.last_viewport != viewport {
            // JS-rendered popups also re-measure when the terminal resizes.
            self.refresh(viewport);
            self.last_viewport = viewport;
        }
        let (width, height) = self.surface.with_lines(|lines| {
            let width = lines
                .iter()
                .map(|l| {
                    l.spans
                        .iter()
                        .map(|sp| sp.text.as_str().width())
                        .sum::<usize>()
                })
                .max()
                .unwrap_or(0)
                .min(viewport.0 as usize);
            (width as u16, (lines.len() as u16).min(viewport.1))
        });
        let (width, height) = match self.size_hint {
            Some((w, h)) => (width.min(w), height.min(h)),
            None => (width, height),
        };
        Some((width, height))
    }
}

/// 把编辑器按键转成 JS onKey 可见的快照；无法表示的键返回 None（不转交 JS）。
/// 本树 KeyEvent 只有 code+modifiers（无 kind，termina 已过滤 Release），
// ponytail: 若 KeyEvent 将来增加 kind 字段，需在此过滤 KeyEventKind::Press。
// 注：不存在 `KeyCode::BackTab` —— `input.rs` 把 termina 的 BackTab 归一化成
// `Tab + SHIFT`，所以 Shift-Tab 在 JS 侧就是 `{name:"Tab", shift:true}`。
pub fn key_to_plugin_key(key: &KeyEvent) -> Option<PluginKey> {
    let name = match key.code {
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Esc => "Esc".into(),
        KeyCode::Enter => "Enter".into(),
        KeyCode::Tab => "Tab".into(),
        KeyCode::Backspace => "Backspace".into(),
        KeyCode::Delete => "Delete".into(),
        KeyCode::Up => "Up".into(),
        KeyCode::Down => "Down".into(),
        KeyCode::Left => "Left".into(),
        KeyCode::Right => "Right".into(),
        KeyCode::Home => "Home".into(),
        KeyCode::End => "End".into(),
        KeyCode::PageUp => "PageUp".into(),
        KeyCode::PageDown => "PageDown".into(),
        KeyCode::Insert => "Insert".into(),
        KeyCode::F(n) => format!("F{n}"),
        _ => return None,
    };
    Some(PluginKey {
        name,
        shift: key.modifiers.contains(KeyModifiers::SHIFT),
        ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
        alt: key.modifiers.contains(KeyModifiers::ALT),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::Component;

    #[test]
    fn required_size_clamps_to_size_hint() {
        let mut p = PluginPopup::new(1, Some((10, 4)));
        p.surface
            .set_lines_for_test(vec![StyledLine::plain("W".repeat(20)); 10]);
        assert_eq!(p.required_size((120, 30)), Some((10, 4)));
    }

    #[test]
    fn required_size_without_hint_uses_content() {
        let mut p = PluginPopup::new(1, None);
        p.surface
            .set_lines_for_test(vec![StyledLine::plain("abc"), StyledLine::plain("a")]);
        assert_eq!(p.required_size((120, 30)), Some((3, 2)));
    }

    #[test]
    fn required_size_never_exceeds_viewport_width() {
        let mut p = PluginPopup::new(1, None);
        p.surface
            .set_lines_for_test(vec![StyledLine::plain("x".repeat(200))]);
        assert_eq!(p.required_size((50, 30)), Some((50, 1)));
    }

    #[test]
    fn required_size_skips_already_closed_popup() {
        // 回归：close_popup 摘注册表后、图层移除前，不要再走 JS render ——
        // 否则 `popup N not open` 会被当成首帧内容。
        let mut p = PluginPopup::new(9_999_999, None);
        assert_eq!(p.required_size((80, 24)), Some((0, 0)));
        assert!(
            p.surface.lines().is_empty(),
            "已关闭弹层不应留下 'not open' 错误行"
        );
    }

    #[test]
    fn proxy_popup_required_size_renders_without_js_host() {
        use helix_protocol::{diff_frame, UiNode, UiNodeKind};
        let tree = UiNode::new("root", UiNodeKind::Col { gap: 0 }).with_children(vec![
            UiNode::new(
                "txt",
                UiNodeKind::Text {
                    text: "patched-popup".into(),
                    style: None,
                },
            ),
            UiNode::new(
                "inp",
                UiNodeKind::Input {
                    value: "v".into(),
                    cursor: 1,
                    focused: false,
                    style: None,
                },
            ),
        ]);
        let mut p = PluginPopup::new(42, None);
        p.apply_ui_patch_batch(diff_frame(42, 1, None, Some(&tree)))
            .unwrap();
        let size = p.required_size((80, 10)).expect("size from proxy lines");
        assert!(size.0 >= "patched-popup".len() as u16, "{size:?}");
        assert!(size.1 >= 2, "{size:?}");
        assert_eq!(p.surface.focus.as_deref(), Some("inp"));
        let text: String = p
            .lines()
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.text.as_str()))
            .collect();
        assert!(text.contains("patched-popup"), "{text:?}");
    }
}
