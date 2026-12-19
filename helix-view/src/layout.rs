//! Session-layer storage for the tiled pane layout.
//!
//! Pure layout state lives here (`helix-view`), independent of terminal rendering
//! components. `helix-term`'s `LayoutTree` is a thin deref wrapper over
//! [`LayoutState`], which also owns the generic content registry metadata/table.

use std::collections::{HashMap, HashSet};

use crate::content::ContentRegistry;
use crate::graphics::Rect;
use crate::scene::{FloatSlot, SceneNode, SceneSplitDir, StackGroup};
use crate::ViewId;

pub use crate::content::ContentId;
pub use crate::scene::SceneSplitDir as SplitDir;

/// 隐藏 pane 在布局树里的原始槽位。
///
/// `C-w x` 会把 pane 从树里摘掉（`prune`），如果只保留内容 id，恢复时只能
/// "在主 pane 旁边新开一个"，原来的左右/上下位置与比例就丢了。这里在 detach
/// 前记住兄弟节点、方向、side 与父 split 的比例，恢复时按原槽位重建。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HiddenSlot {
    /// 原父 split 的兄弟节点（叶子或组）。恢复时以它为锚切分。
    pub sibling: u64,
    pub dir: SplitDir,
    /// 隐藏的 pane 原来是 first（左/上）还是 second（右/下）。
    pub new_first: bool,
    /// 原父 split 的 ratio（first 占比）。
    pub ratio: f32,
    /// 原来是底部 dock 叶（恢复后要重新标记 `dock`）。
    pub dock: bool,
}

/// 组 id 的起点：叶子 id 由 `next_id` 从 1 递增分配，调用方还可能显式传 id
/// （`split_side_ratio(..., new_id)`），所以组**必须**用一段叶子碰不到的号段，
/// 否则"叶子 1 / 组 1"撞车会让 `find_node` 二义。1<<40 远在叶子增长之外，
/// 同时仍能精确放进 JS 的 double（< 2^53）。
pub const GROUP_ID_BASE: u64 = 1 << 40;

#[derive(Debug)]
pub enum LayoutNode {
    Split {
        /// 容器（组）id。与叶子共用同一个 id 空间 ⇒ 任何 u64 只可能是二者之一
        /// （`LayoutTree::node_kind` 判）。有了它，组才能被当成**切分/操作目标**：
        /// 在组上切一刀，新 pane 就跨满该组的整宽/整高（"地板的 term 横跨左右两个编辑区"）。
        id: u64,
        dir: SplitDir,
        ratio: f32,
        first: Box<LayoutNode>,
        second: Box<LayoutNode>,
    },
    Leaf {
        id: u64,
    },
}

/// 一个 id 在树里是什么（不存在的 id → None）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// 叶子：持有组件（编辑器/终端/面板）
    Leaf,
    /// 组（容器节点）：只占区域，不持有组件；可作为切分/equalize/minimize 的目标
    Group,
}

/// Session-layer layout + content table state.
///
/// `C` is the frontend's component handle (`()` in view-only tests,
/// `Box<dyn Component>` in the terminal crate). LayoutState never knows the
/// component trait; it only owns the generic registry and pure layout data.
pub struct LayoutState<C = ()> {
    pub root: LayoutNode,
    pub active: u64,
    pub next_id: u64,
    /// 下一个组 id（从 [`GROUP_ID_BASE`] 起；与叶子 id 不共享号段）
    pub next_group: u64,
    /// 缩放中的叶子 id（占满全区，其他叶子隐藏）
    pub zoomed: Option<u64>,
    /// 浮动 pane 槽位：多窗 + z 序 + 比例几何。
    pub floats: Vec<FloatSlot>,
    /// pane id -> content id（纯映射）。
    pub pane_content: HashMap<u64, ContentId>,
    /// 被 `C-w x` 隐藏的 pane 原槽位（按内容 id）。
    pub hidden_slots: HashMap<ContentId, HiddenSlot>,
    /// 内容 id -> 元数据 + 前端组件句柄。
    pub contents: ContentRegistry<C>,
    /// 堆叠组。key = 锚成员 id（= `members[0]` = 当前显示的那个）。
    pub stacks: HashMap<u64, StackGroup>,
    /// 最小化的节点 id（叶子或组）。
    pub minimized: Vec<u64>,
    /// 最近一次渲染的叶子区域（鼠标命中查询；每帧渲染更新）
    pub leaf_rects: HashMap<u64, Rect>,
    /// 最近一次渲染传给叶子组件的实际内容区域（已扣除堆叠标题/焦点边框/浮窗边框）
    pub leaf_content_rects: HashMap<u64, Rect>,
    /// 最近一次渲染的组区域（容器节点的包围盒）
    pub group_rects: HashMap<u64, Rect>,
    /// 几何变化标记（Compositor 用它决定要不要刷新 `pane.list()` 快照）
    pub rects_dirty: bool,
    /// 固定叶子 id 集合（不被模式操作 swap/resize/close/minimize/equalize，可被焦点穿过）
    pub fixed: HashSet<u64>,
    /// 底部停靠叶：恒为 root 的直接子叶（V 分屏的下半，占全宽）。
    pub dock: Option<u64>,
    /// rail（侧栏轨道）叶子：恒为 root 的直接子叶（H 分屏边缘侧，占全高）。
    pub rail: Option<u64>,
    /// 另一个 workspace 的 BufferLeaf view id（布局排除用）
    pub external_claimed: Vec<ViewId>,
}

impl<C> Default for LayoutState<C> {
    fn default() -> Self {
        Self {
            root: LayoutNode::Leaf { id: 0 },
            active: 0,
            next_id: 1,
            next_group: GROUP_ID_BASE,
            zoomed: None,
            floats: Vec::new(),
            pane_content: HashMap::new(),
            hidden_slots: HashMap::new(),
            contents: ContentRegistry::default(),
            stacks: HashMap::new(),
            minimized: Vec::new(),
            leaf_rects: HashMap::new(),
            leaf_content_rects: HashMap::new(),
            group_rects: HashMap::new(),
            rects_dirty: false,
            fixed: HashSet::new(),
            dock: None,
            rail: None,
            external_claimed: Vec::new(),
        }
    }
}

impl<C> LayoutState<C> {
    /// Current root as a pure scene node (geometry adapter).
    pub fn scene_root(&self) -> SceneNode {
        fn convert(node: &LayoutNode) -> SceneNode {
            match node {
                LayoutNode::Leaf { id } => SceneNode::Leaf { id: *id },
                LayoutNode::Split {
                    id,
                    dir,
                    ratio,
                    first,
                    second,
                } => SceneNode::Split {
                    id: *id,
                    dir: match dir {
                        SceneSplitDir::H => SceneSplitDir::H,
                        SceneSplitDir::V => SceneSplitDir::V,
                    },
                    ratio: *ratio,
                    first: Box::new(convert(first)),
                    second: Box::new(convert(second)),
                },
            }
        }
        convert(&self.root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_state_defaults_live_in_session_layer() {
        let state = LayoutState::<()>::default();
        assert_eq!(state.active, 0);
        assert_eq!(state.next_id, 1);
        assert_eq!(state.next_group, GROUP_ID_BASE);
        assert!(state.floats.is_empty() && state.stacks.is_empty());
        assert!(
            state.pane_content.is_empty()
                && state.hidden_slots.is_empty()
                && state.contents.is_empty()
        );
        assert!(state.leaf_content_rects.is_empty());
        assert!(matches!(state.scene_root(), SceneNode::Leaf { id: 0 }));
    }

    #[test]
    fn layout_state_owns_pane_content_mapping_and_hidden_slots() {
        let mut state = LayoutState::<()>::default();
        let content = ContentId::from_u64(7);
        state.pane_content.insert(3, content);
        state.hidden_slots.insert(
            content,
            HiddenSlot {
                sibling: 0,
                dir: SplitDir::H,
                new_first: true,
                ratio: 0.4,
                dock: false,
            },
        );
        assert_eq!(state.pane_content.get(&3), Some(&content));
        assert_eq!(state.hidden_slots.get(&content).unwrap().ratio, 0.4);
    }
}
