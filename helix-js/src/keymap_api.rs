//! `helix.keymap.*` 的核心 keymap 只读查询入口。
//!
//! 这里只读 `helix-term` 注入的展开快照；写绑定仍走 `helix.map` / `UiRequest::MapKey`。
//! `helix.keymap.scope/resolve/hints` 是面板单键 scope，另一套机制，保持不动。

use boa_engine::object::builtins::JsArray;
use boa_engine::{Context, JsValue};
use serde_json::{json, Value};

use crate::host::{host_state, HostState};

fn keymap_entries(st: &HostState) -> Vec<Value> {
    let raw = st.keymaps.borrow();
    serde_json::from_str::<Value>(&raw)
        .ok()
        .and_then(|value| value.get("entries").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

fn parse_optional_mode(
    args: &[JsValue],
    index: usize,
    ctx: &mut Context,
    api: &str,
) -> Result<Option<String>, boa_engine::JsError> {
    let Some(value) = args.get(index) else {
        return Ok(None);
    };
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    let mode: String = value
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: mode must be a string")))?;
    if !["normal", "select", "insert"].contains(&mode.as_str()) {
        return Err(crate::js_err(format!(
            "{api}: unknown mode '{mode}' (expected normal/select/insert)"
        )));
    }
    Ok(Some(mode))
}

/// 接受 `"g g"` / `"gg"` / `["g", "g"]`，统一成快照里的序列串。
fn parse_keys(
    value: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> Result<String, boa_engine::JsError> {
    if let Some(obj) = value.as_object() {
        if obj.is_array() {
            let arr = JsArray::from_object(obj.clone()).expect("is_array checked");
            let len = arr.length(ctx)?;
            let mut out = String::new();
            for i in 0..len {
                let part: String = arr.get(i, ctx)?.try_js_into(ctx).map_err(|_| {
                    crate::js_err(format!("{api}: keys array must contain strings"))
                })?;
                out.push_str(part.trim());
            }
            return Ok(out);
        }
    }
    let raw: String = value
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: keys must be a string or string array")))?;
    Ok(raw.chars().filter(|c| !c.is_whitespace()).collect())
}

fn json_result(value: Value, ctx: &mut Context, api: &str) -> boa_engine::JsResult<JsValue> {
    crate::layout_api::js_json_parse(
        serde_json::to_string(&value).expect("keymap info serializes"),
        ctx,
        api,
    )
}

pub(crate) fn js_keymap_list(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let mode = parse_optional_mode(args, 0, ctx, "helix.keymap.list")?;
    let st = host_state(ctx);
    let entries = keymap_entries(st)
        .into_iter()
        .filter(|entry| {
            mode.as_deref()
                .is_none_or(|mode| entry.get("mode").and_then(Value::as_str) == Some(mode))
        })
        .collect::<Vec<_>>();
    json_result(Value::Array(entries), ctx, "helix.keymap.list")
}

pub(crate) fn js_keymap_lookup(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let mode = parse_optional_mode(args, 0, ctx, "helix.keymap.lookup")?
        .ok_or_else(|| crate::js_err("helix.keymap.lookup: mode is required"))?;
    let keys = parse_keys(
        args.get(1).unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.keymap.lookup",
    )?;
    if keys.is_empty() {
        return Err(crate::js_err("helix.keymap.lookup: keys must not be empty"));
    }
    let st = host_state(ctx);
    let hit = keymap_entries(st).into_iter().find(|entry| {
        entry.get("mode").and_then(Value::as_str) == Some(mode.as_str())
            && entry.get("keys").and_then(Value::as_str) == Some(keys.as_str())
    });
    match hit {
        Some(entry) => json_result(entry, ctx, "helix.keymap.lookup"),
        None => Ok(JsValue::null()),
    }
}

pub(crate) fn js_keymap_layers(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let mode = parse_optional_mode(args, 0, ctx, "helix.keymap.layers")?;
    let st = host_state(ctx);
    let entries = keymap_entries(st);
    let modes = mode.map(|mode| vec![mode]).unwrap_or_else(|| {
        vec![
            "normal".to_string(),
            "select".to_string(),
            "insert".to_string(),
        ]
    });

    let mut layers = Vec::new();
    for mode in modes {
        let mut counts: std::collections::BTreeMap<Option<String>, usize> =
            std::collections::BTreeMap::new();
        counts.insert(None, 0);
        for entry in &entries {
            if entry.get("mode").and_then(Value::as_str) != Some(mode.as_str())
                || entry.get("kind").and_then(Value::as_str) == Some("node")
            {
                continue;
            }
            let owner = entry
                .get("owner")
                .and_then(Value::as_str)
                .map(str::to_string);
            *counts.entry(owner).or_default() += 1;
        }
        for (owner, count) in counts {
            let name = owner
                .as_deref()
                .map(|owner| format!("plugin:{owner}"))
                .unwrap_or_else(|| "base".to_string());
            layers.push(json!({
                "mode": mode,
                "name": name,
                "source": if owner.is_some() { "plugin" } else { "native" },
                "owner": owner,
                "entries": count,
            }));
        }
    }
    json_result(Value::Array(layers), ctx, "helix.keymap.layers")
}
