//! `UiOp` —— 一次 UI 变更的**描述**(G12)。
//!
//! 为什么改成值:原先 pane 族的 24 个 handler 各自把 UI 接线塞进
//! `job::dispatch_blocking(move |editor, compositor, mut _js| { … })` 闭包里 —— 想验证
//! 「这个请求到底要做什么」只能起一个 `Application`;而且
//! `set_layout_change_kind(..) + sync_layout_cache(js.as_deref_mut())` 这对调用在 24 处手写,
//! 漏一处就产出 `kind: null` 的 `layout-change` 事件(`docs/plugin-api.md` §4 记过这个坑)。
//!
//! 现在:handler 只负责「请求 → op」的映射与参数校验(可单测),执行收敛到
//! [`UiOp::apply`] 一处。
//!
//! **两条刻意的不变**:
//! 1. 一个请求仍然只 `dispatch` 一次(不合并成批)—— 合并会改变与其他 UI 工作的相对时序;
//! 2. `apply` **不补齐**缺失的 `set_layout_change_kind`:哪些操作发 `layout-change` 是既有行为,
//!    顺手补上属于行为变化(铁律 2)。这里只把"原先有的"照原样留住。

use super::*;

use crate::compositor::Compositor;
use crate::ui::layout::SplitDir;

pub(crate) use helix_js::session_runtime::{PaneOp as UiOp, SplitAt};
use helix_view::Editor;

fn layout_dir(dir: helix_js::session_runtime::PaneDir) -> SplitDir {
    match dir {
        helix_js::session_runtime::PaneDir::H => SplitDir::H,
        helix_js::session_runtime::PaneDir::V => SplitDir::V,
    }
}

/// 唯一的执行点。函数体逐段搬自各 handler 原来的闭包,**没有改任何判断条件**。
pub(crate) fn apply_ui_op(
    op: UiOp,
    editor: &mut Editor,
    compositor: &mut Compositor,
    mut js: Option<&mut helix_js::host::JsHost>,
) {
    let host_state = js
        .as_deref()
        .map(|h| h.state_rc().clone())
        .or_else(|| crate::session_host::get(editor));
    match op {
        UiOp::OpenPanel {
            id,
            side,
            size,
            focusable,
            rail,
            at,
            scope,
            owner,
        } => {
            let panel = ui::PluginPanel::new(id, side, focusable)
                .with_host_state(host_state.clone())
                .with_scope(scope)
                .with_owner(owner)
                .with_session_cache(editor);
            // rail:true + left/right → 注册 rail(贴边全高)
            // rail:true + bottom    → 停靠到底部(贴底全宽)
            // 否则维持"在当前活动叶上分裂"
            if rail && matches!(side, ui::PanelSide::Left | ui::PanelSide::Right) {
                compositor.register_panel(panel, side, size, js.as_deref_mut());
            } else if rail && matches!(side, ui::PanelSide::Bottom) {
                compositor.register_bottom_panel(panel, size, js.as_deref_mut());
            } else {
                let (dir, first) = match side {
                    ui::PanelSide::Right => (SplitDir::H, false),
                    ui::PanelSide::Left => (SplitDir::H, true),
                    ui::PanelSide::Bottom => (SplitDir::V, false),
                };
                match at {
                    // 缺省：在当前活动叶上分裂（旧行为）
                    SplitAt::Active => {
                        let _ = compositor.split_leaf_with_ratio(
                            dir,
                            first,
                            size,
                            Box::new(panel),
                            js.as_deref_mut(),
                        );
                    }
                    // `at`：整窗 / 指定组 ⇒ 面板跨满那个区域的宽或高
                    SplitAt::Root | SplitAt::Node(_) => {
                        let target = match at {
                            SplitAt::Node(g) => Some(g),
                            _ => None,
                        };
                        let _ = compositor.split_at_group(
                            target,
                            dir,
                            first,
                            size,
                            Box::new(panel),
                            js.as_deref_mut(),
                        );
                    }
                }
            }
        }
        UiOp::ClosePanel { id } => {
            // popup id ≠ 布局树 leaf id(split 分配):由 close_panel_by_id 按它找叶
            // 先清 render 注册表(幂等),再按实例 id 关掉树里的面板叶
            if let Some(st) = js.as_deref().map(|h| h.state_rc().clone()) {
                let _ = helix_js::close_popup_in(&st, id);
            }
            compositor.close_panel_by_id(id, js.as_deref_mut());
        }
        UiOp::SetRegister { text, register } => {
            // 目标寄存器：默认未命名 `"`；顺带写系统剪贴板（`+`）—— 与 `y` 后
            // 主剪贴板一致的行为（用户按 `p` 就能粘贴）
            let name = register
                .as_deref()
                .and_then(|s| s.chars().next())
                .unwrap_or('"');
            if editor.registers.write(name, vec![text.clone()]).is_ok() && name != '+' {
                let _ = editor.registers.write('+', vec![text]);
            }
        }
        UiOp::SetReadonly { on, all } => {
            let ids: Vec<_> = if all {
                editor.documents.keys().copied().collect()
            } else {
                vec![helix_view::current_ref!(editor).0.doc]
            };
            for id in ids {
                if let Some(doc) = editor.documents.get_mut(&id) {
                    doc.readonly_forced = on;
                }
            }
        }
        UiOp::FocusPanel { id } => {
            if !compositor.focus_panel_by_id(editor, id, js.as_deref_mut()) {
                editor.set_error("focus_panel: 没有这个面板");
            }
        }
        UiOp::MovePanel { id, side } => {
            if !compositor.set_panel_side(id, side, js.as_deref_mut()) {
                editor.set_error(format!("move_panel: no panel with id {id}"));
            }
        }
        UiOp::SplitLeaf {
            id,
            dir,
            first,
            size,
            kind,
            cmd,
            at,
            owner,
        } => {
            let dir = layout_dir(dir);
            let component: Box<dyn Component> = match kind.as_str() {
                "terminal" => {
                    if let (Some(st), Some(cmd)) = (host_state.as_deref(), cmd.as_deref()) {
                        if let Err(err) =
                            helix_js::ensure_terminal_pty_in(st, id, id, cmd, None, None, &[])
                        {
                            editor.set_error(format!("split terminal: {err}"));
                        }
                    }
                    Box::new(
                        crate::ui::plugin_terminal::PluginTerminal::new(id, id, size)
                            .with_owner(owner)
                            .with_host_state(host_state.clone())
                            .with_session_cache(editor),
                    )
                }
                _ => Box::new(
                    ui::PluginPanel::new(id, ui::PanelSide::Right, false)
                        .with_host_state(host_state.clone())
                        .with_owner(owner)
                        .with_session_cache(editor),
                ),
            };
            // 用预分配 id 直接建叶子(split 的 id 由 JS 分配,回调已注册)
            match at {
                // 缺省 = 切当前窗口（旧行为，一字不改）
                SplitAt::Active => compositor.split_leaf_prealloc(
                    id,
                    dir,
                    first,
                    size,
                    component,
                    js.as_deref_mut(),
                ),
                // `at: "root"` / `at: <组 id>` = 在那个区域的整宽/整高上切
                SplitAt::Root | SplitAt::Node(_) => {
                    let target = match at {
                        SplitAt::Node(g) => Some(g),
                        _ => None,
                    };
                    compositor.split_at_prealloc(
                        id,
                        target,
                        dir,
                        first,
                        size,
                        component,
                        js.as_deref_mut(),
                    )
                }
            }
            // 标注变更种类(紧随其后的 sync_layout_cache 会把它带进 layout-change 事件)
            compositor.set_layout_change_kind("split");
            compositor.sync_layout_cache(js.as_deref_mut());
        }
        UiOp::MoveInto {
            id,
            at,
            dir,
            first,
            size,
        } => {
            let dir = layout_dir(dir);
            let target = match at {
                SplitAt::Node(g) => Some(g),
                _ => None, // Active/Root 都当"整窗"——搬移的落点就是整窗边缘
            };
            compositor.move_leaf_into(id, target, dir, first, size, js.as_deref_mut());
            compositor.set_layout_change_kind("move");
            compositor.sync_layout_cache(js.as_deref_mut());
        }
        UiOp::CloseLeaf { id } => {
            compositor.close_leaf_clean(editor, id, false, js.as_deref_mut());
            compositor.set_layout_change_kind("close");
            compositor.sync_layout_cache(js.as_deref_mut());
        }
        UiOp::SetFloat { id } => {
            // 复用 ②-1 的浮窗模型:set_float 给默认居中槽位
            compositor.set_float(id, js.as_deref_mut());
            compositor.set_layout_change_kind("float");
            compositor.sync_layout_cache(js.as_deref_mut());
        }
        UiOp::StackCreate { id } => {
            // 非兄弟 → None(无效操作);成功才刷新缓存
            if compositor
                .layout_tree()
                .stack_new_with_sibling(id)
                .is_some()
            {
                compositor.set_layout_change_kind("stack-create");
                compositor.sync_layout_cache(js.as_deref_mut());
            }
        }
        UiOp::StackActivate { id, member } => {
            let lt = compositor.layout_tree();
            if lt.is_stacked(id) {
                // 轮转到 member 成为锚(= 当前显示)。2 人组最多一次;
                // 上限用成员数,便于将来 >2 成员时不改这里。
                for _ in 0..lt.stack_members(id).len() {
                    if lt.stack_anchor_of(id) == Some(member) {
                        break;
                    }
                    lt.stack_rotate(id, true);
                }
                compositor.set_layout_change_kind("stack-activate");
                compositor.sync_layout_cache(js.as_deref_mut());
            }
        }
        UiOp::StackRemove { id } => {
            compositor.layout_tree().stack_remove_member(id);
            compositor.set_layout_change_kind("stack-remove");
            compositor.sync_layout_cache(js.as_deref_mut());
        }
        UiOp::RaiseLeaf { id } => {
            compositor.layout_tree().float_raise(id);
            compositor.set_layout_change_kind("raise");
            compositor.sync_layout_cache(js.as_deref_mut());
        }
        UiOp::PinLeaf { id, on } => {
            compositor.layout_tree().float_set_pinned(id, on);
            compositor.set_layout_change_kind("pin");
            compositor.sync_layout_cache(js.as_deref_mut());
        }
        UiOp::EmbedLeaf { id } => {
            compositor.layout_tree().remove_float(id);
            compositor.set_layout_change_kind("embed");
            compositor.sync_layout_cache(js.as_deref_mut());
        }
        UiOp::Zoom { id } => compositor.zoom_leaf(id, js.as_deref_mut()),
        UiOp::Unzoom => compositor.unzoom(js.as_deref_mut()),
        UiOp::ResizeLeaf { id, ratio } => compositor.resize_leaf(id, ratio, js.as_deref_mut()),
        UiOp::ResizeLeafDir { id, dir, delta } => {
            let dir = layout_dir(dir);
            if !compositor.resize_leaf_dir(id, dir, delta, js.as_deref_mut()) {
                editor.set_error("layout_resize: 该叶子此方向不可调（父分割方向不匹配）");
            }
        }
        UiOp::SwapLeaves { id1, id2 } => {
            if !compositor.swap_leaves(id1, id2, js.as_deref_mut()) {
                editor.set_error("layout_swap: 叶子不存在");
            }
        }
        UiOp::Minimize { id, minimized } => {
            compositor.minimize_leaf(id, minimized, js.as_deref_mut())
        }
        UiOp::SetFixed { id, fixed } => compositor.set_leaf_fixed(id, fixed, js.as_deref_mut()),
        UiOp::FocusLeafDir { id, dir, first } => {
            let dir = layout_dir(dir);
            if compositor
                .focus_leaf_dir(
                    id,
                    dir,
                    first,
                    editor.config().focus_scope,
                    js.as_deref_mut(),
                )
                .is_none()
            {
                editor.set_error("layout_focus: 该方向无邻居（边界）");
            }
        }
        UiOp::SwapLeafDir { id, dir, first } => {
            let dir = layout_dir(dir);
            if !compositor.swap_leaf_dir(id, dir, first, js.as_deref_mut()) {
                editor.set_error("layout_swap_dir: 该方向无邻居");
            }
        }
        UiOp::Equalize { id } => compositor.equalize_node(id, js.as_deref_mut()),
        UiOp::FocusLeaf { id } => {
            compositor.focus_leaf(id, js.as_deref_mut());
            compositor.sync_editor_focus(editor);
        }
        UiOp::RestoreLayout { json } => {
            match serde_json::from_str::<serde_json::Value>(&json) {
                Ok(v) => {
                    if let Err(e) = compositor.layout_tree().restore(&v) {
                        editor.set_error(format!("restore_layout: {e}"));
                    } else {
                        if let Some(st) = js.as_deref().map(|h| h.state()) {
                            helix_js::cache_layout(st, &json);
                        }
                        compositor.sync_editor_focus(editor);
                        compositor.set_layout_change_kind("restore");
                        compositor.sync_layout_cache(js);
                        // 布局里带的折叠态（`:layout load` / `helix.layout.restore`）
                        super::fold::apply_layout_folds(editor, &v);
                    }
                }
                Err(e) => editor.set_error(format!("restore_layout: 非法 JSON: {e}")),
            }
        }
    }
}

/// 分派:保持「一个请求一次 dispatch」(与改造前逐请求一次的时序一致)。
pub(crate) fn dispatch(op: Option<UiOp>) {
    if let Some(op) = op {
        job::dispatch_blocking(move |editor, compositor, js| {
            apply_ui_op(op, editor, compositor, js)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::pane::*;
    use super::*;

    /// 映射逻辑的单测:不起 `Application`,直接断言「这个请求要做什么」。
    /// 真正执行仍由集成测试覆盖(377 条),这里只钉参数映射与白名单。
    #[test]
    fn zoom_leaf_builds_zoom_op() {
        let op = handle_zoom_leaf(ZoomLeafReq { id: 7 }).unwrap();
        assert_eq!(op, Some(UiOp::Zoom { id: 7 }));
    }

    #[test]
    fn split_leaf_maps_all_directions() {
        let mk = |dir: &str| SplitLeafReq {
            id: 1,
            dir: dir.to_string(),
            kind: "panel".into(),
            cmd: None,
            size: 30,
            at: None,
            owner: None,
        };
        assert_eq!(
            handle_split_leaf(mk("right")).unwrap(),
            Some(UiOp::SplitLeaf {
                id: 1,
                dir: helix_js::session_runtime::PaneDir::H,
                first: false,
                size: 30,
                kind: "panel".into(),
                cmd: None,
                at: SplitAt::Active,
                owner: None,
            })
        );
        assert_eq!(
            handle_split_leaf(mk("top")).unwrap(),
            Some(UiOp::SplitLeaf {
                id: 1,
                dir: helix_js::session_runtime::PaneDir::V,
                first: true,
                size: 30,
                kind: "panel".into(),
                cmd: None,
                at: SplitAt::Active,
                owner: None,
            })
        );
        let err = handle_split_leaf(mk("diagonal")).unwrap_err().to_string();
        assert!(err.contains("split: unknown dir"), "{err}");
    }

    #[test]
    fn open_panel_maps_side_and_keeps_rail() {
        let mk = |side: &str, rail: bool| OpenPanelReq {
            id: 3,
            side: side.to_string(),
            size: 20,
            focusable: true,
            rail,
            at: None,
            scope: None,
            owner: None,
        };
        assert_eq!(
            handle_open_panel(mk("left", true)).unwrap(),
            Some(UiOp::OpenPanel {
                id: 3,
                side: ui::PanelSide::Left,
                size: 20,
                focusable: true,
                rail: true,
                at: SplitAt::Active,
                scope: None,
                owner: None,
            })
        );
        let err = handle_open_panel(mk("center", false))
            .unwrap_err()
            .to_string();
        assert!(err.contains("open_panel: unknown side"), "{err}");
    }

    #[test]
    fn cache_layout_carries_json_verbatim() {
        let json = r#"{"leaves":[]}"#.to_string();
        let op = handle_cache_layout(CacheLayoutReq { text: json.clone() }).unwrap();
        assert_eq!(op, Some(UiOp::RestoreLayout { json }));
    }

    #[test]
    fn close_leaf_has_no_editor_side_effect_at_build_time() {
        // 建 op 阶段不碰 editor/compositor:只是把请求翻译成描述
        let op = handle_close_leaf(CloseLeafReq { id: 9 }).unwrap();
        assert_eq!(op, Some(UiOp::CloseLeaf { id: 9 }));
    }
}
