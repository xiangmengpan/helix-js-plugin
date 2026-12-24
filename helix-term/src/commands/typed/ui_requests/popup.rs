//! 弹窗请求(`OpenPopup`)—— 建浮层并交给事件循环。
//!
//! 从 `typed.rs` 的 `apply_ui_requests` 拆出(G7):每个 arm 变成一个 handler,
//! 顶层只留分派。请求结构体的字段解构写在 handler 签名里,handler 体内是原 arm 的原文。

use super::*;

pub(crate) fn handle_popup_request(
    js: Option<&mut helix_js::host::JsHost>,
    OpenPopupReq {
        id,
        width,
        height,
        position,
        layer,
        center,
        bottom,
        keep_pane_mode,
        delegate_unhandled,
        size_pct,
        scope,
        esc_blur,
        native,
    }: OpenPopupReq,
) -> anyhow::Result<()> {
    let Some(st) = js.as_deref().map(|h| h.state_rc().clone()) else {
        return Ok(());
    };
    let lid = layer_id(&st, &layer);
    // 由事件循环在下一轮推层并渲染。PluginPopup 持有会话宿主态句柄（!Send），
    // 因此在主线程回调闭包内构造，而不是跨 Send job 通道传递。
    job::dispatch_blocking(move |editor, compositor, js| {
        let host_state = js
            .as_deref()
            .map(|h| h.state_rc().clone())
            .or_else(|| crate::session_host::get(editor));
        let popup = if bottom {
            ui::Popup::new(
                lid,
                ui::PluginPopup::new(id, None)
                    .with_host_state(host_state)
                    .with_layer(lid)
                    .with_scope(scope.clone())
                    .with_native(native)
                    .with_session_cache(editor),
            )
            .bottom(width, height, size_pct)
            .auto_close(false)
            .keep_pane_mode(keep_pane_mode)
            // which-key 分页：非翻页键由插件先 close_popup 再返回 "ignore"。
            // 外层不能再做 Esc 关闭 / Page 滚动兜底，否则 Esc 被吞、前缀不会取消。
            // 不传时保持历史默认 true。
            .delegate_unhandled(delegate_unhandled.unwrap_or(true))
        } else if center {
            ui::Popup::new(
                lid,
                ui::PluginPopup::new(id, None)
                    .with_host_state(host_state)
                    .with_layer(lid)
                    .with_scope(scope.clone())
                    .with_native(native)
                    .with_session_cache(editor),
            )
            .floating(width, height, size_pct)
            .auto_close(false)
            .keep_pane_mode(keep_pane_mode)
            // which-key 的居中分页浮层同样需要“未消费键先 close 再透传”。
            .delegate_unhandled(delegate_unhandled.unwrap_or(false))
        } else {
            ui::Popup::new(
                lid,
                ui::PluginPopup::new(id, width.zip(height))
                    .with_host_state(host_state)
                    .with_layer(lid)
                    .with_scope(scope)
                    .with_native(native)
                    .with_session_cache(editor),
            )
            .position(
                position.map(|(row, col)| helix_core::Position::new(row as usize, col as usize)),
            )
            .auto_close(false)
            .keep_pane_mode(keep_pane_mode)
            .delegate_unhandled(delegate_unhandled.unwrap_or(false))
            .ignore_escape_key(esc_blur)
        };
        compositor.replace_or_push(lid, popup);
        // **必须主动请求重绘**：推层本身不改编辑器/终端的任何状态，事件循环可能就此
        // 闲着等输入 ⇒ 浮层"已经存在但没画出来"（实测：`:arsenal` 按了没反应，
        // 直到窗口 resize 才出现）。
        helix_event::request_redraw();
    });

    Ok(())
}

/// `helix.close_popup(id)`:主动关闭一个 JS 弹层。
///
/// 顺序与 onKey 的 "close" 路径**完全一致**:先 `helix_js::close_popup`(触发
/// `onClose` 并从注册表移除;幂等),再由宿主按实例 id 找到并移除对应层
/// (弹层可能不在栈顶,所以不能 `pop()`)。
pub(crate) fn handle_close_popup(
    js: Option<&mut helix_js::host::JsHost>,
    ClosePopupReq { id }: ClosePopupReq,
) -> anyhow::Result<()> {
    if let Some(st) = js.as_deref().map(|h| h.state_rc().clone()) {
        let _ = helix_js::close_popup_in(&st, id);
    }
    job::dispatch_blocking(move |_editor, compositor, mut _js| {
        compositor.close_popup_by_id(id);
        helix_event::request_redraw();
    });
    Ok(())
}
