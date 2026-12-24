//! `helix.text.*` helpers (display width / truncate / pad) sharing the renderer width table.

use boa_engine::{Context, JsObject, JsString, JsValue};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

fn prop(obj: &JsObject, key: &str, ctx: &mut Context) -> Option<JsValue> {
    obj.get(JsString::from(key), ctx).ok()
}

fn as_string(v: &JsValue) -> Option<String> {
    v.as_string()
        .map(|s| s.to_std_string_escaped())
        .filter(|s| !s.is_empty())
}

fn opt_obj(args: &[JsValue], i: usize) -> Option<JsObject> {
    args.get(i).and_then(|v| v.as_object())
}

fn opt_str_prop(obj: &Option<JsObject>, key: &str, ctx: &mut Context) -> Option<String> {
    obj.as_ref()
        .and_then(|o| prop(o, key, ctx))
        .and_then(|v| as_string(&v))
}

/// 数字参数 → u16(负数/NaN 视作 0)
fn num(args: &[JsValue], i: usize) -> u16 {
    args.get(i)
        .and_then(|v| v.as_number())
        .map(|n| n.clamp(0.0, u16::MAX as f64) as u16)
        .unwrap_or(0)
}

fn first_string(args: &[JsValue]) -> String {
    args.first()
        .and_then(|v| v.as_string())
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default()
}

/// `helix.text.width(s)` —— 显示列宽(CJK/全角 = 2),与渲染器**同一张宽度表**
pub(crate) fn js_text_width(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    Ok(JsValue::from(first_string(args).width() as f64))
}

/// `helix.text.truncate(s, width)` —— 按显示宽度截断(不会切出半个宽字符)
pub(crate) fn js_text_truncate(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let s = first_string(args);
    let limit = num(args, 1) as usize;
    let mut out = String::new();
    let mut used = 0usize;
    for g in s.graphemes(true) {
        let gw = g.width();
        if used + gw > limit {
            break;
        }
        out.push_str(g);
        used += gw;
    }
    Ok(JsValue::from(JsString::from(out)))
}

/// `helix.text.pad(s, width, opts?)` —— `opts.align`: `left`(缺省) / `right` / `center`
pub(crate) fn js_text_pad(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let s = first_string(args);
    let width = num(args, 1) as usize;
    let align = opt_str_prop(&opt_obj(args, 2), "align", ctx).unwrap_or_else(|| "left".into());
    let used = s.width();
    if used >= width {
        return Ok(JsValue::from(JsString::from(s)));
    }
    let pad = width - used;
    let (left, right) = match align.as_str() {
        "right" => (pad, 0),
        "center" => (pad / 2, pad - pad / 2),
        _ => (0, pad),
    };
    Ok(JsValue::from(JsString::from(format!(
        "{}{}{}",
        " ".repeat(left),
        s,
        " ".repeat(right)
    ))))
}
