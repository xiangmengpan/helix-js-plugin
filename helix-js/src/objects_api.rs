//! `helix.objects.*` 的 JS 入口。
//!
//! 注册表本身在 `objects/mod.rs`；这里只做参数校验、快照对账和 JSON 返回。
//! 放在顶层文件是为了让能力检查脚本能按 `helix-js/src/*.rs` 扫描到实现函数。

use boa_engine::{Context, JsString, JsValue};
use serde_json::Value;

use crate::host::host_state;
use crate::objects::{ObjectKey, ObjectKind, ObjectRef};

fn sync_registry(st: &crate::host::HostState) {
    let epoch = st.snapshot_epoch.get();
    let mut registry = st.objects.borrow_mut();
    if registry.needs_reconcile(epoch) {
        let buffers = st.buffers.borrow().clone();
        let panes = st.panes.borrow().clone();
        registry.reconcile(epoch, &buffers, &panes);
    }
}

fn current_buffer_id(st: &crate::host::HostState) -> Option<u64> {
    let raw = st.buffers.borrow();
    serde_json::from_str::<Value>(&raw)
        .ok()?
        .get("current")?
        .as_u64()
}

fn parse_kind(
    value: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> Result<ObjectKind, boa_engine::JsError> {
    let name: String = value
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: kind must be a string")))?;
    ObjectKind::parse(&name)
        .ok_or_else(|| crate::js_err(format!("{api}: unknown object kind '{name}'")))
}

fn parse_key(value: &JsValue, api: &str) -> Result<ObjectKey, boa_engine::JsError> {
    if let Some(id) = value.as_number() {
        if !id.is_finite() || id < 0.0 || id.fract() != 0.0 {
            return Err(crate::js_err(format!(
                "{api}: id must be a non-negative integer or string"
            )));
        }
        return Ok(ObjectKey::Num(id as u64));
    }
    if let Some(id) = value.as_string() {
        return Ok(ObjectKey::Str(id.to_std_string_escaped()));
    }
    Err(crate::js_err(format!(
        "{api}: id must be a non-negative integer or string"
    )))
}

fn parse_ref(
    value: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> Result<ObjectRef, boa_engine::JsError> {
    let object = value
        .as_object()
        .ok_or_else(|| crate::js_err(format!("{api}: expected {{kind,id,gen}}")))?;
    let kind_value = object.get(JsString::from("kind"), ctx)?;
    let kind = parse_kind(&kind_value, ctx, api)?;
    let id_value = object.get(JsString::from("id"), ctx)?;
    let key = parse_key(&id_value, api)?;
    let gen_value = object.get(JsString::from("gen"), ctx)?;
    let generation = gen_value
        .as_number()
        .filter(|gen| gen.is_finite() && *gen >= 0.0 && gen.fract() == 0.0)
        .ok_or_else(|| crate::js_err(format!("{api}: gen must be a non-negative integer")))?
        as u64;
    Ok(ObjectRef {
        kind,
        key,
        generation,
    })
}

pub(crate) fn js_objects_kinds(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let kinds: Vec<&str> = ObjectKind::all()
        .into_iter()
        .map(ObjectKind::as_str)
        .collect();
    crate::layout_api::js_json_parse(
        serde_json::to_string(&kinds).expect("object kinds serialize"),
        ctx,
        "helix.objects.kinds",
    )
}

pub(crate) fn js_objects_list(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let kind = parse_kind(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.objects.list",
    )?;
    let st = host_state(ctx);
    sync_registry(st);
    let refs = st.objects.borrow().list(kind);
    crate::layout_api::js_json_parse(
        serde_json::to_string(&refs).expect("object list serialize"),
        ctx,
        "helix.objects.list",
    )
}

pub(crate) fn js_objects_get(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let kind = parse_kind(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.objects.get",
    )?;
    let key = parse_key(
        args.get(1).unwrap_or(&JsValue::undefined()),
        "helix.objects.get",
    )?;
    let st = host_state(ctx);
    sync_registry(st);
    let value = st.objects.borrow().get(kind, &key);
    match value {
        Some(value) => crate::layout_api::js_json_parse(
            serde_json::to_string(&value).expect("object ref serialize"),
            ctx,
            "helix.objects.get",
        ),
        None => Ok(JsValue::null()),
    }
}

pub(crate) fn js_objects_current(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let kind = parse_kind(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.objects.current",
    )?;
    let st = host_state(ctx);
    sync_registry(st);
    let value = st.objects.borrow().current(kind, current_buffer_id(st));
    match value {
        Some(value) => crate::layout_api::js_json_parse(
            serde_json::to_string(&value).expect("object ref serialize"),
            ctx,
            "helix.objects.current",
        ),
        None => Ok(JsValue::null()),
    }
}

pub(crate) fn js_objects_describe(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.objects.describe",
    )?;
    let st = host_state(ctx);
    sync_registry(st);
    let value = st
        .objects
        .borrow()
        .describe(&object)
        .map_err(crate::js_err)?;
    crate::layout_api::js_json_parse(
        serde_json::to_string(&value).expect("object describe serialize"),
        ctx,
        "helix.objects.describe",
    )
}

pub(crate) fn js_objects_alive(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.objects.alive",
    )?;
    let st = host_state(ctx);
    sync_registry(st);
    Ok(JsValue::from(st.objects.borrow().alive(&object)))
}

pub(crate) fn js_objects_relations(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.objects.relations",
    )?;
    let st = host_state(ctx);
    sync_registry(st);
    let value = st
        .objects
        .borrow()
        .relations(&object)
        .map_err(crate::js_err)?;
    crate::layout_api::js_json_parse(
        serde_json::to_string(&value).expect("object relations serialize"),
        ctx,
        "helix.objects.relations",
    )
}
