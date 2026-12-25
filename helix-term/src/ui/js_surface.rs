//! `JsSurface` —— JS 组件(面板/弹窗)的共享骨架(G10)。
//!
//! 为什么有这层:`PluginPanel`(369 行)与 `PluginPopup`(401 行)有 73 个 20 行窗口是重复的
//! ——「粘贴 → 节点焦点路由 → 文档快照 → 调 JS onKey → drain 三类请求」这段骨架两边各写一遍,
//! 改一个键要改两处。这里把**骨架**收进来,把**语义**留在各自容器:
//!
//! - 收进来:状态(`id/focus/focusables/lines/diff`)、刷新渲染、Tab 焦点循环、
//!   节点按键路由(Enter/方向键/编辑键)、paste、drain(消息 + 游标/编辑/装饰 + UI 请求);
//! - 留在容器:**Esc 语义**(面板 = 取消焦点;弹窗 = 关闭)、关闭/自愈动作、`required_size`、
//!   面板的 `focusable` 开关、弹窗的 layer 语义。
//!
//! 设计约束:**这一层不实现 `Component`**,也不写 `if 是面板 / 是弹窗` —— 差异一律由
//! `SurfaceOpts` 或调用方显式传入。这样加第四个 JS 组件时,复制的是"调用顺序",不是 200 行。

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use helix_view::graphics::Rect;
use helix_view::input::{KeyEvent, MouseEvent, MouseEventKind};

use crate::commands::typed::{
    apply_cursor_requests, apply_plugin_decorations, apply_plugin_edits, apply_ui_requests,
};
use crate::compositor::{Context, EventResult};
use crate::ui::comp_layout::{self, DiffRenderer};
use crate::ui::ui_proxy::{PatchInputRoute, PatchSurface};
use helix_js::{CommandContext, PluginKey, StyledLine};
use helix_protocol::{UiInputEvent, UiPatchBatch};
use helix_view::theme::Theme;
use tui::buffer::Buffer as Surface;

/// 会话级 JS 表面命中矩形派生缓存：挂在 `Editor` 扩展槽里；按 `(surface cache_id,
/// render revision)` 以有界 LRU（64 项）保存从最近渲染树/代理表面派生的 hit map，
/// 组件只持 cache id 与内容 revision，不保存命中表。
#[derive(Default)]
pub(crate) struct JsHitMapCache {
    next_id: u64,
    entries: HashMap<u64, (u64, Vec<(String, Rect)>)>,
    order: VecDeque<u64>,
}

const MAX_CACHED_SURFACES: usize = 64;

/// 会话级 JS 表面渲染状态：挂在 `Editor` 扩展槽里；按 surface cache id 保存最近
/// 渲染的行/树/视口、revision、hover 去重状态与代理表面，组件只持 cache id 与
/// 共享句柄，不保存布局/渲染结果（无 `Context` 的布局期路径也经共享句柄访问）。
/// 条目随实例分配并在 `JsSurface` Drop 时移除，只保留存活表面的状态。
#[derive(Clone, Default)]
pub(crate) struct JsSurfaceCache {
    inner: Rc<RefCell<JsSurfaceCacheInner>>,
}

#[derive(Default)]
struct JsSurfaceCacheInner {
    next_id: u64,
    entries: HashMap<u64, SurfaceState>,
}

#[derive(Default)]
struct SurfaceState {
    lines: Vec<StyledLine>,
    tree: Option<helix_protocol::UiNode>,
    viewport: (u16, u16),
    render_revision: u64,
    /// Revision of the cached host-pushed surface frame last laid out.
    frame_revision: u64,
    last_hover: Option<String>,
    /// Optional host-pushed keyed-tree patch surface (Phase 5D). When attached,
    /// renders derive from patches without calling JS on the paint path.
    proxy: Option<PatchSurface>,
}

impl JsSurfaceCache {
    fn alloc_id(&self) -> u64 {
        let mut inner = self.inner.borrow_mut();
        inner.next_id = inner.next_id.saturating_add(1).max(1);
        let id = inner.next_id;
        inner.entries.insert(id, SurfaceState::default());
        id
    }

    fn remove(&self, id: u64) {
        if let Ok(mut inner) = self.inner.try_borrow_mut() {
            inner.entries.remove(&id);
        }
    }

    fn with_state<R>(&self, id: u64, f: impl FnOnce(&SurfaceState) -> R) -> R {
        let inner = self.inner.borrow();
        match inner.entries.get(&id) {
            Some(state) => f(state),
            None => f(&SurfaceState::default()),
        }
    }

    fn with_state_mut<R>(&self, id: u64, f: impl FnOnce(&mut SurfaceState) -> R) -> R {
        let mut inner = self.inner.borrow_mut();
        match inner.entries.get_mut(&id) {
            Some(state) => f(state),
            None => f(&mut SurfaceState::default()),
        }
    }
}

impl JsHitMapCache {
    fn alloc_id(&mut self) -> u64 {
        self.next_id = self.next_id.saturating_add(1).max(1);
        self.next_id
    }

    fn touch(&mut self, id: u64) {
        if let Some(pos) = self.order.iter().position(|&old| old == id) {
            self.order.remove(pos);
        }
        self.order.push_back(id);
        while self.order.len() > MAX_CACHED_SURFACES {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
    }

    /// Look up a hit against the cached map without cloning it. Returns `None`
    /// when the entry is missing or stale, otherwise the cached lookup result.
    fn hit_at(&mut self, id: u64, revision: u64, x: u16, y: u16) -> Option<Option<String>> {
        let hit = {
            let (cached_revision, map) = self.entries.get(&id)?;
            if *cached_revision != revision {
                return None;
            }
            comp_layout::hit_map_at(map, x, y)
        };
        self.touch(id);
        Some(hit)
    }

    fn put(&mut self, id: u64, revision: u64, map: Vec<(String, Rect)>) {
        self.touch(id);
        self.entries.insert(id, (revision, map));
    }
}

/// 共享层的运行时差异(由容器提供,避免在这里写类型判断)。
#[derive(Clone, Copy)]
pub(crate) struct SurfaceOpts {
    /// 是否提取可聚焦节点。面板只在 `focusable` 时提取(未启用 = 零行为变化)。
    pub collect_focusables: bool,
    /// 焦点节点在新树里消失时是否清空焦点。面板要,弹窗不要(弹窗 focusables 恒在收集)。
    pub reset_missing_focus: bool,
    /// **首个可聚焦节点自动获得焦点**（弹窗开）。
    ///
    /// 为什么需要：节点级编辑（字符/退格/方向键/粘贴）全部经 `self.focus` 路由
    /// （见 `node_key` / `paste`）—— 没有焦点就一个键都进不去 input。
    /// 而 `apply_content` 只**收集** focusables、不设焦点 ⇒ `el("input")` 必须先按 Tab
    /// 才能打字，于是没人用它（实测：全仓 0 处使用）。
    /// 只对弹窗开：面板里焦点是"进/出"语义，自动抢焦点会改行为。
    pub auto_focus_first: bool,
    /// 错误文案里的组件名(`"panel"` / `"popup"`)。
    pub label: &'static str,
}

impl SurfaceOpts {
    fn error_line(&self, err: &str) -> StyledLine {
        StyledLine::plain(format!("<plugin {} error: {err}>", self.label))
    }
}

pub(crate) struct JsSurface {
    pub id: u64,
    /// 当前焦点节点 id(`None` = 无节点焦点,按键走容器级 onKey)
    pub focus: Option<String>,
    /// 可聚焦节点 id 列表(树序,渲染时刷新)
    pub focusables: Vec<String>,
    /// 会话级渲染状态句柄（`Editor` 扩展槽持有同一份）与实例 cache id。
    surface_cache: JsSurfaceCache,
    cache_id: u64,
    /// 会话级 hit map 缓存 id（见 `JsHitMapCache`）；组件不保存命中表。
    hit_cache_id: u64,
}

impl Drop for JsSurface {
    fn drop(&mut self) {
        self.surface_cache.remove(self.cache_id);
    }
}

impl JsSurface {
    pub fn new(id: u64) -> Self {
        let surface_cache = JsSurfaceCache::default();
        let cache_id = surface_cache.alloc_id();
        Self {
            id,
            focus: None,
            focusables: Vec::new(),
            surface_cache,
            cache_id,
            hit_cache_id: 0,
        }
    }

    /// 绑定会话级渲染状态缓存（由 `Editor` 扩展槽持有；组件只保存 cache id）。
    pub fn rebind_session_cache(&mut self, editor: &helix_view::Editor) {
        self.surface_cache = editor.with_extension::<JsSurfaceCache, _>(|cache| cache.clone());
        self.cache_id = self.surface_cache.alloc_id();
    }

    /// 清空脏格 diff 状态(测试向不同 surface 渲染时需要重置)
    pub fn reset_render_state(&mut self) {
        self.surface_cache.with_state_mut(self.cache_id, |state| {
            if let Some(proxy) = state.proxy.as_mut() {
                proxy.reset_render_state();
            }
        });
    }

    /// Host patch entry point; editor/plugin process wiring lands with Phase 5D completion.
    pub fn apply_patch_batch(
        &mut self,
        batch: UiPatchBatch,
        opts: SurfaceOpts,
    ) -> Result<(), String> {
        let result = self.surface_cache.with_state_mut(self.cache_id, |state| {
            if let Some(proxy) = state.proxy.as_mut() {
                proxy.apply_batch(batch.clone())
            } else {
                let mut proxy = PatchSurface::new(batch.surface_id);
                proxy.apply_batch(batch)?;
                state.proxy = Some(proxy);
                Ok(())
            }
        });
        result?;
        let viewport = self
            .surface_cache
            .with_state(self.cache_id, |state| state.viewport);
        self.apply_proxy_view(viewport, opts);
        Ok(())
    }

    /// Whether host-pushed keyed patches drive this surface (no JS on render/input).
    pub fn is_proxy(&self) -> bool {
        self.surface_cache
            .with_state(self.cache_id, |state| state.proxy.is_some())
    }

    /// Clear node focus in proxy mode as well as the shared focus slot.
    pub fn release_focus(&mut self) {
        self.focus = None;
        self.surface_cache.with_state_mut(self.cache_id, |state| {
            if let Some(proxy) = state.proxy.as_mut() {
                proxy.set_focus(None);
            }
        });
    }

    /// Notify the JS host that the focused node changed so the next refresh boundary
    /// evaluates the surface view with the new focus (paint only reads the cache).
    pub fn sync_focus_to_host(&self, cx: &mut Context) {
        let Some(st) = cx.session_state() else {
            return;
        };
        if helix_js::note_surface_focus_in(&st, self.id, self.focus.as_deref()) {
            helix_event::request_redraw();
        }
    }

    #[cfg(test)]
    pub(crate) fn set_lines_for_test(&mut self, lines: Vec<StyledLine>) {
        self.surface_cache
            .with_state_mut(self.cache_id, |state| state.lines = lines);
    }

    /// Route a key through the proxy surface (declarative input routing, no JS on route).
    pub fn route_patch_key(&mut self, key: &KeyEvent) -> Option<PatchInputRoute> {
        let focus = self.focus.clone();
        let route = self.surface_cache.with_state_mut(self.cache_id, |state| {
            let proxy = state.proxy.as_mut()?;
            proxy.set_focus(focus);
            Some(proxy.route_key(key))
        })?;
        if let PatchInputRoute::FocusChanged { key } = &route {
            self.focus = key.clone();
        }
        Some(route)
    }

    fn apply_proxy_view(&mut self, viewport: (u16, u16), opts: SurfaceOpts) {
        let new_focusables = self.surface_cache.with_state_mut(self.cache_id, |state| {
            let proxy = state.proxy.as_mut()?;
            let lines = if viewport.0 == 0 || viewport.1 == 0 {
                // Before layout the surface viewport is unknown; keep lines empty so
                // required_size refreshes with the real viewport instead of caching a
                // zero-width layout.
                Vec::new()
            } else {
                proxy.refresh(viewport).to_vec()
            };
            let new_focusables = opts.collect_focusables.then(|| proxy.focusable_keys());
            state.render_revision = state.render_revision.wrapping_add(1);
            if viewport.0 != 0 && viewport.1 != 0 {
                state.viewport = viewport;
            }
            state.tree = None;
            state.last_hover = None;
            state.lines = lines;
            Some(new_focusables)
        });
        let Some(new_focusables) = new_focusables else {
            return;
        };
        if let Some(focusables) = new_focusables {
            self.focusables = focusables;
            if opts.auto_focus_first && self.focus.is_none() {
                self.focus = self.focusables.first().cloned();
            }
            if opts.reset_missing_focus {
                if let Some(focus) = &self.focus {
                    if !self.focusables.contains(focus) {
                        self.focus = None;
                    }
                }
            }
        }
    }

    /// 测试/诊断访问器:当前布局行
    pub fn lines(&self) -> Vec<StyledLine> {
        self.surface_cache
            .with_state(self.cache_id, |state| state.lines.clone())
    }

    /// Viewport of the last applied proxy layout.
    pub(crate) fn viewport(&self) -> (u16, u16) {
        self.surface_cache
            .with_state(self.cache_id, |state| state.viewport)
    }

    /// 在持有借用期间访问当前布局行（布局期测量避免复制整段行）。
    pub(crate) fn with_lines<R>(&self, f: impl FnOnce(&[StyledLine]) -> R) -> R {
        self.surface_cache
            .with_state(self.cache_id, |state| f(&state.lines))
    }

    /// 用**当前宿主**刷新(有 `Context` 的路径:渲染)。
    pub fn refresh(&mut self, cx: &mut Context, viewport: (u16, u16), opts: SurfaceOpts) {
        if self.is_proxy() {
            self.apply_proxy_view(viewport, opts);
            return;
        }
        let st = cx.session_state();
        self.refresh_cached(st.as_deref(), viewport, opts);
    }

    /// 无 `Context` 的布局期路径；同样只读宿主推送的缓存帧，不执行 JS。
    pub fn refresh_global(
        &mut self,
        st: Option<&helix_js::host::HostState>,
        viewport: (u16, u16),
        opts: SurfaceOpts,
    ) {
        if self.is_proxy() {
            self.apply_proxy_view(viewport, opts);
            return;
        }
        self.refresh_cached(st, viewport, opts);
    }

    fn refresh_cached(
        &mut self,
        st: Option<&helix_js::host::HostState>,
        viewport: (u16, u16),
        opts: SurfaceOpts,
    ) {
        let Some(st) = st else {
            let empty = self.surface_cache.with_state(self.cache_id, |state| {
                state.tree.is_none() && state.lines.is_empty()
            });
            if empty {
                self.apply_content(Err("no JS host in session".to_string()), viewport, opts);
            }
            return;
        };
        if viewport.0 != 0 && viewport.1 != 0 {
            let changed = helix_js::note_surface_viewport_in(
                st,
                self.id,
                viewport.0,
                viewport.1,
                self.focus.as_deref(),
            );
            if changed {
                helix_event::request_redraw();
            }
        }
        let Some(frame) = helix_js::cached_surface_frame_in(st, self.id) else {
            let empty = self.surface_cache.with_state(self.cache_id, |state| {
                state.tree.is_none() && state.lines.is_empty()
            });
            if empty {
                self.apply_content(Err(format!("popup {} not open", self.id)), viewport, opts);
            }
            return;
        };
        let (last_revision, last_viewport) =
            self.surface_cache.with_state(self.cache_id, |state| {
                (state.frame_revision, state.viewport)
            });
        if last_revision == frame.revision && last_viewport == viewport {
            return;
        }
        let focus_before = self.focus.clone();
        match frame.tree {
            Some(node) => self.apply_content(Ok(node), viewport, opts),
            None => {
                if let Some(error) = frame.error {
                    self.apply_content(Err(error), viewport, opts);
                }
            }
        }
        if self.focus != focus_before
            && helix_js::note_surface_focus_in(st, self.id, self.focus.as_deref())
        {
            helix_event::request_redraw();
        }
        self.surface_cache
            .with_state_mut(self.cache_id, |state| state.frame_revision = frame.revision);
    }

    fn apply_content(
        &mut self,
        rendered: Result<helix_protocol::UiNode, String>,
        viewport: (u16, u16),
        opts: SurfaceOpts,
    ) {
        match rendered {
            Ok(node) => {
                let tree = Some(node.clone());
                let new_focusables = if opts.collect_focusables {
                    let mut focusables = Vec::new();
                    helix_js::focusable_node_ids(&node, &mut focusables);
                    Some(focusables)
                } else {
                    None
                };
                let lines = comp_layout::layout(&node, viewport);
                if let Some(focusables) = new_focusables {
                    self.focusables = focusables;
                    // 弹窗：首个可聚焦节点直接拿焦点（否则 input 收不到任何编辑键）
                    if opts.auto_focus_first && self.focus.is_none() {
                        self.focus = self.focusables.first().cloned();
                    }
                    // 焦点失效重置:焦点节点不在新列表 → 清空。content 非 Tree 时列表为空 ⇒ 同样清空。
                    // 先传旧 focus 供 JS 样式,提取后再重置。
                    if opts.reset_missing_focus {
                        if let Some(f) = &self.focus {
                            if !self.focusables.contains(f) {
                                self.focus = None;
                            }
                        }
                    }
                }
                self.surface_cache.with_state_mut(self.cache_id, |state| {
                    state.render_revision = state.render_revision.wrapping_add(1);
                    state.viewport = viewport;
                    state.tree = tree;
                    // 重新渲染后旧 hover 可能指向已消失/换位的节点
                    state.last_hover = None;
                    state.lines = lines;
                });
            }
            Err(err) => {
                let line = opts.error_line(&err);
                self.surface_cache.with_state_mut(self.cache_id, |state| {
                    state.render_revision = state.render_revision.wrapping_add(1);
                    state.tree = None;
                    state.viewport = viewport;
                    state.last_hover = None;
                    state.lines = vec![line];
                });
            }
        }
    }

    /// 把 `lines` 画到 area(脏格 diff:只重绘变化格)
    pub fn render_lines(&mut self, area: Rect, surface: &mut Surface, theme: &Theme) {
        self.surface_cache.with_state(self.cache_id, |state| {
            let mut diff = DiffRenderer;
            diff.render(&state.lines, area, surface, theme);
        });
    }

    /// 屏幕坐标 → 本 surface 内的命中节点 id（无树/越界 ⇒ `None`）。
    pub fn hit_test_screen(
        &mut self,
        area: Rect,
        column: u16,
        row: u16,
        cx: &mut Context,
    ) -> Option<String> {
        if column < area.x
            || row < area.y
            || column >= area.x.saturating_add(area.width)
            || row >= area.y.saturating_add(area.height)
        {
            return None;
        }
        let revision = self
            .surface_cache
            .with_state(self.cache_id, |state| state.render_revision);
        let local_column = column.saturating_sub(area.x);
        let local_row = row.saturating_sub(area.y);
        if self.hit_cache_id == 0 {
            self.hit_cache_id = cx
                .editor
                .with_extension::<JsHitMapCache, _>(|cache| cache.alloc_id());
        }
        if let Some(hit) = cx.editor.with_extension::<JsHitMapCache, _>(|cache| {
            cache.hit_at(self.hit_cache_id, revision, local_column, local_row)
        }) {
            return hit;
        }
        let map = self.surface_cache.with_state(self.cache_id, |state| {
            if let Some(proxy) = &state.proxy {
                proxy.hit_map(state.viewport)
            } else {
                state
                    .tree
                    .as_ref()
                    .map(|node| comp_layout::hit_map(node, state.viewport))
                    .unwrap_or_default()
            }
        });
        let hit = comp_layout::hit_map_at(&map, local_column, local_row);
        cx.editor.with_extension::<JsHitMapCache, _>(|cache| {
            cache.put(self.hit_cache_id, revision, map)
        });
        hit
    }

    /// 鼠标：点击命中节点 → 设焦点 + onPress；Moved/Drag → `component-event`
    /// （`hover` / `drag`，坐标为 surface 本地坐标）。
    ///
    /// 返回 `Some(Consumed)` 表示点击被消费；`Moved`/`Drag` 不消费（编辑器仍能
    /// 处理正文鼠标），只把事件透给 JS。
    pub fn mouse(
        &mut self,
        mouse: &MouseEvent,
        area: Rect,
        cx: &mut Context,
        opts: SurfaceOpts,
    ) -> Option<EventResult> {
        if mouse.column < area.x
            || mouse.row < area.y
            || mouse.column >= area.x.saturating_add(area.width)
            || mouse.row >= area.y.saturating_add(area.height)
        {
            return None;
        }
        let x = mouse.column.saturating_sub(area.x);
        let y = mouse.row.saturating_sub(area.y);
        let is_proxy = self.is_proxy();
        if is_proxy && !matches!(mouse.kind, MouseEventKind::Down(_)) {
            return None;
        }

        match mouse.kind {
            MouseEventKind::Down(_) => {
                if is_proxy {
                    if let Some(id) = self.hit_test_screen(area, mouse.column, mouse.row, cx) {
                        if self.focusables.contains(&id) {
                            self.focus = Some(id.clone());
                            let event = UiInputEvent {
                                surface_id: self.id,
                                target: Some(id),
                                key: "Click".into(),
                                shift: false,
                                ctrl: false,
                                alt: false,
                            };
                            return Some(crate::ui::ui_proxy::proxy_key_event_result(
                                PatchInputRoute::Input(event),
                                cx,
                            ));
                        }
                    }
                    return Some(EventResult::Consumed(None));
                }
                if cx.js_emit_component_event(self.id, "click", x, y) {
                    return Some(EventResult::Consumed(None));
                }
                let id = self.hit_test_screen(area, mouse.column, mouse.row, cx)?;
                // 只有可聚焦节点（button/input）能 onPress；Text 的 id 不派发。
                if !self.focusables.contains(&id) {
                    return Some(EventResult::Consumed(None));
                }
                self.focus = Some(id.clone());
                self.sync_focus_to_host(cx);
                match cx.js_dispatch_node_event(self.id, &id, None) {
                    Ok(()) => {
                        drain_light(cx);
                        Some(EventResult::Consumed(None))
                    }
                    Err(err) => {
                        drain_light(cx);
                        cx.editor.set_error(format!("{err}"));
                        Some(EventResult::Consumed(None))
                    }
                }
            }
            MouseEventKind::Moved => {
                let id = self.hit_test_screen(area, mouse.column, mouse.row, cx);
                let changed = self.surface_cache.with_state_mut(self.cache_id, |state| {
                    if id != state.last_hover {
                        state.last_hover = id;
                        true
                    } else {
                        false
                    }
                });
                if changed {
                    let _ = cx.js_emit_component_event(self.id, "hover", x, y);
                }
                let _ = opts;
                None
            }
            MouseEventKind::Drag(_) => {
                let _ = cx.js_emit_component_event(self.id, "drag", x, y);
                None
            }
            _ => None,
        }
    }

    /// Tab/Shift-Tab:焦点在可聚焦节点间循环(`back` = 反向)。
    /// 返回是否真的移动了(`false` = 没有可聚焦节点,调用方应把键让给 onKey)。
    ///
    /// 说明:`Shift-Tab` 在键码层**没有**独立变体 —— `helix-view/src/input.rs`
    /// 把 `termina::KeyCode::BackTab` 归一化成 `Tab + SHIFT`,所以方向只能靠
    /// `PluginKey.shift` 传进来。
    pub fn tab_focus(&mut self, back: bool) -> bool {
        if self.focusables.is_empty() {
            return false;
        }
        let n = self.focusables.len();
        let idx = self
            .focusables
            .iter()
            .position(|f| Some(f) == self.focus.as_ref());
        let next = match (idx, back) {
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
            (None, false) => 0,
            (None, true) => n - 1,
        };
        self.focus = Some(self.focusables[next].clone());
        true
    }

    /// 粘贴:焦点在 input → 批量插入整段 + 一次 onChange;否则 `None`(冒泡给编辑器正文粘贴)。
    ///
    /// 注意:input 状态已变更后才调 onChange —— 失败绝不能冒泡(否则编辑器正文再插一份)。
    pub fn paste(
        &mut self,
        contents: &str,
        cx: &mut Context,
        opts: SurfaceOpts,
    ) -> Option<EventResult> {
        if self.is_proxy() {
            return None;
        }
        let fid = self.focus.as_ref()?;
        if !cx.js_input_has_state(self.id, fid) {
            return None;
        }
        match cx.js_dispatch_input_paste(self.id, fid, contents) {
            Ok(()) => {
                drain_light(cx);
                Some(EventResult::Consumed(None))
            }
            Err(e) => {
                cx.editor
                    .set_error(format!("plugin {} input paste failed: {e}", opts.label));
                Some(EventResult::Consumed(None))
            }
        }
    }

    /// 节点焦点路由:焦点在 button/input 时按键直接路由,不经过容器级 onKey。
    ///
    /// 返回 `None` = 该键不归节点处理(调用方继续自己的 onKey)。
    pub fn node_key(&mut self, key: &PluginKey, cx: &mut Context) -> Option<EventResult> {
        let fid = self.focus.as_ref()?;
        match key.name.as_str() {
            // Enter:multiline input → 插入换行(dispatch_input_key 消费,不触发 onKey/提交);
            // 否则 input → onKey("Enter");button → onPress
            "Enter" => {
                if cx.js_input_has_state(self.id, fid)
                    && cx.js_input_is_multiline(self.id, fid)
                    && cx.js_dispatch_input_key(self.id, fid, &key.name).is_ok()
                {
                    drain_light(cx);
                    return Some(EventResult::Consumed(None));
                }
                let event = if cx.js_input_has_state(self.id, fid) {
                    Some(key.name.as_str())
                } else {
                    None
                };
                match cx.js_dispatch_node_event(self.id, fid, event) {
                    Ok(()) => {
                        drain_light(cx);
                        return Some(EventResult::Consumed(None));
                    }
                    Err(err) => {
                        // 失败可见:dispatch 的调用点用的是 is_ok()(失败 = 不消费按键),
                        // 错误若只往上传就会被**静默吞掉** —— 权限拒绝/插件抛错的表现
                        // 会变成"按了没反应"。这里上屏(Error)后继续冒泡。
                        drain_light(cx);
                        cx.editor.set_error(format!("{err}"));
                    }
                }
            }
            // 水平方向键/Home/End:input 光标移动(input_edit 对这些键返回 None,不触发 onChange)
            "Left" | "Right" | "Home" | "End" => {
                if cx.js_input_has_state(self.id, fid)
                    && cx.js_dispatch_input_key(self.id, fid, &key.name).is_ok()
                {
                    drain_light(cx);
                    return Some(EventResult::Consumed(None));
                }
            }
            // Up/Down:multiline input → 光标行间移动;否则候选导航(走 onKey)
            "Up" | "Down" => {
                if cx.js_input_has_state(self.id, fid) && cx.js_input_is_multiline(self.id, fid) {
                    if cx.js_dispatch_input_key(self.id, fid, &key.name).is_ok() {
                        drain_light(cx);
                        return Some(EventResult::Consumed(None));
                    }
                } else if cx.js_input_has_state(self.id, fid)
                    && cx
                        .js_dispatch_node_event(self.id, fid, Some(&key.name))
                        .is_ok()
                {
                    drain_light(cx);
                    return Some(EventResult::Consumed(None));
                } else if !cx.js_input_has_state(self.id, fid) {
                    // 失败可见(同上):非 input 节点的 onKey 抛错/被权限拒绝时也要上屏
                    drain_light(cx);
                }
            }
            // 编辑键:input → dispatch_input_key(改值 + onChange);否则(button)→ onKey
            key_name
                if key_name.chars().count() == 1
                    || key_name == "Backspace"
                    || key_name == "Delete" =>
            {
                if cx.js_input_has_state(self.id, fid) {
                    if cx.js_dispatch_input_key(self.id, fid, &key.name).is_ok() {
                        drain_light(cx);
                        return Some(EventResult::Consumed(None));
                    }
                } else if cx
                    .js_dispatch_node_event(self.id, fid, Some(&key.name))
                    .is_ok()
                {
                    drain_light(cx);
                    return Some(EventResult::Consumed(None));
                } else {
                    drain_light(cx);
                }
            }
            _ => {}
        }
        None
    }

    /// 当前文档快照。弹窗是模态层(打开期间文档不变),面板非模态(每次按键重新序列化)。
    pub fn command_context(cx: &mut Context) -> CommandContext {
        let (view, doc) = helix_view::current_ref!(cx.editor);
        let text = doc.text();
        let primary = doc.selection(view.id).primary();
        let pos = primary.cursor(text.slice(..));
        let line = text.char_to_line(pos);
        let col = pos - text.line_to_char(line);
        let anchor_line = text.char_to_line(primary.anchor);
        let head_line = text.char_to_line(primary.head);
        CommandContext {
            path: doc.path().map(|p| p.to_string_lossy().into_owned()),
            text: text.to_string(),
            cursor: (line, col),
            selection: (
                (anchor_line, primary.anchor - text.line_to_char(anchor_line)),
                (head_line, primary.head - text.line_to_char(head_line)),
            ),
            docs: vec![],
        }
    }

    /// onKey 之后的收尾:应用游标/编辑/装饰、刷消息、即时应用 UI 请求。
    ///
    /// 顺序不能变:编辑在 `surface_key_dispatch` 之后同步应用,否则会拖到下一次按键。
    pub fn drain_after_onkey(cx: &mut Context, opts: SurfaceOpts) {
        let st = cx.session_state();
        let cursor_reqs = st
            .as_deref()
            .map(helix_js::take_cursor_requests_in)
            .unwrap_or_default();
        if !cursor_reqs.is_empty() {
            if let Err(err) = apply_cursor_requests(cx.editor, &cursor_reqs) {
                cx.editor
                    .set_error(format!("plugin {} cursor failed: {err}", opts.label));
            }
        }
        let edits = st
            .as_deref()
            .map(helix_js::take_edits_in)
            .unwrap_or_default();
        if !edits.is_empty() {
            if let Err(err) = apply_plugin_edits(cx.editor, &edits) {
                cx.editor
                    .set_error(format!("plugin {} edit failed: {err}", opts.label));
            }
        }
        let decorations = st
            .as_deref()
            .map(helix_js::take_decorations_in)
            .unwrap_or_default();
        if !decorations.is_empty() {
            if let Err(err) = apply_plugin_decorations(cx.editor, &decorations) {
                cx.editor
                    .set_error(format!("plugin {} decorations failed: {err}", opts.label));
            }
        }
        let msgs = st
            .as_deref()
            .map(helix_js::take_messages_in)
            .unwrap_or_default();
        if !msgs.is_empty() {
            cx.editor.set_status(msgs.join(" "));
        }
        // onKey 里发起的 UI 请求(open_file / move_panel / open_terminal 等)即时应用——
        // 否则请求搁置到下一个 :命令才被 drain
        let reqs = st
            .as_deref()
            .map(helix_js::take_ui_requests_in)
            .unwrap_or_default();
        if let Err(err) = apply_ui_requests(cx.js.as_deref_mut(), reqs) {
            cx.editor.set_error(err.to_string());
        }
    }
}

/// 节点事件/粘贴之后的轻量 drain:只刷消息 + 即时应用 UI 请求(不动游标/编辑/装饰)。
fn drain_light(cx: &mut Context) {
    let st = cx.session_state();
    let msgs = st
        .as_deref()
        .map(helix_js::take_messages_in)
        .unwrap_or_default();
    if !msgs.is_empty() {
        cx.editor.set_status(msgs.join(" "));
    }
    let reqs = st
        .as_deref()
        .map(helix_js::take_ui_requests_in)
        .unwrap_or_default();
    if let Err(err) = apply_ui_requests(cx.js.as_deref_mut(), reqs) {
        cx.editor.set_error(err.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_protocol::{diff_frame, UiNode, UiNodeKind};

    #[test]
    fn surface_cache_keeps_live_state_until_drop() {
        let cache = JsSurfaceCache::default();
        let mut surface = JsSurface::new(1);
        surface.surface_cache = cache.clone();
        surface.cache_id = cache.alloc_id();
        let id = surface.cache_id;
        cache.with_state_mut(id, |state| {
            state.lines = vec![StyledLine::plain("a")];
            state.proxy = Some(PatchSurface::new(1));
        });
        for _ in 0..MAX_CACHED_SURFACES + 4 {
            let _ = cache.alloc_id();
        }
        // 大量其它 surface 分配不会淘汰存活实例的渲染/代理状态。
        assert_eq!(cache.with_state(id, |state| state.lines.len()), 1);
        assert!(cache.with_state(id, |state| state.proxy.is_some()));
        assert!(cache.inner.borrow().entries.contains_key(&id));
        drop(surface);
        assert!(!cache.inner.borrow().entries.contains_key(&id));
        assert_eq!(cache.inner.borrow().entries.len(), MAX_CACHED_SURFACES + 4);
    }

    #[test]
    fn missing_surface_state_degrades_without_panicking() {
        let cache = JsSurfaceCache::default();
        assert_eq!(cache.with_state(999, |state| state.lines.len()), 0);
        cache.with_state_mut(999, |state| state.lines.push(StyledLine::plain("x")));
        assert_eq!(cache.with_state(999, |state| state.lines.len()), 0);
        assert!(!cache.inner.borrow().entries.contains_key(&999));
    }

    #[test]
    fn hit_map_cache_keys_revision_and_evicts_lru() {
        let mut cache = JsHitMapCache::default();
        let first = cache.alloc_id();
        assert!(cache.hit_at(first, 1, 0, 0).is_none());
        cache.put(first, 1, vec![("a".into(), Rect::new(0, 0, 1, 1))]);
        assert_eq!(cache.hit_at(first, 1, 0, 0), Some(Some("a".into())));
        assert_eq!(cache.hit_at(first, 1, 5, 5), Some(None));
        assert!(cache.hit_at(first, 2, 0, 0).is_none());

        let others: Vec<u64> = (0..MAX_CACHED_SURFACES - 1)
            .map(|_| {
                let id = cache.alloc_id();
                cache.put(id, 1, Vec::new());
                id
            })
            .collect();
        assert!(cache.hit_at(first, 1, 0, 0).is_some());
        let newest = cache.alloc_id();
        cache.put(newest, 1, Vec::new());
        assert_eq!(cache.entries.len(), MAX_CACHED_SURFACES);
        assert!(cache.entries.contains_key(&first));
        assert!(!cache.entries.contains_key(&others[0]));
        assert!(cache.entries.contains_key(&newest));
    }

    fn opts() -> SurfaceOpts {
        SurfaceOpts {
            collect_focusables: true,
            reset_missing_focus: true,
            auto_focus_first: true,
            label: "popup",
        }
    }

    #[test]
    fn patch_surface_refresh_skips_js_host_and_keeps_focus() {
        let mut surface = JsSurface::new(11);
        let tree = UiNode::new("root", UiNodeKind::Col { gap: 0 }).with_children(vec![
            UiNode::new(
                "title",
                UiNodeKind::Text {
                    text: "patched".into(),
                    style: None,
                },
            ),
            UiNode::new(
                "btn",
                UiNodeKind::Button {
                    label: "Run".into(),
                    disabled: false,
                    style: None,
                },
            ),
        ]);
        surface
            .apply_patch_batch(diff_frame(11, 1, None, Some(&tree)), opts())
            .unwrap();
        // No JS host exists; proxy refresh must succeed without calling JS.
        surface.refresh_global(None, (30, 6), opts());
        let text: String = surface
            .lines()
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.text.as_str()))
            .collect();
        assert!(text.contains("patched"), "{text:?}");
        assert_eq!(surface.focus.as_deref(), Some("btn"));
        assert!(surface.is_proxy());
    }
}
