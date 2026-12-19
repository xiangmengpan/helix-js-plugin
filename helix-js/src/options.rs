//! 运行时读取/修改 `editor` 段配置（后续 Phase B3）。
//!
//! * `helix.get_option(path)` —— 从宿主里的 `EditorConfig` JSON 快照同步读；
//! * `helix.set_option(path, value)` —— 入队，由 Application 在命令边界反序列化到
//!   `helix_view::editor::Config`（`deny_unknown_fields` 会拒绝拼错的键）。
//!
//! 路径用 kebab-case 的字段名，`soft-wrap.enable` 这种嵌套用 `.` 分隔。
//! 第一版只支持 `editor.*`（`theme` / `keys` 有各自的入口）。

use boa_engine::{Context, JsValue};
use serde_json::Value;

use crate::host::host_state;
use crate::types::SetOptionReq;

/// 去掉可选的 `editor.` 前缀，按 `.` 切段。
fn path_segments(path: &str) -> Vec<&str> {
    let path = path.strip_prefix("editor.").unwrap_or(path);
    path.split('.').filter(|s| !s.is_empty()).collect()
}

fn snapshot(st: &crate::host::HostState) -> Value {
    serde_json::from_str(&st.config_snapshot.borrow()).unwrap_or(Value::Null)
}

/// 依次下钻对象；失败返回 `None`。
fn walk<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = root;
    for seg in path_segments(path) {
        cur = cur.get(seg)?;
    }
    Some(cur)
}

fn parse_path(value: &JsValue, ctx: &mut Context, api: &str) -> boa_engine::JsResult<String> {
    let path: String = value
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: path must be a string")))?;
    if path.is_empty() {
        return Err(crate::js_err(format!("{api}: path must not be empty")));
    }
    Ok(path)
}

/// `helix.get_option(path)` → 值或 `null`（未知路径不抛错，便于探测）。
pub(crate) fn js_get_option(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let path = parse_path(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.get_option",
    )?;
    let mut with_source = false;
    if let Some(opts) = args.get(1).and_then(|v| v.as_object()) {
        if let Ok(flag) = opts
            .get(boa_engine::JsString::from("withSource"), ctx)
            .and_then(|v| v.try_js_into::<bool>(ctx))
        {
            with_source = flag;
        }
    }
    let st = host_state(ctx);
    let snap = snapshot(st);
    let Some(found) = walk(&snap, &path) else {
        return Ok(JsValue::null());
    };
    let value = if with_source {
        let normalized = format!("editor.{}", path_segments(&path).join("."));
        let source = if st.runtime_option_overrides.borrow().contains(&normalized) {
            "runtime".to_string()
        } else {
            let sources: Value =
                serde_json::from_str(&st.option_sources.borrow()).unwrap_or(Value::Null);
            sources
                .get(&normalized)
                .and_then(Value::as_str)
                .unwrap_or("defaults")
                .to_string()
        };
        serde_json::json!({"value": found, "source": source})
    } else {
        found.clone()
    };
    JsValue::from_json(&value, ctx).map_err(|e| crate::js_err(format!("helix.get_option: {e}")))
}

/// `helix.set_option(path, value)` —— 入队（命令边界应用）。
pub(crate) fn js_set_option(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let path = parse_path(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.set_option",
    )?;
    // 先转值（会可变借用 ctx），再取宿主（不可变借用）。
    let value = args.get(1).cloned().unwrap_or(JsValue::undefined());
    let json = value
        .to_json(ctx)
        .map_err(|e| {
            crate::js_err(format!(
                "helix.set_option: value must be JSON-serializable: {e}"
            ))
        })?
        .unwrap_or(Value::Null);
    let text = serde_json::to_string(&json)
        .map_err(|e| crate::js_err(format!("helix.set_option: {e}")))?;

    let st = host_state(ctx);

    // 按快照校验路径存在：拼错时立刻报错，而不是等到下一帧才在状态栏出现。
    let snap = snapshot(st);
    if walk(&snap, &path).is_none() {
        return Err(crate::js_err(format!(
            "helix.set_option: unknown option '{path}' (editor.* only)"
        )));
    }

    st.option_writes
        .borrow_mut()
        .push(SetOptionReq { path, value: text });
    Ok(JsValue::undefined())
}

/// 供 Application 用：把 `value_path` 处的值替换成 `new_value`，中间层必须已存在。
pub fn apply_json_path(root: &mut Value, path: &str, new_value: Value) -> Result<(), String> {
    let segments = path_segments(path);
    let (last, rest) = segments
        .split_last()
        .ok_or_else(|| "empty option path".to_string())?;
    let mut cur = root;
    for seg in rest {
        cur = cur
            .get_mut(*seg)
            .ok_or_else(|| format!("unknown option segment '{seg}'"))?;
    }
    let obj = cur
        .as_object_mut()
        .ok_or_else(|| "option parent is not an object".to_string())?;
    if !obj.contains_key(*last) {
        return Err(format!("unknown option '{path}'"));
    }
    obj.insert((*last).to_string(), new_value);
    Ok(())
}
