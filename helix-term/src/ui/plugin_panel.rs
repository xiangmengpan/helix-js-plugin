use crate::compositor::{Component, Compositor, Context, Event, EventResult};
use crate::ui::displayable::{CloseOutcome, CloseReason, ContentCaps, ContentKind, Displayable};
use helix_js::{PopupKeyResult, StyledLine};
use helix_view::graphics::Rect;
use tui::buffer::Buffer as Surface;

use super::plugin_popup::key_to_plugin_key;

/// 侧边面板停靠边（与 open_panel 的 side 白名单对应）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelSide {
    Right,
    Left,
    Bottom,
}

/// JS 插件侧边面板层：内容由 JS `render` 回调绘制（复用 render_popup 注册表），
/// 按键由 JS `onKey` 回调处理（未注册 onKey 时缺省全 Ignore——事件穿透给编辑器）。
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
}

impl PluginPanel {
    pub fn new(id: u64, side: PanelSide, focusable: bool) -> Self {
        Self {
            surface: crate::ui::js_surface::JsSurface::new(id),
            side,
            focusable,
            scope: None,
            owner: None,
        }
    }

    /// 绑定键位作用域（`open_panel({scope})`，B 阶段：徽标 / Esc 兜底）
    pub fn with_scope(mut self, scope: Option<String>) -> Self {
        self.scope = scope;
        self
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
            esc_releases_focus: true,
            label: "panel",
        }
    }

    /// 清空脏格 diff 状态（测试向不同 surface 渲染时需要重置）
    pub fn reset_render_state(&mut self) {
        self.surface.reset_render_state();
    }

    /// 测试/诊断访问器：当前布局行数
    pub fn lines(&self) -> &[StyledLine] {
        self.surface.lines()
    }

    /// 面板实例 id（open_panel 分配的 u64，与 render 注册表共用）；
    /// compositor 用它区分并存的多面板层（remove_panel / 排布收集）。
    pub(crate) fn id(&self) -> u64 {
        self.surface.id
    }

    /// 绑定的键位作用域名（`open_panel({scope})`）；按属主清理时作为 owner 的兜底。
    pub(crate) fn scope(&self) -> Option<&str> {
        self.scope.as_deref()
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
                helix_js::close_panel_state(id);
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

impl Component for PluginPanel {
    fn as_displayable(&self) -> Option<&dyn Displayable> {
        Some(self)
    }

    fn as_displayable_mut(&mut self) -> Option<&mut dyn Displayable> {
        Some(self)
    }

    fn handle_event(&mut self, event: &Event, cx: &mut Context) -> EventResult {
        // 鼠标：点击命中节点 → 焦点 + onPress；Moved/Drag → component-event。
        // 放在 insert 模式让路之前：点面板上的按钮/输入框不该被"正在打字"挡住。
        if let Event::Mouse(mouse) = event {
            let opts = self.opts();
            return self
                .surface
                .mouse(mouse, cx, opts)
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
            return self
                .surface
                .paste(contents, cx, self.opts())
                .unwrap_or(EventResult::Ignored(None));
        }
        let Event::Key(key_event) = event else {
            return EventResult::Ignored(None);
        };
        let key = key_to_plugin_key(key_event);
        // 节点焦点路由（focusable 面板启用）：Tab 移动焦点；焦点在节点时按键直达；
        // Esc 取消焦点回 onKey；无焦点时走 onKey（现状）。未启用 → 走下方既有逻辑。
        if self.focusable && !self.surface.focusables.is_empty() {
            let Some(key) = &key else {
                return EventResult::Ignored(None);
            };
            if key.name == "Tab" && self.surface.tab_focus(key.shift) {
                return EventResult::Consumed(None);
            }
            if let Some(result) = self.surface.node_key(key, cx, self.opts()) {
                return result;
            }
        }
        // 无 onKey 的面板：缺省全 Ignore，不调 popup_key（其缺省 Esc→Close 语义只适用于弹窗）。
        // 面板在 JS 注册表已丢失（reload/状态丢失的僵尸）：自动移除自愈
        // 活性检查必须问**同一个宿主**（`cx.js`）。走隐式解析时若当前没有 active host,
        // 解析会建一个空的新宿主 ⇒ 面板被判成僵尸（真实现象：按 `t` 时面板被自愈关掉）。
        let id = self.surface.id;
        let alive = cx
            .with_js(|host| {
                (
                    helix_js::panel_has_onkey_in(host.state(), id),
                    helix_js::popup_exists_in(host.state(), id),
                )
            })
            .unwrap_or_else(|| (helix_js::panel_has_onkey(id), helix_js::popup_exists(id)));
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
        let result = cx.js_popup_key(self.surface.id, &key, &ctx);
        // 应用编辑/光标/消息（在 popup_key 之后：onKey 入队的编辑在本次按键内同步应用）
        crate::ui::js_surface::JsSurface::drain_after_onkey(cx, self.opts());
        match result {
            Ok(PopupKeyResult::Close) => {
                let id = self.surface.id;
                // 先通知 JS（触发 onClose，echo 消息入队），再按实例 id 移除层，最后把
                // echo 消息刷成状态栏（与命令路径取消息的约定一致）。
                EventResult::Consumed(Some(Box::new(
                    move |compositor: &mut Compositor, cx: &mut Context| {
                        let _ = helix_js::close_popup(id);
                        compositor.close_panel_by_id(id, cx.js.as_deref_mut());
                        let msgs = helix_js::take_messages();
                        if !msgs.is_empty() {
                            cx.editor.set_status(msgs.join(" "));
                        }
                    },
                )))
            }
            Ok(PopupKeyResult::Handled) => EventResult::Consumed(None),
            // 穿透给编辑器；Err 仅发生在 JS 侧异常时（popup 已不在 JS 注册表——热重载/状态
            // 丢失后的僵尸面板）：自动移除面板自愈，否则渲染报错 + 按键穿透无法关闭
            Ok(PopupKeyResult::Ignored) => EventResult::Ignored(None),
            // 这里原先一律当"僵尸面板"自愈 —— 但 `js_popup_key` 的 Err 也包含
            // **onKey 自己抛异常**（两层含义不同，混起来会把真错误报成"面板状态丢失"）。
            Err(err) => {
                let id = self.surface.id;
                let registered = cx
                    .with_js(|host| helix_js::popup_exists_in(host.state(), id))
                    .unwrap_or_else(|| helix_js::popup_exists(id));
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

    fn key_scope(&self) -> Option<String> {
        self.scope.clone()
    }

    fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        // focusable 面板:刷新时传焦点 + 提取可聚焦节点;未启用保持现状(传 None 不提取)
        self.surface
            .refresh(cx, (area.width, area.height), self.opts());
        // 脏格 diff 渲染：只重绘变化格
        self.surface.render_lines(area, surface, &cx.editor.theme);
    }

    // 无静态 id：多面板下各层需独立标识，移除/排布一律走 u64 实例 id
    //（compositor.remove_panel / layout_panels 收集）。
}
