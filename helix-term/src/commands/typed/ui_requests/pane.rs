//! 面板/布局/堆叠/缩放类请求(24 个 arm)。
//!
//! 从 `typed.rs` 的 `apply_ui_requests` 拆出(G7):每个 arm 变成一个 handler。
//! G12 起 handler 不再自己 `job::dispatch_blocking`,而是返回
//! `ui_op::UiOp` 描述 —— 参数映射可单测,执行收敛在
//! `UiOp::apply` 一处。函数体里的 `bail!` 与参数白名单**未改**。

use super::*;

use ui_op::SplitAt;

pub(crate) fn handle_open_panel(
    OpenPanelReq {
        id,
        side,
        size,
        focusable,
        rail,
        at,
        scope,
        owner,
    }: OpenPanelReq,
) -> anyhow::Result<Option<UiOp>> {
    // side 已在 JS 侧白名单校验，此处仅防御性映射
    let side = match side.as_str() {
        "right" => ui::PanelSide::Right,
        "left" => ui::PanelSide::Left,
        "bottom" => ui::PanelSide::Bottom,
        other => bail!("open_panel: unknown side '{other}'"),
    };
    // 切分目标（与 split 同语义；rail:true 时忽略）
    let at = match at.as_deref() {
        None | Some("") | Some("active") => SplitAt::Active,
        Some("root") => SplitAt::Root,
        Some(other) => match other.parse::<u64>() {
            Ok(g) => SplitAt::Node(g),
            Err(_) => bail!("open_panel: at must be 'root' or a numeric group id, got '{other}'"),
        },
    };
    Ok(Some(UiOp::OpenPanel {
        id,
        side,
        size,
        focusable,
        rail,
        at,
        scope,
        owner,
    }))
}

pub(crate) fn handle_close_panel(
    ClosePanelReq { id }: ClosePanelReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::ClosePanel { id }))
}

pub(crate) fn handle_move_panel(
    MovePanelReq { id, side }: MovePanelReq,
) -> anyhow::Result<Option<UiOp>> {
    // side 已在 JS 侧白名单校验，此处仅防御性映射（与 OpenPanel 同款）
    let side = match side.as_str() {
        "right" => ui::PanelSide::Right,
        "left" => ui::PanelSide::Left,
        "bottom" => ui::PanelSide::Bottom,
        other => bail!("move_panel: unknown side '{other}'"),
    };
    Ok(Some(UiOp::MovePanel { id, side }))
}

pub(crate) fn handle_set_register(
    SetRegisterReq { text, register }: SetRegisterReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::SetRegister { text, register }))
}

pub(crate) fn handle_set_readonly(
    SetReadonlyReq { on, all }: SetReadonlyReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::SetReadonly { on, all }))
}

pub(crate) fn handle_focus_panel(
    FocusPanelReq { id }: FocusPanelReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::FocusPanel { id }))
}

pub(crate) fn handle_set_panel_debug_keys(
    SetPanelDebugKeysReq { id, enabled }: SetPanelDebugKeysReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::SetPanelDebugKeys { id, enabled }))
}

pub(crate) fn handle_split_leaf(
    SplitLeafReq {
        id,
        dir,
        kind,
        size,
        at,
        owner,
        ..
    }: SplitLeafReq,
) -> anyhow::Result<Option<UiOp>> {
    use helix_js::session_runtime::PaneDir as SplitDir;
    use ui_op::SplitAt;
    let (dir, first) = match dir.as_str() {
        "right" => (SplitDir::H, false),
        "left" => (SplitDir::H, true),
        "bottom" => (SplitDir::V, false),
        "top" => (SplitDir::V, true),
        other => bail!("split: unknown dir '{other}'"),
    };
    // 切分目标：`"root"` = 整窗切一刀，数字 = 组/叶子 id，缺省 = 当前窗口
    let at = match at.as_deref() {
        None | Some("") | Some("active") => SplitAt::Active,
        Some("root") => SplitAt::Root,
        Some(other) => match other.parse::<u64>() {
            Ok(id) => SplitAt::Node(id),
            Err(_) => bail!("split: at must be 'root' or a numeric pane/group id, got '{other}'"),
        },
    };
    Ok(Some(UiOp::SplitLeaf {
        id,
        dir,
        first,
        size,
        kind,
        at,
        owner,
    }))
}

pub(crate) fn handle_pane_move_into(
    PaneMoveIntoReq { id, at, dir, size }: PaneMoveIntoReq,
) -> anyhow::Result<Option<UiOp>> {
    use helix_js::session_runtime::PaneDir as SplitDir;
    use ui_op::SplitAt;
    let (dir, first) = match dir.as_str() {
        "right" => (SplitDir::H, false),
        "left" => (SplitDir::H, true),
        "bottom" => (SplitDir::V, false),
        "top" => (SplitDir::V, true),
        other => bail!("pane.move_into: unknown dir '{other}'"),
    };
    let at = match at.as_deref() {
        None | Some("") | Some("root") | Some("active") => SplitAt::Root,
        Some(other) => match other.parse::<u64>() {
            Ok(g) => SplitAt::Node(g),
            Err(_) => {
                bail!("pane.move_into: at must be 'root' or a numeric group id, got '{other}'")
            }
        },
    };
    Ok(Some(UiOp::MoveInto {
        id,
        at,
        dir,
        first,
        size,
    }))
}

pub(crate) fn handle_close_leaf(CloseLeafReq { id }: CloseLeafReq) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::CloseLeaf { id }))
}

pub(crate) fn handle_pane_float(PaneFloatReq { id }: PaneFloatReq) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::SetFloat { id }))
}

pub(crate) fn handle_stack_create(
    StackCreateReq { id }: StackCreateReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::StackCreate { id }))
}

pub(crate) fn handle_stack_activate(
    StackActivateReq { id, member }: StackActivateReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::StackActivate { id, member }))
}

pub(crate) fn handle_stack_remove(
    StackRemoveReq { id }: StackRemoveReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::StackRemove { id }))
}

pub(crate) fn handle_pane_raise(PaneRaiseReq { id }: PaneRaiseReq) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::RaiseLeaf { id }))
}

pub(crate) fn handle_pane_pin(PanePinReq { id, on }: PanePinReq) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::PinLeaf { id, on }))
}

pub(crate) fn handle_pane_embed(PaneEmbedReq { id }: PaneEmbedReq) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::EmbedLeaf { id }))
}

pub(crate) fn handle_zoom_leaf(ZoomLeafReq { id }: ZoomLeafReq) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::Zoom { id }))
}

pub(crate) fn handle_unzoom() -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::Unzoom))
}

pub(crate) fn handle_resize_leaf(
    ResizeLeafReq { id, ratio }: ResizeLeafReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::ResizeLeaf { id, ratio }))
}

pub(crate) fn handle_resize_leaf_dir(
    ResizeLeafDirReq { id, dir, delta }: ResizeLeafDirReq,
) -> anyhow::Result<Option<UiOp>> {
    use helix_js::session_runtime::PaneDir as SplitDir;
    let dir = match dir.as_str() {
        "h" => SplitDir::H,
        "v" => SplitDir::V,
        other => bail!("layout_resize: unknown dir '{other}'"),
    };
    Ok(Some(UiOp::ResizeLeafDir { id, dir, delta }))
}

pub(crate) fn handle_swap_leaves(
    SwapLeavesReq { id1, id2 }: SwapLeavesReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::SwapLeaves { id1, id2 }))
}

pub(crate) fn handle_minimize_leaf(
    MinimizeLeafReq { id, minimized }: MinimizeLeafReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::Minimize { id, minimized }))
}

pub(crate) fn handle_layout_fix(
    LayoutFixReq { id, fixed }: LayoutFixReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::SetFixed { id, fixed }))
}

pub(crate) fn handle_focus_leaf_dir(
    FocusLeafDirReq { id, dir }: FocusLeafDirReq,
) -> anyhow::Result<Option<UiOp>> {
    use helix_js::session_runtime::PaneDir as SplitDir;
    let (dir, first) = match dir.as_str() {
        "left" => (SplitDir::H, true),
        "right" => (SplitDir::H, false),
        "up" => (SplitDir::V, true),
        "down" => (SplitDir::V, false),
        other => bail!("layout_focus: unknown dir '{other}'"),
    };
    Ok(Some(UiOp::FocusLeafDir { id, dir, first }))
}

pub(crate) fn handle_swap_leaf_dir(
    SwapLeafDirReq { id, dir }: SwapLeafDirReq,
) -> anyhow::Result<Option<UiOp>> {
    use helix_js::session_runtime::PaneDir as SplitDir;
    let (dir, first) = match dir.as_str() {
        "left" => (SplitDir::H, true),
        "right" => (SplitDir::H, false),
        "up" => (SplitDir::V, true),
        "down" => (SplitDir::V, false),
        other => bail!("layout_swap_dir: unknown dir '{other}'"),
    };
    Ok(Some(UiOp::SwapLeafDir { id, dir, first }))
}

pub(crate) fn handle_equalize_leaf(
    EqualizeLeafReq { id }: EqualizeLeafReq,
) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::Equalize { id }))
}

pub(crate) fn handle_focus_leaf(FocusLeafReq { id }: FocusLeafReq) -> anyhow::Result<Option<UiOp>> {
    Ok(Some(UiOp::FocusLeaf { id }))
}

pub(crate) fn handle_cache_layout(
    CacheLayoutReq { text: json }: CacheLayoutReq,
) -> anyhow::Result<Option<UiOp>> {
    // **纯翻译**:这里没有宿主(L4-③ 收口后不再摸隐式宿主)。
    // 缓存写入与重建树一起放到 `UiOp::RestoreLayout::apply` —— 那里 `js` 是显式形参,
    // 且两件事在同一个阻塞任务里做,时序比"翻译期写缓存"更一致。
    Ok(Some(UiOp::RestoreLayout { json }))
}
