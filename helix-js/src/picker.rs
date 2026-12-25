//! helix.picker：插件 picker 源表 + define/run（任务 2；term 侧驱动在任务 3）。
//! define 注册 {columns, items, ...} 到源表；run 取源调 items（同步数组或 Promise 续体），
//! 把候选行经 UiRequest::OpenPicker 交给 helix-term 渲染。

use crate::host::HostState;
use boa_engine::object::builtins::{JsArray, JsFunction};
use boa_engine::object::FunctionObjectBuilder;
use boa_engine::{Context, JsObject, JsString, JsValue, NativeFunction};

use crate::state::with_picker_sources;
use crate::types::{OpenPickerReq, UiRequest};

/// picker 候选行（纯数据，跨线程）：cells = 各列文本；payload = 原样数据（action/preview 用）
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct RowSpec {
    pub cells: Vec<String>,
    pub payload: Vec<String>,
}

/// helix.picker.define(name, { columns, items, preview?, action? })：注册源到源表
pub(crate) fn js_picker_define(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("picker.define: name must be a string"))?;
    let Some(config) = args.get(1).and_then(|v| v.as_object()) else {
        return Err(crate::js_err("picker.define: config must be an object"));
    };
    // 校验 columns：字符串数组
    let columns = config.get(JsString::from("columns"), context)?;
    let columns_obj = columns
        .as_object()
        .ok_or_else(|| crate::js_err("picker.define: columns must be an array"))?;
    let columns_arr = boa_engine::object::builtins::JsArray::from_object(columns_obj)
        .map_err(|_| crate::js_err("picker.define: columns must be an array"))?;
    let columns_len = columns_arr
        .length(context)
        .map_err(|_| crate::js_err("picker.define: columns must be an array"))?;
    if columns_len > MAX_PICKER_CELLS as u64 {
        return Err(crate::js_err(format!(
            "picker.define: columns length {columns_len} exceeds maximum {MAX_PICKER_CELLS}"
        )));
    }
    // 校验 items：可调用
    let items = config.get(JsString::from("items"), context)?;
    if !items.is_callable() {
        return Err(crate::js_err("picker.define: items must be a function"));
    }
    // S2:校验**可选** onKey —— 存在则必须是函数 ✓(absent/undefined 合法 ⇒ 零行为变化 ✓)
    // 契约见 picker_key_hook:返回 "handled" 才消费;抛错 = 未处理 ✓
    if let Ok(cb) = config.get(JsString::from("onKey"), context) {
        if !cb.is_undefined() && cb.as_callable().is_none() {
            return Err(crate::js_err("picker.define: onKey must be a function"));
        }
    }
    // 注册期绑定属主:items/onKey/action/preview 都是**这个源**注册的
    crate::permissions::bind_callback(
        crate::host::host_state(context),
        crate::permissions::CbKey::picker(&name),
    );
    with_picker_sources(crate::host::host_state(context), |m| {
        m.insert(name, config.into());
    });
    Ok(JsValue::undefined())
}

/// helix.picker.run(name)：取源 → 调 items（同步数组或 Promise）→ push UiRequest::OpenPicker
/// S1(简化):**不新建注册表** —— 源 config 本身已存在 `PICKER_SOURCES` 中 ✓
/// ⇒ `onKey` 随之存好,这里只做**查询** ✓
/// (并列再存一份 = 踩 R3「留两套实现」红线 ✗ ⇒ 故不这么做 ✓)
/// 显式宿主：该 picker 源是否注册了 onKey。
pub fn picker_has_on_key_in(st: &HostState, source: &str) -> bool {
    crate::state::with_engine_in(st, |engine| {
        let Some(config) = crate::state::with_picker_sources(st, |m| m.get(source).cloned()) else {
            return false;
        };
        let Some(obj) = config.as_object() else {
            return false;
        };
        obj.get(JsString::from("onKey"), engine)
            .map(|v| v.is_callable())
            .unwrap_or(false)
    })
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn picker_has_on_key(source: &str) -> bool {
    if !crate::host::engine_exists() {
        return false;
    }
    crate::host::with_host_ref(|h| picker_has_on_key_in(h.state(), source))
}

/// S3:核心把**核心不认识的键**交给插件的钩子(派发点在 `handle_event` 的 `_ =>` 臂 ✓)。
///
/// 契约:
///   - 仅当插件**返回字符串 `"handled"`** 才返回 true(消费该键)✓
///   - 无该源 / 无 onKey / 抛错 / 返回其它 ⇒ **false = 未处理** ✓(不静默改状态、不上抛 ✓)
///   - 只在**事件回调**里被调用 ⇒ **不在每帧路径** ✓(无 3.2 ms 那类代价 ✓)
///
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn picker_key_hook(
    source: &str,
    key: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    query: &str,
    selected: i64,
) -> bool {
    crate::host::with_host_ref_or_init(|h| {
        picker_key_hook_in(h.state(), source, key, ctrl, alt, shift, query, selected)
    })
}

/// 显式会话版本：picker `onKey` 钩子。
#[allow(clippy::too_many_arguments)]
pub fn picker_key_hook_in(
    st: &HostState,
    source: &str,
    key: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    query: &str,
    selected: i64,
) -> bool {
    crate::state::with_engine_in(st, |engine| {
        let Some(config) = crate::state::with_picker_sources(st, |m| m.get(source).cloned()) else {
            return false;
        };
        let Some(obj) = config.as_object() else {
            return false;
        };
        let Ok(cb) = obj.get(JsString::from("onKey"), engine) else {
            return false;
        };
        let Some(func) = cb
            .as_callable()
            .and_then(boa_engine::object::builtins::JsFunction::from_object)
        else {
            return false;
        };
        // 只暴露**事实**(只读 ✓):不给"阻止关闭"之类的口子 ⇒ 不变量留核心 ✓
        use boa_engine::object::ObjectInitializer;
        use boa_engine::property::Attribute;
        let facts = ObjectInitializer::new(engine)
            .property(JsString::from("key"), JsString::from(key), Attribute::all())
            .property(JsString::from("ctrl"), ctrl, Attribute::all())
            .property(JsString::from("alt"), alt, Attribute::all())
            .property(JsString::from("shift"), shift, Attribute::all())
            .property(
                JsString::from("query"),
                JsString::from(query),
                Attribute::all(),
            )
            .property(JsString::from("selected"), selected, Attribute::all())
            .build();
        let cb_key = crate::permissions::CbKey::picker(source);
        match crate::permissions::with_callback_owner(st, &cb_key, || {
            func.call(&JsValue::undefined(), &[JsValue::from(facts)], engine)
        }) {
            Ok(v) => v.strict_equals(&JsValue::from(JsString::from("handled"))),
            Err(_) => false, // 抛错 = 未处理 ✓
        }
    })
}

pub(crate) fn js_picker_run(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("picker.run: name must be a string"))?;
    let config =
        with_picker_sources(crate::host::host_state(context), |m| m.get(&name).cloned())
            .ok_or_else(|| crate::js_err(format!("picker.run: source '{name}' not defined")))?;
    let config_obj = config.as_object().unwrap().clone();
    // 列名随请求下发（define 已校验 columns 是数组）：term 侧建表头 + 行宽校验用
    let columns = read_cells(
        &config_obj
            .get(JsString::from("columns"), context)?
            .as_object()
            .ok_or_else(|| crate::js_err("picker.run: source has no columns array"))?,
        context,
    )?;
    let items_fn = config_obj.get(JsString::from("items"), context)?;
    let items_fn = items_fn
        .as_callable()
        .and_then(JsFunction::from_object)
        .ok_or_else(|| crate::js_err("picker.run: source has no callable items"))?;
    // 属主 = 该源的注册者(items 里可能起进程/读文件)
    let host_state = crate::host::host_state_rc(context);
    let result = crate::permissions::with_callback_owner(
        host_state.as_ref(),
        &crate::permissions::CbKey::picker(&name),
        || items_fn.call(&JsValue::undefined(), &[], context),
    )?;
    // 同步数组 → 立即 push；Promise → .then 续体里 push
    push_open_picker(&name, columns, result, context)?;
    Ok(JsValue::undefined())
}

/// 把一条消息推入指定宿主的消息队列（term 侧 drain 后 set_status）。
fn push_message_in(st: &HostState, msg: String) {
    crate::log::error_in(st, "picker", &msg);
    crate::host::push_message_in(st, msg);
}

/// 字符串切片 → JS 数组（action/preview 的 payload 传参）
fn js_array_from_strings(items: &[String], ctx: &mut Context) -> JsValue {
    let arr = JsArray::new(ctx).expect("JsArray::new");
    for s in items {
        let _ = arr.push(JsValue::from(JsString::from(s.as_str())), ctx);
    }
    JsValue::from(arr)
}

/// Enter：调 JS action(payload 数组)；源未定义/action 未定义/抛错 → 忽略（不崩）
/// 显式宿主：Enter 调 JS action(payload 数组)。
pub fn invoke_action_in(st: &HostState, source: &str, payload: &[String]) {
    crate::state::with_engine_in(st, |engine| {
        let Some(config) = crate::state::with_picker_sources(st, |m| m.get(source).cloned()) else {
            return;
        };
        let Some(config) = config.as_object() else {
            return;
        };
        let Ok(action) = config.get(JsString::from("action"), engine) else {
            return;
        };
        if !action.is_callable() {
            return;
        }
        let Some(func) = action.as_callable().and_then(JsFunction::from_object) else {
            return;
        };
        let arr = js_array_from_strings(payload, engine);
        let _ = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::picker(source),
            || func.call(&JsValue::undefined(), &[arr], engine),
        );
    });
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn invoke_action(source: &str, payload: &[String]) {
    crate::host::with_host_ref_or_init(|h| invoke_action_in(h.state(), source, payload));
}

/// 选中：调 JS preview(payload) → {path, line}；源未定义/preview 未定义/返回 null/缺 path/抛错 → None（无预览）
pub fn invoke_preview(st: &HostState, source: &str, payload: &[String]) -> Option<(String, usize)> {
    crate::state::with_engine_in(st, |engine| {
        let config = crate::state::with_picker_sources(st, |m| m.get(source).cloned())?;
        let config = config.as_object()?;
        let preview = config.get(JsString::from("preview"), engine).ok()?;
        if !preview.is_callable() {
            return None;
        }
        let func = preview.as_callable().and_then(JsFunction::from_object)?;
        let arr = js_array_from_strings(payload, engine);
        let value = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::picker(source),
            || func.call(&JsValue::undefined(), &[arr], engine),
        )
        .ok()?;
        if value.is_null_or_undefined() {
            return None;
        }
        let obj = value.as_object()?;
        let path: String = obj
            .get(JsString::from("path"), engine)
            .ok()?
            .try_js_into(engine)
            .ok()?;
        let line = obj
            .get(JsString::from("line"), engine)
            .ok()
            .and_then(|v| v.as_number())
            .map(|n| n as usize)
            .unwrap_or(0);
        Some((path, line))
    })
}

/// 行宽校验：每行 cells.len() 必须等于列数；不匹配 → push_message 报错并返回 false（不打开 picker）
fn validate_row_width(st: &HostState, source: &str, columns: &[String], rows: &[RowSpec]) -> bool {
    for row in rows {
        if row.cells.len() != columns.len() {
            push_message_in(
                st,
                format!(
                    "picker.run('{source}'): 行宽 {} 与列数 {} 不匹配(cells={:?})",
                    row.cells.len(),
                    columns.len(),
                    row.cells
                ),
            );
            return false;
        }
    }
    true
}

/// 把 items 结果（同步数组或 Promise）转成 OpenPicker 请求 push 出去
fn push_open_picker(
    name: &str,
    columns: Vec<String>,
    items_result: JsValue,
    context: &mut Context,
) -> boa_engine::JsResult<()> {
    if let Some(promise) = items_result.as_promise() {
        // async items：注册 .then 续体，resolve 后 push（含行数据）；
        // reject / 行解析失败 / 行宽不匹配 → push_message 反馈到状态栏（不静默，任务 2 审查 I1）
        let name = JsString::from(name);
        let resolve = NativeFunction::from_copy_closure_with_captures(
            |_, args, (name, columns): &(JsString, Vec<String>), ctx| {
                let st = crate::host::host_state_rc(ctx);
                let name = name.to_std_string_escaped();
                let value = args.first().cloned().unwrap_or_default();
                match parse_rows(value, ctx) {
                    Ok(rows) if validate_row_width(st.as_ref(), &name, columns, &rows) => {
                        crate::state::push_ui_request_in(
                            st.as_ref(),
                            UiRequest::OpenPicker(OpenPickerReq {
                                source: name,
                                columns: columns.clone(),
                                rows,
                            }),
                        );
                        Ok(JsValue::undefined())
                    }
                    Ok(_) => Ok(JsValue::undefined()),
                    Err(e) => {
                        push_message_in(st.as_ref(), format!("picker.run('{name}'): {e}"));
                        Ok(JsValue::undefined())
                    }
                }
            },
            (name.clone(), columns.clone()),
        );
        let reject = NativeFunction::from_copy_closure_with_captures(
            |_, args, name: &JsString, ctx| {
                let st = crate::host::host_state_rc(ctx);
                let name = name.to_std_string_escaped();
                let err = args
                    .first()
                    .map(|v| v.to_string(ctx).map(|s| s.to_std_string_escaped()))
                    .transpose()
                    .ok()
                    .flatten()
                    .unwrap_or_else(|| "unknown error".to_string());
                push_message_in(st.as_ref(), format!("picker.run('{name}') rejected: {err}"));
                Ok(JsValue::undefined())
            },
            name,
        );
        let f = FunctionObjectBuilder::new(context.realm(), resolve).build();
        let g = FunctionObjectBuilder::new(context.realm(), reject).build();
        promise.then(Some(f), Some(g), context)?;
        Ok(())
    } else {
        let rows = parse_rows(items_result, context)?;
        let st = crate::host::host_state(context);
        if validate_row_width(st, name, &columns, &rows) {
            crate::state::push_ui_request_in(
                st,
                UiRequest::OpenPicker(OpenPickerReq {
                    source: name.to_string(),
                    columns,
                    rows,
                }),
            );
        }
        Ok(())
    }
}

/// items 行 → `Vec<RowSpec>`；行 = 数组 `[c1,c2]` 或对象 {cells, payload}
fn parse_rows(value: JsValue, context: &mut Context) -> boa_engine::JsResult<Vec<RowSpec>> {
    let rows_arr = value
        .as_object()
        .filter(|o| o.is_array())
        .ok_or_else(|| crate::js_err("picker: items must return an array of rows"))?;
    let length = rows_arr
        .get(JsString::from("length"), context)?
        .as_number()
        .unwrap_or(0.0) as usize;
    let mut rows = Vec::with_capacity(length);
    for i in 0..length {
        let row = rows_arr.get(i, context)?;
        rows.push(parse_row(row, context)?);
    }
    Ok(rows)
}

fn parse_row(value: JsValue, context: &mut Context) -> boa_engine::JsResult<RowSpec> {
    let err = |msg: &str| crate::js_err(format!("picker: {msg}"));
    let Some(obj) = value.as_object() else {
        return Err(err("each row must be an array or object"));
    };
    if obj.is_array() {
        // 数组行：cells = payload = 数组元素字符串
        let cells = read_cells(&obj, context)?;
        return Ok(RowSpec {
            payload: cells.clone(),
            cells,
        });
    }
    // 对象行 {cells:[..], payload?:[..]}；payload 缺省 = cells
    let cells_obj = obj
        .get(JsString::from("cells"), context)?
        .as_object()
        .ok_or_else(|| err("row.cells must be an array"))?;
    let cells = read_cells(&cells_obj, context)?;
    let payload = match obj.get(JsString::from("payload"), context)? {
        v if v.is_undefined() => cells.clone(),
        v => read_cells(
            &v.as_object()
                .ok_or_else(|| err("row.payload must be an array"))?,
            context,
        )?,
    };
    Ok(RowSpec { cells, payload })
}

/// Upper bound for JS-controlled arrays converted into Rust vectors.
const MAX_PICKER_CELLS: usize = 65_536;

/// 读 JS 数组元素为字符串（数字/布尔经 to_string 归一）
fn read_cells(arr: &JsObject, context: &mut Context) -> boa_engine::JsResult<Vec<String>> {
    let length = arr
        .get(JsString::from("length"), context)?
        .as_number()
        .unwrap_or(0.0) as usize;
    if length > MAX_PICKER_CELLS {
        return Err(crate::js_err(format!(
            "array length {length} exceeds maximum {MAX_PICKER_CELLS}"
        )));
    }
    let mut out = Vec::with_capacity(length);
    for i in 0..length {
        let v = arr.get(i, context)?;
        out.push(v.to_string(context)?.to_std_string_escaped());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{load_script, pump_jobs, take_messages, take_ui_requests};
    use std::sync::Mutex;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn picker_source_exists(name: &str) -> bool {
        crate::state::with_picker_sources_current(|m| m.contains_key(name))
    }

    #[test]
    fn picker_define_and_validate() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        // 非法：columns 非数组 / items 非函数 → 报错
        assert!(
            load_script(r#"helix.picker.define("x", { columns: "nope", items: () => [] });"#)
                .is_err()
        );
        assert!(
            load_script(r#"helix.picker.define("x", { columns: ["a"], items: 42 });"#).is_err()
        );
        // 合法注册后可读
        load_script(
            r#"helix.picker.define("f", { columns: ["name", "path"], items: () => [["a.rs", "src/a.rs"]] });"#,
        )
        .unwrap();
        assert!(picker_source_exists("f"));
    }

    #[test]
    fn picker_run_unknown_source_errors() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        assert!(load_script(r#"helix.picker.run("nope");"#).is_err());
    }

    #[test]
    fn picker_run_pushes_open_picker_sync_rows() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        load_script(
            r#"helix.picker.define("f", { columns: ["name"], items: () => [["a.rs"], { cells: ["b.rs"], payload: ["b.rs", "extra"] }] });"#,
        )
        .unwrap();
        load_script(r#"helix.picker.run("f");"#).unwrap();
        let reqs = take_ui_requests();
        let rows = match &reqs[0] {
            UiRequest::OpenPicker(OpenPickerReq {
                source,
                columns,
                rows,
            }) => {
                assert_eq!(source, "f");
                // 列名下随请求（表头用真实列名）
                assert_eq!(columns, &vec!["name".to_string()]);
                rows
            }
            other => panic!("expected OpenPicker, got {other:?}"),
        };
        assert_eq!(rows.len(), 2);
        // 数组行：cells = payload = 数组元素字符串
        assert_eq!(rows[0].cells, vec!["a.rs"]);
        assert_eq!(rows[0].payload, vec!["a.rs"]);
        // 对象行：cells/payload 分离
        assert_eq!(rows[1].cells, vec!["b.rs"]);
        assert_eq!(rows[1].payload, vec!["b.rs", "extra"]);
    }

    #[test]
    fn picker_run_async_items_pushes_after_pump() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        load_script(
            r#"helix.picker.define("f", { columns: ["name", "path"], items: async () => [["a.rs", "src/a.rs"]] });"#,
        )
        .unwrap();
        load_script(r#"helix.picker.run("f");"#).unwrap();
        // Promise 未兑现前不 push；pump_jobs 执行 .then 续体后 push
        assert!(take_ui_requests().is_empty());
        pump_jobs().unwrap();
        let reqs = take_ui_requests();
        match &reqs[0] {
            UiRequest::OpenPicker(OpenPickerReq {
                source,
                columns,
                rows,
            }) => {
                assert_eq!(source, "f");
                assert_eq!(columns, &vec!["name".to_string(), "path".to_string()]);
                assert_eq!(rows[0].cells, vec!["a.rs", "src/a.rs"]);
            }
            other => panic!("expected OpenPicker, got {other:?}"),
        }
    }

    #[test]
    fn picker_run_empty_rows_still_opens() {
        // 空 rows（如 grep 无匹配）→ 仍 push OpenPicker（columns 非空,term 侧建空列表展示）
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        load_script(r#"helix.picker.define("f", { columns: ["name"], items: () => [] });"#)
            .unwrap();
        load_script(r#"helix.picker.run("f");"#).unwrap();
        let reqs = take_ui_requests();
        match &reqs[0] {
            UiRequest::OpenPicker(OpenPickerReq {
                source,
                columns,
                rows,
            }) => {
                assert_eq!(source, "f");
                assert_eq!(columns, &vec!["name".to_string()]);
                assert!(rows.is_empty());
            }
            other => panic!("expected OpenPicker, got {other:?}"),
        }
    }

    #[test]
    fn picker_run_width_mismatch_reports_and_skips() {
        // 行宽与列数不匹配 → push_message 报错,不 push OpenPicker（同步路径）
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        load_script(
            r#"helix.picker.define("f", { columns: ["name"], items: () => [["a.rs", "extra"]] });"#,
        )
        .unwrap();
        load_script(r#"helix.picker.run("f");"#).unwrap();
        assert!(take_ui_requests().is_empty());
        let msgs = take_messages();
        assert!(
            msgs.iter().any(|m| m.contains("不匹配")),
            "expected width mismatch feedback, got {msgs:?}"
        );
    }

    #[test]
    fn picker_run_async_width_mismatch_reports_and_skips() {
        // 行宽不匹配（Promise 路径）→ 同样报错不 push
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        load_script(
            r#"helix.picker.define("f", { columns: ["name"], items: async () => [["a", "b"]] });"#,
        )
        .unwrap();
        load_script(r#"helix.picker.run("f");"#).unwrap();
        pump_jobs().unwrap();
        assert!(take_ui_requests().is_empty());
        let msgs = take_messages();
        assert!(
            msgs.iter().any(|m| m.contains("不匹配")),
            "expected width mismatch feedback, got {msgs:?}"
        );
    }

    #[test]
    fn picker_run_async_items_rejection_feedback() {
        // 任务 2 审查 I1：Promise reject → push_message 反馈（不静默），且不 push OpenPicker
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        load_script(
            r#"helix.picker.define("f", { columns: ["name"], items: async () => { throw new Error("boom"); } });"#,
        )
        .unwrap();
        load_script(r#"helix.picker.run("f");"#).unwrap();
        assert!(take_ui_requests().is_empty());
        pump_jobs().unwrap();
        assert!(take_ui_requests().is_empty());
        let msgs = take_messages();
        assert!(
            msgs.iter().any(|m| m.contains("boom")),
            "expected rejection feedback, got {msgs:?}"
        );
    }

    #[test]
    fn picker_run_async_items_bad_rows_feedback() {
        // I1：resolve 但行解析失败（非数组）→ 同样反馈，不 push
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        load_script(r#"helix.picker.define("f", { columns: ["name"], items: async () => 42 });"#)
            .unwrap();
        load_script(r#"helix.picker.run("f");"#).unwrap();
        pump_jobs().unwrap();
        assert!(take_ui_requests().is_empty());
        let msgs = take_messages();
        assert!(
            msgs.iter().any(|m| m.contains("picker")),
            "expected bad-rows feedback, got {msgs:?}"
        );
    }

    #[test]
    fn picker_invoke_action_and_preview() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        // 带 action/preview 的源：action 经 helix.echo 可观察（走 MESSAGES）
        load_script(
            r#"helix.picker.define("f", {
                columns: ["name"],
                items: () => [],
                action: (payload) => { helix.echo("action:" + payload.join(",")); },
                preview: (payload) => ({ path: "/tmp/" + payload[0], line: 3 }),
            });"#,
        )
        .unwrap();
        // preview → {path, line}；line 缺省 0
        assert_eq!(
            crate::host::with_state_or_init(|st| invoke_preview(st, "f", &["a.rs".to_string()])),
            Some(("/tmp/a.rs".to_string(), 3))
        );
        // action 收到 payload 数组
        invoke_action("f", &["a.rs".to_string(), "x".to_string()]);
        let msgs = take_messages();
        assert!(
            msgs.iter().any(|m| m == "action:a.rs,x"),
            "expected action echo, got {msgs:?}"
        );
        // 未定义 preview/action → None / 不崩；未知源 → 不崩
        load_script(r#"helix.picker.define("g", { columns: ["n"], items: () => [] });"#).unwrap();
        crate::host::with_state_or_init(|st| {
            assert_eq!(invoke_preview(st, "g", &["x".to_string()]), None)
        });
        invoke_action("g", &["x".to_string()]);
        invoke_action("nope", &["x".to_string()]);
        crate::host::with_state_or_init(|st| {
            assert_eq!(invoke_preview(st, "nope", &["x".to_string()]), None)
        });
    }
}
