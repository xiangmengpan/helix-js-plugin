//! Phase 5: `helix.var.*` JS 入口。
//!
//! 变量只存在宿主侧 `VarStore` 里，不写回 Rust `Config`。
//! ref 作用域必须是仍然存活的 buffer/window/pane/content；对象关闭后按需 prune。

use boa_engine::object::builtins::JsArray;
use boa_engine::property::PropertyKey;
use boa_engine::{Context, JsObject, JsValue};
use serde_json::Value;

use crate::host::host_state;
use crate::objects::var::{VarKey, VarScope};
use crate::objects::{ObjectKey, ObjectKind, ObjectRef};
use crate::objects_api::{parse_ref, sync_registry};

fn json_result(value: Value, ctx: &mut Context, api: &str) -> boa_engine::JsResult<JsValue> {
    crate::layout_api::js_json_parse(
        serde_json::to_string(&value).expect("var json serialize"),
        ctx,
        api,
    )
}

fn parse_name(value: &JsValue, ctx: &mut Context, api: &str) -> boa_engine::JsResult<String> {
    let name: String = value
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: name must be a string")))?;
    if name.trim().is_empty() {
        return Err(crate::js_err(format!("{api}: name must not be empty")));
    }
    Ok(name)
}

fn parse_optional_ref(
    args: &[JsValue],
    index: usize,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Option<ObjectRef>> {
    match args.get(index) {
        Some(value) if !value.is_undefined() && !value.is_null() => {
            parse_ref(value, ctx, api).map(Some)
        }
        _ => Ok(None),
    }
}

fn scope_for(
    st: &crate::host::HostState,
    object: Option<&ObjectRef>,
    api: &str,
) -> boa_engine::JsResult<VarScope> {
    let Some(object) = object else {
        return Ok(VarScope::Global);
    };
    st.objects
        .borrow()
        .validate(object)
        .map_err(|e| crate::js_err(format!("{api}: {e}")))?;
    let id = match &object.key {
        ObjectKey::Num(id) => *id,
        ObjectKey::Str(_) => {
            return Err(crate::js_err(format!(
                "{api}: {} ref id must be numeric",
                object.kind.as_str()
            )))
        }
    };
    match object.kind {
        ObjectKind::Buffer => Ok(VarScope::Buffer(id)),
        ObjectKind::Window => Ok(VarScope::Window(id)),
        ObjectKind::Pane => Ok(VarScope::Pane(id)),
        ObjectKind::Content => Ok(VarScope::Content(id)),
        _ => Err(crate::js_err(format!(
            "{api}: var scope must be buffer/window/pane/content, got {}",
            object.kind.as_str()
        ))),
    }
}

fn ensure_json_value(
    value: &JsValue,
    ctx: &mut Context,
    api: &str,
    seen: &mut Vec<JsObject>,
) -> boa_engine::JsResult<()> {
    if value.is_callable() {
        return Err(crate::js_err(format!(
            "{api}: values must be JSON-serializable (functions are not allowed)"
        )));
    }
    let Some(object) = value.as_object() else {
        return Ok(());
    };
    if seen.iter().any(|seen| seen == &object) {
        return Err(crate::js_err(format!(
            "{api}: values must be JSON-serializable (cycles are not allowed)"
        )));
    }
    seen.push(object.clone());
    if object.is_array() {
        let array = JsArray::from_object(object.clone()).expect("is_array checked");
        let len = array.length(ctx)?;
        for index in 0..len {
            ensure_json_value(&array.get(index, ctx)?, ctx, api, seen)?;
        }
    } else {
        let keys = object.own_property_keys(ctx)?;
        for key in keys {
            if matches!(key, PropertyKey::String(_)) {
                ensure_json_value(&object.get(key, ctx)?, ctx, api, seen)?;
            }
        }
    }
    seen.pop();
    Ok(())
}

fn var_key(
    args: &[JsValue],
    ctx: &mut Context,
    api: &str,
    ref_index: usize,
) -> boa_engine::JsResult<VarKey> {
    let name = parse_name(args.first().unwrap_or(&JsValue::undefined()), ctx, api)?;
    let object = parse_optional_ref(args, ref_index, ctx, api)?;
    let scope = {
        let st = host_state(ctx);
        sync_registry(st);
        scope_for(st, object.as_ref(), api)?
    };
    Ok(VarKey::new(scope, name))
}

pub(crate) fn js_var_get(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.var.get";
    let key = var_key(args, ctx, api, 1)?;
    let value = {
        let st = host_state(ctx);
        st.vars.borrow().get(&key).cloned()
    };
    match value {
        Some(value) => {
            JsValue::from_json(&value, ctx).map_err(|e| crate::js_err(format!("{api}: {e}")))
        }
        None => Ok(JsValue::undefined()),
    }
}

pub(crate) fn js_var_set(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.var.set";
    let key = var_key(args, ctx, api, 2)?;
    let undefined = JsValue::undefined();
    let value = args.get(1).unwrap_or(&undefined);
    ensure_json_value(value, ctx, api, &mut Vec::new())?;
    let json = value
        .to_json(ctx)
        .map_err(|e| crate::js_err(format!("{api}: {e}")))?
        .unwrap_or(Value::Null);
    let owner = crate::permissions::current_owner(crate::host::host_state(ctx))
        .or_else(|| crate::permissions::current_declared(crate::host::host_state(ctx)));
    let object = {
        let st = host_state(ctx);
        st.vars.borrow_mut().set(key, json, owner)
    };
    json_result(object.to_json(), ctx, api)
}

pub(crate) fn js_var_unset(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.var.unset";
    let key = var_key(args, ctx, api, 1)?;
    let removed = {
        let st = host_state(ctx);
        st.vars.borrow_mut().unset(&key)
    };
    Ok(JsValue::from(removed))
}

pub(crate) fn js_var_list(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.var.list";
    let object = parse_optional_ref(args, 0, ctx, api)?;
    let values = {
        let st = host_state(ctx);
        sync_registry(st);
        let scope = scope_for(st, object.as_ref(), api)?;
        st.vars.borrow().list(Some(&scope))
    };
    json_result(Value::Array(values), ctx, api)
}

pub(crate) fn js_var_ref(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.var.ref";
    let key = var_key(args, ctx, api, 1)?;
    let object = {
        let st = host_state(ctx);
        st.vars.borrow().ref_for(&key)
    };
    match object {
        Some(object) => json_result(object.to_json(), ctx, api),
        None => Ok(JsValue::null()),
    }
}
