//! `helix.pane.set_buffer(pane, bufferRef)`：同一 `Document` 在多个 pane 显示。
//!
//! 这里**不共享** `ContentId`：每个 pane 仍持有自己的 `BufferLeaf` / `View`，
//! 只是多个 View 指向同一个 `Document`（Emacs 的“同 buffer 多窗口”语义）。
//! 与其它写 API 一样，本文件只做参数/引用校验并入队；View 注册与旧内容回收
//! 由 helix-term 主线程通过 [`UiRequest::SetPaneBuffer`] 应用。
//!
//! 放在顶层 `helix-js/src/*.rs` 是为了让能力检查脚本能扫描到实现函数。

use boa_engine::{Context, JsValue};

use crate::host::host_state;
use crate::objects::{ObjectKey, ObjectKind};
use crate::objects_api::{parse_ref, sync_registry};
use crate::types::{SetPaneBufferReq, UiRequest};

/// 解析并校验 buffer 引用，返回数字 id。
///
/// 校验走统一对象注册表（`gen` 过期 / 已关闭 / 类型不是 buffer 都会明确报错），
/// 不在 JS 侧直接暴露 `Document`。
fn buffer_ref_id(value: &JsValue, ctx: &mut Context, api: &str) -> boa_engine::JsResult<u64> {
    let object = parse_ref(value, ctx, api)?;
    if object.kind != ObjectKind::Buffer {
        return Err(crate::js_err(format!(
            "{api}: expected a buffer reference, got '{}'",
            object.kind.as_str()
        )));
    }
    let ObjectKey::Num(id) = &object.key else {
        return Err(crate::js_err(format!("{api}: buffer id must be numeric")));
    };
    let st = host_state(ctx);
    sync_registry(st);
    st.objects
        .borrow()
        .validate(&object)
        .map_err(|message| crate::js_err(format!("{api}: {message}")))?;
    Ok(*id)
}

/// `helix.pane.set_buffer(paneId, bufferRef)`：返回是否已入队。
///
/// pane 0 在这里直接拒绝；目标 pane 是否存在、是否为 rail/fixed/Editor 内容由
/// term 侧 `Compositor::set_pane_buffer` 以主线程真实布局为准再校验一次。
pub(crate) fn js_pane_set_buffer(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.pane.set_buffer";
    let pane: f64 = args
        .first()
        .ok_or_else(|| crate::js_err(format!("{api}: pane id is required")))?
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: pane id must be a number")))?;
    if !pane.is_finite() || pane < 0.0 || pane.fract() != 0.0 {
        return Err(crate::js_err(format!("{api}: pane id must be a number")));
    }
    if pane == 0.0 {
        return Err(crate::js_err(format!(
            "{api}: pane 0 is the main editor and cannot be replaced"
        )));
    }
    let buffer = buffer_ref_id(
        args.get(1)
            .ok_or_else(|| crate::js_err(format!("{api}: buffer ref is required")))?,
        ctx,
        api,
    )?;
    crate::state::UI_REQUESTS
        .get()
        .unwrap()
        .lock()
        .unwrap()
        .push(UiRequest::SetPaneBuffer(SetPaneBufferReq {
            pane: pane as u64,
            buffer,
        }));
    Ok(JsValue::from(true))
}
