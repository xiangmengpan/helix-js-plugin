//! 阶段 2 的会话命令 reducer / runtime 分派。
//!
//! 边界处把 `UiRequest` 的 pane / terminal 族解码为类型化[`Command`]；reducer
//! （[`reduce_command`]）校验并产出[`Effect`]；runtime（[`execute_effect`]）只在
//! 已有的 job 边界 / handler 上执行效果，保持“一个请求一次 dispatch”的既有顺序。

use super::*;
use helix_js::session_runtime::{Command, Effect, PaneCommand, PaneOp, TerminalCommand};
use ui_requests::ui_op::dispatch;

/// 把 pane / terminal 请求从 legacy `UiRequest` 线协议解码成类型化命令。
/// 其余请求原样返回（仍由 `handle_legacy_ui_request` 分派）。
pub(crate) fn route_request(req: helix_js::UiRequest) -> Result<Command, Box<helix_js::UiRequest>> {
    use helix_js::UiRequest as R;
    let cmd = match req {
        R::OpenPanel(r) => Command::Pane(PaneCommand::OpenPanel(r)),
        R::ClosePanel(r) => Command::Pane(PaneCommand::ClosePanel(r)),
        R::MovePanel(r) => Command::Pane(PaneCommand::MovePanel(r)),
        R::FocusPanel(r) => Command::Pane(PaneCommand::FocusPanel(r)),
        R::SetPanelDebugKeys(r) => Command::Pane(PaneCommand::SetPanelDebugKeys(r)),
        R::SetReadonly(r) => Command::Pane(PaneCommand::SetReadonly(r)),
        R::SetRegister(r) => Command::Pane(PaneCommand::SetRegister(r)),
        R::SplitLeaf(r) => Command::Pane(PaneCommand::SplitLeaf(r)),
        R::PaneMoveInto(r) => Command::Pane(PaneCommand::MoveInto(r)),
        R::CloseLeaf(r) => Command::Pane(PaneCommand::CloseLeaf(r)),
        R::PaneFloat(r) => Command::Pane(PaneCommand::PaneFloat(r)),
        R::PaneEmbed(r) => Command::Pane(PaneCommand::PaneEmbed(r)),
        R::PaneRaise(r) => Command::Pane(PaneCommand::PaneRaise(r)),
        R::PanePin(r) => Command::Pane(PaneCommand::PanePin(r)),
        R::StackCreate(r) => Command::Pane(PaneCommand::StackCreate(r)),
        R::StackActivate(r) => Command::Pane(PaneCommand::StackActivate(r)),
        R::StackRemove(r) => Command::Pane(PaneCommand::StackRemove(r)),
        R::ZoomLeaf(r) => Command::Pane(PaneCommand::ZoomLeaf(r)),
        R::Unzoom => Command::Pane(PaneCommand::Unzoom),
        R::ResizeLeaf(r) => Command::Pane(PaneCommand::ResizeLeaf(r)),
        R::ResizeLeafDir(r) => Command::Pane(PaneCommand::ResizeLeafDir(r)),
        R::FocusLeafDir(r) => Command::Pane(PaneCommand::FocusLeafDir(r)),
        R::SwapLeafDir(r) => Command::Pane(PaneCommand::SwapLeafDir(r)),
        R::EqualizeLeaf(r) => Command::Pane(PaneCommand::EqualizeLeaf(r)),
        R::SwapLeaves(r) => Command::Pane(PaneCommand::SwapLeaves(r)),
        R::MinimizeLeaf(r) => Command::Pane(PaneCommand::MinimizeLeaf(r)),
        R::LayoutFix(r) => Command::Pane(PaneCommand::LayoutFix(r)),
        R::FocusLeaf(r) => Command::Pane(PaneCommand::FocusLeaf(r)),
        R::CacheLayout(r) => Command::Pane(PaneCommand::CacheLayout(r)),
        R::OpenTerminal(r) => Command::Terminal(TerminalCommand::Open(r)),
        R::TermFeed(r) => Command::Terminal(TerminalCommand::Feed(r)),
        R::TermShow(r) => Command::Terminal(TerminalCommand::Show(r)),
        R::TermMode(r) => Command::Terminal(TerminalCommand::Mode(r)),
        R::TermClear(r) => Command::Terminal(TerminalCommand::Clear(r)),
        R::TermSave(r) => Command::Terminal(TerminalCommand::Save(r)),
        R::TermResize(r) => Command::Terminal(TerminalCommand::Resize(r)),
        R::TermClose(r) => Command::Terminal(TerminalCommand::Close(r)),
        other => return Err(Box::new(other)),
    };
    Ok(cmd)
}

fn pane_effects(op: Option<PaneOp>) -> Vec<Effect> {
    op.into_iter().map(Effect::Pane).collect()
}

/// 纯 reducer：校验参数并返回效果列表（校验失败时机与旧 handler 一致）。
pub(crate) fn reduce_command(cmd: Command) -> anyhow::Result<Vec<Effect>> {
    match cmd {
        Command::Pane(pane) => {
            use ui_requests::pane;
            let op = match pane {
                PaneCommand::OpenPanel(r) => pane::handle_open_panel(r)?,
                PaneCommand::ClosePanel(r) => pane::handle_close_panel(r)?,
                PaneCommand::MovePanel(r) => pane::handle_move_panel(r)?,
                PaneCommand::FocusPanel(r) => pane::handle_focus_panel(r)?,
                PaneCommand::SetPanelDebugKeys(r) => pane::handle_set_panel_debug_keys(r)?,
                PaneCommand::SetReadonly(r) => pane::handle_set_readonly(r)?,
                PaneCommand::SetRegister(r) => pane::handle_set_register(r)?,
                PaneCommand::SplitLeaf(r) => pane::handle_split_leaf(r)?,
                PaneCommand::MoveInto(r) => pane::handle_pane_move_into(r)?,
                PaneCommand::CloseLeaf(r) => pane::handle_close_leaf(r)?,
                PaneCommand::PaneFloat(r) => pane::handle_pane_float(r)?,
                PaneCommand::PaneEmbed(r) => pane::handle_pane_embed(r)?,
                PaneCommand::PaneRaise(r) => pane::handle_pane_raise(r)?,
                PaneCommand::PanePin(r) => pane::handle_pane_pin(r)?,
                PaneCommand::StackCreate(r) => pane::handle_stack_create(r)?,
                PaneCommand::StackActivate(r) => pane::handle_stack_activate(r)?,
                PaneCommand::StackRemove(r) => pane::handle_stack_remove(r)?,
                PaneCommand::ZoomLeaf(r) => pane::handle_zoom_leaf(r)?,
                PaneCommand::Unzoom => pane::handle_unzoom()?,
                PaneCommand::ResizeLeaf(r) => pane::handle_resize_leaf(r)?,
                PaneCommand::ResizeLeafDir(r) => pane::handle_resize_leaf_dir(r)?,
                PaneCommand::FocusLeafDir(r) => pane::handle_focus_leaf_dir(r)?,
                PaneCommand::SwapLeafDir(r) => pane::handle_swap_leaf_dir(r)?,
                PaneCommand::EqualizeLeaf(r) => pane::handle_equalize_leaf(r)?,
                PaneCommand::SwapLeaves(r) => pane::handle_swap_leaves(r)?,
                PaneCommand::MinimizeLeaf(r) => pane::handle_minimize_leaf(r)?,
                PaneCommand::LayoutFix(r) => pane::handle_layout_fix(r)?,
                PaneCommand::FocusLeaf(r) => pane::handle_focus_leaf(r)?,
                PaneCommand::CacheLayout(r) => pane::handle_cache_layout(r)?,
            };
            Ok(pane_effects(op))
        }
        // 终端族的效果执行仍沿用既有 handler（参数校验在 handler 中完成）。
        Command::Terminal(cmd) => Ok(vec![Effect::Terminal(cmd)]),
    }
}

/// 只在已有的 job/handler 边界执行效果，不引入新线程。
pub(crate) fn execute_effect(
    js: Option<&mut helix_js::host::JsHost>,
    effect: Effect,
) -> anyhow::Result<()> {
    match effect {
        Effect::Pane(op) => {
            dispatch(Some(op));
            Ok(())
        }
        Effect::Terminal(cmd) => {
            use ui_requests::term;
            match cmd {
                TerminalCommand::Open(r) => {
                    let mut js = js;
                    term::handle_open_terminal(&mut js, r)
                }
                TerminalCommand::Feed(r) => term::handle_term_feed(r),
                TerminalCommand::Show(r) => term::handle_term_show(r),
                TerminalCommand::Mode(r) => term::handle_term_mode(r),
                TerminalCommand::Clear(r) => term::handle_term_clear(r),
                TerminalCommand::Save(r) => term::handle_term_save(r),
                TerminalCommand::Resize(r) => term::handle_term_resize(r),
                TerminalCommand::Close(r) => term::handle_term_close(r),
            }
        }
        // fs/process 效果由 helix-js async runtime 执行，不会进入主线程 UI reducer。
        Effect::Fs(_) | Effect::Process(_) => {
            anyhow::bail!("async effect routed to UI session runtime")
        }
    }
}

/// 命令入口：reduce 后按顺序执行每个效果。
pub(crate) fn apply_command(
    js: Option<&mut helix_js::host::JsHost>,
    cmd: Command,
) -> anyhow::Result<()> {
    let mut js = js;
    for effect in reduce_command(cmd)? {
        execute_effect(js.as_deref_mut(), effect)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_js::{TermClearReq, ZoomLeafReq};

    #[test]
    fn zoom_leaf_decodes_and_reduces_to_pane_effect() {
        let cmd = route_request(helix_js::UiRequest::ZoomLeaf(ZoomLeafReq { id: 7 })).unwrap();
        let effects = reduce_command(cmd).unwrap();
        assert!(matches!(
            effects.as_slice(),
            [Effect::Pane(PaneOp::Zoom { id: 7 })]
        ));
    }

    #[test]
    fn terminal_request_decodes_to_terminal_effect() {
        let cmd =
            route_request(helix_js::UiRequest::TermClear(TermClearReq { view_id: 4 })).unwrap();
        let effects = reduce_command(cmd).unwrap();
        assert!(matches!(
            effects.as_slice(),
            [Effect::Terminal(TerminalCommand::Clear(TermClearReq {
                view_id: 4
            }))]
        ));
    }

    #[test]
    fn non_migrated_request_is_returned_unchanged() {
        let req = helix_js::UiRequest::Quit;
        assert!(matches!(
            route_request(req),
            Err(req) if matches!(*req, helix_js::UiRequest::Quit)
        ));
    }
}
