//! 整块 picker 渲染模板（`picker`）。
//!
//! 与 which-key 的 `keymap hint 模板` 同一思路：**核心算状态，插件画界面**。
//! 区别只是 picker 的 payload 更大（标题/查询/可见行/选中/滚动偏移）。
//!
//! 引擎仍留在核心（nucleo 匹配、分页、预览、模态键、列过滤）；插件只负责把
//! `PickerTemplateState` 画成圆角浮层。插件未加载/抛错/返回空 ⇒ 调用方回退 Rust
//! 原生渲染。

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsString, JsValue};

/// 一帧 picker 的状态。只含**事实**，不含主题/渲染策略。
#[derive(Debug, Clone, Default)]
pub struct PickerTemplateState {
    /// picker 名称（`files` / `buffers` / `diagnostics` …）
    pub title: String,
    /// 当前查询原文
    pub query: String,
    /// 查询光标在 `> ` 之后的显示列宽
    pub prompt_cursor: u16,
    /// 命中数
    pub matched: usize,
    /// 总数
    pub total: usize,
    /// 全局选中下标
    pub cursor: usize,
    /// 可见窗口起点
    pub offset: usize,
    /// 后台仍在注入条目
    pub running: bool,
    /// 该 picker 是否支持预览（不代表预览已打开）
    pub preview: bool,
    /// 当前可见行；每行是各列的纯文本
    pub rows: Vec<Vec<String>>,
}

/// 注册/清空整块 picker 渲染器（SDK 模板桥内部入口）。
///
/// - `null` / `undefined` ⇒ 清空
/// - 非函数 ⇒ 报错（与 `set_component_render` 一致）
/// - 注册时绑定当前插件属主，`:plugin-unload` 自动清空
pub(crate) fn js_register_picker_template(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let arg = args.first().cloned().unwrap_or(JsValue::null());
    let clear = arg.is_null_or_undefined();
    if !clear && arg.as_callable().is_none() {
        return Err(crate::js_err(
            "picker 模板: render must be a function or null",
        ));
    }
    if !clear {
        crate::permissions::bind_callback(
            crate::host::host_state(context),
            crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_PICKER_RENDER),
        );
    }
    let st = crate::host::host_state(context);
    *st.picker_render_hook.borrow_mut() = if clear { None } else { Some(arg) };
    *st.picker_render_cache.borrow_mut() = None;
    Ok(JsValue::undefined())
}

/// 是否注册了整块 picker 渲染器（只查注册表，不执行 JS）。
pub fn has_picker_render_in(st: &crate::host::HostState) -> bool {
    st.picker_render_hook.borrow().is_some()
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn has_picker_render() -> bool {
    crate::state::try_with_picker_render_hook(|h| h.is_some()).unwrap_or(false)
}

/// 显式宿主：调插件渲染器；无 hook / 返回空 / 抛错 ⇒ `None`（调用方回退 Rust）。
fn picker_context_signature(state: &PickerTemplateState, width: u16, height: u16) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    width.hash(&mut h);
    height.hash(&mut h);
    state.title.hash(&mut h);
    state.query.hash(&mut h);
    state.prompt_cursor.hash(&mut h);
    state.matched.hash(&mut h);
    state.total.hash(&mut h);
    state.cursor.hash(&mut h);
    state.offset.hash(&mut h);
    state.running.hash(&mut h);
    state.preview.hash(&mut h);
    for row in &state.rows {
        for cell in row {
            cell.hash(&mut h);
        }
        h.write_u8(0xff);
    }
    h.finish()
}

/// Signature of the picker template input, including config/theme revisions
/// when a host state is available.
pub fn signature(
    st: Option<&crate::host::HostState>,
    state: &PickerTemplateState,
    width: u16,
    height: u16,
) -> u64 {
    let mut signature = picker_context_signature(state, width, height);
    if let Some(st) = st {
        signature ^=
            st.config_revision.get().rotate_left(17) ^ st.theme_revision.get().rotate_left(33);
    }
    signature
}

/// Read the cached picker template result without executing JS.
pub fn cached_picker_render_in(
    st: &crate::host::HostState,
    state: &PickerTemplateState,
    width: u16,
    height: u16,
) -> crate::types::TemplateLookup<helix_protocol::UiNode> {
    if !has_picker_render_in(st) {
        return crate::types::TemplateLookup {
            value: None,
            fresh: true,
        };
    }
    let signature = signature(Some(st), state, width, height);
    match &*st.picker_render_cache.borrow() {
        Some((cached_signature, cached)) => crate::types::TemplateLookup {
            value: cached.clone(),
            fresh: *cached_signature == signature,
        },
        None => crate::types::TemplateLookup {
            value: None,
            fresh: false,
        },
    }
}

/// Evaluate the picker template now (used by the event-driven pump) and update
/// the cache.
pub fn evaluate_picker_render_in(
    st: &crate::host::HostState,
    state: &PickerTemplateState,
    width: u16,
    height: u16,
) -> Option<helix_protocol::UiNode> {
    if !has_picker_render_in(st) {
        return None;
    }
    let signature = signature(Some(st), state, width, height);
    if let Some((cached_signature, cached)) = &*st.picker_render_cache.borrow() {
        if *cached_signature == signature {
            return cached.clone();
        }
    }
    let content = render_picker_uncached(st, state, width, height);
    *st.picker_render_cache.borrow_mut() = Some((signature, content.clone()));
    content
}

pub fn render_picker_in(
    st: &crate::host::HostState,
    state: &PickerTemplateState,
    width: u16,
    height: u16,
) -> Option<helix_protocol::UiNode> {
    evaluate_picker_render_in(st, state, width, height)
}

fn render_picker_uncached(
    st: &crate::host::HostState,
    state: &PickerTemplateState,
    width: u16,
    height: u16,
) -> Option<helix_protocol::UiNode> {
    let hook = crate::state::with_picker_render_hook(st, |h| h.clone())?;
    let func = hook
        .as_callable()
        .and_then(boa_engine::object::builtins::JsFunction::from_object)?;
    crate::state::with_engine_in(st, |engine| {
        let undefined = JsValue::undefined();
        let rows = JsArray::new(engine).ok()?;
        for row in &state.rows {
            let cells = JsArray::new(engine).ok()?;
            for cell in row {
                if cells
                    .push(JsValue::from(JsString::from(cell.clone())), engine)
                    .is_err()
                {
                    return None;
                }
            }
            if rows.push(JsValue::from(cells), engine).is_err() {
                return None;
            }
        }
        let ctx = ObjectInitializer::new(engine)
            .property(
                JsString::from("width"),
                JsValue::from(width as u32),
                Attribute::all(),
            )
            .property(
                JsString::from("height"),
                JsValue::from(height as u32),
                Attribute::all(),
            )
            .property(
                JsString::from("title"),
                JsValue::from(JsString::from(state.title.clone())),
                Attribute::all(),
            )
            .property(
                JsString::from("query"),
                JsValue::from(JsString::from(state.query.clone())),
                Attribute::all(),
            )
            .property(
                JsString::from("prompt_cursor"),
                JsValue::from(state.prompt_cursor as u32),
                Attribute::all(),
            )
            .property(
                JsString::from("matched"),
                JsValue::from(state.matched as u32),
                Attribute::all(),
            )
            .property(
                JsString::from("total"),
                JsValue::from(state.total as u32),
                Attribute::all(),
            )
            .property(
                JsString::from("cursor"),
                JsValue::from(state.cursor as u32),
                Attribute::all(),
            )
            .property(
                JsString::from("offset"),
                JsValue::from(state.offset as u32),
                Attribute::all(),
            )
            .property(
                JsString::from("running"),
                JsValue::from(state.running),
                Attribute::all(),
            )
            .property(
                JsString::from("preview"),
                JsValue::from(state.preview),
                Attribute::all(),
            )
            .property(
                JsString::from("rows"),
                JsValue::from(rows),
                Attribute::all(),
            )
            .build();

        let ret = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_PICKER_RENDER),
            || func.call(&undefined, &[JsValue::from(ctx)], engine),
        );
        let ret = match ret {
            Ok(v) => v,
            Err(err) => {
                crate::log::error_in(st, "picker", format!("render: {err:?}"));
                return None;
            }
        };
        if ret.is_null_or_undefined() {
            return None;
        }
        match crate::popup::content_from_value(st, &ret, engine, 0, "picker") {
            Ok(content) => Some(content),
            Err(err) => {
                crate::log::error_in(st, "picker", format!("render: {err:#}"));
                None
            }
        }
    })
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn render_picker(
    state: &PickerTemplateState,
    width: u16,
    height: u16,
) -> Option<helix_protocol::UiNode> {
    crate::host::with_host_ref(|h| render_picker_in(h.state(), state, width, height))
}
