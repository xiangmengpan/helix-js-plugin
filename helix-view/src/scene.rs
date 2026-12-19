//! 统一场景树的纯数据模型（阶段 3）。
//!
//! `Scene` 是布局树几何、overlay 层、焦点路径与模式栈的只读有序视图：
//! - 几何来自 `LayoutTree` 最近一次渲染结果（`leaf_rects`/`group_rects`/floats），
//!   不在这里重新计算第二套布局；
//! - 鼠标命中、焦点目标、顶层插件作用域与模式徽标统一从 `Scene` 读取；
//! - 组件仍是 `Box<dyn Component>`，渲染快速路径不变；后续阶段再将组件数据化。

use crate::graphics::Rect;

/// 场景树分裂方向（与 term 的 SplitDir 同语义，scene 不依赖 term）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneSplitDir {
    H,
    V,
}

/// 组件对 Esc 键的显式语义声明（不改变既有行为，供 Scene/焦点路径统一读取）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EscBehavior {
    /// 组件自行处理（默认，保持原行为）。
    #[default]
    Default,
    /// 不消费，继续冒泡。
    Pass,
    /// 消费但不关闭。
    Consume,
    /// 关闭当前层/视图。
    Close,
    /// 取消当前输入/操作。
    Cancel,
}

/// 组件对 Tab 键的显式语义声明。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabBehavior {
    #[default]
    Default,
    Pass,
    Consume,
    Complete,
    FocusNext,
}

/// 浮窗槽位（纯数据，原 term layout::FloatSlot 上移到 scene）。
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FloatSlot {
    pub id: u64,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub z: i32,
    pub pinned: bool,
}

impl FloatSlot {
    pub fn centered(id: u64) -> Self {
        Self {
            id,
            x: 0.2,
            y: 0.15,
            w: 0.6,
            h: 0.7,
            z: 0,
            pinned: false,
        }
    }

    pub fn rect_of(&self, area: Rect) -> Rect {
        let max_w = area.width.max(1);
        let max_h = area.height.max(1);
        let w = ((area.width as f32 * self.w).round() as u16).clamp(40.min(max_w), max_w);
        let h = ((area.height as f32 * self.h).round() as u16).clamp(10.min(max_h), max_h);
        let x = (area.x as f32 + area.width as f32 * self.x).round() as i32;
        let y = (area.y as f32 + area.height as f32 * self.y).round() as i32;
        let x = x.clamp(area.x as i32, (area.x + max_w).saturating_sub(w) as i32) as u16;
        let y = y.clamp(area.y as i32, (area.y + max_h).saturating_sub(h) as i32) as u16;
        Rect::new(x, y, w, h)
    }
}

/// 堆叠组成员（成员必须是兄弟；members[0] 是锚/当前显示）。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StackGroup {
    pub members: Vec<u64>,
}

impl StackGroup {
    pub fn anchor(&self) -> Option<u64> {
        self.members.first().copied()
    }
}

/// 布局树节点（纯数据镜像）。
#[derive(Debug, Clone, PartialEq)]
pub enum SceneNode {
    Split {
        id: u64,
        dir: SceneSplitDir,
        ratio: f32,
        first: Box<SceneNode>,
        second: Box<SceneNode>,
    },
    Leaf {
        id: u64,
    },
}

/// 叶子在场景中的位置形态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneLeafPlace {
    Tiled,
    Rail,
    Float,
}

/// 一个布局叶子（pane）的只读场景描述。
#[derive(Debug, Clone, PartialEq)]
pub struct SceneLeaf {
    pub id: u64,
    pub rect: Option<Rect>,
    pub kind: String,
    pub place: SceneLeafPlace,
    pub focused: bool,
    pub fixed: bool,
    pub pinned: bool,
    pub z: Option<i32>,
    pub view_id: Option<u64>,
    pub content_id: Option<u64>,
    pub content_kind: Option<String>,
    pub title: String,
    pub scope: Option<String>,
    pub stack: Vec<u64>,
    /// 浮窗的相对几何 [x, y, w, h]（比例 0..1）；非浮窗为 None。
    pub float_frame: Option<[f32; 4]>,
    pub esc: EscBehavior,
    pub tab: TabBehavior,
}

/// 组（Split 容器）的场景描述。
#[derive(Debug, Clone, PartialEq)]
pub struct SceneGroup {
    pub id: u64,
    pub rect: Option<Rect>,
    pub children: Vec<u64>,
    pub leaves: Vec<u64>,
    pub focused: bool,
}

/// 覆盖层最近一次渲染的实际几何：外框与传给内容的内区。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayFrame {
    pub outer: Rect,
    pub inner: Rect,
}

/// 覆盖层（compositor layers，栈底在前）。
#[derive(Debug, Clone, PartialEq)]
pub struct SceneOverlay {
    /// 组件的静态 layer id（`Component::id()`）；多数弹层为 None。
    pub id: Option<String>,
    pub type_name: String,
    pub scope: Option<String>,
    pub keep_pane_mode: bool,
    /// 组件显式声明的输入态层分类（终端/面板等叶子式内容为 false）。
    pub is_input_layer: bool,
    /// 是否为底部 UI 层（命令行提示/选择器）：渲染、事件与光标区域缩一行。
    pub is_bottom_ui: bool,
    pub esc: EscBehavior,
    pub tab: TabBehavior,
    /// 最近一次渲染记录的几何；事件使用它，避免重新查询布局。
    pub frame: Option<OverlayFrame>,
}

/// 纯数据布局几何结果：平铺叶子与组（容器）的绝对矩形（叶子按树序）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneGeometry {
    pub leaves: Vec<(u64, Rect)>,
    pub groups: Vec<(u64, Rect)>,
}

fn node_excluded(node: &SceneNode, excluded: &[u64]) -> bool {
    match node {
        SceneNode::Leaf { id } => excluded.contains(id),
        SceneNode::Split {
            id, first, second, ..
        } => {
            excluded.contains(id)
                || (node_excluded(first, excluded) && node_excluded(second, excluded))
        }
    }
}

impl SceneNode {
    /// 计算布局几何：给定区域与需让位的节点 id（浮窗/堆叠非锚/最小化）。
    /// 这是唯一的布局几何算法；term 的 LayoutTree 渲染直接消费本结果。
    pub fn geometry(&self, area: Rect, excluded: &[u64]) -> SceneGeometry {
        fn walk(
            node: &SceneNode,
            area: Rect,
            out: &mut Vec<(u64, Rect)>,
            groups: &mut Vec<(u64, Rect)>,
            excluded: &[u64],
        ) {
            if node_excluded(node, excluded) {
                return;
            }
            match node {
                SceneNode::Leaf { id } => out.push((*id, area)),
                SceneNode::Split {
                    id,
                    dir,
                    ratio,
                    first,
                    second,
                } => {
                    groups.push((*id, area));
                    let (first_gone, second_gone) = (
                        node_excluded(first, excluded),
                        node_excluded(second, excluded),
                    );
                    match (first_gone, second_gone) {
                        (true, true) => return,
                        (true, false) => return walk(second, area, out, groups, excluded),
                        (false, true) => return walk(first, area, out, groups, excluded),
                        _ => {}
                    }
                    let ratio = ratio.clamp(0.05, 0.95);
                    match dir {
                        SceneSplitDir::H => {
                            let w = (area.width as f32 * ratio) as u16;
                            walk(
                                first,
                                Rect::new(area.x, area.y, w, area.height),
                                out,
                                groups,
                                excluded,
                            );
                            walk(
                                second,
                                Rect::new(
                                    area.x + w,
                                    area.y,
                                    area.width.saturating_sub(w),
                                    area.height,
                                ),
                                out,
                                groups,
                                excluded,
                            );
                        }
                        SceneSplitDir::V => {
                            let h = (area.height as f32 * ratio) as u16;
                            walk(
                                first,
                                Rect::new(area.x, area.y, area.width, h),
                                out,
                                groups,
                                excluded,
                            );
                            walk(
                                second,
                                Rect::new(
                                    area.x,
                                    area.y + h,
                                    area.width,
                                    area.height.saturating_sub(h),
                                ),
                                out,
                                groups,
                                excluded,
                            );
                        }
                    }
                }
            }
        }
        let mut leaves = Vec::new();
        let mut groups = Vec::new();
        walk(self, area, &mut leaves, &mut groups, excluded);
        SceneGeometry { leaves, groups }
    }
}

/// 当前焦点路径：叶子 + 顶层带 scope 的 overlay + 最终作用域。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FocusPath {
    pub leaf: Option<u64>,
    pub overlay: Option<usize>,
    pub scope: Option<String>,
}

/// 输入模式层种类（与 term input_router 的 LayerKind 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeLayerKind {
    Transient,
    DebugPaused,
    Pane,
    TerminalInput,
    Plugin,
    Editing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeSwallow {
    Consume,
    Pass,
}

/// 一层模式（栈顶在前）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeLayer {
    pub kind: ModeLayerKind,
    pub label: String,
    pub badge: String,
    pub swallow: ModeSwallow,
    /// Plugin 层的原始作用域名（大写徽标可由它派生）。
    pub scope: Option<String>,
}

/// 有序模式栈（栈顶在前，Editing 永驻栈底）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModeStack {
    pub layers: Vec<ModeLayer>,
}

impl ModeStack {
    pub fn badges(&self) -> String {
        self.layers
            .iter()
            .map(|l| l.badge.as_str())
            .filter(|b| !b.is_empty())
            .collect::<Vec<_>>()
            .join("│")
    }

    pub fn top(&self) -> Option<&ModeLayer> {
        self.layers.first()
    }
}

/// 统一场景快照。
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub area: Rect,
    pub tree: Option<SceneNode>,
    pub leaves: Vec<SceneLeaf>,
    pub groups: Vec<SceneGroup>,
    pub overlays: Vec<SceneOverlay>,
    pub minimized: Vec<u64>,
    pub active_leaf: Option<u64>,
    pub zoomed: Option<u64>,
    pub focus: FocusPath,
    pub modes: ModeStack,
    pub revision: u64,
}

fn rect_contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.x && x < r.x.saturating_add(r.width) && y >= r.y && y < r.y.saturating_add(r.height)
}

/// One overlay stack entry: pure Scene metadata paired with the frontend's
/// component handle. Keeping metadata beside the handle means Scene snapshots
/// read the stack without re-querying every component and event/render routing
/// share one ordered source.
pub struct OverlayEntry<C> {
    pub meta: SceneOverlay,
    pub component: C,
}

/// Ordered overlay stack (bottom-to-top) owned by the UI session layer.
pub struct OverlayStack<C> {
    entries: Vec<OverlayEntry<C>>,
}

impl<C> Default for OverlayStack<C> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
        }
    }
}

impl<C> OverlayStack<C> {
    pub fn push(&mut self, meta: SceneOverlay, component: C) {
        self.entries.push(OverlayEntry { meta, component });
    }

    pub fn pop(&mut self) -> Option<OverlayEntry<C>> {
        self.entries.pop()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&OverlayEntry<C>> {
        self.entries.get(index)
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut OverlayEntry<C>> {
        self.entries.get_mut(index)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, OverlayEntry<C>> {
        self.entries.iter()
    }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, OverlayEntry<C>> {
        self.entries.iter_mut()
    }

    pub fn overlays(&self) -> impl DoubleEndedIterator<Item = &SceneOverlay> {
        self.entries.iter().map(|entry| &entry.meta)
    }

    pub fn position_id(&self, id: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.meta.id.as_deref() == Some(id))
    }

    pub fn remove(&mut self, index: usize) -> Option<OverlayEntry<C>> {
        if index < self.entries.len() {
            Some(self.entries.remove(index))
        } else {
            None
        }
    }

    pub fn replace(&mut self, index: usize, meta: SceneOverlay, component: C) {
        if let Some(entry) = self.entries.get_mut(index) {
            entry.meta = meta;
            entry.component = component;
        }
    }

    pub fn retain(&mut self, mut f: impl FnMut(&OverlayEntry<C>) -> bool) {
        self.entries.retain(|entry| f(entry));
    }
}

impl Scene {
    pub fn leaf(&self, id: u64) -> Option<&SceneLeaf> {
        self.leaves.iter().find(|l| l.id == id)
    }

    /// 平铺叶子命中（保持既有 `LayoutTree::leaf_id_at` 语义：浮窗不算在内）。
    pub fn tiled_leaf_at(&self, x: u16, y: u16) -> Option<u64> {
        self.leaves
            .iter()
            .filter(|l| l.place != SceneLeafPlace::Float)
            .find_map(|l| l.rect.filter(|r| rect_contains(*r, x, y)).map(|_| l.id))
    }

    /// 浮窗命中（按 z 最大者最上层）。
    pub fn float_at(&self, x: u16, y: u16) -> Option<u64> {
        self.leaves
            .iter()
            .filter(|l| l.place == SceneLeafPlace::Float)
            .filter(|l| l.rect.is_some_and(|r| rect_contains(r, x, y)))
            .max_by_key(|l| l.z.unwrap_or(0))
            .map(|l| l.id)
    }

    /// 鼠标命中平铺叶子（与旧 `leaf_id_at` 等价）。
    pub fn leaf_id_at(&self, x: u16, y: u16) -> Option<u64> {
        self.tiled_leaf_at(x, y)
    }

    /// 这次点击该不该换布局焦点、目标是谁（保留浮窗/zoom 排除规则）。
    pub fn focus_target_at(&self, x: u16, y: u16) -> Option<u64> {
        if let Some(z) = self.zoomed {
            return if self.groups.iter().any(|g| g.id == z) {
                self.tiled_leaf_at(x, y)
            } else {
                None
            };
        }
        let in_float = self
            .leaves
            .iter()
            .filter(|l| l.place == SceneLeafPlace::Float)
            .any(|l| l.rect.is_some_and(|r| rect_contains(r, x, y)));
        if in_float {
            return None;
        }
        self.tiled_leaf_at(x, y)
    }

    /// 顶层带键位作用域的 overlay 名。
    pub fn top_overlay_scope(&self) -> Option<&str> {
        self.overlays.iter().rev().find_map(|o| o.scope.as_deref())
    }

    /// 当前占着键的插件作用域：顶层 overlay scope 优先，其次活动叶子的 scope。
    pub fn top_plugin_scope(&self) -> Option<String> {
        self.overlays
            .iter()
            .rev()
            .find_map(|o| o.scope.clone())
            .or_else(|| {
                self.active_leaf
                    .and_then(|id| self.leaf(id))
                    .and_then(|l| l.scope.clone())
            })
    }

    /// 是否有底部 UI 覆盖层（命令行提示/选择器）在栈中。
    pub fn bottom_ui_active(&self) -> bool {
        self.overlays.iter().any(|o| o.is_bottom_ui)
    }

    /// 是否有非模态的 `keep_pane_mode` 提示层在栈中。
    pub fn keep_pane_mode_active(&self) -> bool {
        self.overlays.iter().any(|o| o.keep_pane_mode)
    }

    /// 是否有输入态覆盖层在栈顶（`keep_pane_mode` 展示层不算）。
    pub fn input_layer_active(&self) -> bool {
        self.overlays
            .iter()
            .any(|o| !o.keep_pane_mode && o.is_input_layer)
    }

    /// 顶层 focus 的 Esc 语义声明（顶层 overlay 优先，其次活动叶子）。
    pub fn focus_esc_behavior(&self) -> EscBehavior {
        self.overlays
            .last()
            .map(|o| o.esc)
            .filter(|b| *b != EscBehavior::Default)
            .or_else(|| {
                self.active_leaf
                    .and_then(|id| self.leaf(id))
                    .map(|l| l.esc)
                    .filter(|b| *b != EscBehavior::Default)
            })
            .unwrap_or(EscBehavior::Default)
    }

    /// 顶层 focus 的 Tab 语义声明。
    pub fn focus_tab_behavior(&self) -> TabBehavior {
        self.overlays
            .last()
            .map(|o| o.tab)
            .filter(|b| *b != TabBehavior::Default)
            .or_else(|| {
                self.active_leaf
                    .and_then(|id| self.leaf(id))
                    .map(|l| l.tab)
                    .filter(|b| *b != TabBehavior::Default)
            })
            .unwrap_or(TabBehavior::Default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_stack_keeps_metadata_and_components_in_order() {
        let meta = |id: &str, esc| SceneOverlay {
            id: Some(id.into()),
            type_name: "Demo".into(),
            scope: None,
            keep_pane_mode: false,
            is_input_layer: true,
            is_bottom_ui: false,
            esc,
            tab: TabBehavior::Default,
            frame: None,
        };
        let mut stack = OverlayStack::default();
        stack.push(meta("bottom", EscBehavior::Close), "a");
        stack.push(meta("top", EscBehavior::Pass), "b");
        assert_eq!(stack.len(), 2);
        assert_eq!(
            stack
                .overlays()
                .map(|m| m.id.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("bottom"), Some("top")]
        );
        assert_eq!(stack.position_id("top"), Some(1));
        stack.replace(1, meta("top", EscBehavior::Cancel), "c");
        assert_eq!(stack.get(1).unwrap().component, "c");
        assert_eq!(stack.get(1).unwrap().meta.esc, EscBehavior::Cancel);
        stack.retain(|entry| entry.meta.id.as_deref() != Some("bottom"));
        assert_eq!(stack.len(), 1);
        assert_eq!(stack.pop().unwrap().component, "c");
        assert!(stack.is_empty());
    }

    fn leaf(id: u64, rect: Rect, place: SceneLeafPlace, z: Option<i32>) -> SceneLeaf {
        SceneLeaf {
            id,
            rect: Some(rect),
            kind: "EditorView".into(),
            place,
            focused: id == 1,
            fixed: false,
            pinned: false,
            z,
            view_id: None,
            content_id: None,
            content_kind: None,
            title: String::new(),
            scope: None,
            stack: vec![],
            float_frame: None,
            esc: EscBehavior::Default,
            tab: TabBehavior::Default,
        }
    }

    fn scene(leaves: Vec<SceneLeaf>, groups: Vec<SceneGroup>, zoomed: Option<u64>) -> Scene {
        let active = leaves.first().map(|l| l.id);
        Scene {
            area: Rect::new(0, 0, 100, 40),
            tree: None,
            leaves,
            groups,
            overlays: vec![],
            minimized: vec![],
            active_leaf: active,
            zoomed,
            focus: FocusPath {
                leaf: active,
                ..Default::default()
            },
            modes: ModeStack::default(),
            revision: 1,
        }
    }

    #[test]
    fn scene_node_geometry_splits_clamps_and_excludes() {
        use crate::scene::{SceneNode, SceneSplitDir};
        let node = SceneNode::Split {
            id: 100,
            dir: SceneSplitDir::H,
            ratio: 0.5,
            first: Box::new(SceneNode::Leaf { id: 1 }),
            second: Box::new(SceneNode::Split {
                id: 101,
                dir: SceneSplitDir::V,
                ratio: 0.01, // 夹到 0.05
                first: Box::new(SceneNode::Leaf { id: 2 }),
                second: Box::new(SceneNode::Leaf { id: 3 }),
            }),
        };
        let g = node.geometry(Rect::new(0, 0, 100, 40), &[]);
        assert_eq!(
            g.leaves,
            vec![
                (1, Rect::new(0, 0, 50, 40)),
                (2, Rect::new(50, 0, 50, 2)),
                (3, Rect::new(50, 2, 50, 38)),
            ]
        );
        assert_eq!(g.groups.len(), 2);
        assert_eq!(g.groups[0], (100, Rect::new(0, 0, 100, 40)));
        assert_eq!(g.groups[1], (101, Rect::new(50, 0, 50, 40)));
        // 排除叶子 1 后，兄弟子树占满整块区域
        let g2 = node.geometry(Rect::new(0, 0, 100, 40), &[1]);
        assert_eq!(
            g2.leaves,
            vec![(2, Rect::new(0, 0, 100, 2)), (3, Rect::new(0, 2, 100, 38))]
        );
    }

    #[test]
    fn tiled_hit_and_float_focus_exclusion() {
        let s = scene(
            vec![
                leaf(1, Rect::new(0, 0, 50, 40), SceneLeafPlace::Tiled, None),
                leaf(2, Rect::new(50, 0, 50, 40), SceneLeafPlace::Tiled, None),
                leaf(3, Rect::new(10, 5, 20, 10), SceneLeafPlace::Float, Some(1)),
            ],
            vec![],
            None,
        );
        assert_eq!(s.leaf_id_at(5, 5), Some(1));
        assert_eq!(s.leaf_id_at(60, 5), Some(2));
        assert_eq!(s.float_at(15, 6), Some(3));
        assert_eq!(s.leaf_id_at(15, 6), Some(1), "平铺命中不看浮窗");
        assert_eq!(
            s.focus_target_at(15, 6),
            None,
            "点击浮窗覆盖区不该把焦点送给被盖住的平铺叶子"
        );
        assert_eq!(s.focus_target_at(60, 5), Some(2));
    }

    #[test]
    fn zoom_leaf_vs_group_focus_rules() {
        let leaves = vec![
            leaf(1, Rect::new(0, 0, 50, 40), SceneLeafPlace::Tiled, None),
            leaf(2, Rect::new(50, 0, 50, 40), SceneLeafPlace::Tiled, None),
        ];
        let group = SceneGroup {
            id: 77,
            rect: Some(Rect::new(0, 0, 100, 40)),
            children: vec![1, 2],
            leaves: vec![1, 2],
            focused: false,
        };
        let zoom_leaf = scene(leaves.clone(), vec![group.clone()], Some(1));
        assert_eq!(zoom_leaf.focus_target_at(5, 5), None, "叶子 zoom 不换焦点");
        let zoom_group = scene(leaves, vec![group], Some(77));
        assert_eq!(
            zoom_group.focus_target_at(60, 5),
            Some(2),
            "组 zoom 内仍可点选可见叶子"
        );
    }

    #[test]
    fn focus_esc_and_tab_behaviors_prefer_top_overlay_then_active_leaf() {
        let mut l1 = leaf(1, Rect::new(0, 0, 100, 40), SceneLeafPlace::Tiled, None);
        l1.esc = EscBehavior::Cancel;
        l1.tab = TabBehavior::Complete;
        let mut s = scene(vec![l1], vec![], None);
        assert_eq!(s.focus_esc_behavior(), EscBehavior::Cancel);
        assert_eq!(s.focus_tab_behavior(), TabBehavior::Complete);
        s.overlays.push(SceneOverlay {
            id: Some("prompt".into()),
            type_name: "Prompt".into(),
            scope: None,
            keep_pane_mode: false,
            is_input_layer: true,
            is_bottom_ui: false,
            esc: EscBehavior::Cancel,
            tab: TabBehavior::Default,
            frame: None,
        });
        assert_eq!(s.focus_esc_behavior(), EscBehavior::Cancel);
        assert_eq!(s.focus_tab_behavior(), TabBehavior::Complete);
        s.overlays.push(SceneOverlay {
            id: Some("popup".into()),
            type_name: "PluginPopup".into(),
            scope: Some("filetree".into()),
            keep_pane_mode: false,
            is_input_layer: true,
            is_bottom_ui: false,
            esc: EscBehavior::Pass,
            tab: TabBehavior::FocusNext,
            frame: None,
        });
        assert_eq!(s.focus_esc_behavior(), EscBehavior::Pass);
        assert_eq!(s.focus_tab_behavior(), TabBehavior::FocusNext);
    }

    #[test]
    fn overlay_scope_wins_over_active_leaf_scope() {
        let mut l1 = leaf(1, Rect::new(0, 0, 100, 40), SceneLeafPlace::Tiled, None);
        l1.scope = Some("filetree".into());
        let mut s = scene(vec![l1], vec![], None);
        assert_eq!(s.top_plugin_scope().as_deref(), Some("filetree"));
        s.overlays.push(SceneOverlay {
            id: None,
            type_name: "PluginPopup".into(),
            scope: Some("popup".into()),
            keep_pane_mode: false,
            is_input_layer: true,
            is_bottom_ui: false,
            esc: EscBehavior::Default,
            tab: TabBehavior::Default,
            frame: None,
        });
        assert_eq!(s.top_overlay_scope(), Some("popup"));
        assert_eq!(s.top_plugin_scope().as_deref(), Some("popup"));
    }

    #[test]
    fn overlay_classification_flags_follow_scene_metadata() {
        let mut s = scene(vec![], vec![], None);
        let meta = |type_name: &str, keep: bool, input: bool, bottom: bool| SceneOverlay {
            id: None,
            type_name: type_name.into(),
            scope: None,
            keep_pane_mode: keep,
            is_input_layer: input,
            is_bottom_ui: bottom,
            esc: EscBehavior::Default,
            tab: TabBehavior::Default,
            frame: None,
        };
        s.overlays.push(meta("Hint", true, true, false));
        assert!(!s.input_layer_active(), "keep_pane_mode 展示层不算输入层");
        assert!(!s.bottom_ui_active());
        s.overlays.push(meta("Prompt", false, true, true));
        assert!(s.input_layer_active());
        assert!(s.bottom_ui_active());
        assert!(s.keep_pane_mode_active());
    }

    #[test]
    fn mode_stack_badges_match_layer_order() {
        let stack = ModeStack {
            layers: vec![
                ModeLayer {
                    kind: ModeLayerKind::Plugin,
                    label: "filetree".into(),
                    badge: "FILETREE".into(),
                    swallow: ModeSwallow::Consume,
                    scope: Some("filetree".into()),
                },
                ModeLayer {
                    kind: ModeLayerKind::DebugPaused,
                    label: "DEBUG".into(),
                    badge: "DEBUG".into(),
                    swallow: ModeSwallow::Pass,
                    scope: None,
                },
                ModeLayer {
                    kind: ModeLayerKind::Editing,
                    label: String::new(),
                    badge: String::new(),
                    swallow: ModeSwallow::Pass,
                    scope: None,
                },
            ],
        };
        assert_eq!(stack.badges(), "FILETREE│DEBUG");
    }
}
