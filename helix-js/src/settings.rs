//! Unified settings registry (`helix.settings()`).
//!
//! One read-only view over both `editor.*` options and plugin configs, each entry
//! carrying its schema/default/startup marker, effective value, and source.
//! The host caches editor values/sources/schemas and plugin schemas/values/sources;
//! this module only joins those caches, so config reload and runtime overrides stay
//! visible without a second resolution path.

use boa_engine::{Context, JsValue};
use serde_json::{Map, Value};

use crate::host::{host_state, HostState};

fn parse(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap_or(Value::Null)
}

fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn default_schema(value: &Value) -> Value {
    serde_json::json!({
        "type": json_type(value),
        "default": value,
        "startup": false,
    })
}

fn walk_leaves(value: &Value, path: &str, out: &mut Vec<(String, Value)>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, child) in map {
                let next = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                walk_leaves(child, &next, out);
            }
        }
        _ if !path.is_empty() => out.push((path.to_string(), value.clone())),
        _ => {}
    }
}

fn plugin_schema(field: &Map<String, Value>) -> Value {
    let ftype = field
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("string");
    let default = field.get("default").cloned().unwrap_or(Value::Null);
    let startup = field
        .get("startup")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut schema = Map::new();
    schema.insert("type".to_string(), Value::String(ftype.to_string()));
    schema.insert("default".to_string(), default);
    schema.insert("startup".to_string(), Value::Bool(startup));
    for key in ["options", "items", "doc"] {
        if let Some(value) = field.get(key) {
            schema.insert(key.to_string(), value.clone());
        }
    }
    Value::Object(schema)
}

pub(crate) fn registry_value(st: &HostState) -> Value {
    let mut entries: Vec<Value> = Vec::new();

    let editor = parse(&st.config_snapshot.borrow());
    let option_sources = parse(&st.option_sources.borrow());
    let option_schemas = parse(&st.option_schemas.borrow());
    let runtime_options = st.runtime_option_overrides.borrow().clone();

    let mut leaves = Vec::new();
    walk_leaves(&editor, "editor", &mut leaves);
    for (path, value) in leaves {
        let schema = option_schemas
            .get(&path)
            .cloned()
            .unwrap_or_else(|| default_schema(&value));
        let source = if runtime_options.contains(&path) {
            "runtime"
        } else {
            option_sources
                .get(&path)
                .and_then(Value::as_str)
                .unwrap_or("defaults")
        };
        let startup = schema
            .get("startup")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let key = path.strip_prefix("editor.").unwrap_or(&path).to_string();
        entries.push(serde_json::json!({
            "path": path,
            "kind": "editor",
            "scope": "editor",
            "key": key,
            "value": value,
            "source": source,
            "startup": startup,
            "schema": schema,
        }));
    }

    let configs = parse(&crate::state::configs(st));
    let config_sources = parse(&crate::state::config_sources(st));
    let runtime_plugins = crate::state::runtime_plugin_override_keys(st);
    for (name, schema_json) in crate::state::config_schemas(st) {
        let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(&schema_json) else {
            continue;
        };
        for (key, field) in fields {
            let Some(field_obj) = field.as_object() else {
                continue;
            };
            let schema = plugin_schema(field_obj);
            let default = schema.get("default").cloned().unwrap_or(Value::Null);
            let value = configs
                .get(&name)
                .and_then(|cfg| cfg.get(&key))
                .cloned()
                .unwrap_or_else(|| default.clone());
            let source = if runtime_plugins.contains(&(name.clone(), key.clone())) {
                "runtime"
            } else {
                config_sources
                    .get(&name)
                    .and_then(|sources| sources.get(&key))
                    .and_then(Value::as_str)
                    .unwrap_or("default")
            };
            let startup = schema
                .get("startup")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            entries.push(serde_json::json!({
                "path": format!("plugins.{name}.{key}"),
                "kind": "plugin",
                "scope": name,
                "key": key,
                "value": value,
                "source": source,
                "startup": startup,
                "schema": schema,
            }));
        }
    }

    entries.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    serde_json::json!({"version": 1, "settings": entries})
}

/// `helix.settings()` — unified registry array (`editor.*` + `plugins.*`).
pub(crate) fn js_settings(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let st = host_state(ctx);
    let registry = registry_value(st);
    let settings = registry
        .get("settings")
        .cloned()
        .unwrap_or_else(|| Value::Array(Vec::new()));
    JsValue::from_json(&settings, ctx).map_err(|e| crate::js_err(format!("helix.settings: {e}")))
}
