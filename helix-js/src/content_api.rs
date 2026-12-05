//! `helix.content.*`：内容提供者（ContentProvider）注册表。
//!
//! 核心只认 provider 声明的 `default_key`，不硬编码任何插件键位；
//! provider 的 `command` 指向已注册的 JS 命令，由 `C-p c` 菜单或默认键触发。
//! 真正的渲染/布局仍由 Rust 侧 `ui::content_menu` / `Compositor` 负责。

use boa_engine::{Context, JsValue};
use serde_json::{json, Value};

use crate::host::{host_state, HostState};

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

    let owner = crate::permissions::current_owner().or_else(crate::permissions::current_declared);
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
    let current = crate::permissions::current_owner().or_else(crate::permissions::current_declared);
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
