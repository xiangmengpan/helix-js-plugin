//! 会话宿主态句柄：挂在 `Editor` 的会话级扩展槽里。
//!
//! `Editor` 是 `Session<H>` 的一部分，因此把会话自己的 `Rc<HostState>` 挂在这里，
//! 让拿不到 `compositor::Context.js` 的结构性路径（组件 `required_size`、菜单 `format`、
//! 异步回调等）仍能显式访问**本会话**的宿主态，而不用退回进程级隐式解析。

use helix_js::host::HostState;
use helix_view::Editor;
use std::rc::Rc;

#[derive(Clone, Default)]
pub(crate) struct SessionHostState(pub(crate) Option<Rc<HostState>>);

/// 绑定当前会话的宿主态（`Application::new` 调用一次）。
pub(crate) fn set(editor: &mut Editor, st: Option<Rc<HostState>>) {
    editor.with_extension::<SessionHostState, _>(|slot| slot.0 = st);
}

/// 取当前会话的宿主态句柄（缺失 ⇒ None，不创建任何宿主）。
pub(crate) fn get(editor: &Editor) -> Option<Rc<HostState>> {
    editor.with_extension::<SessionHostState, _>(|slot| slot.0.clone())
}
