// Each component declares its own size constraints and gets fitted based on its parent.
// Q: how does this work with popups?
// cursive does compositor.screen_mut().add_layer_at(pos::absolute(x, y), <component>)
use helix_core::Position;
use helix_view::graphics::{CursorKind, Rect};

use tui::buffer::Buffer as Surface;

pub type Callback = Box<dyn FnOnce(&mut Compositor, &mut Context)>;
pub type SyncCallback = Box<dyn FnOnce(&mut Compositor, &mut Context) + Sync>;

// Cursive-inspired
pub enum EventResult {
    Ignored(Option<Callback>),
    Consumed(Option<Callback>),
}

/// pane 操作只有两档：普通/锁定。
///
/// `C-w` 进入 `Pane`，`C-g` 进入 `Locked`。尺寸调整与滚动不再占用独立
/// 顶层模式，而是 `Pane` 内部的前缀：`r` 进入 resize，`y` 进入 scroll。
/// 旧的 `C-n` / `C-y` 顶层入口已删除；`C-h` 仅保留为进/出 Pane 的兼容键。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaneMode {
    Normal,
    /// 除 `C-g` 外全部放行给当前叶子
    Locked,
    /// 聚焦 / 分屏 / 关闭 / 全屏 / 最小化 / resize / scroll
    Pane,
}

/// `Pane` 内部前缀。不单独对外暴露成顶层模式。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum PanePrefix {
    #[default]
    None,
    Resize,
    Scroll,
}

/// `split_active_leaf` 要往新叶里放什么。
///
/// 统一分屏入口只描述"内容来源"，不描述具体键位：
/// - `CurrentDoc`：当前活动叶的 doc（`hsplit`/`vsplit`、Pane `d`/`v`）
/// - `Scratch`：新建 scratch doc（`*_new`、Pane `n`）
/// - `Area`：整区域/根组按固定尺寸切（Pane `D`/`R`）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SplitKind {
    CurrentDoc,
    Scratch,
    Area { size: u16 },
}

use crate::job::Jobs;
use crate::ui::picker;
use crate::ui::plugin_panel::PanelSide;
use helix_view::Editor;

use helix_view::document::Mode;
pub use helix_view::input::Event;

pub struct Context<'a> {
    pub editor: &'a mut Editor,
    pub scroll: Option<usize>,
    pub jobs: &'a mut Jobs,
    /// JS 宿主(Phase D-1)。
    ///
    /// **刻意是 `Option`**:本仓既有语义是"没有宿主 ⇒ 没有 JS ⇒ 走原路径" ——
    /// 36 个构造点(18 个集成测试 + 6 个生产 + 其余)本来就没有宿主,填 `None` 行为零变化。
    ///
    /// 为什么把宿主放进 `Context`:它是 helix-term 里"一次命令/一帧"的公共载体。
    /// 宿主一旦跟着 `cx` 走,`cx.js` 就是 **`&mut JsHost`** ⇒ 同一棵调用树里再次拿它
    /// 是**借用检查期**的错(而不是 JS 回调里那句 `RefCell` 借用冲突的 panic)。
    /// 见 `docs/superpowers/plans/2026-10-14-js-host-phaseD-and-boundary.md` §T1/D-1。
    pub js: Option<&'a mut helix_js::host::JsHost>,
}

impl Context<'_> {
    /// 在宿主上执行 `f`;没有宿主 ⇒ `None`(不建宿主、不借引擎)。
    ///
    /// D-2 的“有 cx 的调用点”统一走这里:拿到的是 **`&mut JsHost`**,
    /// 所以同一个 `cx` 在同一时刻只能有一条 JS 入口路径 —— 重入在编译期就过不去。
    ///
    /// 没有宿主时的**唯一一条 legacy 回退**是显式写在调用点的
    /// (`None => helix_js::xxx(...)`,即那层隐式活性宿主解析)。它的定位是
    /// “没有 `cx` 的调用点”与跨线程通道,不是“有 cx 但懒得传宿主”。
    pub fn with_js<T>(&mut self, f: impl FnOnce(&mut helix_js::host::JsHost) -> T) -> Option<T> {
        self.js.as_deref_mut().map(f)
    }

    /// 本会话的宿主态句柄：优先 `cx.js`，否则读 `Editor` 上的会话扩展槽。
    pub(crate) fn session_state(&self) -> Option<std::rc::Rc<helix_js::host::HostState>> {
        self.js
            .as_deref()
            .map(|h| h.state_rc().clone())
            .or_else(|| crate::session_host::get(self.editor))
    }

    // ── D-2 的泵包装:有宿主走宿主(`&mut JsHost`),无宿主退回 legacy 隐式解析 ──
    //
    // 为什么包一层而不是在每个调用点写 match:调用点有近百个(ui/plugin_panel.rs
    // 一处就有 8 个分发点),match 糊在各处会把真正的改动淹掉;包装把“走哪条路”
    // 收敛到一处 ⇒ **legacy 分支只在这些包装里出现**。

    /// 渲染组件(有宿主 ⇒ `JsHost::render_component`,独占借用)
    pub fn js_render_component(
        &mut self,
        id: u64,
        width: u16,
        height: u16,
        focus: Option<&str>,
    ) -> anyhow::Result<helix_js::Content> {
        match self.session_state() {
            Some(st) => helix_js::render_component(&st, id, width, height, focus),
            None => Err(anyhow::anyhow!("no JS host in session")),
        }
    }

    /// 带输入签名缓存的组件渲染
    pub fn js_render_component_cached(
        &mut self,
        id: u64,
        width: u16,
        height: u16,
        focus: Option<&str>,
        sig: &str,
    ) -> anyhow::Result<helix_js::Content> {
        match self.session_state() {
            Some(st) => helix_js::render_component_cached(&st, id, width, height, focus, sig),
            None => Err(anyhow::anyhow!("no JS host in session")),
        }
    }

    /// 渲染弹窗
    pub fn js_render_popup(
        &mut self,
        id: u64,
        width: u16,
        height: u16,
        focus: Option<&str>,
    ) -> anyhow::Result<helix_js::Content> {
        match self.session_state() {
            Some(st) => helix_js::render_popup(&st, id, width, height, focus),
            None => Err(anyhow::anyhow!("no JS host in session")),
        }
    }

    /// 把按键送给节点回调(`onKey`/input 光标移动)
    /// `input` 节点是否有编辑状态；**必须**与 `js_dispatch_input_key` 用同一份宿主，
    /// 否则路由会判成"不是 input"（字符被当普通 onKey 丢掉，实测踩过）。
    pub fn js_input_has_state(&mut self, popup_id: u64, node_id: &str) -> bool {
        self.session_state()
            .is_some_and(|st| helix_js::input_has_state_in(&st, popup_id, node_id))
    }

    /// 同上（多行判定：Enter/Up/Down 是编辑键还是 onKey）
    pub fn js_input_is_multiline(&mut self, popup_id: u64, node_id: &str) -> bool {
        self.session_state()
            .is_some_and(|st| helix_js::input_is_multiline_in(&st, popup_id, node_id))
    }

    pub fn js_dispatch_input_key(
        &mut self,
        popup_id: u64,
        node_id: &str,
        key: &str,
    ) -> anyhow::Result<()> {
        match self.session_state() {
            Some(st) => helix_js::dispatch_input_key(&st, popup_id, node_id, key),
            None => Ok(()),
        }
    }

    /// 把粘贴文本送给节点回调(`onChange`)
    pub fn js_dispatch_input_paste(
        &mut self,
        popup_id: u64,
        node_id: &str,
        text: &str,
    ) -> anyhow::Result<()> {
        match self.session_state() {
            Some(st) => helix_js::dispatch_input_paste(&st, popup_id, node_id, text),
            None => Ok(()),
        }
    }

    /// 把节点事件(`onPress`/`onChange`)送给回调
    pub fn js_dispatch_node_event(
        &mut self,
        view_id: u64,
        node_id: &str,
        key: Option<&str>,
    ) -> anyhow::Result<()> {
        match self.session_state() {
            Some(st) => helix_js::dispatch_node_event(&st, view_id, node_id, key),
            None => Ok(()),
        }
    }

    /// 弹窗/面板节点按键(`onKey` + 节点路由)
    pub fn js_popup_key(
        &mut self,
        id: u64,
        key: &helix_js::PluginKey,
        ctx: &helix_js::CommandContext,
    ) -> anyhow::Result<helix_js::PopupKeyResult> {
        match self.session_state() {
            Some(st) => helix_js::popup_key(&st, id, key, ctx),
            None => Ok(helix_js::PopupKeyResult::Ignored),
        }
    }

    /// 组件节点上的鼠标/输入事件;返回 true = 插件消费了它
    pub fn js_emit_component_event(&mut self, id: u64, kind: &str, x: u16, y: u16) -> bool {
        self.session_state()
            .is_some_and(|st| helix_js::emit_component_event(&st, id, kind, x, y))
    }

    /// 终端按键钩子(`term-key`)
    pub fn js_emit_term_key(
        &mut self,
        pty_id: u64,
        code: &str,
        shift: bool,
        ctrl: bool,
        alt: bool,
    ) -> Option<helix_js::TermKeyDecision> {
        self.session_state()
            .and_then(|st| helix_js::emit_term_key(&st, pty_id, code, shift, ctrl, alt))
    }

    /// 终端显示模式通知(`term-mode-change`)
    pub fn js_emit_term_mode(&mut self, pty_id: u64, mode: &str) {
        if let Some(st) = self.session_state() {
            helix_js::emit_term_mode_in(&st, pty_id, mode);
        }
    }

    /// 终端尺寸通知(`term-resize`)
    pub fn js_emit_term_resize(&mut self, pty_id: u64, rows: u16, cols: u16) {
        if let Some(st) = self.session_state() {
            helix_js::emit_term_resize_in(&st, pty_id, rows, cols);
        }
    }

    /// Waits on all pending jobs, and then tries to flush all pending write
    /// operations for all documents.
    pub fn block_try_flush_writes(&mut self) -> anyhow::Result<()> {
        tokio::task::block_in_place(|| helix_lsp::block_on(self.jobs.finish(self.editor, None)))?;
        tokio::task::block_in_place(|| helix_lsp::block_on(self.editor.flush_writes()))?;
        Ok(())
    }
}

pub trait Component: Any + AnyComponent {
    /// Process input events, return true if handled.
    fn handle_event(&mut self, _event: &Event, _ctx: &mut Context) -> EventResult {
        EventResult::Ignored(None)
    }

    /// Process an event with the viewport this component was rendered in.
    ///
    /// Scene-aware dispatch passes the same geometry used for `render`, so
    /// components can derive hit testing without caching layout state.
    fn handle_event_in(&mut self, event: &Event, _area: Rect, cx: &mut Context) -> EventResult {
        self.handle_event(event, cx)
    }

    /// Render an overlay layer and report the geometry it used, so event
    /// dispatch can reuse the last painted frame without recomputing layout.
    fn render_overlay(
        &mut self,
        area: Rect,
        frame: &mut Surface,
        cx: &mut Context,
    ) -> Option<helix_view::scene::OverlayFrame> {
        self.render(area, frame, cx);
        None
    }

    fn handle_event_overlay(
        &mut self,
        event: &Event,
        area: Rect,
        _frame: Option<helix_view::scene::OverlayFrame>,
        cx: &mut Context,
    ) -> EventResult {
        self.handle_event_in(event, area, cx)
    }
    // , args: ()

    /// Should redraw? Useful for saving redraw cycles if we know component didn't change.
    fn should_update(&self) -> bool {
        true
    }

    /// Render the component onto the provided surface.
    fn render(&mut self, area: Rect, frame: &mut Surface, ctx: &mut Context);

    /// Get cursor position and cursor kind.
    fn cursor(&self, _area: Rect, _ctx: &Editor) -> (Option<Position>, CursorKind) {
        (None, CursorKind::Hidden)
    }

    /// May be used by the parent component to compute the child area.
    /// viewport is the maximum allowed area, and the child should stay within those bounds.
    ///
    /// The returned size might be larger than the viewport if the child is too big to fit.
    /// In this case the parent can use the values to calculate scroll.
    fn required_size(&mut self, _viewport: (u16, u16)) -> Option<(u16, u16)> {
        None
    }

    /// 首次渲染时内容希望占用的滚动行（例如 Markdown 预览定位到光标块）。
    /// 外层滚动容器（`Popup`）只在第一帧采用该值，之后完全交给用户滚动。
    fn initial_scroll(&mut self, _area: Rect) -> Option<usize> {
        None
    }

    fn type_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }

    fn id(&self) -> Option<&'static str> {
        None
    }

    /// 该组件占用的**键位作用域**（`helix.keymap.scope` 声明的名字，B 阶段）。
    ///
    /// 名字在**构造组件时**就随 `OpenPopupReq/OpenPanelReq.scope` 带下来了（见
    /// `PluginPopup::with_scope`）—— 不在渲染期反查宿主：多宿主下会查错表（实测踩过）。
    fn key_scope(&self) -> Option<String> {
        None
    }

    /// 打开这个层时是否**保留** `Pane` 平级模式。
    ///
    /// 普通弹窗/菜单要求“弹窗出现时退出平级模式”，否则路由先被 `pane_mode_key`
    /// 吃掉、弹窗收不到键。但 which-key 的底部提示层是**非模态展示**：它打开时
    /// 不能把 Pane 模式踢掉，否则 `C-w` 之后的快捷键全部失效，提示也永远停在 C-w。
    fn keep_pane_mode(&self) -> bool {
        false
    }

    /// 组件对 Esc 键的显式语义声明（Scene/FocusPath 统一读取）。
    fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
        helix_view::scene::EscBehavior::Default
    }

    /// 组件对 Tab 键的显式语义声明。
    fn tab_behavior(&self) -> helix_view::scene::TabBehavior {
        helix_view::scene::TabBehavior::Default
    }

    /// 是否为输入态覆盖层（命令行/提示/选择器/菜单/补全）；终端/面板等叶子式内容返回 false。
    fn is_input_layer(&self) -> bool {
        true
    }

    /// 是否为底部 UI 层（命令行 prompt/picker）：渲染与光标区域缩一行。
    fn is_bottom_ui(&self) -> bool {
        false
    }

    /// Esc 场景按键处理；`None` 表示该组件未迁移，继续走旧的 `handle_event` 分支。
    fn handle_esc(
        &mut self,
        _key: &helix_view::input::KeyEvent,
        _cx: &mut Context,
    ) -> Option<EventResult> {
        None
    }

    /// Tab/Shift-Tab 场景按键处理；`None` 表示未迁移。
    fn handle_tab(
        &mut self,
        _key: &helix_view::input::KeyEvent,
        _cx: &mut Context,
    ) -> Option<EventResult> {
        None
    }

    /// 内容协议视图（Phase A 影子层）。没实现 `Displayable` 的组件返回 `None`，
    /// 布局树会把它当作 `ContentKind::Custom`。
    fn as_displayable(&self) -> Option<&dyn crate::ui::displayable::Displayable> {
        None
    }

    /// 内容若像 buffer 一样绑定文本视图，返回只读身份。
    fn as_buffer_like(&self) -> Option<&dyn crate::ui::displayable::BufferLike> {
        None
    }

    /// 焦点钩子需要可变 Displayable；默认内容没有钩子。
    fn as_displayable_mut(&mut self) -> Option<&mut dyn crate::ui::displayable::Displayable> {
        None
    }
}

/// 统一 Esc/Tab 场景分发：迁移后的组件实现 [`Component::handle_esc`] /
/// [`Component::handle_tab`]；返回 `None` 时调用方继续旧的事件路径，保持兼容。
pub(crate) fn dispatch_scene_focus_key(
    component: &mut dyn Component,
    event: &Event,
    cx: &mut Context,
) -> Option<EventResult> {
    let Event::Key(key) = event else {
        return None;
    };
    match key.code {
        helix_view::input::KeyCode::Esc => component.handle_esc(key, cx),
        helix_view::input::KeyCode::Tab => component.handle_tab(key, cx),
        _ => None,
    }
}

/// 布局标签条组件 id：JS 侧经 set_component_render(TABBAR_ID, fn) 注册视图回调，
/// compositor 渲染时在屏幕顶部画 1 行（未注册 → 树占满）。
pub const TABBAR_ID: u64 = 0x7ABB_0001;

fn overlay_meta(layer: &dyn Component) -> helix_view::scene::SceneOverlay {
    helix_view::scene::SceneOverlay {
        id: layer.id().map(str::to_string),
        type_name: layer.type_name().to_string(),
        scope: layer.key_scope(),
        keep_pane_mode: layer.keep_pane_mode(),
        is_input_layer: layer.is_input_layer(),
        is_bottom_ui: layer.is_bottom_ui(),
        esc: layer.esc_behavior(),
        tab: layer.tab_behavior(),
        frame: None,
    }
}

pub struct Compositor {
    /// 瞬态覆盖层（弹窗/菜单/提示）——不参与布局，渲染在主区域之上。
    /// 组件句柄与 `SceneOverlay` 元数据由 session 扩展槽持有，compositor
    /// 只保留共享 handle 的克隆。
    session_layers: crate::session_layers::SessionLayers,
    /// 主区域布局树：编辑器/终端/面板都是叶子（tmux 式二分树）
    main_tree: crate::ui::layout::LayoutTree,
    area: Rect,
    /// Last rendered viewport; event coordinates are expressed in this space.
    render_area: Rect,

    pub(crate) last_picker: Option<Box<dyn Component>>,
    pub(crate) full_redraw: bool,
    /// 顶层 pane 模式：Normal / Locked / Pane
    pub(crate) pane_mode: PaneMode,
    /// `Pane` 内部前缀：resize / scroll
    pub(crate) pane_prefix: PanePrefix,
    /// `C-w a` 激活的标签聚焦状态；`None` = 不在标签选择中
    pane_labels: Option<crate::ui::pane_labels::PaneLabels>,
    /// 最近一帧主区域（标签按这里的几何绘制）
    tree_area: Rect,
    /// 标签条脏格 diff 渲染器
    tabbar_diff: crate::ui::comp_layout::DiffRenderer,
    /// 下一次 `sync_layout_cache` 要带的种类(`set_layout_change_kind` 写入,读完即清)。
    /// 种类存在**变更发生的那一层**(而不是宿主字段):谁标谁用,不用隔着共享状态"先 set 再 emit"。
    layout_change_stash: Option<&'static str>,
    /// `layout-change` 的投递模式,来自 `editor.config().js_layout_change_batch`
    /// (帧首/事件首刷新 ⇒ 配置热重载后即时生效)。`false` = 逐点发(默认),`true` = 攒到帧首批量发。
    layout_change_batch: bool,
    /// 批量模式下的待发意图(每项 = 一次 `sync_layout_cache`;`None` = 该次没标种类)。
    /// 逐点模式下**恒为空**。
    pending_layout_changes: Vec<Option<&'static str>>,
    /// 上一帧的"调试是否暂停"（用于"暂停瞬间弹一次 Debug 键位提示"）
    last_debug_paused: bool,
    /// 上一次暂停期间的 dapui 焦点（焦点切换时刷新调试键提示）
    last_debug_panel_focus: Option<bool>,
    /// 上一次已通知的内容；focus 变化时触发 on_blur/on_focus 与事件
    last_focused_content: Option<crate::ui::content::ContentId>,
    /// 当前 active 的 workspace（user / debug）
    active_workspace: WorkspaceKind,
    /// 另一个 workspace（只有调试期间存在）
    inactive_workspace: Option<StoredWorkspace>,
    /// 缓存上一帧构建的统一场景（overlay/layout/focus/mode 的只读视图）。
    scene_cache: std::cell::RefCell<Option<(SceneCacheKey, std::rc::Rc<helix_view::scene::Scene>)>>,
    /// 布局/overlay/focus/模式变更后置脏，查询或下一帧重新构建。
    scene_dirty: std::cell::Cell<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct SceneCacheKey {
    area: Rect,
    debug_paused: bool,
    terminal_insert: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorkspaceKind {
    User,
    Debug,
}

/// 暂存的一个 workspace。
struct StoredWorkspace {
    kind: WorkspaceKind,
    tree: crate::ui::layout::LayoutTree,
    /// 该 workspace 的主编辑器（未认领 view）状态
    view: Option<SavedEditorView>,
}

#[derive(Clone)]
struct SavedEditorView {
    id: helix_view::ViewId,
    view: helix_view::view::View,
    selection: helix_core::Selection,
    offset: helix_view::view::ViewPosition,
}

/// 状态栏是否按“聚焦”样式渲染。
///
/// 主 EditorView（`editor`）和 split 出来的 BufferLeaf（`buffer`）都算聚焦；
/// terminal / panel 聚焦时状态栏仍显示编辑器文档，保持 `ui.statusline.inactive`。
fn statusline_focused(active_leaf_type: &str) -> bool {
    matches!(active_leaf_type, "editor" | "buffer")
}

impl Compositor {
    pub fn new(area: Rect) -> Self {
        Self {
            main_tree: Default::default(),
            session_layers: Default::default(),
            area,
            render_area: area,
            last_picker: None,
            full_redraw: false,
            pane_mode: PaneMode::Normal,
            pane_prefix: PanePrefix::None,
            pane_labels: None,
            tree_area: area,
            last_debug_paused: false,
            last_debug_panel_focus: None,
            last_focused_content: None,
            tabbar_diff: Default::default(),
            layout_change_stash: None,
            layout_change_batch: false,
            pending_layout_changes: Vec::new(),
            active_workspace: WorkspaceKind::User,
            inactive_workspace: None,
            scene_cache: std::cell::RefCell::new(None),
            scene_dirty: std::cell::Cell::new(true),
        }
    }

    /// 把本 compositor 的 overlay handle 挂到编辑器会话扩展槽。
    pub(crate) fn bind_session_layers(&self, editor: &mut Editor) {
        crate::session_layers::bind(editor, &self.session_layers);
    }

    /// 共享的 session overlay 层 handle（测试/会话挂接用）。
    #[cfg(test)]
    pub(crate) fn session_layers(&self) -> crate::session_layers::SessionLayers {
        self.session_layers.clone()
    }

    /// 当前平级模式(状态栏指示与集成测试用)
    pub fn pane_mode(&self) -> PaneMode {
        self.pane_mode
    }

    pub fn size(&self) -> Rect {
        self.area
    }

    pub fn resize(&mut self, area: Rect) {
        self.area = area;
        self.render_area = area;
        self.pane_labels = None;
        self.session_layers.with_mut(|stack| {
            for entry in stack.iter_mut() {
                entry.meta.frame = None;
            }
        });
        self.invalidate_scene();
    }

    fn invalidate_scene(&self) {
        self.scene_dirty.set(true);
    }

    /// 组件的 Esc/Tab/scope/keep_pane 元数据可能随状态变化（如 Ibuffer 输入模式），
    /// 事件/渲染入口按需刷新 overlay meta，同时保留最近渲染的 `frame` 几何。
    fn refresh_layer_metadata(&mut self) {
        let mut changed = false;
        self.session_layers.with_mut(|stack| {
            for entry in stack.iter_mut() {
                let frame = entry.meta.frame;
                let mut meta = overlay_meta(entry.component.as_ref());
                meta.frame = frame;
                if entry.meta != meta {
                    entry.meta = meta;
                    changed = true;
                }
            }
        });
        if changed {
            self.invalidate_scene();
        }
    }

    /// 返回缓存的统一场景；脏时按当前几何/overlay/焦点重建。
    pub(crate) fn cached_scene(
        &self,
        area: Rect,
        debug_paused: bool,
        terminal_insert: bool,
    ) -> std::rc::Rc<helix_view::scene::Scene> {
        let key = SceneCacheKey {
            area,
            debug_paused,
            terminal_insert,
        };
        if !self.scene_dirty.get() {
            if let Some((cached_key, scene)) = self.scene_cache.borrow().as_ref() {
                if *cached_key == key {
                    return std::rc::Rc::clone(scene);
                }
            }
        }
        let scene = std::rc::Rc::new(self.scene_snapshot(area, debug_paused, terminal_insert));
        *self.scene_cache.borrow_mut() = Some((key, std::rc::Rc::clone(&scene)));
        self.scene_dirty.set(false);
        scene
    }

    /// Scene for overlay/panes queries: reuse the clean scene when it covers the
    /// last rendered viewport (query consumers read overlays/leaves/groups/focus,
    /// independent of mode flags), or rebuild for that viewport.
    fn cached_scene_query(&self) -> std::rc::Rc<helix_view::scene::Scene> {
        if !self.scene_dirty.get() {
            if let Some((key, scene)) = self.scene_cache.borrow().as_ref() {
                if key.area == self.render_area {
                    return std::rc::Rc::clone(scene);
                }
            }
        }
        self.cached_scene(self.render_area, false, false)
    }

    fn refresh_scene_cache(&mut self, area: Rect, debug_paused: bool) {
        let terminal_insert = self.terminal_passthrough();
        let key = SceneCacheKey {
            area,
            debug_paused,
            terminal_insert,
        };
        let scene = self.scene_snapshot(area, debug_paused, terminal_insert);
        *self.scene_cache.borrow_mut() = Some((key, std::rc::Rc::new(scene)));
        self.scene_dirty.set(false);
    }

    /// Add a layer to be rendered in front of all existing layers.
    pub fn push(&mut self, mut layer: Box<dyn Component>) {
        self.invalidate_scene();
        // 打开弹窗/菜单时自动退模式:不退出的话弹窗按键会被 pane_mode_key 吞掉。
        // `keep_pane_mode` 是显式例外（which-key 的底部提示层）：它只展示、不抢键。
        if self.pane_mode != PaneMode::Normal && layer.id().is_some() && !layer.keep_pane_mode() {
            self.pane_mode = PaneMode::Normal;
            self.pane_prefix = PanePrefix::None;
            self.pane_labels = None;
            // 全局镜像：`:keys` 这类拿不到 compositor 的命令要读它
            crate::input_router::set_current_pane_mode(PaneMode::Normal);
        }
        // immediately clear last_picker field to avoid excessive memory
        // consumption for picker with many items
        if layer.id() == Some(picker::ID) {
            self.last_picker = None;
        }
        let size = self.size();
        // trigger required_size on init
        layer.required_size((size.width, size.height));
        let meta = overlay_meta(layer.as_ref());
        self.session_layers
            .with_mut(|stack| stack.push(meta, layer));
    }

    /// Replace a component that has the given `id` with the new layer and if
    /// no component is found, push the layer normally.
    pub fn replace_or_push<T: Component>(&mut self, id: &'static str, layer: T) {
        self.invalidate_scene();
        let mut layer = Some(layer);
        let replaced = self.session_layers.with_mut(|stack| {
            let Some(index) = stack.position_id(id).or_else(|| {
                stack
                    .iter()
                    .position(|entry| entry.component.id() == Some(id))
            }) else {
                return false;
            };
            let layer = layer.take().expect("replacement layer present");
            let meta = overlay_meta(&layer);
            stack.replace(index, meta, Box::new(layer));
            true
        });
        if replaced {
            return;
        }
        let layer = layer.expect("replacement layer kept when not in overlay stack");
        self.push(Box::new(layer))
    }

    pub fn pop(&mut self) -> Option<Box<dyn Component>> {
        self.invalidate_scene();
        self.session_layers
            .with_mut(|stack| stack.pop().map(|entry| entry.component))
    }

    pub fn remove(&mut self, id: &'static str) -> Option<Box<dyn Component>> {
        self.invalidate_scene();
        self.session_layers.with_mut(|stack| {
            let idx = stack.position_id(id)?;
            Some(stack.remove(idx)?.component)
        })
    }

    pub fn remove_type<T: 'static>(&mut self, js: Option<&mut helix_js::host::JsHost>) {
        self.invalidate_scene();
        let type_name = std::any::type_name::<T>();
        self.session_layers.with_mut(|stack| {
            stack.retain(|entry| entry.component.type_name() != type_name);
        });
        // 布局树里的同类组件（如终端叶子）也移除
        self.main_tree.remove_component_type::<T>();
        self.sync_layout_cache(js);
    }

    /// 按插件面板实例 id 关闭面板(布局树路径)。
    /// 面板住在树里(rail 叶子或普通叶子),所以先找叶子再关 ——
    /// `close_panel` / 面板状态自愈 / Esc 关闭三条路径共用这一处。
    /// 按弹层实例 id 移除 JS 弹层(`helix.close_popup` 的宿主侧)。
    ///
    /// 为什么不能 `pop()`:弹层可能不在栈顶(异层并存/被别的层压住),`pop` 会误伤。
    /// 为什么不能按 layer 名:`Compositor::remove` 收 `&'static str`,而 JS 传来的
    /// 层名是运行期字符串 —— 按组件内的实例 id 找更稳。
    pub fn close_popup_by_id(&mut self, id: u64) -> bool {
        self.invalidate_scene();
        use crate::ui::plugin_popup::PluginPopup;
        self.session_layers.with_mut(|stack| {
            let Some(pos) = stack.iter().position(|entry| {
                entry
                    .component
                    .as_any()
                    .downcast_ref::<crate::ui::popup::Popup<PluginPopup>>()
                    .is_some_and(|p| p.contents().id() == id)
            }) else {
                return false;
            };
            stack.remove(pos);
            true
        })
    }

    pub fn close_panel_by_id(
        &mut self,
        id: u64,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        use crate::ui::plugin_panel::PluginPanel;
        if let Some(leaf) = self.main_tree.find_leaf_id::<PluginPanel>(|p| p.id() == id) {
            // rail 面板要走 close_rail(remove 对 rail 免疫)
            if !self.close_rail(leaf, js.as_deref_mut()) {
                self.remove_leaf(leaf, js.as_deref_mut());
            }
            self.sync_layout_cache(js);
            return true;
        }

        // 面板在 inactive 的 debug 工作区：直接在那棵树里摘掉，不要把用户切过去。
        if let Some(other) = self.inactive_workspace.as_mut() {
            if other.kind == WorkspaceKind::Debug {
                if let Some(leaf) = other.tree.find_leaf_id::<PluginPanel>(|p| p.id() == id) {
                    if other.tree.is_rail(leaf) {
                        other.tree.take_rail();
                    } else {
                        other.tree.remove(leaf);
                    }
                    return true;
                }
            }
        }
        false
    }

    /// 按面板实例 id 改停靠边(move_panel 请求)。**面板住在布局树里**,
    /// 所以走树:rail 叶子换边 = 取出组件→按新边重新注册(保住宽度比例)。
    /// 旧实现查 `compositor.layers`,而面板不在那儿 → 恒 false,
    /// 于是 `move_panel` 永远报 "no panel with id"(见 plugin_panel.rs 的钉住测试)。
    pub fn set_panel_side(
        &mut self,
        id: u64,
        side: PanelSide,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        use crate::ui::plugin_panel::PluginPanel;
        let Some(leaf) = self.main_tree.find_leaf_id::<PluginPanel>(|p| p.id() == id) else {
            return false;
        };
        // 只有 rail 面板支持换边:非 rail 面板是普通叶分裂,换边会牵动布局树结构
        if !self.main_tree.is_rail(leaf) {
            return false;
        }
        let left = match side {
            PanelSide::Left => true,
            PanelSide::Right => false,
            // rail 只有左右两侧(register_panel 也只对 left/right 生效)
            PanelSide::Bottom => return false,
        };
        let ratio = self.main_tree.rail_ratio().unwrap_or(0.2);
        let Some(mut comp) = self.main_tree.take_rail_component() else {
            return false;
        };
        if let Some(panel) = comp.as_any_mut().downcast_mut::<PluginPanel>() {
            panel.set_side(side);
        } else {
            return false;
        }
        self.main_tree.register_rail(comp, left, ratio);
        self.sync_layout_cache(js);
        // 焦点跟到新的 rail 叶(旧 id 已被 prune 掉)
        if let Some(new_leaf) = self.main_tree.rail_leaf() {
            self.main_tree.focus(new_leaf);
        }
        true
    }
    pub fn handle_event(&mut self, event: &Event, cx: &mut Context) -> bool {
        // 投递模式从配置刷新:键盘路径可能在下一帧之前就改布局(批量模式下要按最新开关排队)
        self.refresh_layout_change_batch(cx);
        // 调试单键只在 dapui 面板聚焦时生效：每次按键前同步一次焦点，
        // 这样编辑器聚焦时 `n/c/p/r` 不会被调试层抢走。
        self.sync_debug_panel_focus(cx);
        self.refresh_layer_metadata();
        // Overlay dispatch classification comes from the unified Scene snapshot.
        let scene = self.cached_scene_query();
        // If it is a key event, a macro is being recorded, and a macro isn't being replayed,
        // push the key event to the recording.
        if let (Event::Key(key), Some((_, keys))) = (event, &mut cx.editor.macro_recording) {
            if cx.editor.macro_replaying.is_empty() {
                keys.push(*key);
            }
        }

        // ── 输入层路由（唯一决策点）──────────────────────────────────────────
        // 平级模式 / 调试层 / 前缀键的"谁先拿键"全部由 `input_router::plan()` 决定；
        // 这里只负责**执行**（它要 `&mut self` 与 `cx`，纯函数做不了）。
        let mut hint_page_key: Option<&helix_view::input::KeyEvent> = None;
        if let Event::Key(key) = event {
            // avy 标签激活时独占键盘：标签/取消之外一律取消，不进入常规模式分发。
            if self.pane_labels.is_some() {
                if matches!(key.code, helix_view::input::KeyCode::Esc) {
                    self.pane_labels = None;
                    if self.pane_mode == PaneMode::Pane {
                        self.pane_mode_hint(self.pane_mode, cx);
                    }
                    return true;
                }
                let target = self
                    .pane_labels
                    .as_ref()
                    .and_then(|labels| labels.target(key));
                self.pane_labels = None;
                if let Some(id) = target {
                    self.main_tree.focus(id);
                    self.sync_editor_focus(cx.editor);
                    self.sync_layout_cache(cx.js.as_deref_mut());
                    self.exit_pane_mode_on_plugin_focus(cx);
                }
                return true;
            }
            // 前缀键的"让路"条件只剩两条：输入态层在前、插入模式。
            // 终端直通不再在这里判断 —— 它已经是 `plan_layered` 里的一层（`Plan::Terminal`）。
            let allow_prefix = !self.input_layer_active() && cx.editor.mode() != Mode::Insert;
            let terminal_insert = self.terminal_passthrough();
            // Pane/Locked 模式默认吞掉所有键；但 which-key 的提示层是 keep_pane_mode
            // （非模态），C-f/C-b 在 Pane 模式里本来是空动作。把这两个翻页键先让给
            // 顶层提示层，提示层不消费时再回退给 pane_mode_key。
            use helix_view::input::{KeyCode, KeyModifiers};
            if self.pane_mode != PaneMode::Normal
                && scene.keep_pane_mode_active()
                && (matches!(key.code, KeyCode::PageDown | KeyCode::PageUp)
                    || (key.modifiers.contains(KeyModifiers::CONTROL)
                        && matches!(key.code, KeyCode::Char('f' | 'b'))))
            {
                hint_page_key = Some(key);
            }
            // 兼容旧 `C-h` Move：普通态进 Pane / Pane 内退出。
            // resize/scroll 只能从 Pane 内 `r`/`y` 进入（`pane_mode_key` 处理）。
            if allow_prefix && !terminal_insert && self.handle_legacy_pane_prefix(*key, cx) {
                return true;
            }
            // 上游 `C-w` 在 Window 模式内是 rotate；这里显式保留该语义。
            // 退出改 Esc/Enter；`C-p` 兼容别名仍可同键进出。
            if allow_prefix
                && !terminal_insert
                && self.pane_mode == PaneMode::Pane
                && key.modifiers.contains(KeyModifiers::CONTROL)
                && key.code == KeyCode::Char('w')
            {
                self.pane_cycle_or_stack(true, cx);
                return true;
            }
            match crate::input_router::plan_layered(
                self.pane_mode,
                cx.editor.is_debug_paused(),
                terminal_insert,
                *key,
                allow_prefix,
            ) {
                crate::input_router::Plan::Toggle(m) => {
                    self.set_pane_mode(
                        if self.pane_mode == m {
                            PaneMode::Normal
                        } else {
                            m
                        },
                        cx,
                    );
                    return true;
                }
                crate::input_router::Plan::Pop => {
                    self.set_pane_mode(PaneMode::Normal, cx);
                    return true;
                }
                crate::input_router::Plan::PaneKey(mode, _) => {
                    if hint_page_key.is_none() {
                        return self.pane_mode_key(mode, key, cx);
                    }
                    // 翻页键：继续走下面的图层路由，让 keep_pane_mode 提示层先处理。
                }
                crate::input_router::Plan::Debug(_cmd) => {
                    // 调试键交给编辑器叶子里的接管逻辑（它需要 commands::Context：
                    // count/register/callback 都在那一层），这里不重复实现。
                }
                // 终端直通：什么都不做 ⇒ 事件继续流向叶子（终端组件把键转给 PTY）
                crate::input_router::Plan::Terminal => {}
                crate::input_router::Plan::Pass => {}
            }
        }

        let mut callbacks = Vec::new();
        let mut consumed = false;

        // propagate events through the layers until we either find a layer that consumes it or we
        // run out of layers (event bubbling), starting at the front layer and then moving to the
        // background.
        let area = self.render_area;
        let bottom_ui = scene.bottom_ui_active();
        let overlay_count = scene.overlays.len();
        self.session_layers.with_mut(|stack| {
            for idx in (0..overlay_count).rev() {
                let Some(entry) = stack.get_mut(idx) else {
                    continue;
                };
                let Some(meta) = scene.overlays.get(idx) else {
                    continue;
                };
                let layer_area = Self::overlay_layer_area(area, bottom_ui, meta.is_bottom_ui);
                match entry
                    .component
                    .handle_event_overlay(event, layer_area, meta.frame, cx)
                {
                    EventResult::Consumed(Some(callback)) => {
                        callbacks.push(callback);
                        consumed = true;
                        break;
                    }
                    EventResult::Consumed(None) => {
                        consumed = true;
                        break;
                    }
                    EventResult::Ignored(Some(callback)) => {
                        callbacks.push(callback);
                    }
                    EventResult::Ignored(None) => {}
                };
            }
        });

        // 鼠标点击命中 → 换布局焦点（规格 §4.1：换焦点、保持当前模式）+ JS 视图层 component-event。
        // 放在 overlay 之后：顶层弹层消费的点击不再先改底层叶子焦点。
        if !consumed {
            if let Event::Mouse(mouse) = event {
                if self.handle_mouse_click(mouse, cx) {
                    consumed = true;
                }
            }
        }

        // 翻页键被让给提示层后，如果提示层没消费，仍然回退到 pane_mode_key，
        // 保证 Pane/Locked 模式原有行为不变。
        if !consumed {
            if let Some(key) = hint_page_key {
                consumed = self.pane_mode_key(self.pane_mode, key, cx);
            }
        }

        // 瞬态层未消费 → 布局树（活动叶子优先，忽略则编辑器叶子兜底）
        if !consumed {
            match self.main_tree.handle_event(event, cx) {
                EventResult::Consumed(Some(callback)) => {
                    callbacks.push(callback);
                    consumed = true;
                }
                EventResult::Consumed(None) => {
                    consumed = true;
                }
                EventResult::Ignored(Some(callback)) => {
                    callbacks.push(callback);
                }
                EventResult::Ignored(None) => {}
            }
        }

        // ── B 阶段（T4.4）：插件层的 **Esc 兜底**（**真·最后一道**）──
        //
        // 位置很关键：必须排在**布局树之后**。面板长在布局树里（不在 `layers`），
        // 放在前面就会抢在面板自己的 `onKey` 之前把 Esc 吃掉 —— 表现为
        // filetree 声明了 `esc: "blur"` 之后 Esc 只剩"焦点回编辑器"，**面板关不掉**
        // （实测 `filetree_reopen_after_esc` 红）。
        // 现在的语义：面板/弹层先拿 Esc（自己关/自己处理），谁都没消费才轮到"退一层"。
        //
        // **编辑器在 insert 模式时不走这条兜底**：insert 的 `Esc` 是"回 normal"，
        // 属于编辑器自己；被这里吃掉会**卡在 insert**，用户接着按 `i` 就真的把 "i"
        // 插进文档（实测症状：光标漂移 / 莫名多字符）。
        let editor_inserting = cx.editor.mode() == helix_view::document::Mode::Insert;
        if !consumed
            && !editor_inserting
            && matches!(event, Event::Key(k) if k.code == helix_view::input::KeyCode::Esc)
        {
            // 只对**叶子式**插件层（面板）有意义：弹层是模态的，焦点挪回编辑器后
            // 按键仍然先到弹层（它压在层栈顶上）⇒ "blur" 对弹层是空动作。
            // 弹层要"Esc 关闭"，请照旧在它的 `onKey` 里返回 "close"。
            let modal_plugin_layer = self.plugin_layer_count() > 0;
            if let Some(scope) = self.top_plugin_scope().filter(|_| !modal_plugin_layer) {
                let action = cx
                    .with_js(|h| helix_js::keymap_scope::esc_action(h.state(), &scope))
                    .unwrap_or_default();
                if action == helix_js::keymap_scope::EscAction::Blur {
                    let editor_leaf = 0;
                    if self.main_tree.active() != editor_leaf {
                        self.main_tree.focus(editor_leaf);
                        self.sync_editor_focus(cx.editor);
                        self.sync_layout_cache(cx.js.as_deref_mut());
                    }
                    return true;
                }
            }
        }

        loop {
            callbacks.extend(crate::commands::take_pending_callbacks(cx.editor));
            if callbacks.is_empty() {
                break;
            }
            let batch = std::mem::take(&mut callbacks);
            for callback in batch {
                callback(self, cx);
            }
        }

        consumed
    }

    fn handle_mouse_click(
        &mut self,
        mouse: &helix_view::input::MouseEvent,
        cx: &mut Context,
    ) -> bool {
        use helix_view::input::MouseEventKind;
        if !matches!(mouse.kind, MouseEventKind::Down(_)) {
            return false;
        }
        let (x, y) = (mouse.column, mouse.row);
        let terminal_insert = self.terminal_passthrough();
        let scene = self.cached_scene(
            self.render_area,
            cx.editor.is_debug_paused(),
            terminal_insert,
        );
        // 点哪儿聚焦哪儿。此前这里只派发 JS 组件事件，布局焦点从不跟随 ⇒ 点击落在
        // 非活动叶子时事件被编辑器叶子兜底消费：**光标跑到点击处、聚焦边框留在原叶子**。
        // 浮窗/zoom 的排除规则统一由 `Scene::focus_target_at` 实现。
        if let Some(id) = scene.focus_target_at(x, y) {
            if self.main_tree.active() != id {
                self.main_tree.focus(id);
                self.sync_editor_focus(cx.editor);
                self.sync_layout_cache(cx.js.as_deref_mut());
            }
        }
        // 标签条：顶部 1 行（有视图回调时）
        let has_tabbar = cx
            .session_state()
            .is_some_and(|st| helix_js::has_component_render_in(&st, TABBAR_ID));
        if has_tabbar
            && y == self.render_area.y
            && cx.js_emit_component_event(TABBAR_ID, "click", x, y)
        {
            return true;
        }
        // 叶子命中：有视图回调的叶子把点击交给 JS 视图层
        if let Some(id) = scene.leaf_id_at(x, y) {
            let has_view = cx
                .session_state()
                .is_some_and(|st| helix_js::has_component_render_in(&st, id));
            if has_view && cx.js_emit_component_event(id, "click", x, y) {
                return true;
            }
        }
        false
    }

    fn overlay_layer_area(area: Rect, bottom_ui: bool, layer_is_bottom: bool) -> Rect {
        if bottom_ui && layer_is_bottom {
            area.clip_bottom(1)
        } else {
            area
        }
    }

    pub fn render(&mut self, area: Rect, surface: &mut Surface, cx: &mut Context) {
        self.render_area = area;
        self.invalidate_scene();
        // 投递模式从配置刷新(热重载即时生效);批量模式下这里就是**边界**:
        // 本帧之前攒下的 layout-change 全部发出(处理器看到的是最终布局)。
        self.refresh_layout_change_batch(cx);
        // 渲染期也要同步：焦点切换后下一帧的 Debug 提示才知道该显示完整表还是只显示 F 键。
        self.sync_debug_panel_focus(cx);
        self.refresh_layer_metadata();
        self.flush_layout_change(cx.js.as_deref_mut());
        let scene = self.cached_scene_query();
        // commandline（prompt/picker）活跃时占状态栏上一行：树多让 1 行；
        // 状态栏永远在最底 1 行（commandline 关闭后自动恢复）
        let bottom_ui = scene.bottom_ui_active();
        // 标签条（JS 视图,顶部 1 行；未注册回调 → 树占满）
        let tabbar = cx
            .session_state()
            .is_some_and(|st| helix_js::has_component_render_in(&st, TABBAR_ID));
        let tree_area = area
            .clip_top(if tabbar { 1 } else { 0 })
            .clip_bottom(if bottom_ui { 2 } else { 1 });
        self.tree_area = tree_area;
        if tabbar {
            let rendered = match cx.session_state() {
                Some(st) => helix_js::render_component(&st, TABBAR_ID, area.width, 1, None),
                None => Err(anyhow::anyhow!("no JS host in session")),
            };
            if let Ok(content) = rendered {
                let lines = crate::ui::comp_layout::render(content, (area.width, 1));
                self.tabbar_diff
                    .render(&lines, area.with_height(1), surface, &cx.editor.theme);
            }
        }
        // 主区域布局树：编辑器/终端/面板叶子各自在矩形里渲染
        // 主编辑器内容(leaf 0)的 view id 是渲染期动态决定的 ⇒ 渲染前后比较，
        // 变了就补一次内容快照(无需等待几何变化)。
        let editor_view_before = self
            .main_tree
            .component(0)
            .and_then(|component| component.as_buffer_like())
            .and_then(|buffer| buffer.view_id());
        self.main_tree.render(tree_area, surface, cx);
        // main_tree.render 刚更新 leaf/group 几何 ⇒ 丢弃渲染前查询可能种下的旧 Scene。
        self.invalidate_scene();
        let editor_view_after = self
            .main_tree
            .component(0)
            .and_then(|component| component.as_buffer_like())
            .and_then(|buffer| buffer.view_id());
        // 瞬态覆盖层（弹窗/菜单/提示）栈序渲染在主区域之上；底部 UI 层缩一行。
        let overlay_count = scene.overlays.len();
        self.session_layers.with_mut(|stack| {
            for idx in 0..overlay_count {
                let Some(entry) = stack.get_mut(idx) else {
                    continue;
                };
                let layer_is_bottom = scene
                    .overlays
                    .get(idx)
                    .is_some_and(|meta| meta.is_bottom_ui);
                let layer_area = Self::overlay_layer_area(area, bottom_ui, layer_is_bottom);
                let frame = entry.component.render_overlay(layer_area, surface, cx);
                entry.meta.frame = frame;
            }
        });
        // 首帧/窗口缩放后几何才可知 ⇒ 这里补一次 pane 快照(只在真的变过时写)
        // 放在 overlay 渲染之后，使缓存 Scene 同时包含最新 overlay 帧。
        if self.main_tree.take_rects_dirty() || editor_view_before != editor_view_after {
            match cx.js.as_deref_mut() {
                Some(host) => self.sync_panes_cache(Some(host)),
                None => self.sync_panes_cache(None),
            }
        }
        // 调试层进入的**边沿**：暂停那一刻弹一次 Debug 键位提示（层有了、提示也要有）。
        // 退出时不弹（避免"继续之后屏幕闪一下"）。
        {
            let paused = cx.editor.is_debug_paused();
            let dapui_focused = cx.editor.debug_panel_focus;
            if paused && !self.last_debug_paused {
                self.pane_mode_hint(self.pane_mode, cx);
            } else if !paused && self.last_debug_paused {
                // 继续执行 ⇒ 收起提示（否则那行 Debug 表会一直挂在屏幕上）
                if self.pane_mode == PaneMode::Normal {
                    cx.editor.autoinfo = None;
                }
            } else if paused && self.last_debug_panel_focus != Some(dapui_focused) {
                // 暂停期间切换焦点：编辑器 ↔ dapui 的键位提示不同（全局 F 键 vs 完整表），
                // 焦点一变就刷新，避免提示和实际按键对不上。
                self.pane_mode_hint(self.pane_mode, cx);
            }
            self.last_debug_paused = paused;
            self.last_debug_panel_focus = if paused { Some(dapui_focused) } else { None };
        }

        // 全局状态栏：永远屏幕最底 1 行
        let statusline_area = area.clip_top(area.height.saturating_sub(1)).clip_bottom(1);
        let spinners = crate::ui::ProgressSpinners::default();
        let (active_leaf_type, active_leaf_path) = self.active_leaf_info(cx);
        let is_focused = statusline_focused(active_leaf_type);
        let (view, doc) = current_ref!(cx.editor);
        // 输入层徽标（栈序）同步给插件（`helix.input_badges()`）：which-key 的 line 提示要用
        let terminal_insert = self.terminal_passthrough();
        // B 阶段：当前占着键的**插件层**（最上层带 scope 的弹层/面板）⇒ 徽标 `FILETREE`
        let plugin_scope = self.top_plugin_scope();
        let badges = crate::input_router::badges_with_plugin(
            self.pane_mode,
            cx.editor.is_debug_paused(),
            terminal_insert,
            plugin_scope.as_deref(),
        );
        if let Some(host) = cx.js.as_deref_mut() {
            helix_js::cache_input_badges(host.state(), &badges);
            // 同一个来源也给 `helix.keymap.active_scope()`：which-key 之类"想显示
            // 当前插件层键位"的消费方需要**名字**（徽标里是大写，不能反推）
            helix_js::cache_active_scope(host.state(), plugin_scope.as_deref().unwrap_or(""));
        }
        let mut context = crate::ui::statusline::RenderContext::new(
            cx.editor,
            doc,
            view,
            is_focused,
            &spinners,
            self.pane_mode != PaneMode::Normal,
            match self.pane_mode {
                PaneMode::Normal => None,
                PaneMode::Locked => Some("LOCKED"),
                PaneMode::Pane => Some("PANE"),
            },
            badges,
            active_leaf_type,
            active_leaf_path,
            cx.js.as_deref_mut(),
        );
        crate::ui::statusline::render(&mut context, statusline_area, surface);
        // keymap 前缀提示(Info):全屏坐标渲染,不随叶子区域漂移;位置由 Info.position 决定
        if cx.editor.config().auto_info {
            if let Some(mut info) = cx.editor.autoinfo.take() {
                info.render(area, surface, cx);
                cx.editor.autoinfo = Some(info)
            }
        }
        // avy 标签叠在最终 Surface 上：TUI 没有透明层，必须最后直接写字符。
        if let Some(labels) = &self.pane_labels {
            labels.render(surface, &cx.editor.theme);
        }
        self.refresh_scene_cache(area, cx.editor.is_debug_paused());
    }

    /// 当前**占着键盘**的插件层作用域（B 阶段）。
    ///
    /// 顺序 = 键的真实去向：先弹层（`layers` 从顶往下），再活动叶子（面板等）。
    /// 只认实现了 `key_scope()` 的组件（`PluginPopup` / `PluginPanel`）。
    /// 当前可见的**插件层数量**（`key_scope()` 非空的层）。
    ///
    /// 用途：`esc: "blur"` 的语义是"回焦点但**保留**弹层" —— 这条要能观测，
    /// 而 `has_component("PluginPopup")` 比不上（层里装的是 `Popup<PluginPopup>`）。
    pub fn plugin_layer_count(&self) -> usize {
        self.cached_scene_query()
            .overlays
            .iter()
            .filter(|o| o.scope.is_some())
            .count()
    }

    pub fn top_plugin_scope(&self) -> Option<String> {
        self.cached_scene_query().top_plugin_scope()
    }

    /// 把"当前焦点是否在 dapui 面板"同步给 `Editor`。
    ///
    /// 暂停时的调试单键（`n/s/o/c/...`）只在 dapui tree/bottom 聚焦时生效；
    /// 编辑器聚焦时保持 100% Helix 键位。见 `Editor::debug_keys_active`。
    fn sync_debug_panel_focus(&mut self, cx: &mut Context) {
        let focused = crate::input_router::is_dapui_scope(self.top_plugin_scope().as_deref());
        cx.editor.debug_panel_focus = focused;
    }

    /// 活动窗口类型与路径(状态栏窗口图标用):editor/buffer 带文件路径,terminal/panel 无。
    ///
    /// **必须按 active 叶子的组件类型判断**，不能 `find_leaf_id::<BufferLeaf>` 取第一个：
    /// 多个 split 时第一个 BufferLeaf 不一定是当前焦点。
    fn active_leaf_info(&mut self, cx: &mut Context) -> (&'static str, Option<String>) {
        let active = self.main_tree.active();
        match self.main_tree.component_kind_of(active).unwrap_or("") {
            "EditorView" => {
                let (_, doc) = current_ref!(cx.editor);
                (
                    "editor",
                    doc.path().map(|p| p.to_string_lossy().into_owned()),
                )
            }
            "BufferLeaf" => {
                let path = self
                    .main_tree
                    .active_view_id()
                    .filter(|vid| cx.editor.views.contains(*vid))
                    .and_then(|vid| {
                        let doc = cx.editor.views.get(vid).doc;
                        cx.editor
                            .document(doc)
                            .and_then(|d| d.path().map(|p| p.to_string_lossy().into_owned()))
                    });
                ("buffer", path)
            }
            "PluginTerminal" => ("terminal", None),
            _ => ("panel", None),
        }
    }

    pub fn cursor(&self, area: Rect, editor: &Editor) -> (Option<Position>, CursorKind) {
        let scene = self.cached_scene_query();
        let bottom_ui = scene.bottom_ui_active();
        let tabbar = crate::session_host::get(editor)
            .is_some_and(|st| helix_js::has_component_render_in(&st, TABBAR_ID));
        let tree_area = area
            .clip_top(if tabbar { 1 } else { 0 })
            .clip_bottom(if bottom_ui { 2 } else { 1 });
        let overlay_cursor = self.session_layers.with_ref(|stack| {
            let len = scene.overlays.len();
            for idx in (0..len).rev() {
                let Some(entry) = stack.get(idx) else {
                    continue;
                };
                let layer_is_bottom = scene
                    .overlays
                    .get(idx)
                    .is_some_and(|meta| meta.is_bottom_ui);
                // 底部 UI 层（commandline）光标与渲染同用缩一行的区域
                let layer_area = if bottom_ui && layer_is_bottom {
                    area.clip_bottom(1)
                } else {
                    area
                };
                let (pos, kind) = entry.component.cursor(layer_area, editor);
                if pos.is_some() {
                    return Some((pos, kind));
                }
            }
            None
        });
        if let Some((pos, kind)) = overlay_cursor {
            return (pos, kind);
        }
        // 布局树活动叶子(编辑器 bar/underline 光标;终端/面板默认 Hidden)
        self.main_tree.cursor(tree_area, editor)
    }

    pub fn has_component(&self, type_name: &str) -> bool {
        self.cached_scene_query()
            .overlays
            .iter()
            .any(|overlay| overlay.type_name == type_name)
            || self.main_tree.has_component(type_name)
    }

    /// Layout-tree component lookup (EditorView / panels / terminals).
    pub fn find<T: 'static>(&mut self) -> Option<&mut T> {
        self.main_tree.find_component::<T>()
    }

    /// Read a session-owned overlay component by concrete type.
    pub fn with_layer<T: 'static, R>(&self, f: impl FnOnce(&T) -> R) -> Option<R> {
        let mut f = Some(f);
        self.session_layers.with_ref(|stack| {
            stack.iter().find_map(|entry| {
                let target = entry.component.as_any().downcast_ref::<T>()?;
                let f = f.take().expect("once");
                Some(f(target))
            })
        })
    }

    /// Mutate a session-owned overlay component by concrete type.
    pub fn with_layer_mut<T: 'static, R>(&mut self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let mut f = Some(f);
        self.session_layers.with_mut(|stack| {
            stack.iter_mut().find_map(|entry| {
                let target = entry.component.as_any_mut().downcast_mut::<T>()?;
                let f = f.take().expect("once");
                Some(f(target))
            })
        })
    }

    /// Mutate a session-owned overlay component with a stable component id.
    pub fn with_layer_id_mut<T: 'static, R>(
        &mut self,
        id: &'static str,
        f: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        let mut f = Some(f);
        self.session_layers.with_mut(|stack| {
            stack.iter_mut().find_map(|entry| {
                if entry.component.id() != Some(id) {
                    return None;
                }
                let target = entry.component.as_any_mut().downcast_mut::<T>()?;
                let f = f.take().expect("once");
                Some(f(target))
            })
        })
    }

    /// Mutate the first matching component across overlays first, then the layout tree.
    pub fn with_find_mut<T: 'static, R>(&mut self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let mut f = Some(f);
        let found = self.session_layers.with_mut(|stack| {
            let target = stack
                .iter_mut()
                .find_map(|entry| entry.component.as_any_mut().downcast_mut::<T>())?;
            let f = f.take().expect("once");
            Some(f(target))
        });
        if found.is_some() {
            return found;
        }
        let target = self.main_tree.find_component::<T>()?;
        let f = f.take().expect("once");
        Some(f(target))
    }

    fn with_find_where_mut<T: 'static, R>(
        &mut self,
        mut pred: impl FnMut(&T) -> bool,
        apply: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        let mut apply = Some(apply);
        let found = self.session_layers.with_mut(|stack| {
            let target = stack.iter_mut().find_map(|entry| {
                let target = entry.component.as_any_mut().downcast_mut::<T>()?;
                if pred(target) {
                    Some(target)
                } else {
                    None
                }
            })?;
            let apply = apply.take().expect("once");
            Some(apply(target))
        });
        if found.is_some() {
            return found;
        }
        let target = self.main_tree.find_component_where::<T>(pred)?;
        let apply = apply.take().expect("once");
        Some(apply(target))
    }

    /// Apply a mutation to a `PluginPanel` by panel id (layers/main/inactive debug).
    pub fn with_panel_mut<R>(
        &mut self,
        panel_id: u64,
        apply: impl FnOnce(&mut crate::ui::plugin_panel::PluginPanel) -> R,
    ) -> Option<R> {
        let mut apply = Some(apply);
        let found = self.with_find_where_mut::<crate::ui::plugin_panel::PluginPanel, R>(
            |panel| panel.id() == panel_id,
            |panel| {
                let apply = apply.take().expect("once");
                apply(panel)
            },
        );
        if found.is_some() {
            return found;
        }
        let apply = apply.take()?;
        let workspace = self
            .inactive_workspace
            .as_mut()
            .filter(|workspace| workspace.kind == WorkspaceKind::Debug)?;
        let panel = workspace
            .tree
            .find_component_where::<crate::ui::plugin_panel::PluginPanel>(|panel| {
                panel.id() == panel_id
            })?;
        Some(apply(panel))
    }

    /// Route a key to a proxy-mode popup/panel surface by id (declarative UI routing).
    pub fn route_ui_key(
        &mut self,
        surface_id: u64,
        key: &helix_view::input::KeyEvent,
    ) -> Option<crate::ui::ui_proxy::PatchInputRoute> {
        if let Some(route) = self.with_panel_mut(surface_id, |panel| panel.route_ui_key(key)) {
            if matches!(
                route,
                Some(crate::ui::ui_proxy::PatchInputRoute::FocusChanged { .. })
            ) {
                helix_event::request_redraw();
            }
            return route;
        }
        let route = self.session_layers.with_mut(|stack| {
            for entry in stack.iter_mut().rev() {
                if let Some(popup) = entry
                    .component
                    .as_any_mut()
                    .downcast_mut::<crate::ui::Popup<crate::ui::PluginPopup>>()
                {
                    if popup.contents().id() == surface_id {
                        return popup.contents_mut().route_ui_key(key);
                    }
                }
            }
            None
        });
        if matches!(
            route,
            Some(crate::ui::ui_proxy::PatchInputRoute::FocusChanged { .. })
        ) {
            helix_event::request_redraw();
        }
        route
    }

    /// Route a host-pushed keyed UI patch batch to the popup/panel surface id.
    /// Returns whether a matching surface was found.
    pub fn apply_ui_patch_batch(
        &mut self,
        batch: helix_protocol::UiPatchBatch,
    ) -> Result<bool, String> {
        let surface_id = batch.surface_id;
        let mut batch = Some(batch);
        if let Some(result) = self.with_panel_mut(surface_id, |panel| {
            panel.apply_ui_patch_batch(batch.take().expect("once"))
        }) {
            result?;
            helix_event::request_redraw();
            return Ok(true);
        }
        let batch = batch.take().expect("batch preserved when panel absent");
        let result = self.session_layers.with_mut(|stack| {
            for entry in stack.iter_mut().rev() {
                if let Some(popup) = entry
                    .component
                    .as_any_mut()
                    .downcast_mut::<crate::ui::Popup<crate::ui::PluginPopup>>()
                {
                    if popup.contents().id() == surface_id {
                        return Some(popup.contents_mut().apply_ui_patch_batch(batch));
                    }
                }
            }
            None
        });
        match result {
            Some(result) => {
                result?;
                helix_event::request_redraw();
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Apply a mutation to a `PluginPanel` embedding `view_id`'s terminal.
    pub fn with_panel_with_terminal_mut<R>(
        &mut self,
        view_id: u64,
        apply: impl FnOnce(&mut crate::ui::plugin_panel::PluginPanel) -> R,
    ) -> Option<R> {
        let mut apply = Some(apply);
        let found = self.with_find_where_mut::<crate::ui::plugin_panel::PluginPanel, R>(
            |panel| panel.has_terminal(view_id),
            |panel| {
                let apply = apply.take().expect("once");
                apply(panel)
            },
        );
        if found.is_some() {
            return found;
        }
        let apply = apply.take()?;
        let workspace = self
            .inactive_workspace
            .as_mut()
            .filter(|workspace| workspace.kind == WorkspaceKind::Debug)?;
        let panel = workspace
            .tree
            .find_component_where::<crate::ui::plugin_panel::PluginPanel>(|panel| {
                panel.has_terminal(view_id)
            })?;
        Some(apply(panel))
    }

    /// Apply a mutation to the terminal for `view_id` (leaf terminal or panel-embedded).
    pub fn with_terminal_mut<R>(
        &mut self,
        view_id: u64,
        apply: impl FnOnce(&mut crate::ui::plugin_terminal::PluginTerminal) -> R,
    ) -> Option<R> {
        let mut apply = Some(apply);
        let found = self.with_find_where_mut::<crate::ui::plugin_terminal::PluginTerminal, R>(
            |terminal| terminal.view_id() == view_id,
            |terminal| {
                let apply = apply.take().expect("once");
                apply(terminal)
            },
        );
        if found.is_some() {
            return found;
        }
        let apply = apply.take()?;
        self.with_panel_with_terminal_mut(view_id, |panel| panel.terminal_mut(view_id).map(apply))
            .flatten()
    }

    /// Apply a mutation to the active leaf's terminal (leaf or visible embedded terminal).
    pub fn with_active_terminal_mut<R>(
        &mut self,
        apply: impl FnOnce(&mut crate::ui::plugin_terminal::PluginTerminal) -> R,
    ) -> Option<R> {
        let active = self.main_tree.active();
        let component = self.main_tree.component_mut(active)?;
        if let Some(terminal) = component
            .as_any_mut()
            .downcast_mut::<crate::ui::plugin_terminal::PluginTerminal>()
        {
            return Some(apply(terminal));
        }
        let panel = component
            .as_any_mut()
            .downcast_mut::<crate::ui::plugin_panel::PluginPanel>()?;
        let terminal = panel.visible_terminal_mut()?;
        Some(apply(terminal))
    }

    /// 重置全部插件面板/弹窗的脏格 diff 状态（测试向不同 surface 渲染时用）
    /// 设置主编辑器（布局树的 id=0 叶子；替换原来的 push EditorView）
    pub fn set_main_editor(&mut self, component: Box<dyn Component>) {
        self.main_tree.set_editor(component);
    }

    /// 是否已经存在调试工作区（active 或 inactive 任一为 Debug）。
    pub fn has_debug_workspace(&self) -> bool {
        self.active_workspace == WorkspaceKind::Debug
            || self
                .inactive_workspace
                .as_ref()
                .is_some_and(|w| w.kind == WorkspaceKind::Debug)
    }

    /// 工作区切换/创建/销毁后通知插件（dapui 据此应用/暂停调试布局）。
    fn emit_workspace_change(&self, editor: &mut Editor) {
        editor.emit_dap_event(
            "workspace-change",
            serde_json::json!({
                "active": match self.active_workspace {
                    WorkspaceKind::User => "user",
                    WorkspaceKind::Debug => "debug",
                },
                "debug_exists": self.has_debug_workspace(),
            }),
        );
    }

    /// 捕获 active 树的**规范 view**（未被 BufferLeaf 认领的那个）的文档/光标/滚动。
    fn capture_canonical_view(&self, editor: &Editor) -> Option<SavedEditorView> {
        let claimed = self.main_tree.claimed_view_ids();
        let id = editor
            .views
            .views()
            .find(|(view, _)| !claimed.contains(&view.id))
            .map(|(view, _)| view.id)?;
        let view = editor.views.try_get(id)?.clone();
        let doc = editor.document(view.doc)?;
        Some(SavedEditorView {
            id,
            view,
            selection: doc.selection(id).clone(),
            offset: doc.view_offset(id),
        })
    }

    /// 把某个 workspace 的规范 view 写回共享的 view id；不在这里设 focus。
    fn restore_canonical_view(editor: &mut Editor, saved: Option<SavedEditorView>) {
        let Some(saved) = saved else {
            return;
        };
        if !editor.views.contains(saved.id) {
            return;
        }
        let doc_id = saved.view.doc;
        if !editor.documents.contains_key(&doc_id) {
            return;
        }
        *editor.views.get_mut(saved.id) = saved.view;
        if let Some(doc) = editor.document_mut(doc_id) {
            doc.set_selection(saved.id, saved.selection);
            doc.set_view_offset(saved.id, saved.offset);
        }
    }

    /// 进入调试工作区：新建一棵 debug tree，把 user tree 原样存进 inactive。
    ///
    /// **会话级**：只在有调试会话时创建一次；`continue` 不切换、不重建。
    pub fn ensure_debug_perspective(
        &mut self,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        if self.has_debug_workspace() || !editor.debug_adapters.has_sessions() {
            return;
        }

        // 进入前先把当前树里的 stale BufferLeaf 清掉，再退出 Insert：
        // 否则自动切到 debug 后继续输入会写进调试源码。
        self.prune_stale_buffer_contents(editor, js.as_deref_mut());
        editor.enter_normal_mode();

        let Some(user_view) = self.capture_canonical_view(editor) else {
            return;
        };

        // 用户可能在启动调试前就手动开着 dapui 面板：先关掉，让插件在首次 stop 时
        // 按调试布局重新打开；否则旧面板留在 user tree 里，`T.panel_id` 会指错树。
        self.close_panels_owned_by("dapui", editor, js.as_deref_mut());

        let Some(editor_component) = self.main_tree.take_editor() else {
            return;
        };
        let mut debug_tree = crate::ui::layout::LayoutTree::default();
        debug_tree.set_editor(editor_component);
        let user_tree = std::mem::replace(&mut self.main_tree, debug_tree);
        let external = user_tree.intrinsic_claimed_view_ids();
        self.main_tree.set_external_claimed(external);
        self.inactive_workspace = Some(StoredWorkspace {
            kind: WorkspaceKind::User,
            tree: user_tree,
            view: Some(user_view),
        });
        self.active_workspace = WorkspaceKind::Debug;
        // 旧标签/前缀指向 user tree 的叶子 ⇒ 直接作废。
        self.pane_labels = None;
        self.pane_prefix = PanePrefix::None;
        self.sync_editor_focus(editor);
        self.sync_layout_cache(js);
        self.emit_workspace_change(editor);
    }

    /// 切到原工作区。没有调试工作区时返回 false。
    pub fn switch_to_user(
        &mut self,
        editor: &mut Editor,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        self.switch_workspace(editor, WorkspaceKind::User, js)
    }

    /// 切到调试工作区。没有调试工作区时返回 false。
    pub fn switch_to_debug(
        &mut self,
        editor: &mut Editor,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        self.switch_workspace(editor, WorkspaceKind::Debug, js)
    }

    /// user ⇄ debug 切换；没有调试工作区时返回 false。
    pub fn toggle_debug_workspace(
        &mut self,
        editor: &mut Editor,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        if !self.has_debug_workspace() {
            return false;
        }
        let target = match self.active_workspace {
            WorkspaceKind::User => WorkspaceKind::Debug,
            WorkspaceKind::Debug => WorkspaceKind::User,
        };
        self.switch_workspace(editor, target, js)
    }

    fn switch_workspace(
        &mut self,
        editor: &mut Editor,
        target: WorkspaceKind,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        if self.active_workspace == target {
            return true;
        }
        let Some(mut other) = self.inactive_workspace.take() else {
            return false;
        };
        if other.kind != target {
            self.inactive_workspace = Some(other);
            return false;
        }

        // 当前树可能有在其他工作区被 `:bc` 关掉后留下的 stale BufferLeaf；
        // 先清掉再捕获，避免把 dead view 的 focus/selection 存进快照。
        self.prune_stale_buffer_contents(editor, js.as_deref_mut());
        // 切工作区等于换“当前编辑器”：和 `Editor::focus` 一样退出 Insert，
        // 否则自动切回 debug 后继续输入会写进调试源码。
        editor.enter_normal_mode();

        let Some(leaving_view) = self.capture_canonical_view(editor) else {
            self.inactive_workspace = Some(other);
            return false;
        };
        let Some(editor_component) = self.main_tree.take_editor() else {
            self.inactive_workspace = Some(other);
            return false;
        };
        let old_tree = std::mem::replace(&mut self.main_tree, other.tree);
        self.main_tree.set_editor(editor_component);
        Self::restore_canonical_view(editor, other.view.take());

        // 新 active 不能把旧 active 的 BufferLeaf view 当未认领 view 再画一遍。
        self.main_tree
            .set_external_claimed(old_tree.intrinsic_claimed_view_ids());

        self.inactive_workspace = Some(StoredWorkspace {
            kind: self.active_workspace,
            tree: old_tree,
            view: Some(leaving_view),
        });
        self.active_workspace = target;
        self.pane_labels = None;
        self.pane_prefix = PanePrefix::None;
        // 目标树也可能有 stale BufferLeaf（inactive 期间文档被关掉）。
        self.prune_stale_buffer_contents(editor, js.as_deref_mut());
        self.sync_editor_focus(editor);
        self.sync_layout_cache(js);
        self.emit_workspace_change(editor);
        true
    }

    /// 最后一个会话结束：若人在调试工作区先切回 user，然后收掉 debug tree。
    pub fn release_debug_perspective(
        &mut self,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        if editor.debug_adapters.has_sessions() || !self.has_debug_workspace() {
            return;
        }

        if self.active_workspace == WorkspaceKind::Debug
            && !self.switch_workspace(editor, WorkspaceKind::User, js.as_deref_mut())
        {
            // 没有可切回的 user tree（异常状态）：不要丢掉当前树。
            return;
        }

        let Some(debug) = self.inactive_workspace.take() else {
            return;
        };
        if debug.kind != WorkspaceKind::Debug {
            self.inactive_workspace = Some(debug);
            return;
        }

        let mut tree = debug.tree;
        self.close_workspace_leaves(&mut tree, editor, js.as_deref_mut());
        drop(tree);
        self.main_tree.clear_external_claimed();
        self.sync_editor_focus(editor);
        self.sync_layout_cache(js);
        self.emit_workspace_change(editor);
    }

    /// 关闭指定插件属主的面板（用于进入调试前重置 dapui 的旧面板）。
    fn close_panels_owned_by(
        &mut self,
        owner: &str,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        use crate::ui::plugin_panel::PluginPanel;
        let leaves: Vec<u64> = self
            .main_tree
            .leaf_ids()
            .into_iter()
            .filter(|id| *id != 0)
            .filter(|id| {
                let Some(entry) = self.main_tree.content_entry_of(*id) else {
                    return false;
                };
                entry.owner.as_deref() == Some(owner)
                    || entry
                        .component()
                        .as_any()
                        .downcast_ref::<PluginPanel>()
                        .and_then(|panel| panel.scope())
                        == Some(owner)
            })
            .collect();
        for leaf in leaves {
            if let Some(panel) = self
                .main_tree
                .component(leaf)
                .and_then(|c| c.as_any().downcast_ref::<PluginPanel>())
            {
                if let Some(host) = js.as_deref() {
                    helix_js::close_panel_state_in(host.state(), panel.id());
                }
            }
            self.close_leaf_clean(editor, leaf, js.as_deref_mut());
        }
    }

    /// 关闭任意 workspace 树里所有非主编辑器叶（面板先清 JS 状态，buffer 叶同步关 view）。
    fn close_workspace_leaves(
        &mut self,
        tree: &mut crate::ui::layout::LayoutTree,
        editor: &mut Editor,
        js: Option<&mut helix_js::host::JsHost>,
    ) {
        use crate::ui::plugin_panel::PluginPanel;
        let leaves: Vec<u64> = tree.leaf_ids().into_iter().filter(|id| *id != 0).collect();
        for leaf in leaves {
            if let Some(panel) = tree
                .component(leaf)
                .and_then(|c| c.as_any().downcast_ref::<PluginPanel>())
            {
                if let Some(host) = js.as_deref() {
                    helix_js::close_panel_state_in(host.state(), panel.id());
                }
            }
            if tree.is_rail(leaf) {
                tree.take_rail();
                continue;
            }
            if let Some(vid) = tree.view_id_of(leaf) {
                let doc_id = editor
                    .views
                    .contains(vid)
                    .then(|| editor.views.get(vid).doc);
                tree.remove(leaf);
                if editor.views.contains(vid) {
                    editor.close(vid);
                }
                if let Some(doc_id) = doc_id {
                    let orphan_scratch = editor
                        .document(doc_id)
                        .map(|d| !d.is_modified() && d.path().is_none())
                        .unwrap_or(false)
                        && !editor.views.views().any(|(v, _)| v.doc == doc_id);
                    if orphan_scratch {
                        let _ = editor.close_document(doc_id, false);
                    }
                }
            } else {
                tree.remove(leaf);
            }
        }
        self.sync_editor_focus(editor);
        self.sync_layout_cache(js);
    }

    /// 把活动叶子按方向切分，新叶子挂 component（new_first=false：右/下侧）；返回新叶子 id
    pub fn split_leaf(
        &mut self,
        dir: crate::ui::layout::SplitDir,
        new_first: bool,
        component: Box<dyn Component>,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> Option<u64> {
        let active = self.main_tree.active();
        let ret = self.main_tree.split_side(active, dir, new_first, component);
        self.sync_layout_cache(js);
        ret
    }

    /// 同上，但新叶子占新叶子 side 的 ratio 份额（按区域尺寸换算成 first 的 ratio）
    pub fn split_leaf_with_ratio(
        &mut self,
        dir: crate::ui::layout::SplitDir,
        new_first: bool,
        new_size: u16,
        component: Box<dyn Component>,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> Option<u64> {
        let active = self.main_tree.active();
        let total = if dir == crate::ui::layout::SplitDir::H {
            self.area.width
        } else {
            self.area.height
        };
        let share = if new_first {
            new_size as f32 / total.max(1) as f32
        } else {
            1.0 - new_size as f32 / total.max(1) as f32
        };
        let ratio = share.clamp(0.1, 0.9);
        let new_id = self.main_tree.next_id_for_split();
        // 直接构造带 ratio 的 split
        let ret = self
            .main_tree
            .split_side_ratio(active, dir, new_first, ratio, component, new_id);
        self.sync_layout_cache(js);
        ret
    }

    /// 用预分配 id 切分（JS 已注册回调；id 由 JS 侧分配）
    pub fn split_leaf_prealloc(
        &mut self,
        id: u64,
        dir: crate::ui::layout::SplitDir,
        new_first: bool,
        new_size: u16,
        component: Box<dyn Component>,
        js: Option<&mut helix_js::host::JsHost>,
    ) {
        let active = self.main_tree.active();
        let total = if dir == crate::ui::layout::SplitDir::H {
            self.area.width
        } else {
            self.area.height
        };
        let share = if new_first {
            new_size as f32 / total.max(1) as f32
        } else {
            1.0 - new_size as f32 / total.max(1) as f32
        };
        let ratio = share.clamp(0.1, 0.9);
        let _ = self
            .main_tree
            .split_side_ratio(active, dir, new_first, ratio, component, id);
        self.sync_layout_cache(js);
    }

    /// 在**组**（容器节点）上切一刀：新叶子跨满该组的整宽/整高。
    ///
    /// `target = None` ⇒ 整窗切（根），就是"term 横跨左右两个编辑区、占满底边"。
    pub fn split_at_group(
        &mut self,
        target: Option<u64>,
        dir: crate::ui::layout::SplitDir,
        new_first: bool,
        new_size: u16,
        component: Box<dyn Component>,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> Option<u64> {
        let total = match target {
            Some(g) => self
                .main_tree
                .group_rect(g)
                .map(|r| {
                    if dir == crate::ui::layout::SplitDir::H {
                        r.width
                    } else {
                        r.height
                    }
                })
                .unwrap_or(if dir == crate::ui::layout::SplitDir::H {
                    self.area.width
                } else {
                    self.area.height
                }),
            None => {
                if dir == crate::ui::layout::SplitDir::H {
                    self.area.width
                } else {
                    self.area.height
                }
            }
        };
        let share = if new_first {
            new_size as f32 / total.max(1) as f32
        } else {
            1.0 - new_size as f32 / total.max(1) as f32
        };
        let ratio = share.clamp(0.1, 0.9);
        let ret = self
            .main_tree
            .split_at_group(target, dir, new_first, ratio, component);
        self.sync_layout_cache(js);
        ret
    }

    /// 用 JS 预分配 id 在**组/根**上切分（`helix.split(dir, {at})` 的落点）
    #[allow(clippy::too_many_arguments)] // 布局原语天然多参（id/target/dir/首尾/size/组件/宿主）
    pub fn split_at_prealloc(
        &mut self,
        id: u64,
        target: Option<u64>,
        dir: crate::ui::layout::SplitDir,
        new_first: bool,
        new_size: u16,
        component: Box<dyn Component>,
        js: Option<&mut helix_js::host::JsHost>,
    ) {
        let total = match target {
            Some(g) => self
                .main_tree
                .group_rect(g)
                .map(|r| {
                    if dir == crate::ui::layout::SplitDir::H {
                        r.width
                    } else {
                        r.height
                    }
                })
                .unwrap_or(if dir == crate::ui::layout::SplitDir::H {
                    self.area.width
                } else {
                    self.area.height
                }),
            None => {
                if dir == crate::ui::layout::SplitDir::H {
                    self.area.width
                } else {
                    self.area.height
                }
            }
        };
        let share = if new_first {
            new_size as f32 / total.max(1) as f32
        } else {
            1.0 - new_size as f32 / total.max(1) as f32
        };
        let ratio = share.clamp(0.1, 0.9);
        let _ = self
            .main_tree
            .split_at_group_prealloc(id, target, dir, new_first, ratio, component);
        self.sync_layout_cache(js);
    }

    /// 把**已有的**叶子搬到指定位置（事后修形）。`target = None` ⇒ 整窗边缘。
    /// 返回是否搬了。
    #[allow(clippy::too_many_arguments)]
    pub fn move_leaf_into(
        &mut self,
        id: u64,
        target: Option<u64>,
        dir: crate::ui::layout::SplitDir,
        new_first: bool,
        new_size: u16,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        let total = match target {
            Some(g) => self
                .main_tree
                .group_rect(g)
                .map(|r| {
                    if dir == crate::ui::layout::SplitDir::H {
                        r.width
                    } else {
                        r.height
                    }
                })
                .unwrap_or(if dir == crate::ui::layout::SplitDir::H {
                    self.area.width
                } else {
                    self.area.height
                }),
            None => {
                if dir == crate::ui::layout::SplitDir::H {
                    self.area.width
                } else {
                    self.area.height
                }
            }
        };
        let share = if new_first {
            new_size as f32 / total.max(1) as f32
        } else {
            1.0 - new_size as f32 / total.max(1) as f32
        };
        let ratio = share.clamp(0.1, 0.9);
        let ok = self.main_tree.move_into(id, target, dir, new_first, ratio);
        self.sync_layout_cache(js);
        ok
    }

    pub fn area(&self) -> Rect {
        self.area
    }

    /// 当前布局活动叶子 id（打开 pane 后把焦点还给原编辑器叶子）。
    pub fn active_leaf(&self) -> u64 {
        self.main_tree.active()
    }

    pub fn remove_leaf(&mut self, id: u64, js: Option<&mut helix_js::host::JsHost>) {
        self.main_tree.remove(id);
        self.sync_layout_cache(js);
    }

    /// 同步 editor.views.focus 到活动叶子承载的 view（叶=可编辑窗口的路由基础）：
    /// 活动叶为 BufferLeaf → focus 指向其 view；活动叶为编辑器(id=0) → focus 指向
    /// 未被任何 BufferLeaf 认领的 view（含旧 view-tree 遗留）；terminal/panel 无 view 不动。
    pub fn sync_editor_focus(&mut self, editor: &mut Editor) {
        let target = match self.main_tree.active() {
            0 => {
                let claimed = self.main_tree.claimed_view_ids();
                let focus_unclaimed = editor
                    .views
                    .views()
                    .any(|(v, _)| v.id == editor.views.focus && !claimed.contains(&v.id));
                if focus_unclaimed {
                    return; // 已指向合法 view,不动
                }
                editor
                    .views
                    .views()
                    .find(|(v, _)| !claimed.contains(&v.id))
                    .map(|(v, _)| v.id)
            }
            id => self.main_tree.view_id_of(id),
        };
        if let Some(vid) = target {
            editor.views.focus = vid;
        }
    }

    /// `:bc` 等 Document 级关闭后，清理 `<doc>` 上所有已失效的 `BufferLeaf`。
    /// `Editor::close_document` 只关 `editor.views` 里的 View；如果布局树还挂着
    /// 对应 `BufferLeaf`，下一帧会 render 一个已删除的 View。这里按 view 存活
    /// 情况回收叶子，Document 的关闭语义仍由 `:bc` / `:bc!` 决定。
    pub fn prune_stale_buffer_contents(
        &mut self,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        let stale: Vec<u64> = self
            .main_tree
            .leaf_ids()
            .into_iter()
            .filter(|id| {
                self.main_tree
                    .view_id_of(*id)
                    .is_some_and(|vid| !editor.views.contains(vid))
            })
            .collect();
        if stale.is_empty() {
            return;
        }
        for id in stale {
            self.remove_buffer_leaf(editor, id, js.as_deref_mut());
        }
        self.sync_layout_cache(js);
        self.sync_editor_focus(editor);
    }

    /// 关闭一个 BufferLeaf 叶子：同步移除其在 editor.views 中注册的 view
    /// （否则 tree.traverse 仍视为“文档被其他窗口显示”，remove_empty_scratch 等误判）。
    pub fn remove_buffer_leaf(
        &mut self,
        editor: &mut Editor,
        id: u64,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        if let Some(vid) = self.main_tree.view_id_of(id) {
            let doc_id = editor
                .views
                .contains(vid)
                .then(|| editor.views.get(vid).doc);
            self.main_tree.remove(id);
            if editor.views.contains(vid) {
                // editor.close 清理所有 doc 上该 view 的 selection + 树节点
                editor.close(vid);
            }
            // 空 scratch(无路径且未修改)失去最后一个 view → 随窗销毁,
            // 否则 ghost buffer 残留(bufferline 按文档数显示,gn 才触发回收)。
            if let Some(doc_id) = doc_id {
                let orphan_scratch = editor
                    .document(doc_id)
                    .map(|d| !d.is_modified() && d.path().is_none())
                    .unwrap_or(false)
                    && !editor.views.views().any(|(v, _)| v.doc == doc_id);
                if orphan_scratch {
                    let _ = editor.close_document(doc_id, false);
                }
            }
            self.sync_layout_cache(js.as_deref_mut());
            self.sync_editor_focus(editor);
        } else {
            self.remove_leaf(id, js);
        }
    }

    /// 关闭任意叶(JS close_leaf 等入口):BufferLeaf 须同步清理其在 editor.views 的 view
    /// (否则 tree.focus 悬空 → 每帧 serialize 的 tree.get(focus) panic);rail 走 take_rail。
    pub fn close_leaf_clean(
        &mut self,
        editor: &mut Editor,
        id: u64,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        if self.main_tree.is_rail(id) {
            self.close_rail(id, js.as_deref_mut());
            self.sync_editor_focus(editor);
        } else if self.main_tree.view_id_of(id).is_some() {
            self.remove_buffer_leaf(editor, id, js.as_deref_mut());
        } else {
            self.remove_leaf(id, js);
            self.sync_editor_focus(editor);
        }
    }

    /// `C-w b`：把当前编辑器 buffer 放进活动 pane（替换当前内容）。
    ///
    /// 旧 buffer 内容只关 View，Document 留在 bufferline；持久终端/面板被替换时
    /// 保持隐藏，不销毁 pty/面板状态。
    pub fn put_current_buffer_in_pane(
        &mut self,
        editor: &mut Editor,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        let pane = self.main_tree.active();
        if pane == 0 {
            editor.set_status("当前是主编辑器 pane；先聚焦到其他 pane 再 C-w b");
            return false;
        }
        let Some(doc_id) = editor.views.try_get(editor.views.focus).map(|v| v.doc) else {
            editor.set_status("当前没有可放入 pane 的 buffer");
            return false;
        };
        let old = self
            .main_tree
            .content_entry_of(pane)
            .map(|entry| (entry.kind, entry.caps));
        if matches!(
            old.map(|(kind, _)| kind),
            Some(crate::ui::displayable::ContentKind::Editor)
        ) {
            editor.set_status("主编辑器 pane 不能被 buffer 替换");
            return false;
        }

        let gutters = editor.config().gutters.clone();
        let cur = editor
            .views
            .try_get(editor.views.focus)
            .filter(|v| v.doc == doc_id)
            .cloned();
        let view = cur.unwrap_or_else(|| helix_view::view::View::new(doc_id, gutters));
        let vid = editor.views.register_flat(view);
        if let Some(doc) = editor.document_mut(doc_id) {
            doc.ensure_view_init(vid);
            doc.mark_as_focused();
        }

        // 旧 buffer 的 View 必须先注销，否则 EditorView 会把它当成未认领 view 再画一遍。
        if matches!(
            old.map(|(kind, _)| kind),
            Some(crate::ui::displayable::ContentKind::Buffer)
        ) {
            if let Some(old_vid) = self.main_tree.view_id_of(pane) {
                if editor.views.contains(old_vid) {
                    editor.close(old_vid);
                }
            }
        }
        // `C-w b` 替换旧内容：buffer 只关 View（上面已处理），非 buffer 一律隐藏。
        let hide_old = matches!(
            old,
            Some((kind, _)) if kind != crate::ui::displayable::ContentKind::Buffer
        );
        let destroy_old = !hide_old;
        let new_id = self
            .main_tree
            .insert_content(Box::new(crate::ui::BufferLeaf { view_id: vid }));
        self.main_tree.replace_content(pane, new_id, destroy_old);
        self.sync_editor_focus(editor);
        self.sync_layout_cache(js);
        if hide_old {
            editor.set_status("旧内容已隐藏；space B 可恢复/销毁");
        }
        true
    }

    /// `helix.pane.set_buffer(pane, buffer)`：在目标 pane 用**新 View** 显示同一
    /// `Document`。
    ///
    /// 这里刻意不共享 `ContentId`：每个 pane 仍持有自己的 `BufferLeaf`，组件只负责
    /// 一个 presentation；多个 View 指向同一 `Document` 才是安全的 Emacs 式行为。
    ///
    /// 规则：
    /// - pane 0 / rail / fixed 叶子 / Editor 内容不能替换；
    /// - 该 buffer 已在目标 pane 显示时只聚焦，不重复建 View；
    /// - 旧 buffer 内容只关 View；旧持久非 buffer 内容隐藏，其余销毁。
    pub fn set_pane_buffer(
        &mut self,
        pane: u64,
        doc_id: helix_view::DocumentId,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) -> Result<(), String> {
        use crate::ui::displayable::ContentKind;

        if pane == 0 || self.main_tree.component(pane).is_none() {
            return Err("pane.set_buffer: 目标 pane 不存在或是主编辑器".into());
        }
        if self.main_tree.is_rail(pane) || self.main_tree.is_fixed(pane) {
            return Err("pane.set_buffer: rail/fixed pane 不能替换内容".into());
        }
        let old = self
            .main_tree
            .content_entry_of(pane)
            .map(|entry| (entry.kind, entry.caps));
        if matches!(old.map(|(kind, _)| kind), Some(ContentKind::Editor)) {
            return Err("pane.set_buffer: 主编辑器内容不能替换".into());
        }
        if !editor.documents.contains_key(&doc_id) {
            return Err(format!(
                "pane.set_buffer: buffer {} 不存在（可能已关闭）",
                doc_id.as_u64()
            ));
        }

        // 已显示同一 Document：只聚焦，不重复建 View / 内容。
        if let Some(vid) = self.main_tree.view_id_of(pane) {
            if editor
                .views
                .try_get(vid)
                .is_some_and(|view| view.doc == doc_id)
            {
                self.main_tree.focus(pane);
                self.sync_editor_focus(editor);
                self.sync_layout_cache(js);
                return Ok(());
            }
        }

        // 新 View：优先克隆当前聚焦 view（复制光标/滚动），否则新建。
        let gutters = editor.config().gutters.clone();
        let cur = editor
            .views
            .try_get(editor.views.focus)
            .filter(|view| view.doc == doc_id)
            .cloned();
        let view = cur.unwrap_or_else(|| helix_view::view::View::new(doc_id, gutters));
        let vid = editor.views.register_flat(view);
        if let Some(doc) = editor.document_mut(doc_id) {
            doc.ensure_view_init(vid);
            doc.mark_as_focused();
        }

        // 旧 buffer 的 View 必须先注销，否则 EditorView 会把它当成未认领 view 再画一遍。
        if matches!(old.map(|(kind, _)| kind), Some(ContentKind::Buffer)) {
            if let Some(old_vid) = self.main_tree.view_id_of(pane) {
                if editor.views.contains(old_vid) {
                    editor.close(old_vid);
                }
            }
        }
        // 旧 buffer 内容随 View 关闭一起销毁；旧非 buffer 内容隐藏。
        let destroy_old = matches!(old.map(|(kind, _)| kind), Some(ContentKind::Buffer));
        let new_id = self
            .main_tree
            .insert_content(Box::new(crate::ui::BufferLeaf { view_id: vid }));
        self.main_tree.replace_content(pane, new_id, destroy_old);
        self.main_tree.focus(pane);
        self.sync_editor_focus(editor);
        self.emit_content_event(editor, js.as_deref_mut(), "content-open", new_id);
        self.emit_content_event(editor, js.as_deref_mut(), "pane-content-change", new_id);
        self.sync_layout_cache(js);
        Ok(())
    }

    /// `C-w x`：隐藏活动 pane 的非 buffer 内容。
    ///
    /// buffer 关闭请用 `C-w q`；终端/面板都只 detach，组件状态与 pty 保留。
    pub fn hide_active_pane(
        &mut self,
        editor: &mut Editor,
        js: Option<&mut helix_js::host::JsHost>,
    ) {
        let pane = self.main_tree.active();
        if pane == 0 {
            editor.set_status("主编辑器 pane 不能关闭");
            return;
        }
        match self.main_tree.content_kind_of(pane) {
            Some(crate::ui::displayable::ContentKind::Buffer) => {
                editor.set_status("buffer 不支持隐藏；C-w q 关闭 View（文档留在 bufferline）");
            }
            Some(crate::ui::displayable::ContentKind::Editor) => {
                editor.set_status("主编辑器 pane 不能隐藏");
            }
            Some(_) => {
                if self.main_tree.detach_pane(pane).is_none() {
                    editor.set_status("当前 pane 固定/侧栏，不能隐藏；C-w q 可关闭");
                    return;
                }
                self.sync_editor_focus(editor);
                self.sync_layout_cache(js);
                editor.set_status("内容已隐藏；space B 可恢复/销毁");
            }
            None => {}
        }
    }

    /// `C-w X`：销毁活动 pane 的非 buffer 内容。buffer 内容拒绝并指向 `:bc`。
    pub fn kill_active_content(
        &mut self,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        let pane = self.main_tree.active();
        let kind = self.main_tree.content_kind_of(pane);
        match kind {
            Some(crate::ui::displayable::ContentKind::Buffer) => {
                editor.set_status("buffer 内容不能单独销毁；关闭 buffer 请用 :bc / :bc!");
                return;
            }
            Some(crate::ui::displayable::ContentKind::Editor) | None => {
                editor.set_status("主编辑器内容不能销毁");
                return;
            }
            Some(_) => {}
        }
        if self.main_tree.is_rail(pane) {
            self.close_rail(pane, js.as_deref_mut());
        } else {
            self.remove_leaf(pane, js);
        }
        self.sync_editor_focus(editor);
    }

    /// 把隐藏内容挂回活动 pane；活动 pane 是主编辑器时先切一个新 pane。
    pub fn restore_hidden_content(
        &mut self,
        id: crate::ui::content::ContentId,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        let Some(entry) = self.main_tree.contents().get(id) else {
            editor.set_status("内容已不存在");
            return;
        };
        if entry.kind == crate::ui::displayable::ContentKind::Buffer
            || entry.kind == crate::ui::displayable::ContentKind::Editor
        {
            editor.set_status("buffer 内容请在 bufferline / C-w b 中处理");
            return;
        }
        // 优先按 `C-w x` 隐藏时记录的原槽位恢复：兄弟节点、方向、side、比例。
        // 这样隐藏的右侧面板不会跑到主编辑器右边，左侧/上方也不会被翻转。
        if let Some(slot) = self.main_tree.hidden_slot(id) {
            if self.main_tree.node_kind(slot.sibling).is_some() {
                let restored = self.main_tree.split_at_group(
                    Some(slot.sibling),
                    slot.dir,
                    slot.new_first,
                    slot.ratio,
                    Box::new(crate::ui::placeholder::ContentPlaceholder),
                );
                if let Some(new_pane) = restored {
                    self.main_tree.take_hidden_slot(id);
                    // 占位组件只用于让 split_at_group 分配 pane；立即换成真实内容。
                    self.main_tree.replace_content(new_pane, id, true);
                    if slot.dock {
                        self.main_tree.set_dock(Some(new_pane));
                    }
                    self.main_tree.focus(new_pane);
                    self.sync_editor_focus(editor);
                    self.emit_content_event(editor, js.as_deref_mut(), "content-open", id);
                    self.sync_layout_cache(js);
                    return;
                }
            }
            // 兄弟节点已经不在树里（被关闭/移动）⇒ 丢弃失效槽位，走回退。
            self.main_tree.take_hidden_slot(id);
        }

        let active = self.main_tree.active();
        let created = active == 0;
        let pane = if created {
            let Some(new_pane) = self.split_leaf(
                crate::ui::layout::SplitDir::H,
                false,
                Box::new(crate::ui::placeholder::ContentPlaceholder),
                js.as_deref_mut(),
            ) else {
                editor.set_error("无法为新内容创建 pane");
                return;
            };
            new_pane
        } else {
            active
        };
        let old_is_buffer = self.main_tree.content_kind_of(pane)
            == Some(crate::ui::displayable::ContentKind::Buffer);
        if old_is_buffer {
            if let Some(old_vid) = self.main_tree.view_id_of(pane) {
                if editor.views.contains(old_vid) {
                    editor.close(old_vid);
                }
            }
        }
        // 新建 pane 的占位组件必须销毁；旧 buffer 内容销毁；旧非 buffer 内容隐藏。
        self.main_tree
            .replace_content(pane, id, old_is_buffer || created);
        self.main_tree.focus(pane);
        self.sync_editor_focus(editor);
        self.emit_content_event(editor, js.as_deref_mut(), "content-open", id);
        self.sync_layout_cache(js);
    }

    /// `space B`：打开 ibuffer（buffer + 可见/隐藏内容）。
    pub fn open_ibuffer(&mut self, editor: &mut Editor, js: Option<&mut helix_js::host::JsHost>) {
        self.open_ibuffer_with(editor, js, crate::ui::ibuffer::IbufferState::default());
    }

    /// 带状态重开（保留排序/过滤/折叠/标记）。
    pub fn open_ibuffer_with(
        &mut self,
        editor: &mut Editor,
        js: Option<&mut helix_js::host::JsHost>,
        state: crate::ui::ibuffer::IbufferState,
    ) {
        self.prune_stale_buffer_contents(editor, js);
        let items = self.ibuffer_items(editor);
        let ibuffer = crate::ui::ibuffer::Ibuffer::new(items, state);
        self.push(Box::new(crate::ui::overlay::overlaid(ibuffer)));
    }

    fn ibuffer_items(&self, editor: &Editor) -> Vec<crate::ui::ibuffer::IbufferItem> {
        use crate::ui::displayable::ContentKind;
        use crate::ui::ibuffer::{IbufferGroup, IbufferItem, IbufferKey};

        let current_doc = editor
            .views
            .try_get(editor.views.focus)
            .map(|view| view.doc);
        let mut items = Vec::new();

        for doc in editor.documents.values() {
            let rel = doc.path().map(helix_stdx::path::get_relative_path);
            let name = rel
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| helix_view::document::SCRATCH_BUFFER_NAME.to_string());
            let info = rel
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default();
            items.push(IbufferItem {
                key: IbufferKey::Buffer(doc.id()),
                name,
                kind: ContentKind::Buffer,
                info,
                modified: doc.is_modified(),
                visible: editor.views.views().any(|(view, _)| view.doc == doc.id()),
                current: current_doc == Some(doc.id()),
                recent: doc.focused_at.elapsed().as_millis() as u64,
                size: doc.text().len_lines(),
                group: IbufferGroup::Buffers,
            });
        }

        for entry in self.main_tree.contents().entries() {
            if matches!(
                entry.kind,
                ContentKind::Buffer | ContentKind::Editor | ContentKind::Picker
            ) {
                continue;
            }
            let pane = self.main_tree.pane_of_content(entry.id);
            let group = match entry.kind {
                ContentKind::Terminal => IbufferGroup::Terminals,
                ContentKind::Panel => IbufferGroup::Panels,
                _ => IbufferGroup::Other,
            };
            items.push(IbufferItem {
                key: IbufferKey::Content(entry.id),
                name: entry.title.clone(),
                kind: entry.kind,
                info: pane
                    .map(|pane| format!("pane {pane}"))
                    .unwrap_or_else(|| "hidden · 隐藏".to_string()),
                modified: false,
                visible: pane.is_some(),
                current: pane == Some(self.main_tree.active()),
                recent: u64::MAX - entry.id.as_u64(),
                size: 0,
                group,
            });
        }

        items
    }

    /// 执行 ibuffer 动作；除“打开”外都会重开列表以刷新快照。
    pub fn run_ibuffer_action(
        &mut self,
        action: crate::ui::ibuffer::IbufferAction,
        mut state: crate::ui::ibuffer::IbufferState,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        use crate::ui::ibuffer::{IbufferAction, IbufferKey, IbufferOpenMode};

        let mut reopen = true;
        match action {
            IbufferAction::Open { key, mode } => {
                reopen = false;
                match key {
                    IbufferKey::Buffer(doc_id) => {
                        let action = match mode {
                            IbufferOpenMode::Replace => helix_view::editor::Action::Replace,
                            IbufferOpenMode::HorizontalSplit => {
                                helix_view::editor::Action::HorizontalSplit
                            }
                            IbufferOpenMode::VerticalSplit => {
                                helix_view::editor::Action::VerticalSplit
                            }
                        };
                        editor.switch(doc_id, action);
                        self.sync_editor_focus(editor);
                    }
                    IbufferKey::Content(content_id) => {
                        if let Some(pane) = self.main_tree.pane_of_content(content_id) {
                            self.focus_leaf(pane, js.as_deref_mut());
                            self.sync_editor_focus(editor);
                        } else {
                            self.restore_hidden_content(content_id, editor, js.as_deref_mut());
                        }
                    }
                }
            }
            IbufferAction::Kill { key, force } => {
                let result = match key {
                    IbufferKey::Buffer(doc_id) => match editor.close_document(doc_id, force) {
                        Ok(()) => Ok(()),
                        Err(helix_view::editor::CloseError::BufferModified(name)) => {
                            Err(format!("{name} 已修改；K 强制关闭"))
                        }
                        Err(helix_view::editor::CloseError::DoesNotExist) => {
                            Err("buffer 不存在".to_string())
                        }
                        Err(helix_view::editor::CloseError::SaveError(err)) => {
                            Err(format!("保存失败: {err}"))
                        }
                    },
                    IbufferKey::Content(content_id) => {
                        self.close_content_by_id(content_id, editor, js.as_deref_mut())
                    }
                };
                match result {
                    Ok(()) => {
                        state.marks.remove(&key);
                        editor.set_status("已关闭");
                    }
                    Err(err) => editor.set_error(format!("关闭失败: {err}")),
                }
            }
            IbufferAction::Execute { force, keys } => {
                let mut closed = 0usize;
                let mut destroyed = 0usize;
                let mut skipped = 0usize;
                let mut failed = 0usize;
                for key in keys {
                    match key {
                        IbufferKey::Buffer(doc_id) => match editor.close_document(doc_id, force) {
                            Ok(()) => {
                                closed += 1;
                                state.marks.remove(&key);
                            }
                            Err(helix_view::editor::CloseError::BufferModified(_)) => {
                                skipped += 1;
                            }
                            Err(_) => {
                                failed += 1;
                            }
                        },
                        IbufferKey::Content(content_id) => {
                            match self.close_content_by_id(content_id, editor, js.as_deref_mut()) {
                                Ok(()) => {
                                    destroyed += 1;
                                    state.marks.remove(&key);
                                }
                                Err(_) => {
                                    failed += 1;
                                }
                            }
                        }
                    }
                }
                editor.set_status(format!(
                    "关闭 {closed} buffer · 销毁 {destroyed} 内容 · 跳过 {skipped} 修改 · 失败 {failed}"
                ));
            }
            IbufferAction::Refresh => {}
        }

        if reopen {
            self.open_ibuffer_with(editor, js, state);
        }
    }

    /// 内容协议事件：从内容表读取元数据，构造 term 侧上下文后泵给 JS。
    fn emit_content_event(
        &mut self,
        editor: &mut Editor,
        js: Option<&mut helix_js::host::JsHost>,
        name: &str,
        id: crate::ui::content::ContentId,
    ) {
        let Some(entry) = self.main_tree.contents().get(id) else {
            return;
        };
        let data = helix_js::ContentEventData {
            content_id: id.as_u64(),
            kind: entry.kind.as_str().to_string(),
            pane_id: self.main_tree.pane_of_content(id),
            title: entry.title.clone(),
        };
        let ctx = crate::commands::typed::command_context(editor);
        if let Some(host) = js {
            if let Err(err) = host.emit_content_event(name, &ctx, data) {
                helix_js::log::error_in(host.state(), "event:content", format!("{name}: {err}"));
            }
        }
    }

    /// `helix.pane.set_content(pane, content)`：把隐藏内容挂到目标 pane。
    ///
    /// 规则（Phase C）：
    /// - pane 0（主编编辑器）不能替换；
    /// - buffer/editor 内容不能通过 content id 搬动；
    /// - 一个 content 只能挂一个 pane（v1 不共享）；
    /// - 目标 pane 的旧 buffer 内容只关 View；旧持久内容隐藏，其余销毁。
    pub fn set_pane_content(
        &mut self,
        pane: u64,
        id: crate::ui::content::ContentId,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) -> Result<(), String> {
        use crate::ui::displayable::ContentKind;

        if pane == 0 || self.main_tree.component(pane).is_none() {
            return Err("pane.set_content: 目标 pane 不存在或是主编辑器".into());
        }
        let Some(entry) = self.main_tree.contents().get(id) else {
            return Err(format!(
                "pane.set_content: content {} 不存在（可能已销毁）",
                id.as_u64()
            ));
        };
        if matches!(entry.kind, ContentKind::Buffer | ContentKind::Editor) {
            return Err("pane.set_content: buffer/editor 内容不能通过 content id 搬动".into());
        }
        if let Some(existing) = self.main_tree.pane_of_content(id) {
            if existing == pane {
                return Ok(());
            }
            return Err(format!(
                "pane.set_content: content {} 已挂在 pane {existing}；v1 不支持跨 pane 共享",
                id.as_u64()
            ));
        }
        let old = self
            .main_tree
            .content_entry_of(pane)
            .map(|entry| (entry.kind, entry.caps));
        if matches!(old.map(|(kind, _)| kind), Some(ContentKind::Buffer)) {
            if let Some(old_vid) = self.main_tree.view_id_of(pane) {
                if editor.views.contains(old_vid) {
                    editor.close(old_vid);
                }
            }
        }
        // 旧 buffer 内容随 View 关闭一起销毁；旧非 buffer 内容隐藏。
        let destroy_old = matches!(old.map(|(kind, _)| kind), Some(ContentKind::Buffer));
        self.main_tree.replace_content(pane, id, destroy_old);
        self.main_tree.focus(pane);
        self.sync_editor_focus(editor);
        self.emit_content_event(editor, js.as_deref_mut(), "content-open", id);
        self.emit_content_event(editor, js.as_deref_mut(), "pane-content-change", id);
        self.sync_layout_cache(js);
        Ok(())
    }

    /// `helix.content.close(ref)` / `:content-close`：按 content id 销毁。
    ///
    /// buffer/editor 内容拒绝；隐藏内容直接从内容表移除；可见内容按 pane 关闭路径销毁。
    pub fn close_content_by_id(
        &mut self,
        id: crate::ui::content::ContentId,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) -> Result<(), String> {
        use crate::ui::displayable::ContentKind;

        let Some(entry) = self.main_tree.contents().get(id) else {
            return Err(format!("content {} 不存在（可能已销毁）", id.as_u64()));
        };
        match entry.kind {
            ContentKind::Buffer => {
                return Err("buffer 内容不能单独销毁；关闭 buffer 请用 :bc / :bc!".into());
            }
            ContentKind::Editor => return Err("主编辑器内容不能销毁".into()),
            _ => {}
        }
        self.emit_content_event(editor, js.as_deref_mut(), "content-close", id);
        let Some(pane) = self.main_tree.pane_of_content(id) else {
            self.main_tree.remove_content(id);
            self.sync_layout_cache(js);
            return Ok(());
        };
        if pane == 0 {
            return Err("主编辑器内容不能销毁".into());
        }
        if self.main_tree.is_rail(pane) {
            self.close_rail(pane, js.as_deref_mut());
        } else {
            self.remove_leaf(pane, js);
        }
        self.sync_editor_focus(editor);
        Ok(())
    }

    /// 关闭 rail(专用:x/ClosePanel 落在 rail 上;LayoutTree.remove 对 rail 免疫)
    pub fn close_rail(&mut self, id: u64, js: Option<&mut helix_js::host::JsHost>) -> bool {
        if self.main_tree.is_rail(id) {
            self.main_tree.take_rail();
            self.sync_layout_cache(js);
            true
        } else {
            false
        }
    }

    /// 收编孤儿 view(旧 view-tree 分裂遗留/启动多文件等非叶 view)为 BufferLeaf 叶:
    /// 保留首个作为编辑器叶,其余逐个开叶。调用点:Application::new 启动末尾。
    pub fn adopt_orphan_views(
        &mut self,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        let claimed = self.main_tree.claimed_view_ids();
        let views: Vec<helix_view::ViewId> = editor
            .views
            .views()
            .map(|(v, _)| v.id)
            .filter(|id| !claimed.contains(id))
            .collect();
        if views.len() <= 1 {
            return; // 0 或仅编辑器自身 view,无需收编
        }
        for vid in views.iter().skip(1) {
            self.split_leaf(
                crate::ui::layout::SplitDir::H,
                false,
                Box::new(crate::ui::BufferLeaf { view_id: *vid }),
                js.as_deref_mut(),
            );
        }
        self.sync_editor_focus(editor);
    }

    /// 把面板注册为 rail(侧栏):side left/right → LayoutTree 边缘全高;bottom 维持普通叶。
    /// size=面板期望列宽(整数值)。返回新叶 id。
    pub fn register_panel(
        &mut self,
        panel: crate::ui::PluginPanel,
        side: crate::ui::plugin_panel::PanelSide,
        size: u16,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> Option<u64> {
        let left = matches!(side, crate::ui::plugin_panel::PanelSide::Left);
        let width = self.area.width.max(1) as f32;
        let ratio = (size as f32 / width).clamp(0.05, 0.9);
        self.main_tree.register_rail(Box::new(panel), left, ratio);
        self.sync_layout_cache(js);
        self.main_tree.rail_leaf()
    }

    /// 把面板**停靠到底部**（横跨整宽）。与 `register_panel`（左右 rail）对称。
    pub fn register_bottom_panel(
        &mut self,
        panel: crate::ui::PluginPanel,
        size: u16,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> Option<u64> {
        let height = self.area.height.max(1) as f32;
        let share = (size as f32 / height).clamp(0.08, 0.9);
        let id = self.main_tree.register_dock_bottom(Box::new(panel), share);
        self.sync_layout_cache(js);
        Some(id)
    }

    /// 打开路径到新叶（buffer_open/:vsplit path/gf 共用落点）：editor.open(Load) 建/取 doc
    /// → open_buffer_leaf 挂叶。失败 set_error。返回是否成功。
    pub fn open_doc_in_new_leaf(
        &mut self,
        editor: &mut Editor,
        path: std::path::PathBuf,
        dir: crate::ui::layout::SplitDir,
        new_first: bool,
    ) -> bool {
        use helix_view::editor::Action;
        let doc_id = match editor.open(&path, Action::Load) {
            Ok(id) => id,
            Err(e) => {
                editor.set_error(format!("open: failed to open {}: {e}", path.display()));
                return false;
            }
        };
        self.open_buffer_leaf(editor, doc_id, dir, new_first, None);
        true
    }

    /// 在活动叶子旁开新 BufferLeaf 叶显示 doc_id（同 doc 双视图/打开文件落点）：
    /// 若当前 view 正显示该 doc 则克隆它（复制光标/滚动，对齐 core switch-Split 语义），
    /// 否则新建 view；register_flat 注册 → split_leaf 挂载 → focus 同步。
    pub fn open_buffer_leaf(
        &mut self,
        editor: &mut Editor,
        doc_id: helix_view::DocumentId,
        dir: crate::ui::layout::SplitDir,
        new_first: bool,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> Option<u64> {
        let gutters = editor.config().gutters.clone();
        let cur = editor
            .views
            .try_get(editor.views.focus)
            .filter(|v| v.doc == doc_id)
            .cloned();
        let view = cur.unwrap_or_else(|| helix_view::view::View::new(doc_id, gutters));
        let vid = editor.views.register_flat(view);
        if let Some(doc) = editor.document_mut(doc_id) {
            doc.ensure_view_init(vid);
            doc.mark_as_focused();
        }
        let leaf = self.split_leaf(
            dir,
            new_first,
            Box::new(crate::ui::BufferLeaf { view_id: vid }),
            js,
        );
        self.sync_editor_focus(editor);
        leaf
    }

    /// 开一个 buffer 叶，**在指定的组/根上切**（而不是切当前窗口）。
    ///
    /// `target = None` ⇒ 整窗切一刀：`dir = V, new_first = false` 就是
    /// "新窗口贴在底边、横跨整宽"（Pane 模式 `C-w D`）。
    #[allow(clippy::too_many_arguments)] // 与 split_* 同一族原语
    pub fn open_buffer_leaf_at(
        &mut self,
        editor: &mut Editor,
        doc_id: helix_view::DocumentId,
        target: Option<u64>,
        dir: crate::ui::layout::SplitDir,
        new_first: bool,
        new_size: u16,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> Option<u64> {
        let gutters = editor.config().gutters.clone();
        let cur = editor
            .views
            .try_get(editor.views.focus)
            .filter(|v| v.doc == doc_id)
            .cloned();
        let view = cur.unwrap_or_else(|| helix_view::view::View::new(doc_id, gutters));
        let vid = editor.views.register_flat(view);
        if let Some(doc) = editor.document_mut(doc_id) {
            doc.ensure_view_init(vid);
            doc.mark_as_focused();
        }
        let leaf = self.split_at_group(
            target,
            dir,
            new_first,
            new_size,
            Box::new(crate::ui::BufferLeaf { view_id: vid }),
            js,
        );
        self.sync_editor_focus(editor);
        leaf
    }

    /// 统一分屏入口：`hsplit` / `vsplit`、`:hsplit` / `:vsplit`、Pane `d/v/n/D/R`
    /// 都走这里，避免"命令一套、模式一套"的重复实现。
    ///
    /// 返回新叶 id（没有可用的 doc 时 `None`）。
    pub fn split_active_leaf(
        &mut self,
        editor: &mut Editor,
        dir: crate::ui::layout::SplitDir,
        kind: SplitKind,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> Option<u64> {
        let doc_id = match kind {
            SplitKind::Scratch => editor.create_scratch_document(),
            SplitKind::CurrentDoc | SplitKind::Area { .. } => {
                editor.views.try_get(editor.views.focus).map(|v| v.doc)?
            }
        };
        match kind {
            SplitKind::Area { size } => {
                self.open_buffer_leaf_at(editor, doc_id, None, dir, false, size, js)
            }
            SplitKind::CurrentDoc | SplitKind::Scratch => {
                self.open_buffer_leaf(editor, doc_id, dir, false, js)
            }
        }
    }

    pub fn zoom_leaf(&mut self, id: u64, js: Option<&mut helix_js::host::JsHost>) {
        self.main_tree.zoom(id);
        self.sync_layout_cache(js);
    }

    pub fn unzoom(&mut self, js: Option<&mut helix_js::host::JsHost>) {
        self.main_tree.unzoom();
        self.sync_layout_cache(js);
    }

    pub fn resize_leaf(&mut self, id: u64, ratio: f32, js: Option<&mut helix_js::host::JsHost>) {
        // 组：只调它自己那条分界（"这排窗口占多少"）；叶子：老行为（路径上所有祖先）
        if self.main_tree.node_kind(id) == Some(crate::ui::layout::NodeKind::Group) {
            self.main_tree.resize_share(id, ratio);
        } else {
            self.main_tree.resize(id, ratio);
        }
        self.sync_layout_cache(js);
    }

    /// 按方向调整叶子份额（H=左右 / V=上下；delta>0 增大该叶子）。返回是否调整。
    pub fn resize_leaf_dir(
        &mut self,
        id: u64,
        dir: crate::ui::layout::SplitDir,
        delta: f32,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        let ret = self.main_tree.resize_leaf_dir(id, dir, delta);
        self.sync_layout_cache(js);
        ret
    }

    /// 交换两个叶子的内容（组件引用互换，树结构/焦点不变）。
    pub fn swap_leaves(
        &mut self,
        id1: u64,
        id2: u64,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        let ret = self.main_tree.swap(id1, id2);
        self.sync_layout_cache(js);
        ret
    }

    /// 最小化/恢复叶子（不占布局，渲染为底部标题横条）
    pub fn minimize_leaf(
        &mut self,
        id: u64,
        minimized: bool,
        js: Option<&mut helix_js::host::JsHost>,
    ) {
        self.main_tree.set_minimized(id, minimized);
        self.sync_layout_cache(js);
    }

    /// 聚焦方向邻居（布局模式 h/j/k/l）；无邻居返回 None。
    /// `scope` 来自 `[editor] focus-scope`（geometry = 可跨组；group = 只在组内）。
    pub fn focus_leaf_dir(
        &mut self,
        id: u64,
        dir: crate::ui::layout::SplitDir,
        first: bool,
        scope: helix_view::editor::FocusScope,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> Option<u64> {
        let ret = self.main_tree.focus_dir_scoped(id, dir, first, scope);
        self.sync_layout_cache(js);
        ret
    }

    /// 与方向邻居交换内容（布局模式 H/J/K/L）；无邻居返回 false
    pub fn swap_leaf_dir(
        &mut self,
        id: u64,
        dir: crate::ui::layout::SplitDir,
        first: bool,
        js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        let ret = self.main_tree.swap_dir(id, dir, first);
        self.sync_layout_cache(js);
        ret
    }

    /// equalize：传叶子 → 它最内层那一层恢复 50/50；传**组** → 组内所有分界都等分。
    pub fn equalize_node(&mut self, id: u64, js: Option<&mut helix_js::host::JsHost>) {
        self.main_tree.equalize_node(id);
        self.sync_layout_cache(js);
    }

    /// 最小化叶子 id
    pub fn minimized_leaf(&self) -> Option<u64> {
        self.main_tree.minimized_leaf()
    }

    /// 方向字符 → (SplitDir, 是否 first 侧)。h/k → first;l/j → second。
    fn window_dir(c: char) -> (crate::ui::layout::SplitDir, bool) {
        match c {
            'h' => (crate::ui::layout::SplitDir::H, true),
            'l' => (crate::ui::layout::SplitDir::H, false),
            'k' => (crate::ui::layout::SplitDir::V, true),
            'j' => (crate::ui::layout::SplitDir::V, false),
            _ => unreachable!(),
        }
    }

    /// 窗口模式:方向聚焦(h/j/k/l)。委托 focus_leaf_dir(内部 neighbor_leaf+focus,含缓存同步)
    /// 终端 Insert 直通模式:前缀键放行给 pty(终端内 vim/emacs 需要),
    /// 模式不在直通态下进入;Normal(滚动)态的终端/编辑器/面板焦点照常进模式。
    fn terminal_passthrough(&mut self) -> bool {
        self.with_active_terminal_mut(|terminal| {
            matches!(
                terminal.input_mode(),
                crate::ui::plugin_terminal::TermInputMode::Insert
            )
        })
        .unwrap_or(false)
    }

    fn window_mode_focus(&mut self, c: char, cx: &mut Context) {
        let (dir, side) = Self::window_dir(c);
        let a = self.main_tree.active();
        let scope = cx.editor.config().focus_scope;
        let moved = self
            .focus_leaf_dir(a, dir, side, scope, cx.js.as_deref_mut())
            .is_some();
        if !moved && scope == helix_view::editor::FocusScope::Group {
            // `group` 作用域下"没动"是**正常**结果（到组边界了），必须说出来，
            // 否则用户以为按键坏了。
            cx.editor.set_status(
                "已到当前组的边界：p / P / Tab 跨组（或 [editor] focus-scope = \"geometry\"）",
            );
        }
        self.sync_editor_focus(cx.editor);
        self.exit_pane_mode_on_plugin_focus(cx);
    }

    /// Pane 模式落到插件面板（dapui/filetree）后自动退出。
    ///
    /// Pane 模式里 `n` 是 split、`j/k` 是窗口导航；如果用户用 `C-w l` 进了 dapui
    /// 还留在 Pane，下一个 `n` 会被当成 split 并把焦点送回新 editor。退出后
    /// dapui 的 `n/s/o` 才会生效。要再切面板，`C-w` 本身是 toggle，按一次即可。
    fn exit_pane_mode_on_plugin_focus(&mut self, cx: &mut Context) {
        if self.pane_mode == PaneMode::Pane && self.main_tree.active_leaf_scope().is_some() {
            self.set_pane_mode(PaneMode::Normal, cx);
        }
    }

    /// 窗口模式:与方向邻居交换内容(H/J/K/L)。委托 swap_leaf_dir(含缓存同步)
    fn window_mode_swap(&mut self, c: char, js: Option<&mut helix_js::host::JsHost>) {
        let (dir, side) = Self::window_dir(c);
        let a = self.main_tree.active();
        let _ = self.swap_leaf_dir(a, dir, side, js);
    }

    /// `p` / `P` / `Tab`:活动叶在堆叠组里 → **轮转堆叠**(组内容就地切换);
    /// 否则维持"切下一个/上一个窗口"。轮转后活动叶跟着新锚走
    /// (零映射:兄弟成员覆盖同一区域 —— 规格 A.6/A.7)。
    fn pane_cycle_or_stack(&mut self, forward: bool, cx: &mut Context) {
        let active = self.main_tree.active();
        if self.main_tree.is_stacked(active) {
            if let Some(new_anchor) = self.main_tree.stack_rotate(active, forward) {
                self.main_tree.focus(new_anchor);
                self.sync_editor_focus(cx.editor);
                self.sync_layout_cache(cx.js.as_deref_mut());
                self.exit_pane_mode_on_plugin_focus(cx);
                return;
            }
        }
        self.window_mode_cycle_focus(forward, cx);
    }

    /// 切到下一个/上一个叶子(按树中序环绕)。zellij 的 `p` / `Tab`。
    fn window_mode_cycle_focus(&mut self, forward: bool, cx: &mut Context) {
        self.cycle_focus(forward, cx.editor, cx.js.as_deref_mut());
        self.exit_pane_mode_on_plugin_focus(cx);
    }

    /// 按树中序循环聚焦；供 Pane 模式与上游 `rotate_view` 共用。
    pub fn cycle_focus(
        &mut self,
        forward: bool,
        editor: &mut Editor,
        js: Option<&mut helix_js::host::JsHost>,
    ) {
        let ids = self.main_tree.leaf_ids();
        if ids.len() < 2 {
            return;
        }
        let active = self.main_tree.active();
        let pos = ids.iter().position(|&i| i == active).unwrap_or(0);
        let next = if forward {
            (pos + 1) % ids.len()
        } else {
            (pos + ids.len() - 1) % ids.len()
        };
        self.main_tree.focus(ids[next]);
        self.sync_editor_focus(editor);
        self.sync_layout_cache(js);
    }

    /// 方向 resize(C-h/l 宽度 ∓5%;C-j/k 高度 ∓5%)。`sign` 取反即反方向。
    /// 委托 resize_leaf_dir(含缓存同步)
    fn window_mode_resize_signed(&mut self, c: char, sign: f32) {
        let (dir, delta) = match c {
            'h' => (crate::ui::layout::SplitDir::H, -0.05),
            'l' => (crate::ui::layout::SplitDir::H, 0.05),
            'j' => (crate::ui::layout::SplitDir::V, -0.05),
            'k' => (crate::ui::layout::SplitDir::V, 0.05),
            _ => unreachable!(),
        };
        let _ = self.resize_leaf_dir(self.main_tree.active(), dir, delta * sign, None);
    }

    /// 兼容旧 `C-h` Move 键：普通态进入 Pane，Pane 内退出。
    ///
    /// `C-n` / `C-y` 的旧顶层入口已删除；resize/scroll 只能从 Pane 内按
    /// `r` / `y` 进入（`pane_mode_key` 处理）。
    fn handle_legacy_pane_prefix(
        &mut self,
        key: helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> bool {
        use helix_view::input::KeyCode;
        // Pane 子前缀里 Esc 只退回 Pane，不退出整个 Pane 模式。
        if self.pane_mode == PaneMode::Pane
            && self.pane_prefix != PanePrefix::None
            && key.code == KeyCode::Esc
        {
            self.set_pane_prefix(PanePrefix::None, cx);
            return true;
        }
        if !key
            .modifiers
            .contains(helix_view::input::KeyModifiers::CONTROL)
            || key.code != KeyCode::Char('h')
        {
            return false;
        }
        match self.pane_mode {
            PaneMode::Normal => self.set_pane_mode(PaneMode::Pane, cx),
            PaneMode::Pane => self.set_pane_mode(PaneMode::Normal, cx),
            PaneMode::Locked => return false,
        }
        true
    }

    fn set_pane_mode(&mut self, mode: PaneMode, cx: &mut Context) {
        self.invalidate_scene();
        self.pane_mode = mode;
        self.pane_labels = None;
        if mode != PaneMode::Pane {
            self.pane_prefix = PanePrefix::None;
        }
        crate::input_router::set_current_pane_mode(mode);
        // 插件侧可见性:helix.pane_mode.* + pane-mode-change 事件(单一来源)
        Self::publish_pane_mode(mode, self.pane_prefix, cx);
        if mode == PaneMode::Normal {
            cx.editor.autoinfo = None;
        } else {
            self.pane_mode_hint(mode, cx);
        }
    }

    /// 只在 `Pane` 内切换 resize/scroll 子前缀。
    ///
    /// 必须同时更新 JS 快照（`helix.pane_mode.keymap()`）并刷新提示，
    /// 否则 which-key 的弹层标题会一直停在 `C-w`。
    fn set_pane_prefix(&mut self, prefix: PanePrefix, cx: &mut Context) {
        self.invalidate_scene();
        if self.pane_prefix == prefix {
            return;
        }
        self.pane_prefix = prefix;
        Self::publish_pane_mode(self.pane_mode, prefix, cx);
        self.pane_mode_hint(self.pane_mode, cx);
    }

    /// 平级模式的键位表(单一来源在 `input_router::pane_hints`)。
    ///
    /// 保留这个薄包装:内置 Info 与 `publish_pane_mode` 都从这里取,而表的**定义**搬到了
    /// 输入层模块(与徽标/路由放在一起,避免又出现"表在这里、语义在那里")。
    fn pane_mode_entries(
        mode: PaneMode,
        prefix: PanePrefix,
    ) -> (
        &'static str,
        Vec<(&'static str, &'static str, &'static str, bool)>,
    ) {
        crate::input_router::pane_hints_with_prefix(mode, prefix)
    }

    /// 把模式快照推给插件:helix.pane_mode.current()/keymap() 读它,
    /// 同时发 pane-mode-change 事件。单一来源 = pane_mode_entries。
    fn publish_pane_mode(mode: PaneMode, prefix: PanePrefix, cx: &mut Context) {
        let (title, entries) = Self::pane_mode_entries(mode, prefix);
        let keys: Vec<serde_json::Value> = entries
            .iter()
            .map(|(k, zh, en, enabled)| {
                let mut o = serde_json::json!({
                    "key": k,
                    "desc": zh,
                    "desc_en": en,
                    "enabled": enabled,
                });
                if !enabled {
                    o["reason"] = serde_json::json!("阶段② 余下");
                    o["reason_en"] = serde_json::json!("stage 2 remaining");
                }
                o
            })
            .collect();
        let json = serde_json::json!({
            "mode": title,
            "title": title,
            "keys": keys,
        })
        .to_string();
        if let Some(st) = cx.session_state() {
            helix_js::cache_pane_mode(&st, &json);
            helix_js::emit_pane_mode_change_in(&st, title);
        }
    }

    /// 键位提示（`input_router::hints()` 是唯一来源）：调试层优先，其次平级模式。
    /// 经 `keymap_hint` 可由 JS `set_keymap_hint` 接管，缺省用内置文本。
    fn pane_mode_hint(&mut self, mode: PaneMode, cx: &mut Context) {
        use helix_view::info::Info;
        let debug = cx.editor.is_debug_paused();
        let dapui_focused = cx.editor.debug_panel_focus;
        // 暂停但焦点在编辑器：只提示全局 F 键；`n/s/o` 要聚焦 dapui 才生效，
        // 不能在这里列出来让人以为"按了没反应"。
        let hint = if mode == PaneMode::Normal && debug && !dapui_focused {
            Some((
                "Debug".to_string(),
                crate::input_router::debug_global_hints(),
            ))
        } else {
            crate::input_router::hints_with_prefix_en(mode, debug, self.pane_prefix)
        };
        let Some((title, owned)) = hint else {
            return;
        };
        // 标题可能是动态的（"Debug"/"C-w r"…）⇒ 交给 JS 时给 `&str`，`Info` 的 title 用 `Cow`
        let key: &str = title.as_str();
        // `keymap_hint` 返回 `KeymapHint`（which-key 的 line 模式会回 `Hide`：自己 echo）
        let builtin = || {
            (
                owned
                    .iter()
                    .map(|(k, d)| format!("{k:<20} {d}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                "bottom-left".to_string(),
            )
        };
        let hinted = cx
            .session_state()
            .and_then(|st| helix_js::keymap_hint_in(&st, key, &owned));
        let (text, position) = match hinted {
            Some(helix_js::KeymapHint::Text { text, position }) => (text, position),
            Some(helix_js::KeymapHint::Hide) => return,
            None => builtin(),
        };
        let width = text.lines().map(|l| l.chars().count()).max().unwrap_or(0) as u16;
        let height = text.lines().count() as u16;
        cx.editor.autoinfo = Some(Info {
            title: std::borrow::Cow::Owned(title.clone()),
            text,
            width: width.saturating_add(2),
            height,
            position: crate::keymap::hint_position(&position),
        });
    }

    /// 是否有"输入态"层在前(命令行/提示/选择器/菜单/补全)。
    /// 终端与面板层不算:它们是叶子式内容,模式要在其焦点下可用。
    fn input_layer_active(&self) -> bool {
        // which-key 这类 `keep_pane_mode` 提示层只是展示，不是输入层；
        // 否则 Pane 子前缀里的 Esc 会被当成“输入层在前的 Prefix 让路”，
        // 直接走 `Plan::Pop` 退出整个 Pane。
        self.cached_scene_query().input_layer_active()
    }

    /// 平级模式内的按键。返回 `true` = 已消费;`false` = 放行给叶子(仅 `Locked`)。
    /// 执行一次"平级模式内的按键"（决策已由 `input_router::plan()` 做完）。
    ///
    /// 这里只留**动作分发**（要 `&mut self` 的方法）；前缀键切换与 `Esc` 弹层都在
    /// `plan()` 里，避免"同一语义两处实现"。
    fn pane_mode_key(
        &mut self,
        mode: PaneMode,
        key: &helix_view::input::KeyEvent,
        cx: &mut Context,
    ) -> bool {
        use helix_view::input::KeyCode;
        let ch = match key.code {
            KeyCode::Char(c) => Some(c),
            _ => None,
        };
        debug_assert_eq!(mode, self.pane_mode, "plan 与当前模式应一致");
        // 前缀键切换 / `Esc` 弹层 / Locked 放行 —— 都在 `input_router::plan()` 里做过了，
        // 走到这里只剩"这个模式的键位动作分发"。
        if mode != PaneMode::Pane {
            return true;
        }
        // 平级模式内的动作只认裸键。`C-n` / `C-y` 旧入口已删，其他 Ctrl 组合
        // （例如 C-d/C-n）也不能被当成 `d`/`n` 触发分屏等动作。
        if key
            .modifiers
            .contains(helix_view::input::KeyModifiers::CONTROL)
        {
            return true;
        }
        // Pane 内部前缀：resize / scroll
        match self.pane_prefix {
            PanePrefix::Resize => {
                let id = self.main_tree.active();
                if self.main_tree.is_leaf_floating(id) {
                    if let Some(c) = ch {
                        let (dw, dh) = match c {
                            'h' => (-0.02, 0.0),
                            'l' => (0.02, 0.0),
                            'j' => (0.0, -0.02),
                            'k' => (0.0, 0.02),
                            'H' => (0.02, 0.0),
                            'L' => (-0.02, 0.0),
                            'J' => (0.0, 0.02),
                            'K' => (0.0, -0.02),
                            '=' | '+' => (0.02, 0.02),
                            '-' => (-0.02, -0.02),
                            _ => (0.0, 0.0),
                        };
                        self.main_tree.float_scale(id, dw, dh);
                    }
                } else {
                    match ch {
                        Some(c @ ('h' | 'j' | 'k' | 'l')) => self.window_mode_resize_signed(c, 1.0),
                        Some(c @ ('H' | 'J' | 'K' | 'L')) => {
                            self.window_mode_resize_signed(c.to_ascii_lowercase(), -1.0)
                        }
                        Some('=') | Some('+') => self.window_mode_resize_signed('l', 1.0),
                        Some('-') => self.window_mode_resize_signed('h', 1.0),
                        _ => {}
                    }
                }
                return true;
            }
            PanePrefix::Scroll => {
                match ch {
                    Some('j') => self.pane_scroll(3, cx),
                    Some('k') => self.pane_scroll(-3, cx),
                    Some('d') => self.pane_scroll(12, cx),
                    Some('u') => self.pane_scroll(-12, cx),
                    Some('f') | Some('l') => self.pane_scroll(24, cx),
                    Some('b') | Some('h') => self.pane_scroll(-24, cx),
                    _ => match key.code {
                        KeyCode::Down => self.pane_scroll(3, cx),
                        KeyCode::Up => self.pane_scroll(-3, cx),
                        KeyCode::PageDown => self.pane_scroll(24, cx),
                        KeyCode::PageUp => self.pane_scroll(-24, cx),
                        _ => {}
                    },
                }
                return true;
            }
            PanePrefix::None => {}
        }
        let active = self.main_tree.active();
        let floating = self.main_tree.is_leaf_floating(active);
        if let Some(c) = ch {
            let provider = cx
                .js
                .as_deref()
                .and_then(|host| helix_js::content_api::provider_for_key(host.state(), c));
            if let Some(provider) = provider {
                return match crate::commands::typed::run_plugin_command(cx, &provider.command, &[])
                {
                    Ok(true) => true,
                    Ok(false) => {
                        cx.editor.set_error(format!(
                            "provider '{}' 的命令 '{}' 未注册",
                            provider.id, provider.command
                        ));
                        true
                    }
                    Err(err) => {
                        cx.editor
                            .set_error(format!("provider '{}' 运行失败: {err}", provider.id));
                        true
                    }
                };
            }
        }
        match ch {
            Some(c @ ('h' | 'j' | 'k' | 'l')) => self.window_mode_focus(c, cx),
            Some('H') if floating => self.main_tree.float_nudge(active, -0.02, 0.0),
            Some('J') if floating => self.main_tree.float_nudge(active, 0.0, 0.02),
            Some('K') if floating => self.main_tree.float_nudge(active, 0.0, -0.02),
            Some('L') if floating => self.main_tree.float_nudge(active, 0.02, 0.0),
            Some('H') => self.window_mode_swap('h', cx.js.as_deref_mut()),
            Some('J') => self.window_mode_swap('j', cx.js.as_deref_mut()),
            Some('K') => self.window_mode_swap('k', cx.js.as_deref_mut()),
            Some('L') => self.window_mode_swap('l', cx.js.as_deref_mut()),
            Some('n') => self.window_mode_split('n', cx),
            Some('d') => self.window_mode_split('s', cx),
            Some('v') => self.window_mode_split('v', cx),
            // 大写：在整个区域上切一刀
            Some('D') => self.window_mode_split('D', cx),
            Some('R') => self.window_mode_split('R', cx),
            Some('T') => self.open_full_width_terminal(cx),
            Some('b') => {
                self.put_current_buffer_in_pane(cx.editor, cx.js.as_deref_mut());
            }
            Some('q') => self.window_mode_close(cx),
            Some('x') => self.hide_active_pane(cx.editor, cx.js.as_deref_mut()),
            Some('X') => self.kill_active_content(cx.editor, cx.js.as_deref_mut()),
            Some('o') => self.only_active_leaf(cx.editor, cx.js.as_deref_mut()),
            Some('t') => {
                if self.main_tree.transpose_active() {
                    self.sync_layout_cache(cx.js.as_deref_mut());
                }
            }
            Some('f') => {
                self.run_command_in_pane(crate::commands::MappableCommand::goto_file_hsplit, cx)
            }
            Some('F') => {
                self.run_command_in_pane(crate::commands::MappableCommand::goto_file_vsplit, cx)
            }
            Some('m') => self.window_mode_zoom(cx.js.as_deref_mut()),
            Some('z') => self.window_mode_minimize(cx.js.as_deref_mut()),
            Some('r') => self.set_pane_prefix(PanePrefix::Resize, cx),
            Some('y') => self.set_pane_prefix(PanePrefix::Scroll, cx),
            Some('=') => {
                let id = self.main_tree.active();
                self.equalize_node(id, cx.js.as_deref_mut());
            }
            Some('a') => {
                let labels = crate::ui::pane_labels::PaneLabels::build(
                    &self.main_tree,
                    self.tree_area,
                    &cx.editor.config().jump_label_alphabet,
                );
                if labels.len() <= 1 {
                    cx.editor.set_status("只有一个可见 pane，无需标签聚焦");
                } else {
                    self.pane_labels = Some(labels);
                    cx.editor.set_status("按标签聚焦 pane，Esc 取消");
                }
            }
            Some('w') => self.pane_cycle_or_stack(true, cx),
            Some('e') => {
                let id = self.main_tree.active();
                self.main_tree.float_toggle(id);
                let now = self.main_tree.is_leaf_floating(id);
                cx.editor.set_status(if now {
                    "浮动 pane(再按 e 收回平铺)".to_string()
                } else {
                    "已收回平铺".to_string()
                });
            }
            Some('i') => {
                let id = self.main_tree.active();
                if self.main_tree.is_leaf_floating(id) {
                    let now = !self.main_tree.float_is_pinned(id);
                    self.main_tree.float_set_pinned(id, now);
                    cx.editor.set_status(if now {
                        "已 pin(置顶)"
                    } else {
                        "已取消 pin"
                    });
                } else {
                    cx.editor.set_status("pin 只对浮动 pane 有意义(w/e 先浮动)");
                }
            }
            Some('s') => self.window_mode_split('s', cx),
            Some('S') => {
                let id = self.main_tree.active();
                if self.main_tree.stack_new_with_sibling(id).is_some() {
                    self.sync_layout_cache(cx.js.as_deref_mut());
                    cx.editor
                        .set_status("已堆叠(p / P / Tab 在组内切换;再按 s 无效)");
                } else if self.main_tree.is_stacked(id) {
                    cx.editor.set_status("已在堆叠组里(p / P / Tab 切换)");
                } else {
                    cx.editor
                        .set_status("堆叠需要两个相邻的窗口(兄弟,可以是一整组):当前无法堆叠");
                }
            }
            Some('p') => self.pane_cycle_or_stack(true, cx),
            Some('P') => self.pane_cycle_or_stack(false, cx),
            _ if matches!(key.code, KeyCode::Tab) => self.pane_cycle_or_stack(true, cx),
            _ => {}
        }
        true // 模式内未绑定的键吞掉(不穿透)
    }

    /// Scroll 模式:滚动当前活动叶子的视口/回看缓冲，**不动光标**。
    ///
    /// - 终端叶子 → 滚回看缓冲（`PluginTerminal::scroll_by`）；
    /// - 编辑器叶子（id=0 里当前那个 view）与 `BufferLeaf`（自己持有的 view）→ 只搬
    ///   `view_offset`（`commands::scroll_view`）。
    ///
    /// 曾经的实现只看终端叶子 ⇒ 在编辑器里按 `C-y` 后 `j/k` 是**完全静默的空操作**，
    /// 看上去就是“模式没生效”。
    fn pane_scroll(&mut self, lines: i32, cx: &mut Context) {
        use helix_core::movement::Direction;
        if self
            .with_active_terminal_mut(|terminal| terminal.scroll_by(lines))
            .is_some()
        {
            return;
        }
        let active = self.main_tree.active();
        // 编辑器叶子：view 可能被其它叶子（BufferLeaf）认领，得避开
        let view_id = if active == 0 {
            let claimed = self.main_tree.claimed_view_ids();
            let focus = cx.editor.views.focus;
            if claimed.contains(&focus) || cx.editor.views.try_get(focus).is_none() {
                cx.editor
                    .views
                    .views()
                    .find(|(v, _)| !claimed.contains(&v.id))
                    .map(|(v, _)| v.id)
            } else {
                Some(focus)
            }
        } else {
            self.main_tree.view_id_of(active)
        };
        let Some(view_id) = view_id else {
            return;
        };
        let (direction, n) = if lines >= 0 {
            (Direction::Forward, lines as usize)
        } else {
            (Direction::Backward, lines.unsigned_abs() as usize)
        };
        crate::commands::scroll_view(cx.editor, view_id, n, direction);
    }

    /// `C-w T`：在**整窗底边**开一个终端。
    ///
    /// 核心不起 pty（那是 JS 侧的活：`helix.open_terminal` 里 spawn worker），
    /// 所以这里做一次**尽力而为**的命令派发：内置 terminal 插件注册的 `hterm-root`
    /// 就是 `open_terminal({side:"bottom", at:"root"})`。没装插件/没注册该命令时
    /// 不静默失败 —— 状态栏直接告诉用户装什么、或该按什么命令。
    fn open_full_width_terminal(&mut self, cx: &mut Context) {
        let ctx = helix_js::CommandContext {
            docs: vec![],
            path: None,
            text: String::new(),
            cursor: (0, 0),
            selection: ((0, 0), (0, 0)),
        };
        let outcome = cx.with_js(|host| host.run_command("hterm-root", &ctx));
        match outcome {
            // `Ok(false)` = 没有这个命令（插件没加载）—— `run_command` 对未注册的名字
            // 返回的是 Ok(false) 而不是 Err，不区分就会变成"按了没反应"。
            Some(Ok(false)) => cx.editor.set_status(
                "整宽终端需要内置 terminal 插件：:plugin-load terminal（之后 C-w T，或直接 :hterm-root）",
            ),
            Some(Ok(true)) => {
                // 插件的命令把请求入队了 ⇒ 在**命令边界**统一应用（与 typed 命令同一条路）
                let reqs =
                    crate::commands::typed::take_ui_requests_for(cx.js.as_deref());
                if let Err(e) = crate::commands::apply_ui_requests(cx.js.as_deref_mut(), reqs) {
                    cx.editor.set_status(format!("打开终端失败: {e}"));
                }
            }
            Some(Err(e)) => cx.editor.set_status(format!(
                "整宽终端打不开：{e}（需要内置 terminal 插件：:plugin-load terminal，或直接 :hterm-root）"
            )),
            None => cx.editor.set_status(
                "没有 JS 宿主：:plugin-load terminal 之后 C-w T 才有整宽终端（或 :hterm-root）",
            ),
        }
    }

    /// 窗口模式:创建新窗(v/s 同 doc 分屏,n 新空 buffer)。
    /// `D`/`R` = 在**根**上切（新窗跨满整个区域的宽/高），不切当前窗口。
    /// 创建后保持模式可连续操作。
    fn window_mode_split(&mut self, c: char, cx: &mut Context) {
        use crate::ui::layout::SplitDir;
        let (dir, kind) = match c {
            'n' => (SplitDir::V, SplitKind::Scratch),
            's' => (SplitDir::V, SplitKind::CurrentDoc),
            'v' => (SplitDir::H, SplitKind::CurrentDoc),
            'D' => (SplitDir::V, SplitKind::Area { size: 12 }),
            'R' => (SplitDir::H, SplitKind::Area { size: 40 }),
            _ => unreachable!(),
        };
        self.split_active_leaf(cx.editor, dir, kind, cx.js.as_deref_mut());
    }

    /// 窗口模式:关闭活动窗口。优先关闭覆盖层(layers)中的终端/面板浮层;
    /// 否则关闭布局树活动叶子(编辑器叶子 id=0 不可关)。
    fn window_mode_close(&mut self, cx: &mut Context) {
        self.close_active_leaf(cx.editor, cx.js.as_deref_mut());
    }

    /// 只保留活动叶（上游 `wonly`）。
    pub fn only_active_leaf(
        &mut self,
        editor: &mut Editor,
        js: Option<&mut helix_js::host::JsHost>,
    ) {
        let active = self.main_tree.active();
        for id in self.main_tree.leaf_ids() {
            if id != active {
                self.main_tree.set_minimized(id, true);
            }
        }
        self.sync_editor_focus(editor);
        self.sync_layout_cache(js);
        editor.set_status("其它 pane 已最小化（z 还原）");
    }

    /// 在 Pane 模式里执行一条 commands 层命令（用于上游 `f`/`F` 的 goto-file split）。
    fn run_command_in_pane(&mut self, cmd: crate::commands::MappableCommand, cx: &mut Context) {
        let callbacks = {
            let mut command_cx = crate::commands::Context {
                register: None,
                count: None,
                editor: cx.editor,
                callback: Vec::new(),
                on_next_key_callback: None,
                jobs: cx.jobs,
                js: cx.js.as_deref_mut(),
            };
            cmd.execute(&mut command_cx);
            command_cx.callback
        };
        for callback in callbacks {
            callback(self, cx);
        }
    }

    /// 关闭活动叶；供 Pane 模式 `x` 与上游 `wclose` 共用。
    pub fn close_active_leaf(
        &mut self,
        editor: &mut Editor,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) {
        let a = self.main_tree.active();
        if a == 0 {
            editor.set_status("主编辑器 pane 不能关闭");
            return;
        }
        if a != 0 {
            if self.main_tree.is_rail(a) {
                self.close_rail(a, js.as_deref_mut());
                self.sync_editor_focus(editor);
            } else if self.main_tree.view_id_of(a).is_some() {
                self.remove_buffer_leaf(editor, a, js.as_deref_mut());
            } else {
                self.remove_leaf(a, js);
            }
            self.sync_editor_focus(editor);
        }
    }

    /// 窗口模式:最小化/还原(z)。已最小化 → 还原;否则最小化活动叶子(编辑器除外)。
    /// 委托 minimize_leaf(含缓存同步)
    fn window_mode_minimize(&mut self, mut js: Option<&mut helix_js::host::JsHost>) {
        if let Some(m) = self.main_tree.minimized() {
            self.minimize_leaf(m, false, js.as_deref_mut());
        } else {
            let a = self.main_tree.active();
            if a != 0 {
                self.minimize_leaf(a, true, js);
            }
        }
    }

    /// 窗口模式:最大化/还原(f)。叶子与**组**都能 zoom；已在 zoom 且焦点在缩放区内
    /// ⇒ 再按一次取消。
    fn window_mode_zoom(&mut self, mut js: Option<&mut helix_js::host::JsHost>) {
        let a = self.main_tree.active();
        match self.main_tree.zoomed() {
            Some(z) if z == a || self.main_tree.node_contains(z, a) => {
                self.unzoom(js.as_deref_mut())
            }
            _ => self.zoom_leaf(a, js),
        }
    }

    /// 设置叶子 fixed 标记（fixed 叶子不被模式操作 swap/resize/close/minimize/equalize，可被焦点穿过）
    pub fn set_leaf_fixed(
        &mut self,
        id: u64,
        fixed: bool,
        js: Option<&mut helix_js::host::JsHost>,
    ) {
        self.main_tree.set_fixed(id, fixed);
        self.sync_layout_cache(js);
    }

    /// 叶子是否 fixed
    pub fn leaf_fixed(&self, id: u64) -> bool {
        self.main_tree.is_fixed(id)
    }

    /// 布局树变更后同步 dump 缓存（get_layout 实时性；否则返回 null/旧值）
    ///
    /// **D-3 残留(已核实,不是没做)**:本函数最后会发 `layout-change`,但它有 **28 个
    /// `self.` 调用点**在 `Compositor` 自己的方法里(`split`/`close`/`set_leaf_*` …),
    /// 那些签各没有 `cx`(也不应该有:它们是布局原语)。只有 typed.rs 的 10 个调用点
    /// 手里有 `cx`。若把 `&mut JsHost` 当参数透传,就要给 28 个布局原语各加一个参数
    /// —— 那是独立一批的改动(D-2 的“compositor.rs 15 点”本该如此拆),本轮不做,
    /// 因此 `layout-change` 仍走 legacy 隐式解析(语义与泵入口一致,只差排他性证明)。
    /// `pane.list()` 的快照(`helix.pane.list()` / `helix.stack.list()` 的唯一数据源)。
    ///
    /// 在当前活动内容变化时触发一次 on_blur/on_focus，并发出内容事件。
    ///
    /// 由 Application 在每帧渲染前调用；只有内容 id 真的变化才做事，
    /// 不在渲染循环里反复调用钩子。
    pub(crate) fn sync_content_focus(&mut self, cx: &mut Context) {
        let current = self.main_tree.content_id_of(self.main_tree.active());
        if current == self.last_focused_content {
            return;
        }
        let previous = std::mem::replace(&mut self.last_focused_content, current);

        if let Some(id) = previous {
            if let Some(component) = self.main_tree.contents_mut().component_mut(id) {
                if let Some(display) = component.as_displayable_mut() {
                    display.on_blur(cx);
                }
            }
            self.emit_content_event(cx.editor, cx.js.as_deref_mut(), "content-blur", id);
        }

        if let Some(id) = current {
            if let Some(component) = self.main_tree.contents_mut().component_mut(id) {
                if let Some(display) = component.as_displayable_mut() {
                    display.on_focus(cx);
                }
            }
            self.emit_content_event(cx.editor, cx.js.as_deref_mut(), "content-focus", id);
        }
    }

    /// 与 `sync_layout_cache` 拆开:几何在**渲染后**才知道(`leaf_rects`),而渲染不是
    /// 布局变更 ⇒ 若只在变更点同步,启动后第一次 `pane.list()` 会是空数组。
    /// 这里只写快照、**不发事件**,所以可以在渲染后按需调用而不惊动插件。
    fn sync_panes_cache(&self, js: Option<&mut helix_js::host::JsHost>) {
        if let Some(host) = js {
            let value = self.panes_snapshot_value();
            helix_js::cache_panes(host.state(), &value.to_string());
        }
    }

    /// Build the protocol/JS panes snapshot (`panes` + `contents` + layout).
    pub(crate) fn panes_snapshot_value(&self) -> serde_json::Value {
        let scene = self.cached_scene_query();
        let active = scene.active_leaf.unwrap_or_else(|| self.main_tree.active());
        let mut panes: Vec<serde_json::Value> = Vec::new();
        for leaf in &scene.leaves {
            if leaf.place == helix_view::scene::SceneLeafPlace::Float {
                let r = leaf.rect.unwrap_or_default();
                let frame = leaf.float_frame.unwrap_or([0.0, 0.0, 1.0, 1.0]);
                panes.push(serde_json::json!({
                    "id": leaf.id,
                    "kind": leaf.kind,
                    "place": "float",
                    "focused": leaf.id == active,
                    "fixed": false,
                    "pinned": leaf.pinned,
                    "z": leaf.z.unwrap_or(0),
                    "view_id": leaf.view_id,
                    "content_id": leaf.content_id,
                    "content_kind": leaf.content_kind,
                    "title": leaf.title,
                    "caps": self.main_tree.content_entry_of(leaf.id).map(|e| e.caps.bits()).unwrap_or(0),
                    "provider": self.main_tree.content_entry_of(leaf.id).and_then(|e| e.owner.clone()),
                    "rect": {
                        "x": frame[0],
                        "y": frame[1],
                        "w": frame[2],
                        "h": frame[3],
                    },
                    "area": { "x": r.x, "y": r.y, "w": r.width, "h": r.height },
                }));
                continue;
            }
            let r = leaf.rect.unwrap_or_default();
            let stack = if leaf.stack.len() > 1 {
                serde_json::json!(leaf.stack)
            } else {
                serde_json::json!([])
            };
            panes.push(serde_json::json!({
                "id": leaf.id,
                "kind": leaf.kind,
                "place": match leaf.place {
                    helix_view::scene::SceneLeafPlace::Rail => "rail",
                    _ => "tiled",
                },
                "focused": leaf.id == active,
                "fixed": leaf.fixed,
                "pinned": false,
                "stack": stack,
                "view_id": leaf.view_id,
                "content_id": leaf.content_id,
                "content_kind": leaf.content_kind,
                "title": leaf.title,
                "caps": self.main_tree.content_entry_of(leaf.id).map(|e| e.caps.bits()).unwrap_or(0),
                "provider": self.main_tree.content_entry_of(leaf.id).and_then(|e| e.owner.clone()),
                "area": { "x": r.x, "y": r.y, "w": r.width, "h": r.height },
            }));
        }
        for group in &scene.groups {
            let r = group.rect.unwrap_or_default();
            panes.push(serde_json::json!({
                "id": group.id,
                "kind": "group",
                "place": "group",
                "focused": group.focused,
                "fixed": false,
                "pinned": false,
                "stack": [],
                "children": group.children,
                "leaves": group.leaves,
                "area": { "x": r.x, "y": r.y, "w": r.width, "h": r.height },
            }));
        }
        // 内容表快照：可见内容带 pane_id，隐藏内容 pane_id=null。
        // Phase C 的 `helix.content.list/get/describe` 直接读这份数据。
        let mut contents: Vec<serde_json::Value> = self
            .main_tree
            .contents()
            .entries()
            .map(|entry| {
                let pane = self.main_tree.pane_of_content(entry.id);
                // 优先用组件**当前**的 buffer 身份：EditorView 的 view 随焦点移动，
                // 插入时抓取的 `entry.view_id` 可能已过时。其他内容(BufferLeaf)
                // 的实时值与存储值一致，保留存储值作为兜底。
                let view_id = entry
                    .component()
                    .as_buffer_like()
                    .and_then(|buffer| buffer.view_id())
                    .or(entry.view_id);
                serde_json::json!({
                    "id": entry.id.as_u64(),
                    "kind": entry.kind.as_str(),
                    "title": entry.title,
                    "caps": entry.caps.bits(),
                    "owner": entry.owner,
                    "provider": entry.owner,
                    "view_id": view_id.map(|v| v.as_u64()),
                    "generation": entry.generation,
                    "alive": entry.alive,
                    "hidden": pane.is_none(),
                    "pane_id": pane,
                })
            })
            .collect();
        contents.sort_by_key(|v| v.get("id").and_then(|id| id.as_u64()).unwrap_or(0));
        serde_json::json!({ "panes": panes, "contents": contents })
    }

    /// Build a protocol snapshot for `kind` from live editor/compositor state.
    pub fn protocol_snapshot(
        &self,
        editor: &helix_view::Editor,
        kind: helix_protocol::SnapshotKind,
    ) -> serde_json::Value {
        use helix_protocol::SnapshotKind as K;
        match kind {
            K::Buffers => serde_json::from_str(&crate::commands::typed::serialize_buffers(editor))
                .unwrap_or_else(|_| serde_json::json!([])),
            K::Windows => serde_json::from_str(&crate::commands::typed::serialize_windows(
                editor,
                &self.main_tree,
            ))
            .unwrap_or_else(|_| serde_json::json!([])),
            K::Panes => self.panes_snapshot_value(),
            K::Layout => serde_json::to_value(self.main_tree.dump())
                .unwrap_or_else(|_| serde_json::json!({})),
            K::Config => {
                let config = editor.config();
                serde_json::to_value(&*config).unwrap_or_else(|_| serde_json::json!({}))
            }
            K::Diagnostics => {
                serde_json::from_str(&crate::commands::typed::serialize_diagnostics(editor))
                    .unwrap_or_else(|_| serde_json::json!([]))
            }
        }
    }

    pub(crate) fn sync_layout_cache(&mut self, mut js: Option<&mut helix_js::host::JsHost>) {
        self.invalidate_scene();
        self.sync_panes_cache(js.as_deref_mut());
        let dump = self.main_tree.dump();
        let mut value = serde_json::to_value(&dump).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(obj) = value.as_object_mut() {
            obj.insert(
                "workspace".to_string(),
                serde_json::json!(match self.active_workspace {
                    WorkspaceKind::User => "user",
                    WorkspaceKind::Debug => "debug",
                }),
            );
        }
        let json = value.to_string();
        let host_state = js.as_deref().map(|h| h.state_rc().clone());
        if let Some(st) = host_state.as_deref() {
            helix_js::cache_layout(st, &json);
        }
        // `layout-change` 事件:两种投递模式(默认逐点,**可配置**切批量)。
        //
        // 逐点(默认):当场发 ⇒ 处理器看到**该变更点当时**的布局(插件侧更可信的契约);
        //   代价是这条事件只能走隐式宿主解析(`sync_layout_cache` 的 27 个调用点藏在布局
        //   原语里,签名不该为发个事件而收宿主)⇒ 有意保留的 legacy 例外之一。
        // 批量(`js_layout_change_batch = true`):攒成意图,帧首统一发 ⇒ 条数与顺序不变,
        //   但每条都在**最终布局**上观察(同一批里省掉重复的 JS 往返)。
        // 快照(上面几行)两种模式下都**同步**写 ⇒ `get_layout()`/`pane.list()` 实时性不受影响。
        let kind = self.layout_change_stash.take();
        if self.layout_change_batch {
            self.pending_layout_changes.push(kind);
            return;
        }
        // P4-1 3b 第 1 层：**调用点显式声明**它能不能给宿主。
        // `Some(host)` ⇒ 走显式入口（不再依赖隐式宿主解析）；
        // `None` ⇒ 该调用点所在函数还没有宿主可传（逐层迁移中，**行为不变**）。
        match host_state.as_deref() {
            Some(st) => {
                if let Err(e) = helix_js::emit_layout_change_kind_in(st, kind) {
                    // 让失败可见(只 log 会静默)
                    helix_js::log::error_in(st, "event:layout-change", format!("发送失败: {e}"));
                    helix_js::host::push_message_in(st, format!("layout-change 事件发送失败: {e}"));
                }
            }
            // **没有宿主**（测试 / 无 JS 构建 / 少数拿不到 `cx` 的路径）：
            // 不再走隐式活动指针，而是把变更点入队 —— 帧首 `flush_layout_change(cx.js)`
            // 用**显式宿主**补发。语义差异：这批事件在该窗口结束时观察布局
            // （与既有的批量模式同一契约，只在"本来就没有宿主"时发生）。
            None => self.pending_layout_changes.push(kind),
        }
    }

    /// 从配置刷新投递模式(帧首/事件首调用 ⇒ 配置热重载即时生效)。
    fn refresh_layout_change_batch(&mut self, cx: &Context) {
        self.layout_change_batch = cx.editor.config().js_layout_change_batch;
    }

    /// 批量模式:把**本轮窗口**攒下的 `layout-change` 合并成**一条**发出
    /// (**帧首**调用,那里有 `cx.js`)。
    ///
    /// 为什么是"合并成一条"而不是"原样逐条转发到帧首":后者与逐点发的**条数相同**,
    /// 只换了时机 —— 实测两者在"每个 job 回调后都会渲染"的前提下几乎观察不到差别
    /// (Application 在回调后即 `render()`),那样的开关等于没有语义。合并之后批量模式
    /// 才有真实收益:同一窗口内常见的"原语内部 sync + 请求臂标种类再 sync"这类**重复**
    /// 发送被收成一条,`kind` 取窗口内**最后一次**标注。
    ///
    /// 窗口结束时的状态 = 处理器看到的状态(`get_layout()`/`pane.list()` 的快照已同步写好)。
    /// 循环 + 轮数上限:处理器的 JS 里可能**又**改布局(嵌套);上限是防"每次收到
    /// layout-change 就改布局"的死循环(旧实现是同步递归会炸栈,这里至少不卡死并**报告**)。
    pub(crate) fn flush_layout_change(&mut self, js: Option<&mut helix_js::host::JsHost>) {
        const MAX_ROUNDS: usize = 8;
        for _ in 0..MAX_ROUNDS {
            if self.pending_layout_changes.is_empty() {
                return;
            }
            let batch: Vec<Option<&'static str>> = self.pending_layout_changes.drain(..).collect();
            // 合并规则:取窗口内**最后一次**标注(全 None ⇒ None)。
            let kind = batch.iter().rev().find_map(|k| *k);
            let host_state = js.as_deref().map(|h| h.state_rc().clone());
            let Some(st) = host_state.as_deref() else {
                // 帧首也没有宿主（测试）：**留在队列里**，等有宿主的那一帧再发；
                // 不用隐式指针（P4-1 3b 的目标），也不吞掉事件。
                self.pending_layout_changes.extend(batch);
                return;
            };
            if let Err(e) = helix_js::emit_layout_change_kind_in(st, kind) {
                helix_js::log::error_in(st, "event:layout-change", format!("发送失败: {e}"));
                helix_js::host::push_message_in(st, format!("layout-change 事件发送失败: {e}"));
            }
        }
        let n = self.pending_layout_changes.len();
        self.pending_layout_changes.clear();
        if let Some(st) = js.as_deref().map(|h| h.state_rc().clone()) {
            helix_js::host::push_message_in(
                &st,
                format!("layout-change 事件被丢弃({n} 条):某个处理器在 layout-change 里反复改布局"),
            );
        }
    }

    /// 标注"接下来的布局变更属于哪种"(在变更**前**调用;由 UI 请求臂/命令用)
    pub(crate) fn set_layout_change_kind(&mut self, kind: &'static str) {
        self.layout_change_stash = Some(kind);
    }

    /// 按**面板实例 id** 聚焦面板叶子（`helix.pane.focus_panel`）。
    ///
    /// 与 `focus_leaf` 的区别：那个收的是**布局叶子 id**，这个收的是 JS `open_panel` 的返回值。
    pub fn focus_panel_by_id(
        &mut self,
        editor: &mut Editor,
        panel_id: u64,
        mut js: Option<&mut helix_js::host::JsHost>,
    ) -> bool {
        use crate::ui::plugin_panel::PluginPanel;
        if let Some(leaf_id) = self
            .main_tree
            .find_leaf_id::<PluginPanel>(|p| p.id() == panel_id)
        {
            self.focus_leaf(leaf_id, js.as_deref_mut());
            self.sync_editor_focus(editor);
            return true;
        }

        // 面板在另一个 workspace（典型：人在 user，dapui 想聚焦自己的树）：
        // 自动切过去再聚焦。
        let Some(other) = self.inactive_workspace.as_ref() else {
            return false;
        };
        if other.kind != WorkspaceKind::Debug
            || other
                .tree
                .find_leaf_id::<PluginPanel>(|p| p.id() == panel_id)
                .is_none()
        {
            return false;
        }
        if !self.switch_workspace(editor, WorkspaceKind::Debug, js.as_deref_mut()) {
            return false;
        }
        let Some(leaf_id) = self
            .main_tree
            .find_leaf_id::<PluginPanel>(|p| p.id() == panel_id)
        else {
            return false;
        };
        self.focus_leaf(leaf_id, js);
        self.sync_editor_focus(editor);
        true
    }

    pub fn focus_leaf(&mut self, id: u64, js: Option<&mut helix_js::host::JsHost>) {
        self.main_tree.focus(id);
        self.sync_layout_cache(js);
    }

    /// 生成统一只读场景快照：布局几何 + overlay 元数据 + 焦点路径 + 模式栈。
    /// 几何直接读取 `LayoutTree` 最近一次渲染结果，不重复计算布局。
    pub fn scene_snapshot(
        &self,
        area: Rect,
        debug_paused: bool,
        terminal_insert: bool,
    ) -> helix_view::scene::Scene {
        use helix_view::scene::{FocusPath, Scene};
        let leaves = self.main_tree.scene_leaves(area);
        let groups = self.main_tree.scene_groups();
        let active_leaf = Some(self.main_tree.active());
        let overlays: Vec<helix_view::scene::SceneOverlay> = self
            .session_layers
            .with_ref(|stack| stack.overlays().cloned().collect());
        let overlay = overlays.iter().rposition(|o| o.scope.is_some());
        let scope = overlay
            .and_then(|idx| overlays[idx].scope.clone())
            .or_else(|| {
                active_leaf
                    .and_then(|id| leaves.iter().find(|l| l.id == id))
                    .and_then(|l| l.scope.clone())
            });
        let modes = crate::input_router::mode_stack(
            self.pane_mode,
            debug_paused,
            terminal_insert,
            scope.as_deref(),
        );
        Scene {
            area,
            tree: Some(self.main_tree.scene_root()),
            leaves,
            groups,
            overlays,
            minimized: self.main_tree.minimized_ids().to_vec(),
            active_leaf,
            zoomed: self.main_tree.zoomed(),
            focus: FocusPath {
                leaf: active_leaf,
                overlay,
                scope,
            },
            modes,
            revision: 0,
        }
    }

    pub fn layout_tree(&mut self) -> &mut crate::ui::layout::LayoutTree {
        self.invalidate_scene();
        &mut self.main_tree
    }
    /// 浮动叶子（终端 Floating 模式）：返回当前浮动叶子 id
    pub fn floating(&self) -> Option<u64> {
        self.main_tree.floating()
    }

    /// 设置浮动叶子（渲染在最上层浮窗）；组件不存在时 no-op
    pub fn set_float(&mut self, id: u64, js: Option<&mut helix_js::host::JsHost>) {
        self.main_tree.set_float(id);
        self.sync_layout_cache(js);
    }

    /// 取消浮动（终端回其 split 位置）
    pub fn unfloat(&mut self, js: Option<&mut helix_js::host::JsHost>) {
        self.main_tree.unfloat();
        self.sync_layout_cache(js);
    }

    pub fn reset_plugin_diffs(&mut self) {
        self.tabbar_diff = Default::default();
        self.session_layers.with_mut(|stack| {
            for entry in stack.iter_mut() {
                let layer = entry.component.as_mut();
                if let Some(p) = layer.as_any_mut().downcast_mut::<crate::ui::PluginPanel>() {
                    p.reset_render_state();
                }
                if let Some(p) = layer
                    .as_any_mut()
                    .downcast_mut::<crate::ui::plugin_popup::PluginPopup>()
                {
                    p.reset_render_state();
                }
                if let Some(p) = layer
                    .as_any_mut()
                    .downcast_mut::<crate::ui::plugin_terminal::PluginTerminal>()
                {
                    p.reset_render_state();
                }
            }
        });
        // 布局树里的面板叶子（split 出的面板 diff 同样需重置，否则测试向新 surface 渲染不重画）
        self.main_tree.reset_plugin_diffs();
    }

    /// 按类型统计层数量（测试/诊断）
    pub fn count_type(&self, type_name: &str) -> usize {
        self.cached_scene_query()
            .overlays
            .iter()
            .filter(|overlay| overlay.type_name == type_name)
            .count()
            + self.main_tree.count_type(type_name)
    }

    pub fn need_full_redraw(&mut self) {
        self.full_redraw = true;
    }

    pub fn layer_count(&self) -> usize {
        self.cached_scene_query().overlays.len()
    }
}

// View casting, taken straight from Cursive

use std::any::Any;

/// A view that can be downcasted to its concrete type.
///
/// This trait is automatically implemented for any `T: Component`.
pub trait AnyComponent {
    /// Downcast self to a `Any`.
    fn as_any(&self) -> &dyn Any;

    /// Downcast self to a mutable `Any`.
    fn as_any_mut(&mut self) -> &mut dyn Any;

    /// Returns a boxed any from a boxed self.
    ///
    /// Can be used before `Box::downcast()`.
    ///
    /// # Examples
    ///
    /// ```rust
    /// use helix_term::{ui::Text, compositor::Component};
    /// let boxed: Box<dyn Component> = Box::new(Text::new("text".to_string()));
    /// let text: Box<Text> = boxed.as_boxed_any().downcast().unwrap();
    /// ```
    fn as_boxed_any(self: Box<Self>) -> Box<dyn Any>;
}

impl<T: Component> AnyComponent for T {
    /// Downcast self to a `Any`.
    fn as_any(&self) -> &dyn Any {
        self
    }

    /// Downcast self to a mutable `Any`.
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn as_boxed_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

impl dyn AnyComponent {
    /// Attempts to downcast `self` to a concrete type.
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.as_any().downcast_ref()
    }

    /// Attempts to downcast `self` to a concrete type.
    pub fn downcast_mut<T: Any>(&mut self) -> Option<&mut T> {
        self.as_any_mut().downcast_mut()
    }

    /// Attempts to downcast `Box<Self>` to a concrete type.
    pub fn downcast<T: Any>(self: Box<Self>) -> Result<Box<T>, Box<Self>> {
        // Do the check here + unwrap, so the error
        // value is `Self` and not `dyn Any`.
        if self.as_any().is::<T>() {
            Ok(self.as_boxed_any().downcast().unwrap())
        } else {
            Err(self)
        }
    }

    /// Checks if this view is of type `T`.
    pub fn is<T: Any>(&mut self) -> bool {
        self.as_any().is::<T>()
    }
}

#[cfg(test)]
mod scene_snapshot_tests {
    use super::*;

    struct DummyLayer {
        id: Option<&'static str>,
        scope: Option<String>,
        keep: bool,
    }

    impl Component for DummyLayer {
        fn render(&mut self, _area: Rect, _surface: &mut Surface, _ctx: &mut Context) {}
        fn id(&self) -> Option<&'static str> {
            self.id
        }
        fn key_scope(&self) -> Option<String> {
            self.scope.clone()
        }
        fn keep_pane_mode(&self) -> bool {
            self.keep
        }
    }

    #[test]
    fn scene_cache_is_reused_until_compositor_state_changes() {
        let area = Rect::new(0, 0, 80, 24);
        let mut comp = Compositor::new(area);
        comp.set_main_editor(Box::new(DummyLayer {
            id: Some("editor"),
            scope: None,
            keep: false,
        }));
        let a = comp.cached_scene(area, false, false);
        let b = comp.cached_scene(area, false, false);
        assert!(std::rc::Rc::ptr_eq(&a, &b), "未变更时复用缓存 Scene");
        comp.push(Box::new(DummyLayer {
            id: Some("panel"),
            scope: Some("filetree".into()),
            keep: true,
        }));
        let c = comp.cached_scene(area, false, false);
        assert!(
            !std::rc::Rc::ptr_eq(&a, &c),
            "push overlay 后缓存失效并重建"
        );
        assert_eq!(c.top_plugin_scope().as_deref(), Some("filetree"));
        assert_eq!(comp.top_plugin_scope().as_deref(), Some("filetree"));
    }

    #[test]
    fn scene_cache_key_tracks_area_and_mode_flags() {
        let area = Rect::new(0, 0, 80, 24);
        let mut comp = Compositor::new(area);
        comp.set_main_editor(Box::new(DummyLayer {
            id: Some("editor"),
            scope: None,
            keep: false,
        }));
        comp.push(Box::new(DummyLayer {
            id: Some("panel"),
            scope: Some("filetree".into()),
            keep: true,
        }));
        let base = comp.cached_scene(area, false, false);
        let debug = comp.cached_scene(area, true, false);
        assert!(!std::rc::Rc::ptr_eq(&base, &debug));
        assert!(debug
            .modes
            .layers
            .iter()
            .any(|l| matches!(l.kind, helix_view::scene::ModeLayerKind::DebugPaused)));
        assert_eq!(comp.top_plugin_scope().as_deref(), Some("filetree"));
        assert!(std::rc::Rc::ptr_eq(
            &debug,
            &comp.cached_scene(area, true, false)
        ));

        let term = comp.cached_scene(area, false, true);
        assert!(!std::rc::Rc::ptr_eq(&base, &term));
        assert!(term
            .modes
            .layers
            .iter()
            .any(|l| matches!(l.kind, helix_view::scene::ModeLayerKind::TerminalInput)));
        assert!(std::rc::Rc::ptr_eq(
            &term,
            &comp.cached_scene(area, false, true)
        ));
        assert!(!std::rc::Rc::ptr_eq(
            &term,
            &comp.cached_scene(area, false, false)
        ));

        let smaller = Rect::new(0, 0, 40, 20);
        let resized = comp.cached_scene(smaller, false, false);
        assert!(!std::rc::Rc::ptr_eq(&base, &resized));
        assert_eq!(resized.area, smaller);
        assert_eq!(
            comp.cached_scene_query().area,
            area,
            "query rebuilds when cache area differs from render_area"
        );

        comp.render_area = smaller;
        comp.invalidate_scene();
        assert_eq!(comp.cached_scene_query().area, smaller);
    }

    #[test]
    fn post_render_geometry_invalidates_pre_render_scene_for_panes() {
        let area = Rect::new(0, 0, 80, 24);
        let mut comp = Compositor::new(area);
        comp.set_main_editor(Box::new(DummyLayer {
            id: Some("editor"),
            scope: None,
            keep: false,
        }));

        // Pre-render query (sync_debug_panel_focus) seeds a clean scene before
        // LayoutTree::render fills leaf_rects.
        let _ = comp.top_plugin_scope();
        let pane_area = |comp: &Compositor| {
            let panes = comp.panes_snapshot_value();
            let pane = panes["panes"]
                .as_array()
                .and_then(|panes| panes.iter().find(|p| p["id"] == 0))
                .expect("leaf 0 in panes snapshot");
            (
                pane["area"]["w"].as_u64().unwrap(),
                pane["area"]["h"].as_u64().unwrap(),
            )
        };
        assert_eq!(pane_area(&comp), (0, 0));

        comp.layout_tree().leaf_rects.insert(0, area);
        comp.invalidate_scene();
        assert_eq!(pane_area(&comp), (80, 24));
    }

    #[test]
    fn resize_clears_overlay_frames() {
        let area = Rect::new(0, 0, 80, 24);
        let mut comp = Compositor::new(area);
        comp.push(Box::new(DummyLayer {
            id: Some("panel"),
            scope: None,
            keep: false,
        }));
        comp.session_layers.with_mut(|stack| {
            stack.get_mut(0).unwrap().meta.frame = Some(helix_view::scene::OverlayFrame {
                outer: Rect::new(10, 5, 30, 10),
                inner: Rect::new(11, 6, 28, 8),
            });
        });
        comp.resize(Rect::new(0, 0, 40, 20));
        assert!(comp
            .session_layers
            .with_ref(|stack| stack.get(0).unwrap().meta.frame.is_none()));
    }

    #[test]
    fn scene_snapshot_combines_layout_overlays_focus_and_modes() {
        let area = Rect::new(0, 0, 80, 24);
        let mut comp = Compositor::new(area);
        comp.set_main_editor(Box::new(DummyLayer {
            id: Some("editor"),
            scope: None,
            keep: false,
        }));
        comp.pane_mode = PaneMode::Pane;
        comp.push(Box::new(DummyLayer {
            id: Some("panel"),
            scope: Some("filetree".into()),
            keep: true,
        }));
        let scene = comp.scene_snapshot(area, false, false);
        assert_eq!(scene.area, area);
        assert_eq!(scene.overlays.len(), 1);
        assert_eq!(scene.overlays[0].id.as_deref(), Some("panel"));
        assert_eq!(scene.focus.overlay, Some(0));
        assert_eq!(scene.focus.scope.as_deref(), Some("filetree"));
        assert_eq!(scene.top_plugin_scope(), comp.top_plugin_scope());
        assert_eq!(scene.modes.badges(), "FILETREE│PANE");
        assert!(scene
            .modes
            .layers
            .iter()
            .any(|l| matches!(l.kind, helix_view::scene::ModeLayerKind::Pane)));
        assert!(scene.tree.is_some());
        assert_eq!(scene.active_leaf, Some(0));
    }

    struct DynamicEscLayer {
        esc: helix_view::scene::EscBehavior,
    }

    impl Component for DynamicEscLayer {
        fn render(&mut self, _area: Rect, _surface: &mut Surface, _ctx: &mut Context) {}
        fn esc_behavior(&self) -> helix_view::scene::EscBehavior {
            self.esc
        }
    }

    #[test]
    fn dynamic_layer_metadata_refreshes_scene_snapshot() {
        use helix_view::scene::EscBehavior;
        let area = Rect::new(0, 0, 80, 24);
        let mut comp = Compositor::new(area);
        comp.push(Box::new(DynamicEscLayer {
            esc: EscBehavior::Close,
        }));
        let before = comp.cached_scene(area, false, false);
        assert_eq!(before.overlays[0].esc, EscBehavior::Close);

        comp.with_layer_mut::<DynamicEscLayer, _>(|layer| layer.esc = EscBehavior::Cancel);
        // 未刷新时缓存保持旧 meta；入口刷新后 Scene 重建并反映动态声明。
        assert_eq!(
            comp.cached_scene(area, false, false).overlays[0].esc,
            EscBehavior::Close
        );
        comp.refresh_layer_metadata();
        let after = comp.cached_scene(area, false, false);
        assert!(!std::rc::Rc::ptr_eq(&before, &after));
        assert_eq!(after.overlays[0].esc, EscBehavior::Cancel);
        assert_eq!(after.focus_esc_behavior(), EscBehavior::Cancel);
    }

    #[test]
    fn compositor_applies_ui_patch_batch_to_popup_surface() {
        use helix_protocol::{diff_frame, UiNode, UiNodeKind};
        let area = Rect::new(0, 0, 80, 24);
        let mut comp = Compositor::new(area);
        comp.push(Box::new(crate::ui::Popup::new(
            "patched-popup",
            crate::ui::PluginPopup::new(42, None),
        )));
        let tree = UiNode::new("root", UiNodeKind::Col { gap: 0 }).with_children(vec![
            UiNode::new(
                "txt",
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
                },
            ),
            UiNode::new(
                "inp",
                UiNodeKind::Input {
                    value: "v".into(),
                    cursor: 1,
                    focused: false,
                },
            ),
        ]);
        assert!(comp
            .apply_ui_patch_batch(diff_frame(42, 1, None, Some(&tree)))
            .unwrap());
        // Second frame needs no patches but still routes.
        assert!(comp
            .apply_ui_patch_batch(diff_frame(42, 2, Some(&tree), Some(&tree)))
            .unwrap());
        assert!(!comp
            .apply_ui_patch_batch(diff_frame(99, 1, None, Some(&tree)))
            .unwrap());
        let sized = comp.with_layer_mut::<crate::ui::Popup<crate::ui::PluginPopup>, _>(|popup| {
            popup.contents_mut().required_size((30, 10)).is_some()
        });
        assert_eq!(sized, Some(true), "patched proxy popup should report size");
        let panes = comp.panes_snapshot_value();
        assert!(panes.get("panes").and_then(|p| p.as_array()).is_some());
        assert!(panes.get("contents").and_then(|c| c.as_array()).is_some());

        use helix_protocol::UiInputEvent;
        let tab = helix_view::input::KeyEvent {
            code: helix_view::input::KeyCode::Tab,
            modifiers: helix_view::input::KeyModifiers::NONE,
        };
        // Popup auto-focused the first focusable ("btn"); Tab advances to "inp".
        assert_eq!(
            comp.route_ui_key(42, &tab),
            Some(crate::ui::ui_proxy::PatchInputRoute::FocusChanged {
                key: Some("inp".into())
            })
        );
        let enter = helix_view::input::KeyEvent {
            code: helix_view::input::KeyCode::Enter,
            modifiers: helix_view::input::KeyModifiers::NONE,
        };
        assert_eq!(
            comp.route_ui_key(42, &enter),
            Some(crate::ui::ui_proxy::PatchInputRoute::Input(UiInputEvent {
                surface_id: 42,
                target: Some("inp".into()),
                key: "Enter".into(),
                shift: false,
                ctrl: false,
                alt: false,
            }))
        );
        assert!(comp.route_ui_key(12345, &tab).is_none());
    }

    #[test]
    fn panel_terminal_lookup_falls_back_to_inactive_debug_workspace() {
        let mut comp = Compositor::new(Rect::new(0, 0, 80, 24));
        let mut debug_tree = crate::ui::layout::LayoutTree::default();
        debug_tree.set_editor(Box::new(DummyLayer {
            id: Some("editor"),
            scope: None,
            keep: false,
        }));
        let mut panel =
            crate::ui::PluginPanel::new(7, crate::ui::plugin_panel::PanelSide::Bottom, false);
        panel.attach_terminal(crate::ui::PluginTerminal::new(42, 43, 80), 0);
        debug_tree
            .split_side(0, crate::ui::layout::SplitDir::H, false, Box::new(panel))
            .expect("split debug tree");
        comp.inactive_workspace = Some(StoredWorkspace {
            kind: WorkspaceKind::Debug,
            tree: debug_tree,
            view: None,
        });
        assert_eq!(
            comp.with_panel_with_terminal_mut(42, |panel| panel.has_terminal(42)),
            Some(true)
        );
        assert_eq!(
            comp.with_terminal_mut(42, |terminal| terminal.view_id()),
            Some(42)
        );
    }
}
