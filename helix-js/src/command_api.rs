//! `helix.command.*` 的 JS 入口。
//!
//! 原生命令元数据由 `helix-term` 在启动时注入一次，JS 命令仍在宿主 registry 里。
//! 本文件只做只读查询 + JS registry 的 define/override/run；原生命令执行留给 Phase 3b
//! 的 Application 级 runner（`apply_ui_requests` 拿不到 `Jobs`，不能在这里硬造 Context）。

use boa_engine::{Context, JsString, JsValue};
use serde_json::{json, Value};

use crate::host::host_state;
use crate::state::{with_command_docs, with_registry};

fn parse_name(
    value: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> Result<String, boa_engine::JsError> {
    value
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: name must be a string")))
}

fn validate_name(name: &str, api: &str) -> Result<(), boa_engine::JsError> {
    if name.is_empty() || name.chars().any(char::is_whitespace) {
        return Err(crate::js_err(format!(
            "{api}: invalid command name {name:?}"
        )));
    }
    Ok(())
}

fn native_commands(st: &crate::host::HostState) -> Vec<Value> {
    let raw = st.native_commands.borrow();
    serde_json::from_str::<Value>(&raw)
        .ok()
        .and_then(|value| value.get("commands").and_then(Value::as_array).cloned())
        .unwrap_or_default()
}

fn find_native(st: &crate::host::HostState, name: &str) -> Option<Value> {
    native_commands(st).into_iter().find(|command| {
        command.get("name").and_then(Value::as_str) == Some(name)
            || command
                .get("aliases")
                .and_then(Value::as_array)
                .is_some_and(|aliases| aliases.iter().any(|alias| alias.as_str() == Some(name)))
    })
}

fn native_names(st: &crate::host::HostState) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    for command in native_commands(st) {
        if let Some(name) = command.get("name").and_then(Value::as_str) {
            names.insert(name.to_string());
        }
        if let Some(aliases) = command.get("aliases").and_then(Value::as_array) {
            for alias in aliases {
                if let Some(alias) = alias.as_str() {
                    names.insert(alias.to_string());
                }
            }
        }
    }
    names
}

fn plugin_info(st: &crate::host::HostState, name: &str) -> Value {
    let doc = with_command_docs(st, |docs| docs.get(name).cloned());
    let owner = crate::permissions::command_owner(name);
    json!({
        "name": name,
        "kind": "plugin",
        "source": "plugin",
        "doc": doc,
        "aliases": [],
        "owner": owner,
    })
}

fn json_result(value: Value, ctx: &mut Context, api: &str) -> boa_engine::JsResult<JsValue> {
    crate::layout_api::js_json_parse(
        serde_json::to_string(&value).expect("command info serializes"),
        ctx,
        api,
    )
}

pub(crate) fn js_command_list(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let st = host_state(ctx);
    let mut commands = native_commands(st);
    let seen = native_names(st);

    let mut js_names = with_registry(st, |registry| registry.keys().cloned().collect::<Vec<_>>());
    js_names.sort();

    for name in js_names {
        if name.starts_with("__mapped_") || seen.contains(&name) {
            continue;
        }
        commands.push(plugin_info(st, &name));
    }

    json_result(Value::Array(commands), ctx, "helix.command.list")
}

pub(crate) fn js_command_get(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name = parse_name(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.command.get",
    )?;
    let st = host_state(ctx);

    let info = if !name.starts_with("__mapped_") {
        find_native(st, &name).or_else(|| {
            with_registry(st, |registry| registry.contains_key(&name))
                .then(|| plugin_info(st, &name))
        })
    } else {
        None
    };

    match info {
        Some(info) => json_result(info, ctx, "helix.command.get"),
        None => Ok(JsValue::null()),
    }
}

pub(crate) fn js_command_define(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name = parse_name(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.command.define",
    )?;
    validate_name(&name, "helix.command.define")?;

    {
        let st = host_state(ctx);
        if find_native(st, &name).is_some() {
            return Err(crate::js_err(format!(
                "helix.command.define: '{name}' is a native command; use helix.command.override only for plugin commands"
            )));
        }
        if with_registry(st, |registry| registry.contains_key(&name)) {
            return Err(crate::js_err(format!(
                "helix.command.define: '{name}' is already registered; use helix.command.override"
            )));
        }
    }

    let func = args.get(1).cloned().unwrap_or(JsValue::undefined());
    if func.as_callable().is_none() {
        return Err(crate::js_err(
            "helix.command.define: second argument must be a function",
        ));
    }

    let mut call_args = vec![JsValue::from(JsString::from(name.clone())), func];
    if let Some(doc) = args.get(2) {
        if !doc.is_null_or_undefined() {
            call_args.push(doc.clone());
        }
    }
    crate::commands::js_register_command(&JsValue::undefined(), &call_args, ctx)?;

    let info = plugin_info(host_state(ctx), &name);
    json_result(info, ctx, "helix.command.define")
}

pub(crate) fn js_command_override(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name = parse_name(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.command.override",
    )?;
    validate_name(&name, "helix.command.override")?;

    let new_doc = match args.get(2) {
        Some(doc) if !doc.is_null_or_undefined() => Some(doc.try_js_into::<String>(ctx)?),
        _ => None,
    };

    {
        let st = host_state(ctx);
        if find_native(st, &name).is_some() {
            return Err(crate::js_err(format!(
                "helix.command.override: '{name}' is a native command and cannot be overridden from JS"
            )));
        }
        if !with_registry(st, |registry| registry.contains_key(&name)) {
            return Err(crate::js_err(format!(
                "helix.command.override: '{name}' is not a registered plugin command"
            )));
        }
    }

    let func = args.get(1).cloned().unwrap_or(JsValue::undefined());
    if func.as_callable().is_none() {
        return Err(crate::js_err(
            "helix.command.override: second argument must be a function",
        ));
    }

    {
        let st = host_state(ctx);
        with_registry(st, |registry| registry.insert(name.clone(), func));
        if let Some(doc) = new_doc {
            with_command_docs(st, |docs| docs.insert(name.clone(), doc));
        }
    }

    let info = plugin_info(host_state(ctx), &name);
    json_result(info, ctx, "helix.command.override")
}

pub(crate) fn js_command_run(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name = parse_name(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.command.run",
    )?;
    let st = host_state(ctx);

    if find_native(st, &name).is_some() {
        return Err(crate::js_err(format!(
            "helix.command.run: native command '{name}' cannot be run through helix.command.run yet (Phase 3b)"
        )));
    }
    if !with_registry(st, |registry| registry.contains_key(&name)) {
        return Err(crate::js_err(format!(
            "helix.command.run: '{name}' is not a registered plugin command"
        )));
    }

    crate::commands::js_run_command(_this, args, ctx)
}
