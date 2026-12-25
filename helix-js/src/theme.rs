//! 主题 API：JS 侧 set_theme/reset_theme → 覆盖集 + 脏位，helix-term drain 合并；
//! get_style/current_theme/list_themes → 查询当前主题（helix-term 注册回调）；
//! set_theme_name → 切换基准主题（UI 请求）。

use std::collections::HashMap;

use boa_engine::{Context, JsString, JsValue};

use crate::host::HostState;
use crate::state::{mark_theme_dirty, take_theme_dirty_flag, with_theme_overrides};
use crate::types::SetThemeReq;

/// 一个 scope 的覆盖样式（fg/bg/modifiers 均可省略；省略项继承基准主题）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StyleOverride {
    pub fg: Option<String>,
    pub bg: Option<String>,
    pub modifiers: Vec<String>,
}

/// 查询到的当前样式（helix-term 从 Theme::get 转换）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StyleInfo {
    pub fg: Option<String>,
    pub bg: Option<String>,
    pub modifiers: Vec<String>,
}

/// scope → 当前样式查询回调（helix-term 注册；返回 None 表示 scope 未知）
pub type StyleQuery = dyn Fn(&str) -> Option<StyleInfo>;

/// 当前主题名 + 可用主题列表回调（helix-term 注册）
pub type ThemeInfoQuery = dyn Fn() -> (String, Vec<String>);

/// 注册「scope → 当前样式」回调 —— **装进当前宿主**（每 app 一份）。
///
/// 为什么不再是 `OnceLock` 静态：集成测试**并行**跑多个 app，而这条回调读的是"当前主题"。
/// 静态 + `OnceLock` 的语义="只注册一次"⇒ 在多 app 下等价于"注册到第一个 app 上"，
/// 于是 A 的插件 `get_style` 会读到 B 的主题（实测：`plugin_statusline::powerline_caps_*`
/// 同一份二进制时过时挂）。与 `config_schemas` / `theme_owners` 等字段同一条修法：搬进宿主。
pub fn set_theme_style_cb_in(st: &HostState, f: Box<StyleQuery>) {
    *st.style_source.borrow_mut() = Some(f);
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn set_theme_style_cb(f: Box<StyleQuery>) {
    crate::host::with_state_or_init(|st| set_theme_style_cb_in(st, f));
}

/// 注册「当前主题名 + 可用主题列表」回调 —— 同样**按宿主**（理由同上）。
pub fn set_theme_info_cb_in(st: &HostState, f: Box<ThemeInfoQuery>) {
    *st.theme_info_source.borrow_mut() = Some(f);
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn set_theme_info_cb(f: Box<ThemeInfoQuery>) {
    crate::host::with_state_or_init(|st| set_theme_info_cb_in(st, f));
}

/// 解析覆盖值：字符串 = fg；对象 = { fg?, bg?, modifiers?: [...] }（未知字段忽略）
fn parse_style_value(
    v: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<StyleOverride> {
    if v.is_string() {
        return Ok(StyleOverride {
            fg: Some(
                v.try_js_into::<String>(ctx)
                    .map_err(|_| crate::js_err(format!("{api}: invalid color value")))?,
            ),
            ..Default::default()
        });
    }
    let Some(obj) = v.as_object() else {
        return Err(crate::js_err(format!(
            "{api}: expected a color string or {{ fg, bg, modifiers }} object"
        )));
    };
    let mut out = StyleOverride::default();
    for key in ["fg", "bg"] {
        if let Ok(val) = obj.get(JsString::from(key), ctx) {
            if val.is_string() {
                let c: String = val
                    .try_js_into(ctx)
                    .map_err(|_| crate::js_err(format!("{api}: '{key}' must be a string")))?;
                if key == "fg" {
                    out.fg = Some(c);
                } else {
                    out.bg = Some(c);
                }
            }
        }
    }
    if let Ok(val) = obj.get(JsString::from("modifiers"), ctx) {
        if let Some(arr) = val
            .as_object()
            .and_then(|o| boa_engine::object::builtins::JsArray::from_object(o.clone()).ok())
        {
            let len: u64 = arr
                .length(ctx)
                .map_err(|_| crate::js_err(format!("{api}: modifiers length")))?;
            for i in 0..len {
                if let Ok(item) = arr.get(i, ctx) {
                    if let Ok(s) = item.try_js_into::<String>(ctx) {
                        out.modifiers.push(s);
                    }
                }
            }
        }
    }
    Ok(out)
}

/// 设置主题覆盖：scope → 颜色字符串或 { fg, bg, modifiers } 对象。
///
/// **合并语义**（2026-10-25 起）：逐 scope 覆盖，**不清掉**本次没提到的 scope。
/// 以前是"整体替换"，于是任何插件调一次 `set_theme` 都会抹掉别的插件的覆盖 ——
/// 历史事故是状态栏按模式懒注册 `statusline.cap.<mode>`，切模式时后一次调用把前一个
/// 模式的 cap scope 抹掉，并顺手抹掉其它插件。
///
/// 传**空对象** `{}` 仍等价"清空所有覆盖"（历史用法，`set_theme({})` 被当 reset 用）。
/// 非字符串/非对象值忽略（不整体报错——部分非法条目不阻断其余覆盖）。
pub(crate) fn js_set_theme(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.set_theme";
    let obj = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .as_object()
        .ok_or_else(|| {
            crate::js_err(format!(
                "{api}: expected an object of {{ scope: color|{{fg,bg,modifiers}} }}"
            ))
        })?;
    let mut overrides = HashMap::new();
    for key in obj.own_property_keys(ctx)? {
        let boa_engine::property::PropertyKey::String(scope) = &key else {
            continue;
        };
        let scope = scope.to_std_string_escaped();
        let value = obj.get(key, ctx)?;
        if let Ok(style) = parse_style_value(&value, ctx, api) {
            overrides.insert(scope, style);
        }
    }
    // 主题覆盖属主:卸载时按 scope 摘掉该插件设的覆盖
    let owner = crate::permissions::current_owner(crate::host::host_state(ctx))
        .or_else(|| crate::permissions::current_declared(crate::host::host_state(ctx)));
    let st = crate::host::host_state(ctx);
    if overrides.is_empty() {
        // 空对象 = 清空该插件自己的覆盖（历史兼容：`set_theme({})` 被当 reset 用）
        match &owner {
            Some(owner) => {
                let scopes: Vec<String> = crate::state::with_theme_owners(st, |owners| {
                    owners
                        .iter()
                        .filter(|(_, existing)| *existing == owner)
                        .map(|(scope, _)| scope.clone())
                        .collect()
                });
                crate::state::with_theme_overrides(st, |o| {
                    for scope in &scopes {
                        o.remove(scope);
                    }
                });
                crate::state::with_theme_owners(st, |owners| {
                    for scope in &scopes {
                        owners.remove(scope);
                    }
                });
            }
            None => {
                crate::state::with_theme_overrides(st, |o| o.clear());
                crate::state::with_theme_owners(st, |owners| owners.clear());
            }
        }
    } else {
        // 合并：只改本次给出的 scope，且不覆盖其他插件拥有的 scope
        if let Some(owner) = &owner {
            crate::state::with_theme_owners(st, |owners| {
                for scope in overrides.keys() {
                    if owners.get(scope).is_none_or(|existing| existing == owner) {
                        owners.insert(scope.clone(), owner.clone());
                    }
                }
            });
            let owners_snapshot = crate::state::with_theme_owners(st, |owners| owners.clone());
            with_theme_overrides(st, |o| {
                for (scope, style) in overrides {
                    if owners_snapshot.get(&scope) == Some(owner) {
                        o.insert(scope, style);
                    }
                }
            });
        } else {
            with_theme_overrides(st, |o| {
                for (scope, style) in overrides {
                    o.insert(scope, style);
                }
            });
        }
    }
    mark_theme_dirty(st);
    Ok(JsValue::undefined())
}

/// 清除主题覆盖并置脏（helix-term 下次 drain 还原基准主题）
pub(crate) fn js_reset_theme(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let st = crate::host::host_state(ctx);
    let owner =
        crate::permissions::current_owner(st).or_else(|| crate::permissions::current_declared(st));
    match owner {
        Some(owner) => {
            let scopes: Vec<String> = crate::state::with_theme_owners(st, |owners| {
                owners
                    .iter()
                    .filter(|(_, existing)| *existing == &owner)
                    .map(|(scope, _)| scope.clone())
                    .collect()
            });
            crate::state::with_theme_overrides(st, |o| {
                for scope in &scopes {
                    o.remove(scope);
                }
            });
            crate::state::with_theme_owners(st, |owners| {
                for scope in &scopes {
                    owners.remove(scope);
                }
            });
        }
        None => {
            crate::state::with_theme_overrides(st, |o| o.clear());
            crate::state::with_theme_owners(st, |owners| owners.clear());
        }
    }
    mark_theme_dirty(st);
    Ok(JsValue::undefined())
}

/// 显式会话版本：清除主题覆盖并置脏。
pub fn reset_theme_in(st: &HostState) {
    with_theme_overrides(st, |o| o.clear());
    crate::state::with_theme_owners(st, |owners| owners.clear());
    mark_theme_dirty(st);
}

/// Rust 侧清除主题覆盖并置脏（helix-term 切基准主题后调用）
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn reset_theme() {
    crate::host::with_host_ref_or_init(|h| reset_theme_in(h.state()));
}

/// 显式会话版本：覆盖集是否变化并清位。
pub fn take_theme_dirty_in(st: &HostState) -> bool {
    take_theme_dirty_flag(st)
}

/// 覆盖集是否自上次 drain 后变化（helix-term 读取并清位）
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn take_theme_dirty() -> bool {
    crate::host::with_host_ref_or_init(|h| take_theme_dirty_in(h.state()))
}

/// 显式会话版本：当前主题覆盖集快照。
pub fn theme_overrides_in(st: &HostState) -> HashMap<String, StyleOverride> {
    with_theme_overrides(st, |o| o.clone())
}

/// 当前主题覆盖集快照（scope → 覆盖样式；helix-term 合并进基准主题）
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn theme_overrides() -> HashMap<String, StyleOverride> {
    crate::host::with_host_ref_or_init(|h| theme_overrides_in(h.state()))
}

/// 当前解析后的样式（fg/bg/modifiers，hex）；scope 未知返回 null。
/// 依赖 helix-term 注册的 STYLE_SOURCE；未注册时返回 null。
pub(crate) fn js_get_style(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let Some(scope) = args.first().and_then(|v| v.as_string()) else {
        return Err(crate::js_err("helix.get_style: expected a scope string"));
    };
    let scope = scope.to_std_string_escaped();
    // 借用只在这个块里：后面要用 `ctx`（可变）建 JS 对象
    let info = {
        let st = crate::host::host_state(ctx);
        let source = st.style_source.borrow();
        let Some(src) = source.as_ref() else {
            return Ok(JsValue::null());
        };
        let Some(info) = src(&scope) else {
            return Ok(JsValue::null());
        };
        info
    };
    let fg = match &info.fg {
        Some(c) => JsValue::from(JsString::from(c.clone())),
        None => JsValue::null(),
    };
    let bg = match &info.bg {
        Some(c) => JsValue::from(JsString::from(c.clone())),
        None => JsValue::null(),
    };
    // modifiers 数组
    let mods = boa_engine::object::builtins::JsArray::new(ctx)?;
    for m in &info.modifiers {
        mods.push(JsValue::from(JsString::from(m.clone())), ctx)
            .map_err(|_| crate::js_err("helix.get_style: modifiers push"))?;
    }
    let obj = boa_engine::object::ObjectInitializer::new(ctx)
        .property(
            JsString::from("fg"),
            fg,
            boa_engine::property::Attribute::all(),
        )
        .property(
            JsString::from("bg"),
            bg,
            boa_engine::property::Attribute::all(),
        )
        .property(
            JsString::from("modifiers"),
            mods,
            boa_engine::property::Attribute::all(),
        )
        .build();
    Ok(obj.into())
}

/// 当前主题名 + 可用主题列表（切换器用）；未注册回调时返回 { name: null, themes: [] }。
pub(crate) fn js_theme_info(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    // 同上：借用只在块内，避免与后面 `ctx` 的可变借用冲突
    let (name, themes) = {
        let st = crate::host::host_state(ctx);
        let source = st.theme_info_source.borrow();
        match source.as_ref() {
            Some(src) => src(),
            None => (String::new(), Vec::new()),
        }
    };
    let arr = boa_engine::object::builtins::JsArray::new(ctx)?;
    for t in &themes {
        arr.push(JsValue::from(JsString::from(t.clone())), ctx)
            .map_err(|_| crate::js_err("helix.theme_info: push"))?;
    }
    let obj = boa_engine::object::ObjectInitializer::new(ctx)
        .property(
            JsString::from("name"),
            if name.is_empty() {
                JsValue::null()
            } else {
                JsValue::from(JsString::from(name))
            },
            boa_engine::property::Attribute::all(),
        )
        .property(
            JsString::from("themes"),
            arr,
            boa_engine::property::Attribute::all(),
        )
        .build();
    Ok(obj.into())
}

/// 切换基准主题（UI 请求：helix-term 加载 + set_theme + 清覆盖）。空串/非字符串报错。
pub(crate) fn js_set_theme_name(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let Some(name) = args.first().and_then(|v| v.as_string()) else {
        return Err(crate::js_err(
            "helix.set_theme_name: expected a theme name string",
        ));
    };
    let name = name.to_std_string_escaped();
    if name.is_empty() {
        return Err(crate::js_err("helix.set_theme_name: empty theme name"));
    }
    crate::state::push_ui_request_in(
        crate::host::host_state(_ctx),
        crate::types::UiRequest::SetTheme(SetThemeReq { name }),
    );
    Ok(JsValue::undefined())
}
