//! 原生命令的 advice / override。
//!
//! Emacs 的 `advice-add` 让插件能给任意函数加前后逻辑；这里给 `MappableCommand`
//! （static + typed 的唯一汇聚点）补最小的一层：
//!
//! * `before` / `after`：同步调用，按注册顺序（after 逆序）；
//! * `override`：替换原命令；回调可调 `runOriginal()` 把原命令**重新入队**，
//!   在当前 JS 栈退出后的命令边界执行（不做同步 around，避免 `&mut Context` 重入）。
//!
//! 所有回调按登记的插件属主记录，`:plugin-unload` 时一起回收。

use std::collections::HashMap;

use boa_engine::object::builtins::JsFunction;
use boa_engine::object::FunctionObjectBuilder;
use boa_engine::{Context, JsString, JsValue, NativeFunction};

use crate::host::HostState;
use crate::types::{CommandContext, NativeCommandKind, NativeCommandReq};

/// 一条 before/after 处理器。
pub(crate) struct AdviceHandler {
    pub id: u64,
    pub owner: Option<String>,
    /// before 回调；`None` = 该相位没传
    pub func: Option<JsValue>,
    /// after 回调；与 `func` 共用同一个 id
    pub after: Option<JsValue>,
}

/// 一个 override。
pub(crate) struct OverrideHandler {
    pub id: u64,
    pub owner: Option<String>,
    pub func: JsValue,
}

#[derive(Default)]
pub(crate) struct AdviceRegistry {
    next_id: u64,
    /// 命令名 → 处理器（保持注册顺序）
    handlers: HashMap<String, Vec<AdviceHandler>>,
    /// 命令名 → override（每命令一个）
    overrides: HashMap<String, OverrideHandler>,
}

impl AdviceRegistry {
    pub(crate) fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
}

/// 这个命令有没有任何 advice / override。
pub fn has_any(st: &HostState, name: &str) -> bool {
    let reg = st.advice.borrow();
    reg.handlers.get(name).is_some_and(|v| !v.is_empty()) || reg.overrides.contains_key(name)
}

/// 这个命令有没有 override。
pub fn has_override(st: &HostState, name: &str) -> bool {
    st.advice.borrow().overrides.contains_key(name)
}

/// 注册阶段：`before` / `after`（任选其一或都传）。
pub fn add_handler(
    st: &HostState,
    name: &str,
    owner: Option<String>,
    before: Option<JsValue>,
    after: Option<JsValue>,
) -> u64 {
    let mut reg = st.advice.borrow_mut();
    let id = reg.next_id();
    reg.handlers
        .entry(name.to_string())
        .or_default()
        .push(AdviceHandler {
            id,
            owner,
            // 两个相位共用一个 id；调用方按 id 删除整条
            func: before,
            after,
        });
    id
}

/// 注册 override（每命令只允许一个；重复调用报错）。
pub fn add_override(
    st: &HostState,
    name: &str,
    owner: Option<String>,
    func: JsValue,
) -> Result<u64, String> {
    let mut reg = st.advice.borrow_mut();
    if reg.overrides.contains_key(name) {
        return Err(format!(
            "helix.command.override_native: '{name}' already has an override (unadvise it first)"
        ));
    }
    let id = reg.next_id();
    reg.overrides
        .insert(name.to_string(), OverrideHandler { id, owner, func });
    Ok(id)
}

/// 删除一条 advice / override（按 id）。返回是否真的删了。
pub fn remove(st: &HostState, name: &str, id: u64) -> bool {
    let mut reg = st.advice.borrow_mut();
    let mut removed = false;
    if let Some(list) = reg.handlers.get_mut(name) {
        let before = list.len();
        list.retain(|h| h.id != id);
        removed |= list.len() != before;
        if list.is_empty() {
            reg.handlers.remove(name);
        }
    }
    if reg.overrides.get(name).is_some_and(|o| o.id == id) {
        reg.overrides.remove(name);
        removed = true;
    }
    removed
}

/// 按属主回收（`:plugin-unload`）。返回清掉的条数（before/after 记录 + override）。
pub fn drop_owner(st: &HostState, owner: &str) -> usize {
    let mut reg = st.advice.borrow_mut();
    let mut n = 0;
    reg.handlers.retain(|_, list| {
        let before = list.len();
        list.retain(|h| h.owner.as_deref() != Some(owner));
        n += before - list.len();
        !list.is_empty()
    });
    let before = reg.overrides.len();
    reg.overrides
        .retain(|_, o| o.owner.as_deref() != Some(owner));
    n += before - reg.overrides.len();
    n
}

/// `:js-advice` 的只读清单：`(命令名, 相位, 属主)`。
pub fn summary(st: &HostState) -> Vec<(String, String, Option<String>)> {
    let reg = st.advice.borrow();
    let mut out = Vec::new();
    for (name, list) in &reg.handlers {
        for h in list {
            if h.func.is_some() {
                out.push((name.clone(), "before".to_string(), h.owner.clone()));
            }
            if h.after.is_some() {
                out.push((name.clone(), "after".to_string(), h.owner.clone()));
            }
        }
    }
    for (name, o) in &reg.overrides {
        out.push((name.clone(), "override".to_string(), o.owner.clone()));
    }
    out.sort();
    out
}

fn report_error(st: &HostState, name: &str, phase: &str, msg: &str) {
    let text = format!("advice {phase} '{name}' failed: {msg}");
    crate::log::error_in(st, name, &text);
    crate::host::push_message_in(st, text);
}

fn call_with_ctx(
    func: &JsValue,
    ctx: &CommandContext,
    extra: &[JsValue],
    engine: &mut Context,
) -> Result<(), String> {
    let func = func
        .as_callable()
        .and_then(JsFunction::from_object)
        .ok_or_else(|| "registered advice is not a function".to_string())?;
    let arg = crate::commands::ctx_to_js(ctx, engine)
        .map_err(|e| format!("failed to build command context: {e}"))?;
    let mut args = Vec::with_capacity(1 + extra.len());
    args.push(arg);
    args.extend(extra.iter().cloned());
    func.call(&JsValue::undefined(), &args, engine)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// 调 before（按注册顺序）。
pub fn run_before(st: &HostState, name: &str, ctx: &CommandContext) {
    let handlers: Vec<(Option<String>, JsValue)> = {
        let reg = st.advice.borrow();
        reg.handlers
            .get(name)
            .map(|list| {
                list.iter()
                    .filter_map(|h| h.func.clone().map(|f| (h.owner.clone(), f)))
                    .collect()
            })
            .unwrap_or_default()
    };
    for (owner, func) in handlers {
        let prev = crate::permissions::set_current_owner(st, owner.as_deref());
        let res = crate::host::with_engine_in(st, |engine| call_with_ctx(&func, ctx, &[], engine));
        crate::permissions::restore_owner(st, prev);
        if let Err(e) = res {
            report_error(st, name, "before", &e);
        }
    }
}

/// 调 after（按注册**逆序**；第二参 `{ ok }`）。
pub fn run_after(st: &HostState, name: &str, ctx: &CommandContext, ok: bool) {
    let handlers: Vec<(Option<String>, JsValue)> = {
        let reg = st.advice.borrow();
        reg.handlers
            .get(name)
            .map(|list| {
                list.iter()
                    .rev()
                    .filter_map(|h| h.after.clone().map(|f| (h.owner.clone(), f)))
                    .collect()
            })
            .unwrap_or_default()
    };
    let flag = JsValue::from(ok);
    for (owner, func) in handlers {
        let prev = crate::permissions::set_current_owner(st, owner.as_deref());
        let res = crate::host::with_engine_in(st, |engine| {
            call_with_ctx(&func, ctx, std::slice::from_ref(&flag), engine)
        });
        crate::permissions::restore_owner(st, prev);
        if let Err(e) = res {
            report_error(st, name, "after", &e);
        }
    }
}

/// 调 override。`runOriginal` 是一个原生 JS 函数：它只把原命令以 `raw:true`
/// **入队**，由 Application 在当前 JS 栈退出后执行。
pub fn run_override(st: &HostState, name: &str, ctx: &CommandContext, args: Option<&str>) {
    let entry = {
        let reg = st.advice.borrow();
        reg.overrides
            .get(name)
            .map(|o| (o.owner.clone(), o.func.clone()))
    };
    let Some((owner, func)) = entry else { return };

    let prev = crate::permissions::set_current_owner(st, owner.as_deref());
    let res = crate::host::with_engine_in(st, |engine| {
        let run_original = NativeFunction::from_copy_closure_with_captures(
            |_this: &JsValue,
             _args: &[JsValue],
             (name, args): &(JsString, JsString),
             ctx: &mut Context| {
                let name = name.to_std_string_escaped();
                let args = args.to_std_string_escaped();
                crate::host::host_state(ctx)
                    .native_command_queue
                    .borrow_mut()
                    .push(NativeCommandReq {
                        name,
                        args: (!args.is_empty()).then_some(args),
                        kind: NativeCommandKind::Auto,
                        raw: true,
                    });
                Ok(JsValue::undefined())
            },
            (
                JsString::from(name.to_string()),
                JsString::from(args.unwrap_or("").to_string()),
            ),
        );
        let run_original = FunctionObjectBuilder::new(engine.realm(), run_original).build();
        call_with_ctx(&func, ctx, &[run_original.into()], engine)
    });
    crate::permissions::restore_owner(st, prev);
    if let Err(e) = res {
        report_error(st, name, "override", &e);
    }
}

// ── JS 入口 ────────────────────────────────────────────────────────────

fn parse_name(value: &JsValue, ctx: &mut Context, api: &str) -> boa_engine::JsResult<String> {
    value
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: name must be a string")))
}

/// `helix.command.advise(name, { before?, after? }) -> id`
pub(crate) fn js_command_advise(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name = parse_name(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.command.advise",
    )?;
    let Some(opts) = args.get(1).and_then(|v| v.as_object()) else {
        return Err(crate::js_err(
            "helix.command.advise: second argument must be { before?, after? }",
        ));
    };
    let before = opts.get(JsString::from("before"), ctx)?;
    let after = opts.get(JsString::from("after"), ctx)?;
    let before = (!before.is_undefined() && !before.is_null()).then_some(before);
    let after = (!after.is_undefined() && !after.is_null()).then_some(after);
    if before.is_none() && after.is_none() {
        return Err(crate::js_err(
            "helix.command.advise: provide at least one of before/after",
        ));
    }
    for f in [before.as_ref(), after.as_ref()].into_iter().flatten() {
        if f.as_callable().is_none() {
            return Err(crate::js_err(
                "helix.command.advise: before/after must be functions",
            ));
        }
    }
    let st = crate::host::host_state(ctx);
    let owner = crate::permissions::current_owner(crate::host::host_state(ctx));
    let id = add_handler(st, &name, owner, before, after);
    Ok(JsValue::from(id))
}

/// `helix.command.unadvise(name, id) -> boolean`
pub(crate) fn js_command_unadvise(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name = parse_name(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.command.unadvise",
    )?;
    let id = args
        .get(1)
        .and_then(|v| v.as_number())
        .ok_or_else(|| crate::js_err("helix.command.unadvise: id must be a number"))?;
    let st = crate::host::host_state(ctx);
    Ok(JsValue::from(remove(st, &name, id as u64)))
}

/// `helix.command.override_native(name, fn) -> id`
pub(crate) fn js_command_override_native(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name = parse_name(
        args.first().unwrap_or(&JsValue::undefined()),
        ctx,
        "helix.command.override_native",
    )?;
    let func = args.get(1).cloned().unwrap_or(JsValue::undefined());
    if func.as_callable().is_none() {
        return Err(crate::js_err(
            "helix.command.override_native: second argument must be a function",
        ));
    }
    let st = crate::host::host_state(ctx);
    let owner = crate::permissions::current_owner(crate::host::host_state(ctx));
    let id = add_override(st, &name, owner, func)
        .map_err(|e| crate::js_err(format!("helix.command.override_native: {e}")))?;
    Ok(JsValue::from(id))
}

/// `helix.command.advice_list() -> [{command, phase, owner}]`
pub(crate) fn js_command_advice_list(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let st = crate::host::host_state(ctx);
    let items: Vec<serde_json::Value> = summary(st)
        .into_iter()
        .map(|(command, phase, owner)| {
            serde_json::json!({ "command": command, "phase": phase, "owner": owner })
        })
        .collect();
    crate::layout_api::js_json_parse(
        serde_json::to_string(&items).expect("advice summary serializes"),
        ctx,
        "helix.command.advice_list",
    )
}
