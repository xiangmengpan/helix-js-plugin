//! 整块命令行渲染模板（`prompt`）。
//!
//! 与 picker / which-key 同一思路：**核心算状态，插件画界面**。
//! 核心保留输入编辑、补全、历史、doc 计算与按键；插件只负责把
//! `PromptTemplateState` 画成命令行浮层。插件未加载/抛错/返回空 ⇒ 回退原生
//! `Prompt` 渲染。

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsString, JsValue};

/// 一条补全候选。只含显示所需的事实。
#[derive(Debug, Clone, Default)]
pub struct PromptCompletion {
    /// 候选文本（要插入输入行的内容）
    pub text: String,
    /// 可选主题 scope（如 `ui.text.directory`），None = `ui.text`
    pub style: Option<String>,
    /// 候选自身的简要说明（首行），通常只有命令候选有
    pub doc: Option<String>,
}

/// 一帧命令行的状态。
#[derive(Debug, Clone, Default)]
pub struct PromptTemplateState {
    /// 提示前缀：`:` / `/` / `pipe:` …
    pub prefix: String,
    /// 当前输入行（不含前缀）
    pub line: String,
    /// 光标前的显示列宽
    pub cursor: u16,
    /// 空行时的历史建议
    pub suggestion: Option<String>,
    /// 当前输入对应的 doc（首行）
    pub doc: Option<String>,
    /// 补全候选
    pub completions: Vec<PromptCompletion>,
    /// 当前选中的候选下标
    pub selected: Option<usize>,
    /// 可用区域
    pub width: u16,
    pub height: u16,
}

/// 注册/清空整块命令行渲染器（SDK 模板桥内部入口）。
pub(crate) fn js_register_prompt_template(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let arg = args.first().cloned().unwrap_or(JsValue::null());
    let clear = arg.is_null_or_undefined();
    if !clear && arg.as_callable().is_none() {
        return Err(crate::js_err(
            "prompt 模板: render must be a function or null",
        ));
    }
    if !clear {
        crate::permissions::bind_callback(
            crate::host::host_state(context),
            crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_PROMPT_RENDER),
        );
    }
    let st = crate::host::host_state(context);
    *st.prompt_render_hook.borrow_mut() = if clear { None } else { Some(arg) };
    *st.prompt_render_cache.borrow_mut() = None;
    Ok(JsValue::undefined())
}

/// 是否注册了命令行渲染器（只查注册表，不执行 JS）。
pub fn has_prompt_render_in(st: &crate::host::HostState) -> bool {
    st.prompt_render_hook.borrow().is_some()
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn has_prompt_render() -> bool {
    crate::state::try_with_prompt_render_hook(|h| h.is_some()).unwrap_or(false)
}

/// 显式宿主：调插件渲染器；无 hook / 返回空 / 抛错 ⇒ `None`（调用方回退原生）。
fn prompt_context_signature(state: &PromptTemplateState, width: u16, height: u16) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    width.hash(&mut h);
    height.hash(&mut h);
    state.prefix.hash(&mut h);
    state.line.hash(&mut h);
    state.cursor.hash(&mut h);
    state.suggestion.hash(&mut h);
    state.doc.hash(&mut h);
    state.selected.hash(&mut h);
    for completion in &state.completions {
        completion.text.hash(&mut h);
        completion.style.hash(&mut h);
        completion.doc.hash(&mut h);
    }
    h.finish()
}

/// Signature of the prompt template input, including config/theme revisions
/// when a host state is available.
pub fn signature(
    st: Option<&crate::host::HostState>,
    state: &PromptTemplateState,
    width: u16,
    height: u16,
) -> u64 {
    let mut signature = prompt_context_signature(state, width, height);
    if let Some(st) = st {
        signature ^=
            st.config_revision.get().rotate_left(17) ^ st.theme_revision.get().rotate_left(33);
    }
    signature
}

/// Read the cached prompt template result without executing JS.
pub fn cached_prompt_render_in(
    st: &crate::host::HostState,
    state: &PromptTemplateState,
    width: u16,
    height: u16,
) -> crate::types::TemplateLookup<helix_protocol::UiNode> {
    if !has_prompt_render_in(st) {
        return crate::types::TemplateLookup {
            value: None,
            fresh: true,
        };
    }
    let signature = signature(Some(st), state, width, height);
    match &*st.prompt_render_cache.borrow() {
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

/// Evaluate the prompt template now (used by the event-driven pump) and update
/// the cache.
pub fn evaluate_prompt_render_in(
    st: &crate::host::HostState,
    state: &PromptTemplateState,
    width: u16,
    height: u16,
) -> Option<helix_protocol::UiNode> {
    if !has_prompt_render_in(st) {
        return None;
    }
    let signature = signature(Some(st), state, width, height);
    if let Some((cached_signature, cached)) = &*st.prompt_render_cache.borrow() {
        if *cached_signature == signature {
            return cached.clone();
        }
    }
    let content = render_prompt_uncached(st, state, width, height);
    *st.prompt_render_cache.borrow_mut() = Some((signature, content.clone()));
    content
}

/// Evaluate (or reuse the cached value for) the prompt template.
pub fn render_prompt_in(
    st: &crate::host::HostState,
    state: &PromptTemplateState,
    width: u16,
    height: u16,
) -> Option<helix_protocol::UiNode> {
    evaluate_prompt_render_in(st, state, width, height)
}

fn render_prompt_uncached(
    st: &crate::host::HostState,
    state: &PromptTemplateState,
    width: u16,
    height: u16,
) -> Option<helix_protocol::UiNode> {
    let hook = crate::state::with_prompt_render_hook(st, |h| h.clone())?;
    let func = hook
        .as_callable()
        .and_then(boa_engine::object::builtins::JsFunction::from_object)?;
    crate::state::with_engine_in(st, |engine| {
        let undefined = JsValue::undefined();

        let completions = JsArray::new(engine).ok()?;
        for completion in &state.completions {
            let item = ObjectInitializer::new(engine)
                .property(
                    JsString::from("text"),
                    JsValue::from(JsString::from(completion.text.clone())),
                    Attribute::all(),
                )
                .property(
                    JsString::from("style"),
                    completion
                        .style
                        .clone()
                        .map(|s| JsValue::from(JsString::from(s)))
                        .unwrap_or_else(JsValue::null),
                    Attribute::all(),
                )
                .property(
                    JsString::from("doc"),
                    completion
                        .doc
                        .clone()
                        .map(|s| JsValue::from(JsString::from(s)))
                        .unwrap_or_else(JsValue::null),
                    Attribute::all(),
                )
                .build();
            if completions.push(JsValue::from(item), engine).is_err() {
                return None;
            }
        }

        let opt_str = |v: &Option<String>| {
            v.clone()
                .map(|s| JsValue::from(JsString::from(s)))
                .unwrap_or_else(JsValue::null)
        };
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
                JsString::from("prefix"),
                JsValue::from(JsString::from(state.prefix.clone())),
                Attribute::all(),
            )
            .property(
                JsString::from("line"),
                JsValue::from(JsString::from(state.line.clone())),
                Attribute::all(),
            )
            .property(
                JsString::from("cursor"),
                JsValue::from(state.cursor as u32),
                Attribute::all(),
            )
            .property(
                JsString::from("suggestion"),
                opt_str(&state.suggestion),
                Attribute::all(),
            )
            .property(JsString::from("doc"), opt_str(&state.doc), Attribute::all())
            .property(
                JsString::from("completions"),
                JsValue::from(completions),
                Attribute::all(),
            )
            .property(
                JsString::from("selected"),
                state
                    .selected
                    .map(|i| JsValue::from(i as u32))
                    .unwrap_or_else(JsValue::null),
                Attribute::all(),
            )
            .build();

        let ret = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_PROMPT_RENDER),
            || func.call(&undefined, &[JsValue::from(ctx)], engine),
        );
        let ret = match ret {
            Ok(v) => v,
            Err(err) => {
                crate::log::error_in(st, "prompt", format!("render: {err:?}"));
                return None;
            }
        };
        if ret.is_null_or_undefined() {
            return None;
        }
        match crate::popup::content_from_value(st, &ret, engine, 0, "prompt") {
            Ok(content) => Some(content),
            Err(err) => {
                crate::log::error_in(st, "prompt", format!("render: {err:#}"));
                None
            }
        }
    })
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn render_prompt(
    state: &PromptTemplateState,
    width: u16,
    height: u16,
) -> Option<helix_protocol::UiNode> {
    crate::host::with_host_ref(|h| render_prompt_in(h.state(), state, width, height))
}
