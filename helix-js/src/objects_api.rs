//! `helix.objects.*` 的 JS 入口。
//!
//! 注册表本身在 `objects/mod.rs`；这里只做参数校验、快照对账和 JSON 返回。
//! 放在顶层文件是为了让能力检查脚本能按 `helix-js/src/*.rs` 扫描到实现函数。

use boa_engine::object::builtins::{JsArray, JsPromise};
use boa_engine::{Context, JsString, JsValue};
use serde_json::Value;

use crate::host::host_state;
use crate::objects::{ObjectKey, ObjectKind, ObjectRef};
use crate::types::{BufferSelection, BufferTextReq, ObjectOp, ObjectOpReq, UiRequest};

pub(crate) fn sync_registry(st: &crate::host::HostState) {
    {
        let epoch = st.snapshot_epoch.get();
        let mut registry = st.objects.borrow_mut();
        if registry.needs_reconcile(epoch) {
            crate::state::note_snapshot_read(st, crate::state::SnapshotKind::Buffers);
            crate::state::note_snapshot_read(st, crate::state::SnapshotKind::Windows);
            crate::state::note_snapshot_read(st, crate::state::SnapshotKind::Panes);
            let buffers = st.buffers.borrow().clone();
            let windows = st.windows.borrow().clone();
            let panes = st.panes.borrow().clone();
            registry.reconcile(epoch, &buffers, &windows, &panes);
        }
    }
    st.vars.borrow_mut().prune(&st.objects.borrow());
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

pub(crate) fn parse_ref(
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
    let refs = if kind == ObjectKind::Var {
        st.vars.borrow().refs(None)
    } else {
        st.objects.borrow().list(kind)
    };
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
    let value = if kind == ObjectKind::Var {
        match &key {
            ObjectKey::Str(id) => st
                .vars
                .borrow()
                .find_by_id(id)
                .map(|object| object.to_json()),
            ObjectKey::Num(_) => None,
        }
    } else {
        st.objects.borrow().get(kind, &key)
    };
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
    let value = if kind == ObjectKind::Var {
        None
    } else {
        st.objects.borrow().current(kind, current_buffer_id(st))
    };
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
    let value = if object.kind == ObjectKind::Var {
        st.vars.borrow().describe(&object)
    } else {
        st.objects.borrow().describe(&object)
    }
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
    let alive = if object.kind == ObjectKind::Var {
        st.vars.borrow().alive(&object)
    } else {
        st.objects.borrow().alive(&object)
    };
    Ok(JsValue::from(alive))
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
    let value = if object.kind == ObjectKind::Var {
        st.vars.borrow().relations(&object)
    } else {
        st.objects.borrow().relations(&object)
    }
    .map_err(crate::js_err)?;
    crate::layout_api::js_json_parse(
        serde_json::to_string(&value).expect("object relations serialize"),
        ctx,
        "helix.objects.relations",
    )
}

/// 校验一个 buffer 引用，并返回它的数字 id。
fn buffer_ref_id(object: &ObjectRef, api: &str) -> Result<u64, boa_engine::JsError> {
    if object.kind != ObjectKind::Buffer {
        return Err(crate::js_err(format!(
            "{api}: expected a buffer reference, got '{}'",
            object.kind.as_str()
        )));
    }
    match &object.key {
        ObjectKey::Num(id) => Ok(*id),
        ObjectKey::Str(_) => Err(crate::js_err(format!("{api}: buffer id must be numeric"))),
    }
}

fn ensure_buffer_ref(
    st: &crate::host::HostState,
    object: &ObjectRef,
    api: &str,
) -> boa_engine::JsResult<()> {
    buffer_ref_id(object, api)?;
    sync_registry(st);
    st.objects
        .borrow()
        .validate(object)
        .map_err(|message| crate::js_err(format!("{api}: {message}")))
}

fn parse_index(value: &JsValue, _ctx: &mut Context, api: &str) -> boa_engine::JsResult<usize> {
    let number = value
        .as_number()
        .filter(|n| n.is_finite() && *n >= 0.0 && n.fract() == 0.0)
        .ok_or_else(|| crate::js_err(format!("{api}: row/col must be non-negative integers")))?;
    Ok(number as usize)
}

fn parse_sel_pos(
    value: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<(usize, usize)> {
    let object = value
        .as_object()
        .ok_or_else(|| crate::js_err(format!("{api}: position must be {{ row, col }}")))?;
    let row = object.get(JsString::from("row"), ctx)?;
    let col = object.get(JsString::from("col"), ctx)?;
    Ok((parse_index(&row, ctx, api)?, parse_index(&col, ctx, api)?))
}

fn parse_buffer_selection(
    value: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<BufferSelection> {
    let object = value.as_object().ok_or_else(|| {
        crate::js_err(format!(
            "{api}: selection must be {{ anchor:{{row,col}}, head:{{row,col}} }}"
        ))
    })?;
    let anchor = parse_sel_pos(&object.get(JsString::from("anchor"), ctx)?, ctx, api)?;
    let head = parse_sel_pos(&object.get(JsString::from("head"), ctx)?, ctx, api)?;
    Ok(BufferSelection { anchor, head })
}

fn parse_buffer_selections(
    value: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Vec<BufferSelection>> {
    if let Some(object) = value.as_object() {
        if object.is_array() {
            let array = JsArray::from_object(object.clone()).expect("is_array checked");
            let length = array.length(ctx)?;
            if length == 0 {
                return Err(crate::js_err(format!("{api}: empty selection array")));
            }
            let mut selections = Vec::with_capacity(length as usize);
            for index in 0..length {
                selections.push(parse_buffer_selection(&array.get(index, ctx)?, ctx, api)?);
            }
            return Ok(selections);
        }
    }
    Ok(vec![parse_buffer_selection(value, ctx, api)?])
}

pub(crate) fn js_buffer_ref(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let key = parse_key(
        args.first().unwrap_or(&JsValue::undefined()),
        "helix.buffer.ref",
    )?;
    let st = host_state(ctx);
    sync_registry(st);
    let value = st.objects.borrow().get(ObjectKind::Buffer, &key);
    match value {
        Some(value) => crate::layout_api::js_json_parse(
            serde_json::to_string(&value).expect("buffer ref serialize"),
            ctx,
            "helix.buffer.ref",
        ),
        None => Ok(JsValue::null()),
    }
}

pub(crate) fn js_buffer_current_ref(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let st = host_state(ctx);
    sync_registry(st);
    let value = st
        .objects
        .borrow()
        .current(ObjectKind::Buffer, current_buffer_id(st));
    match value {
        Some(value) => crate::layout_api::js_json_parse(
            serde_json::to_string(&value).expect("buffer ref serialize"),
            ctx,
            "helix.buffer.current_ref",
        ),
        None => Ok(JsValue::null()),
    }
}

pub(crate) fn js_buffer_describe(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.buffer.describe",
    )?;
    let st = host_state(ctx);
    ensure_buffer_ref(st, &object, "helix.buffer.describe")?;
    let value = st
        .objects
        .borrow()
        .describe(&object)
        .map_err(crate::js_err)?;
    crate::layout_api::js_json_parse(
        serde_json::to_string(&value).expect("buffer describe serialize"),
        ctx,
        "helix.buffer.describe",
    )
}

pub(crate) fn js_buffer_set_selection(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.buffer.set_selection",
    )?;
    let id = buffer_ref_id(&object, "helix.buffer.set_selection")?;
    let st = host_state(ctx);
    ensure_buffer_ref(st, &object, "helix.buffer.set_selection")?;
    let selections = parse_buffer_selections(
        args.get(1).unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.buffer.set_selection",
    )?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ObjectOp(ObjectOpReq {
            op: ObjectOp::BufferSetSelection { id, selections },
        }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_buffer_save(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.buffer.save",
    )?;
    let id = buffer_ref_id(&object, "helix.buffer.save")?;
    let st = host_state(ctx);
    ensure_buffer_ref(st, &object, "helix.buffer.save")?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ObjectOp(ObjectOpReq {
            op: ObjectOp::BufferSave { id },
        }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_buffer_set_readonly(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.buffer.set_readonly",
    )?;
    let id = buffer_ref_id(&object, "helix.buffer.set_readonly")?;
    let on: bool = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("helix.buffer.set_readonly: 'on' must be a boolean"))?;
    let st = host_state(ctx);
    ensure_buffer_ref(st, &object, "helix.buffer.set_readonly")?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ObjectOp(ObjectOpReq {
            op: ObjectOp::BufferSetReadonly { id, on },
        }),
    );
    Ok(JsValue::undefined())
}

type TextPos = (usize, usize);

fn parse_text_pos(
    value: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Option<(usize, usize)>> {
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    let object = value
        .as_object()
        .ok_or_else(|| crate::js_err(format!("{api}: position must be {{row,col}}")))?;
    let row: u64 = object
        .get(JsString::from("row"), ctx)?
        .try_js_into(ctx)
        .map_err(|_| {
            crate::js_err(format!(
                "{api}: position.row must be a non-negative integer"
            ))
        })?;
    let col: u64 = object
        .get(JsString::from("col"), ctx)?
        .try_js_into(ctx)
        .map_err(|_| {
            crate::js_err(format!(
                "{api}: position.col must be a non-negative integer"
            ))
        })?;
    Ok(Some((row as usize, col as usize)))
}

fn parse_text_range(
    value: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<(Option<TextPos>, Option<TextPos>)> {
    if value.is_undefined() || value.is_null() {
        return Ok((None, None));
    }
    let object = value
        .as_object()
        .ok_or_else(|| crate::js_err(format!("{api}: range must be {{start?,end?}}")))?;
    let start = parse_text_pos(&object.get(JsString::from("start"), ctx)?, ctx, api)?;
    let end = parse_text_pos(&object.get(JsString::from("end"), ctx)?, ctx, api)?;
    Ok((start, end))
}

/// `helix.buffer.text(ref, range?)`：异步返回 Rope 快照；不向 JS 暴露 Rope。
pub(crate) fn js_buffer_text(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.buffer.text";
    let object = parse_ref(args.first().unwrap_or(&JsValue::undefined()), ctx, api)?;
    let id = buffer_ref_id(&object, api)?;
    {
        let st = host_state(ctx);
        ensure_buffer_ref(st, &object, api)?;
    }
    let range_value = args.get(1).cloned().unwrap_or_else(JsValue::undefined);
    let (start, end) = parse_text_range(&range_value, ctx, api)?;

    let (promise, resolving) = JsPromise::new_pending(ctx);
    let promise_id = crate::state::next_async_id_in(crate::host::host_state(ctx));
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::async_promise(promise_id),
    );
    crate::state::with_async_promises(host_state(ctx), |m| {
        m.insert(promise_id, resolving);
    });
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::BufferText(BufferTextReq {
            id,
            start,
            end,
            promise: promise_id,
        }),
    );
    Ok(promise.into())
}

fn window_ref_id(object: &ObjectRef, api: &str) -> Result<u64, boa_engine::JsError> {
    if object.kind != ObjectKind::Window {
        return Err(crate::js_err(format!(
            "{api}: expected a window reference, got '{}'",
            object.kind.as_str()
        )));
    }
    match &object.key {
        ObjectKey::Num(id) => Ok(*id),
        ObjectKey::Str(_) => Err(crate::js_err(format!("{api}: window id must be numeric"))),
    }
}

fn ensure_window_ref(
    st: &crate::host::HostState,
    object: &ObjectRef,
    api: &str,
) -> boa_engine::JsResult<()> {
    window_ref_id(object, api)?;
    sync_registry(st);
    st.objects
        .borrow()
        .validate(object)
        .map_err(|message| crate::js_err(format!("{api}: {message}")))
}

fn parse_buffer_id_arg(value: &JsValue, ctx: &mut Context, api: &str) -> boa_engine::JsResult<u64> {
    if value.as_object().is_some() {
        let object = parse_ref(value, ctx, api)?;
        let id = buffer_ref_id(&object, api)?;
        let st = host_state(ctx);
        ensure_buffer_ref(st, &object, api)?;
        return Ok(id);
    }
    let key = parse_key(value, api)?;
    let ObjectKey::Num(id) = key else {
        return Err(crate::js_err(format!("{api}: buffer id must be numeric")));
    };
    let st = host_state(ctx);
    sync_registry(st);
    if st
        .objects
        .borrow()
        .get(ObjectKind::Buffer, &ObjectKey::Num(id))
        .is_none()
    {
        return Err(crate::js_err(format!("{api}: unknown buffer id {id}")));
    }
    Ok(id)
}

pub(crate) fn js_pane_ref(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let key = parse_key(
        args.first().unwrap_or(&JsValue::undefined()),
        "helix.pane.ref",
    )?;
    let st = host_state(ctx);
    sync_registry(st);
    let value = st.objects.borrow().get(ObjectKind::Pane, &key);
    match value {
        Some(value) => crate::layout_api::js_json_parse(
            serde_json::to_string(&value).expect("pane ref serialize"),
            ctx,
            "helix.pane.ref",
        ),
        None => Ok(JsValue::null()),
    }
}

pub(crate) fn js_pane_describe(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.pane.describe",
    )?;
    if object.kind != ObjectKind::Pane {
        return Err(crate::js_err(format!(
            "helix.pane.describe: expected a pane reference, got '{}'",
            object.kind.as_str()
        )));
    }
    let st = host_state(ctx);
    sync_registry(st);
    st.objects
        .borrow()
        .validate(&object)
        .map_err(|message| crate::js_err(format!("helix.pane.describe: {message}")))?;
    let value = st
        .objects
        .borrow()
        .describe(&object)
        .map_err(crate::js_err)?;
    crate::layout_api::js_json_parse(
        serde_json::to_string(&value).expect("pane describe serialize"),
        ctx,
        "helix.pane.describe",
    )
}

pub(crate) fn js_window_list(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let st = host_state(ctx);
    sync_registry(st);
    let refs = st.objects.borrow().list(ObjectKind::Window);
    crate::layout_api::js_json_parse(
        serde_json::to_string(&refs).expect("window list serialize"),
        ctx,
        "helix.window.list",
    )
}

pub(crate) fn js_window_current(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let st = host_state(ctx);
    sync_registry(st);
    let value = st
        .objects
        .borrow()
        .current(ObjectKind::Window, current_buffer_id(st));
    match value {
        Some(value) => crate::layout_api::js_json_parse(
            serde_json::to_string(&value).expect("window ref serialize"),
            ctx,
            "helix.window.current",
        ),
        None => Ok(JsValue::null()),
    }
}

pub(crate) fn js_window_ref(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let key = parse_key(
        args.first().unwrap_or(&JsValue::undefined()),
        "helix.window.ref",
    )?;
    let st = host_state(ctx);
    sync_registry(st);
    let value = st.objects.borrow().get(ObjectKind::Window, &key);
    match value {
        Some(value) => crate::layout_api::js_json_parse(
            serde_json::to_string(&value).expect("window ref serialize"),
            ctx,
            "helix.window.ref",
        ),
        None => Ok(JsValue::null()),
    }
}

pub(crate) fn js_window_get(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    js_window_ref(_this, args, ctx)
}

pub(crate) fn js_window_describe(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.window.describe",
    )?;
    let st = host_state(ctx);
    ensure_window_ref(st, &object, "helix.window.describe")?;
    let value = st
        .objects
        .borrow()
        .describe(&object)
        .map_err(crate::js_err)?;
    crate::layout_api::js_json_parse(
        serde_json::to_string(&value).expect("window describe serialize"),
        ctx,
        "helix.window.describe",
    )
}

pub(crate) fn js_window_focus(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.window.focus",
    )?;
    let id = window_ref_id(&object, "helix.window.focus")?;
    let st = host_state(ctx);
    ensure_window_ref(st, &object, "helix.window.focus")?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ObjectOp(ObjectOpReq {
            op: ObjectOp::WindowFocus { id },
        }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_window_set_buffer(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.window.set_buffer",
    )?;
    let id = window_ref_id(&object, "helix.window.set_buffer")?;
    let st = host_state(ctx);
    ensure_window_ref(st, &object, "helix.window.set_buffer")?;
    let buffer_id = parse_buffer_id_arg(
        args.get(1).unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.window.set_buffer",
    )?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ObjectOp(ObjectOpReq {
            op: ObjectOp::WindowSetBuffer { id, buffer_id },
        }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_window_selection(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.window.selection",
    )?;
    let st = host_state(ctx);
    ensure_window_ref(st, &object, "helix.window.selection")?;
    let value = st
        .objects
        .borrow()
        .describe(&object)
        .map_err(crate::js_err)?;
    match value.get("selection").cloned() {
        Some(selection) => crate::layout_api::js_json_parse(
            serde_json::to_string(&selection).expect("window selection serialize"),
            ctx,
            "helix.window.selection",
        ),
        None => Ok(JsValue::null()),
    }
}

pub(crate) fn js_window_set_selection(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let object = parse_ref(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.window.set_selection",
    )?;
    let id = window_ref_id(&object, "helix.window.set_selection")?;
    let st = host_state(ctx);
    ensure_window_ref(st, &object, "helix.window.set_selection")?;
    let selections = parse_buffer_selections(
        args.get(1).unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.window.set_selection",
    )?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ObjectOp(ObjectOpReq {
            op: ObjectOp::WindowSetSelection { id, selections },
        }),
    );
    Ok(JsValue::undefined())
}
