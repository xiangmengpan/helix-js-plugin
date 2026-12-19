//! `helix.content.*`：内容提供者（ContentProvider）注册表。
//!
//! 核心只认 provider 声明的 `default_key`，不硬编码任何插件键位；
//! provider 的 `command` 指向已注册的 JS 命令，由 `C-p c` 菜单或默认键触发。
//! 真正的渲染/布局仍由 Rust 侧 `ui::content_menu` / `Compositor` 负责。

use boa_engine::{Context, JsString, JsValue};
use serde_json::{json, Value};

use crate::host::{host_state, HostState};
use crate::objects::{ObjectKey, ObjectKind};
use crate::types::{ContentOp, ContentOpReq, UiRequest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentProviderInfo {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub default_key: Option<char>,
    pub command: String,
    pub owner: Option<String>,
}

impl ContentProviderInfo {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "kind": self.kind,
            "default_key": self.default_key.map(|c| c.to_string()),
            "command": self.command,
            "owner": self.owner,
        })
    }
}

/// 核心 Pane 保留键：provider 不得占用。
pub const RESERVED_KEYS: &[char] = &[
    'h', 'j', 'k', 'l', 'H', 'J', 'K', 'L', 'n', 'd', 'v', 'D', 'R', 'T', 'b', 'x', 'X', 'f', 'z',
    'r', 'y', '=', 'a', 'w', 'e', 'i', 's', 'p', 'P', 'c',
];

fn json_result(value: Value, ctx: &mut Context, api: &str) -> boa_engine::JsResult<JsValue> {
    crate::layout_api::js_json_parse(
        serde_json::to_string(&value).expect("content provider info serializes"),
        ctx,
        api,
    )
}

fn opt_string(
    obj: &boa_engine::JsObject,
    key: &str,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Option<String>> {
    let value = obj.get(boa_engine::JsString::from(key), ctx)?;
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    let text: String = value
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: {key} must be a string")))?;
    Ok(Some(text))
}

fn required_string(
    obj: &boa_engine::JsObject,
    key: &str,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<String> {
    let text = opt_string(obj, key, ctx, api)?
        .ok_or_else(|| crate::js_err(format!("{api}: {key} is required")))?;
    if text.trim().is_empty() {
        return Err(crate::js_err(format!("{api}: {key} must not be empty")));
    }
    Ok(text)
}

/// Host-side provider registration (used by protocol runtimes to mirror
/// declarative providers into the main JS host).
pub fn register_provider_in(st: &HostState, info: ContentProviderInfo) -> Result<(), String> {
    if info.id.trim().is_empty() || info.title.trim().is_empty() || info.command.trim().is_empty() {
        return Err("content provider id/title/command must not be empty".to_string());
    }
    if !["terminal", "panel", "custom"].contains(&info.kind.as_str()) {
        return Err("content provider kind must be terminal/panel/custom".to_string());
    }
    if let Some(key) = info.default_key {
        if RESERVED_KEYS.contains(&key) {
            return Err(format!("default_key '{key}' is reserved by core Pane keys"));
        }
    }
    let mut providers = st.content_providers.borrow_mut();
    if providers.iter().any(|p| p.id == info.id) {
        return Err(format!("provider '{}' is already registered", info.id));
    }
    if let Some(key) = info.default_key {
        if let Some(existing) = providers.iter().find(|p| p.default_key == Some(key)) {
            return Err(format!(
                "default_key '{key}' already used by provider '{}'",
                existing.id
            ));
        }
    }
    providers.push(info);
    Ok(())
}

pub(crate) fn js_content_register_provider(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.content.register_provider";
    let obj = args
        .first()
        .and_then(JsValue::as_object)
        .ok_or_else(|| crate::js_err(format!("{api}: options object is required")))?;

    let id = required_string(&obj, "id", ctx, api)?;
    let title = required_string(&obj, "title", ctx, api)?;
    let command = required_string(&obj, "command", ctx, api)?;
    let kind = opt_string(&obj, "kind", ctx, api)?.unwrap_or_else(|| "panel".to_string());
    if !["terminal", "panel", "custom"].contains(&kind.as_str()) {
        return Err(crate::js_err(format!(
            "{api}: kind must be terminal/panel/custom"
        )));
    }
    let default_key = match opt_string(&obj, "default_key", ctx, api)? {
        Some(raw) => {
            let mut chars = raw.chars();
            let c = chars
                .next()
                .filter(|_| chars.next().is_none())
                .ok_or_else(|| {
                    crate::js_err(format!("{api}: default_key must be one character"))
                })?;
            if RESERVED_KEYS.contains(&c) {
                return Err(crate::js_err(format!(
                    "{api}: default_key '{c}' is reserved by core Pane keys"
                )));
            }
            Some(c)
        }
        None => None,
    };

    let owner = crate::permissions::current_owner(crate::host::host_state(ctx))
        .or_else(|| crate::permissions::current_declared(crate::host::host_state(ctx)));
    let st = host_state(ctx);
    let mut providers = st.content_providers.borrow_mut();
    if providers.iter().any(|p| p.id == id) {
        return Err(crate::js_err(format!(
            "{api}: provider '{id}' is already registered"
        )));
    }
    if let Some(key) = default_key {
        if let Some(existing) = providers.iter().find(|p| p.default_key == Some(key)) {
            return Err(crate::js_err(format!(
                "{api}: default_key '{key}' already used by provider '{}'",
                existing.id
            )));
        }
    }
    let info = ContentProviderInfo {
        id,
        title,
        kind,
        default_key,
        command,
        owner,
    };
    providers.push(info.clone());
    drop(providers);
    json_result(info.to_json(), ctx, api)
}

pub(crate) fn js_content_unregister_provider(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.content.unregister_provider";
    let id: String = args
        .first()
        .ok_or_else(|| crate::js_err(format!("{api}: id is required")))?
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: id must be a string")))?;
    let current = crate::permissions::current_owner(crate::host::host_state(ctx))
        .or_else(|| crate::permissions::current_declared(crate::host::host_state(ctx)));
    let st = host_state(ctx);
    let mut providers = st.content_providers.borrow_mut();
    let Some(pos) = providers.iter().position(|p| p.id == id) else {
        return Ok(JsValue::from(false));
    };
    if providers[pos].owner.is_some() && providers[pos].owner != current {
        return Err(crate::js_err(format!(
            "{api}: provider '{id}' belongs to another plugin"
        )));
    }
    providers.remove(pos);
    Ok(JsValue::from(true))
}

pub(crate) fn js_content_providers(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let st = host_state(ctx);
    let list: Vec<Value> = st
        .content_providers
        .borrow()
        .iter()
        .map(ContentProviderInfo::to_json)
        .collect();
    json_result(Value::Array(list), ctx, "helix.content.providers")
}

/// helix-term 读取：当前所有 provider。
pub fn providers(st: &HostState) -> Vec<ContentProviderInfo> {
    st.content_providers.borrow().clone()
}

/// helix-term 读取：`Pane` 模式下该字符对应的 provider。
pub fn provider_for_key(st: &HostState, key: char) -> Option<ContentProviderInfo> {
    st.content_providers
        .borrow()
        .iter()
        .find(|p| p.default_key == Some(key))
        .cloned()
}

/// 插件卸载时回收 provider，返回回收数量。
pub(crate) fn remove_owner(st: &HostState, owner: &str) -> usize {
    let mut providers = st.content_providers.borrow_mut();
    let before = providers.len();
    providers.retain(|p| p.owner.as_deref() != Some(owner));
    before - providers.len()
}

// ── Phase C：内容查询/切换/关闭 ───────────────────────────────────────

fn panes_snapshot(st: &HostState) -> Value {
    let raw = crate::state::panes_json_in(st);
    serde_json::from_str(&raw).unwrap_or_else(|_| json!({ "panes": [], "contents": [] }))
}

fn contents_snapshot(snapshot: &Value) -> Vec<Value> {
    snapshot
        .get("contents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn parse_content_id(value: &JsValue, ctx: &mut Context, api: &str) -> boa_engine::JsResult<u64> {
    if let Some(id) = value.as_number() {
        if id.is_finite() && id >= 0.0 && id.fract() == 0.0 {
            return Ok(id as u64);
        }
    }
    if let Some(obj) = value.as_object() {
        let id = obj.get(JsString::from("id"), ctx)?;
        if let Some(id) = id.as_number() {
            if id.is_finite() && id >= 0.0 && id.fract() == 0.0 {
                return Ok(id as u64);
            }
        }
    }
    Err(crate::js_err(format!(
        "{api}: content ref must be a number or {{ id }}"
    )))
}

fn find_content(contents: &[Value], id: u64) -> Option<&Value> {
    contents
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_u64) == Some(id))
}

fn content_public(entry: &Value) -> Value {
    let mut out = entry.clone();
    if let Some(obj) = out.as_object_mut() {
        obj.insert("alive".into(), Value::Bool(true));
    }
    out
}

fn find_pane(snapshot: &Value, pane: Option<u64>) -> Option<&Value> {
    let panes = snapshot.get("panes")?.as_array()?;
    match pane {
        Some(want) => panes
            .iter()
            .find(|entry| entry.get("id").and_then(Value::as_u64) == Some(want)),
        None => panes
            .iter()
            .find(|entry| entry.get("focused").and_then(Value::as_bool) == Some(true)),
    }
}

/// `helix.pane.content(paneId?)`：当前 pane 的内容摘要；无内容/无 pane → null。
pub(crate) fn js_pane_content(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.pane.content";
    let pane_id = match args.first() {
        Some(value) if !value.is_undefined() && !value.is_null() => {
            let id: f64 = value
                .try_js_into(ctx)
                .map_err(|_| crate::js_err(format!("{api}: pane id must be a number")))?;
            if !id.is_finite() || id < 0.0 || id.fract() != 0.0 {
                return Err(crate::js_err(format!("{api}: pane id must be a number")));
            }
            Some(id as u64)
        }
        _ => None,
    };
    let snapshot = panes_snapshot(host_state(ctx));
    let Some(pane) = find_pane(&snapshot, pane_id) else {
        return Ok(JsValue::null());
    };
    let Some(content_id) = pane.get("content_id").and_then(Value::as_u64) else {
        return Ok(JsValue::null());
    };
    let info = json!({
        "content_id": content_id,
        "content_kind": pane.get("content_kind").cloned().unwrap_or(Value::Null),
        "title": pane.get("title").cloned().unwrap_or(Value::Null),
        "caps": pane.get("caps").cloned().unwrap_or(Value::from(0)),
        "provider": pane.get("provider").cloned().unwrap_or(Value::Null),
        "owner": pane.get("provider").cloned().unwrap_or(Value::Null),
        "hidden": false,
    });
    json_result(info, ctx, api)
}

/// 内容绑定的 view → window 快照里的 buffer id → 统一 buffer 引用。
fn buffer_ref_for_content(st: &HostState, entry: &Value) -> Option<Value> {
    let view_id = entry.get("view_id").and_then(Value::as_u64)?;
    let windows_json = crate::state::windows_json_in(st);
    let windows = serde_json::from_str::<Value>(&windows_json).ok()?;
    let buffer_id = windows
        .get("windows")
        .and_then(Value::as_array)?
        .iter()
        .find(|window| window.get("id").and_then(Value::as_u64) == Some(view_id))?
        .get("buffer_id")
        .and_then(Value::as_u64)?;
    crate::objects_api::sync_registry(st);
    st.objects
        .borrow()
        .get(ObjectKind::Buffer, &ObjectKey::Num(buffer_id))
}

/// `helix.content.buffer(ref)`：内容若绑定文本视图，返回对应 buffer 的统一引用。
pub(crate) fn js_content_buffer(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.content.buffer";
    let id = parse_content_id(
        args.first()
            .ok_or_else(|| crate::js_err(format!("{api}: content ref is required")))?,
        ctx,
        api,
    )?;
    let snapshot = panes_snapshot(host_state(ctx));
    let contents = contents_snapshot(&snapshot);
    let Some(entry) = find_content(&contents, id) else {
        return Ok(JsValue::null());
    };
    let value = {
        let st = host_state(ctx);
        buffer_ref_for_content(st, entry)
    };
    match value {
        Some(value) => json_result(value, ctx, api),
        None => Ok(JsValue::null()),
    }
}

/// `helix.content.list(options?)`：默认列非 buffer/editor 内容（可见 + 隐藏）。
pub(crate) fn js_content_list(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.content.list";
    let mut include_buffers = false;
    if let Some(obj) = args.first().and_then(JsValue::as_object) {
        let flag = obj.get(JsString::from("includeBuffers"), ctx)?;
        if !flag.is_undefined() && !flag.is_null() {
            include_buffers = flag.try_js_into(ctx).unwrap_or(false);
        }
    }
    let snapshot = panes_snapshot(host_state(ctx));
    let list: Vec<Value> = contents_snapshot(&snapshot)
        .into_iter()
        .filter(|entry| {
            let kind = entry.get("kind").and_then(Value::as_str).unwrap_or("");
            include_buffers || (kind != "buffer" && kind != "editor")
        })
        .map(|entry| content_public(&entry))
        .collect();
    json_result(Value::Array(list), ctx, api)
}

/// `helix.content.get(ref)`：不存在 → null。
pub(crate) fn js_content_get(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.content.get";
    let id = parse_content_id(
        args.first()
            .ok_or_else(|| crate::js_err(format!("{api}: content ref is required")))?,
        ctx,
        api,
    )?;
    let snapshot = panes_snapshot(host_state(ctx));
    let contents = contents_snapshot(&snapshot);
    match find_content(&contents, id) {
        Some(entry) => json_result(content_public(entry), ctx, api),
        None => Ok(JsValue::null()),
    }
}

/// `helix.content.describe(ref)`：不存在/已销毁 → throw。
pub(crate) fn js_content_describe(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.content.describe";
    let id = parse_content_id(
        args.first()
            .ok_or_else(|| crate::js_err(format!("{api}: content ref is required")))?,
        ctx,
        api,
    )?;
    let snapshot = panes_snapshot(host_state(ctx));
    let contents = contents_snapshot(&snapshot);
    let entry = find_content(&contents, id).ok_or_else(|| {
        crate::js_err(format!(
            "{api}: content {id} does not exist (destroyed or never created)"
        ))
    })?;
    json_result(content_public(entry), ctx, api)
}

/// `helix.pane.set_content(paneId, contentRef)`：把隐藏内容挂到 pane。
pub(crate) fn js_pane_set_content(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.pane.set_content";
    let pane: f64 = args
        .first()
        .ok_or_else(|| crate::js_err(format!("{api}: pane id is required")))?
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: pane id must be a number")))?;
    if !pane.is_finite() || pane < 0.0 || pane.fract() != 0.0 {
        return Err(crate::js_err(format!("{api}: pane id must be a number")));
    }
    let content = parse_content_id(
        args.get(1)
            .ok_or_else(|| crate::js_err(format!("{api}: content ref is required")))?,
        ctx,
        api,
    )?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ContentOp(ContentOpReq {
            op: ContentOp::SetPaneContent {
                pane: pane as u64,
                content,
            },
        }),
    );
    Ok(JsValue::from(true))
}

/// `helix.content.close(ref)`：销毁内容；buffer/editor 由 term 侧拒绝。
pub(crate) fn js_content_close(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.content.close";
    let content = parse_content_id(
        args.first()
            .ok_or_else(|| crate::js_err(format!("{api}: content ref is required")))?,
        ctx,
        api,
    )?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ContentOp(ContentOpReq {
            op: ContentOp::CloseContent { content },
        }),
    );
    Ok(JsValue::from(true))
}
