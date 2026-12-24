use crate::host::HostState;
use anyhow::{anyhow, Result};
use boa_engine::object::builtins::{JsArray, JsFunction};
use boa_engine::object::{JsObject, ObjectInitializer};
use boa_engine::property::Attribute;
use boa_engine::Source;
use boa_engine::{Context, JsString, JsValue};

use crate::pty;

use crate::state::with_terms;
use crate::state::{with_popups, with_statusline_hook};

use crate::commands::doc_to_js;
use crate::input::InputState;
use crate::types::*;

pub(crate) fn opt_u16(
    v: &JsValue,
    ctx: &mut Context,
    name: &str,
) -> boa_engine::JsResult<Option<u16>> {
    if v.is_null_or_undefined() {
        return Ok(None);
    }
    let n: f64 = v
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("'{name}' must be a number")))?;
    if !n.is_finite() || n < 0.0 || n > u16::MAX as f64 || n.fract() != 0.0 {
        return Err(crate::js_err(format!(
            "'{name}' must be an integer in [0, {}]",
            u16::MAX
        )));
    }
    Ok(Some(n as u16))
}

/// surface open width/height 尺寸值:数字 → 像素(px);"NN%" 字符串 → 视口百分比
#[derive(Clone, Copy, Debug, PartialEq)]
enum Dim {
    Px(u16),
    Pct(u16),
}

/// 解析单个尺寸字段:缺省 → None;数字 → Px(沿用 opt_u16 的 [0, u16::MAX] 整数约束);
/// "NN%"(NN∈`[1,100]` 整数) → Pct;其余(无 % 的字符串、小数 %、越界 %) → Err。
fn opt_dim(v: &JsValue, ctx: &mut Context, name: &str) -> boa_engine::JsResult<Option<Dim>> {
    if v.is_null_or_undefined() {
        return Ok(None);
    }
    if v.is_number() {
        let n: f64 = v
            .try_js_into(ctx)
            .map_err(|_| crate::js_err(format!("'{name}' must be a number")))?;
        if !n.is_finite() || n < 0.0 || n > u16::MAX as f64 || n.fract() != 0.0 {
            return Err(crate::js_err(format!(
                "'{name}' must be an integer in [0, {}]",
                u16::MAX
            )));
        }
        return Ok(Some(Dim::Px(n as u16)));
    }
    // 非数字:必须为 "NN%" 百分比字符串
    let s: String = v
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("'{name}' must be a number (px) or a 'NN%' string")))?;
    let Some(num) = s.strip_suffix('%') else {
        return Err(crate::js_err(format!(
            "'{name}' must be a number (px) or a 'NN%' string"
        )));
    };
    if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
        return Err(crate::js_err(format!(
            "'{name}' percent must be a whole number in 1..=100"
        )));
    }
    let pct: u16 = num.parse().map_err(|_| {
        crate::js_err(format!(
            "'{name}' percent must be a whole number in 1..=100"
        ))
    })?;
    if !(1..=100).contains(&pct) {
        return Err(crate::js_err(format!(
            "'{name}' percent must be in 1..=100"
        )));
    }
    Ok(Some(Dim::Pct(pct)))
}

/// __helix_open_surface("popup", { render, onKey?, onClose?, width?, height?, position?, layer? })。
/// - render 必需(函数);onKey/onClose 可选函数。
/// - width/height:数字 → px 尺寸(锚点模式 = 上限 hint;center 模式 = 固定 px);
///   "NN%"(0<NN≤100)→ 视口百分比——仅 position:"center" 支持且须两轴成对,否则报错。
/// - position:缺省或 {row,col} 对象 → 锚点模式(参照光标/锚点,现状);"center" → 居中浮层。
/// - layer:可选字符串,缺省 "plugin-popup"——同 layer 再 open 替换同层,不同 layer 叠层并存。
///
/// 任一字段非法 → 整体报错,不产生半注册(回调不插入、无 UI 请求)。
/// `helix.popup_exists(id)` —— 弹层是否仍在 JS 注册表里。
///
/// 为什么需要(2026-10):JS 侧**没有**主动关闭弹层的入口(`helix.close_popup` 未注册,
/// 关闭只能靠 onKey 返回 "close"),于是插件自己记的 `popup` 句柄会在"层被外部移除"
/// (reload / 别的插件 / Esc)之后**永远**指着已死的层 —— 典型症状:`:arsenal` 一直回
/// "already open"。有了这条查询,插件能自查自愈;也不再有"只能靠猜"的探测代码。
/// `helix.close_popup(id)` —— 关掉一个弹层(**主动关闭**的唯一入口)。
///
/// 语义与 onKey 返回 "close" 完全一致:先 `close_popup(id)`(触发 `onClose`、
/// 从注册表移除),再由宿主移除对应的 compositor 层。
///
/// 为什么需要它:在此之前 JS 侧无法主动关层,插件只能靠按键路径;一旦层被外部移除
/// (reload/别的插件),本地句柄只能靠 `helix.popup_exists` 自愈,却关不掉别人的层。
pub(crate) fn js_close_popup(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("helix.close_popup: id must be a number"))?;
    crate::state::push_ui_request_in(
        crate::host::host_state(context),
        UiRequest::ClosePopup(crate::types::ClosePopupReq { id }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_popup_exists(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("helix.popup_exists: id must be a number"))?;
    Ok(JsValue::from(popup_exists_in(
        crate::host::host_state(context),
        id,
    )))
}

/// Internal SDK bridge used to open a modal surface (popup/panel).
/// Public plugins use `definePlugin({ surfaces })` / `plugin.openSurface`.
pub(crate) fn js_open_surface(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let kind: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("__helix_open_surface: kind must be a string"))?;
    let rest = args.get(1..).unwrap_or(&[]);
    match kind.as_str() {
        "popup" => js_open_surface_popup(&JsValue::undefined(), rest, ctx),
        "panel" => js_open_surface_panel(&JsValue::undefined(), rest, ctx),
        other => Err(crate::js_err(format!(
            "__helix_open_surface: unknown surface kind '{other}'"
        ))),
    }
}

pub(crate) fn js_open_surface_popup(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let opts = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .as_object()
        .ok_or_else(|| crate::js_err("open surface: options object required"))?;
    let render = opts.get(JsString::from("render"), ctx)?;
    if render.as_callable().is_none() {
        return Err(crate::js_err("open surface: render must be a function"));
    }
    let on_key = opts.get(JsString::from("onKey"), ctx)?;
    let on_key = on_key.as_callable().map(|_| on_key);
    // B 阶段：弹窗/面板可以绑定一个**键位作用域**（`helix.keymap.scope` 声明的那个名字）
    let key_scope: Option<String> = opts
        .get(JsString::from("scope"), ctx)
        .ok()
        .filter(|v| !v.is_null_or_undefined())
        .and_then(|v| v.try_js_into::<String>(ctx).ok());
    let on_close = opts.get(JsString::from("onClose"), ctx)?;
    let on_close = on_close.as_callable().map(|_| on_close);
    // which-key 的底部提示层是**非模态**的：Pane 模式下打开它不能把模式踢掉。
    // 其他弹窗/菜单保持默认 false（打开即退出平级模式）。
    let keep_pane_mode = opts
        .get(JsString::from("keep_pane_mode"), ctx)
        .ok()
        .filter(|v| !v.is_null_or_undefined())
        .map(|v| {
            v.as_boolean()
                .ok_or_else(|| crate::js_err("open surface: 'keep_pane_mode' must be a boolean"))
        })
        .transpose()?
        .unwrap_or(false);
    // 未消费键放行（which-key 居中分页用）：外层不做 Esc 自关 / Page 滚动兜底。
    // 不传 = 按位置取默认（bottom true / center+anchor false），显式传 false 也能生效。
    let delegate_unhandled = opts
        .get(JsString::from("delegate_unhandled"), ctx)
        .ok()
        .filter(|v| !v.is_null_or_undefined())
        .map(|v| {
            v.as_boolean().ok_or_else(|| {
                crate::js_err("open surface: 'delegate_unhandled' must be a boolean")
            })
        })
        .transpose()?;
    // 图层名/尺寸/位置在注册前解析：任一非法则整体失败，不产生半注册。
    // 缺省层名 "plugin-popup"：旧调用不传 layer → 单弹窗层现状，零破坏。
    let layer: String = {
        let v = opts.get(JsString::from("layer"), ctx)?;
        if v.is_null_or_undefined() {
            "plugin-popup".to_string()
        } else {
            v.try_js_into::<String>(ctx)
                .map_err(|_| crate::js_err("open surface: 'layer' must be a string"))?
        }
    };
    // position: "center" → 居中浮层;"bottom" → 贴底浮层(预留 statusline);{row,col} → anchor 参照点;缺省 → anchor
    let (position, center, bottom) = {
        let v = opts.get(JsString::from("position"), ctx)?;
        if v.is_null_or_undefined() {
            (None, false, false)
        } else if let Some(obj) = v.as_object() {
            let row = opt_u16(&obj.get(JsString::from("row"), ctx)?, ctx, "position.row")?
                .ok_or_else(|| crate::js_err("open surface: 'position.row' is required"))?;
            let col = opt_u16(&obj.get(JsString::from("col"), ctx)?, ctx, "position.col")?
                .ok_or_else(|| crate::js_err("open surface: 'position.col' is required"))?;
            (Some((row, col)), false, false)
        } else {
            let s: String = v.try_js_into(ctx).map_err(|_| {
                crate::js_err(
                    "open surface: 'position' must be an object with row/col or \"center\"/\"bottom\""
                )
            })?;
            match s.as_str() {
                "center" => (None, true, false),
                "bottom" => (None, false, true),
                _ => {
                    return Err(crate::js_err(
                        "open surface: 'position' must be an object with row/col or \"center\"/\"bottom\"",
                    ));
                }
            }
        }
    };
    // width/height:数字 → px(既有语义);"NN%" → 视口百分比。百分比 v1 仅 center 模式支持
    // (锚点语义不做百分比膨胀)且须两轴成对——视口相对尺寸必须双轴确定。
    let width = opt_dim(&opts.get(JsString::from("width"), ctx)?, ctx, "width")?;
    let height = opt_dim(&opts.get(JsString::from("height"), ctx)?, ctx, "height")?;
    let (width, height, size_pct) = match (width, height) {
        (Some(Dim::Pct(w)), Some(Dim::Pct(h))) if center || bottom => (None, None, Some((w, h))),
        (Some(Dim::Pct(_)), _) | (_, Some(Dim::Pct(_))) if !(center || bottom) => {
            return Err(crate::js_err(
                "open surface: percentage sizes require position: \"center\" or \"bottom\"",
            ));
        }
        (Some(Dim::Pct(_)), _) | (_, Some(Dim::Pct(_))) => {
            return Err(crate::js_err(
                "open surface: percentage width/height must be given as a pair",
            ));
        }
        (Some(Dim::Px(w)), Some(Dim::Px(h))) => (Some(w), Some(h), None),
        (Some(Dim::Px(w)), None) => (Some(w), None, None),
        (None, Some(Dim::Px(h))) => (None, Some(h), None),
        (None, None) => (None, None, None),
    };

    let id = crate::state::next_popup_id(crate::host::host_state(ctx));
    let (view_w, view_h) = {
        let (vw, vh) = crate::viewport_snapshot_in(crate::host::host_state(ctx));
        (
            width.unwrap_or_else(|| vw.max(1)),
            height.unwrap_or_else(|| vh.max(1)),
        )
    };
    // 注册期绑定属主:render/onKey/onClose 执行时由 `with_callback_owner` 切回来
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::popup(id),
    );
    with_popups(crate::host::host_state(ctx), |p| {
        p.insert(
            id,
            PopupCallbacks {
                render,
                on_key,
                on_close,
                key_scope: key_scope.clone(),
                native: None,
                last: None,
                last_key: None,
                pure: false,
                frame: None,
                viewport: Some((view_w, view_h, None)),
                refreshed_epoch: 0,
                dirty: true,
                is_surface: true,
            },
        )
    });
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::OpenPopup(OpenPopupReq {
            id,
            width,
            height,
            position,
            layer,
            center,
            bottom,
            keep_pane_mode,
            delegate_unhandled,
            size_pct,
            scope: key_scope.clone(),
            esc_blur: key_scope
                .as_deref()
                .map(|s| {
                    crate::keymap_scope::esc_action(crate::host::host_state(ctx), s)
                        == crate::keymap_scope::EscAction::Blur
                })
                .unwrap_or(false),
            native: false,
        }),
    );
    Ok(JsValue::from(id))
}

/// 登记一个**核心弹窗**（`helix.dialog.*`）并入队 `OpenPopup`。
///
/// 与 JS 表面共用同一套弹层机制（layer/几何/关闭），区别只有两点：
/// render 不吃 JS（`NativeDialog` 直接给组件树）、Esc/Enter 由核心判。
pub(crate) fn register_native_dialog(ctx: &mut Context, id: u64, dlg: crate::dialog::NativeDialog) {
    // 弹层名由调用方给（同层会互相替换：主窗与叠在它上面的菜单要分属两层）
    let layer = dlg
        .layer
        .clone()
        .unwrap_or_else(|| "helix-dialog".to_string());
    let width = dlg.width;
    let height = dlg.height;
    // 注册期绑定属主：`on_submit`/`on_ok`/`on_pick`/`on_key` 由**核心**在按键路径里调，
    // 那时执行期属主是 None ⇒ 受保护 API（fs/process）会 fail-closed。与
    // `js_open_surface_popup` / `js_open_surface_panel` 同一条约定（回调经 `with_popup_owner` 切回来）。
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::popup(id),
    );
    with_popups(crate::host::host_state(ctx), |p| {
        p.insert(
            id,
            PopupCallbacks {
                render: JsValue::undefined(),
                on_key: None,
                on_close: None,
                key_scope: None,
                native: Some(dlg),
                last: None,
                last_key: None,
                pure: false,
                frame: None,
                viewport: Some((width, height, None)),
                refreshed_epoch: 0,
                dirty: true,
                is_surface: true,
            },
        )
    });
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::OpenPopup(OpenPopupReq {
            id,
            width: Some(width),
            height: Some(height),
            position: None,
            layer,
            center: true,
            bottom: false,
            keep_pane_mode: false,
            delegate_unhandled: None,
            size_pct: None,
            scope: None,
            esc_blur: false,
            native: false,
        }),
    );
}

/// 注销组件视图回调(组件 Drop 时;纯移除,不触发 onClose)。/// 注销组件视图回调(组件 Drop 时;纯移除,不触发 onClose)。
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn unregister_component_render(id: u64) {
    crate::host::with_host_ref(|h| unregister_component_render_with(h.state(), id));
}

/// **显式变体**(L4-③):调用方自带 `&HostState`。
pub fn unregister_component_render_with(st: &HostState, id: u64) {
    crate::state::with_popups(st, |p| {
        p.remove(&id);
    });
}

/// 组件视图回调注册:helix.set_component_render(id, fn)。
/// 不创建弹窗/面板——只把 render 回调挂到共享注册表;
/// Rust 组件(如终端)渲染时经 render_component 调用,JS 视图层画其外观。
pub(crate) fn js_set_component_render(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("set_component_render: id must be a number"))?;
    let render = match args.get(1) {
        Some(v) => v,
        None => &JsValue::undefined(),
    };
    if render.as_callable().is_none() {
        return Err(crate::js_err(
            "set_component_render: render must be a function",
        ));
    }
    // 第三个可选参数 `{ pure: true }`:插件声明"我的渲染**只依赖宿主传入的输入**"
    // (focus + ctx{width,height} + 调用前宿主 `set_*` 喂进来、我读到的快照),**不含**主题 /
    // 缓冲区 / 配置 / 时间等外部状态。只有这样声明过的渲染器,才允许被 `render_component_cached`
    // 按输入签名命中并**跳过整次 JS 调用**(未声明 ⇒ 逐帧真渲染,行为与今天一致)。
    let mut pure = false;
    if let Some(v) = args.get(2) {
        if !v.is_undefined() && !v.is_null() {
            let obj = v
                .as_object()
                .ok_or_else(|| crate::js_err("set_component_render: opts must be an object"))?;
            let p = obj.get(JsString::from("pure"), ctx)?;
            if !p.is_undefined() {
                pure = p.as_boolean().ok_or_else(|| {
                    crate::js_err("set_component_render: opts.pure must be a boolean")
                })?;
            }
        }
    }
    // 注册期绑定属主:render/onKey/onClose 执行时由 `with_callback_owner` 切回来
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::popup(id),
    );
    with_popups(crate::host::host_state(ctx), |p| {
        p.insert(
            id,
            PopupCallbacks {
                render: render.clone(),
                on_key: None,
                on_close: None,
                key_scope: None,
                native: None,
                last: None,
                last_key: None,
                pure,
                frame: None,
                viewport: None,
                refreshed_epoch: 0,
                dirty: false,
                is_surface: false,
            },
        )
    });
    Ok(JsValue::undefined())
}

/// open_panel 允许的 side 白名单
const PANEL_SIDES: [&str; 3] = ["right", "left", "bottom"];

/// 侧边面板：校验 side 白名单 / size / render 后注册回调（onKey 可选，同 popup surface），
/// 入队 OpenPanel。id 与弹窗共用 NEXT_POPUP_ID 空间，面板渲染复用 render_popup 同一注册表。
pub(crate) fn js_open_surface_panel(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let opts = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .as_object()
        .ok_or_else(|| crate::js_err("open_panel: options object required"))?;
    let side: String = opts
        .get(JsString::from("side"), ctx)?
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("open_panel: 'side' must be a string"))?;
    if !PANEL_SIDES.contains(&side.as_str()) {
        return Err(crate::js_err(format!(
            "open_panel: unknown side '{side}' (expected right|left|bottom)"
        )));
    }
    let render = opts.get(JsString::from("render"), ctx)?;
    if render.as_callable().is_none() {
        return Err(crate::js_err("open_panel: render must be a function"));
    }
    let on_close = opts.get(JsString::from("onClose"), ctx)?;
    let on_close = on_close.as_callable().map(|_| on_close);
    let on_key = opts.get(JsString::from("onKey"), ctx)?;
    let on_key = on_key.as_callable().map(|_| on_key);
    // B 阶段：弹窗/面板可以绑定一个**键位作用域**（`helix.keymap.scope` 声明的那个名字）
    let key_scope: Option<String> = opts
        .get(JsString::from("scope"), ctx)
        .ok()
        .filter(|v| !v.is_null_or_undefined())
        .and_then(|v| v.try_js_into::<String>(ctx).ok());
    let size = {
        let v = opts.get(JsString::from("size"), ctx)?;
        let n: f64 = v
            .try_js_into(ctx)
            .map_err(|_| crate::js_err("open_panel: 'size' must be a number"))?;
        if !n.is_finite() || n < 1.0 || n > u16::MAX as f64 || n.fract() != 0.0 {
            return Err(crate::js_err(format!(
                "open_panel: 'size' must be an integer in [1, {}]",
                u16::MAX
            )));
        }
        n as u16
    };

    // 节点焦点路由开关（缺省 false）：启用后 Tab 移动焦点/Esc 取消/节点按键直达
    let focusable = match opts.get(JsString::from("focusable"), ctx)? {
        v if v.is_undefined() => false,
        v => v
            .try_js_into::<bool>(ctx)
            .map_err(|_| crate::js_err("open_panel: 'focusable' must be a boolean"))?,
    };
    // 侧栏 rail 开关（缺省 false）:true 且 side=left/right → 固定边缘全高(不参与窗口分割)
    let rail = match opts.get(JsString::from("rail"), ctx)? {
        v if v.is_undefined() => false,
        v => v
            .try_js_into::<bool>(ctx)
            .map_err(|_| crate::js_err("open_panel: 'rail' must be a boolean"))?,
    };

    // `at`：切分目标（与 open_terminal 同语义；`rail:true` 时以 rail 为准）
    let at = parse_at(&opts, ctx, "open_panel")?;

    let id = crate::state::next_popup_id(crate::host::host_state(ctx));
    crate::state::set_last_panel_id(crate::host::host_state(ctx), Some(id));
    crate::state::with_open_panels(crate::host::host_state(ctx), |p| p.push(id));
    // 注册期绑定属主:render/onKey/onClose 执行时由 `with_callback_owner` 切回来
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::popup(id),
    );
    let (view_w, view_h) = crate::viewport_snapshot_in(crate::host::host_state(ctx));
    with_popups(crate::host::host_state(ctx), |p| {
        p.insert(
            id,
            PopupCallbacks {
                render,
                on_key,
                on_close,
                key_scope: key_scope.clone(),
                native: None,
                last: None,
                last_key: None,
                pure: false,
                frame: None,
                viewport: Some((view_w.max(1), view_h.max(1), None)),
                refreshed_epoch: 0,
                dirty: true,
                is_surface: true,
            },
        )
    });
    let owner = crate::permissions::current_owner(crate::host::host_state(ctx))
        .or_else(|| crate::permissions::current_declared(crate::host::host_state(ctx)));
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::OpenPanel(OpenPanelReq {
            id,
            side,
            size,
            focusable,
            rail,
            at,
            scope: key_scope.clone(),
            owner,
        }),
    );
    Ok(JsValue::from(id))
}

/// 入队 ClosePanel（id 校验）；JS 侧与 :panel-close 共用
pub(crate) fn js_close_panel(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("close_panel: id must be a number"))?;
    let st = crate::host::host_state(ctx);
    if crate::state::last_panel_id(st) == Some(id) {
        crate::state::set_last_panel_id(st, None);
    }
    crate::state::with_open_panels(st, |p| p.retain(|x| *x != id));
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ClosePanel(ClosePanelReq { id }),
    );
    Ok(JsValue::undefined())
}

/// helix.open_terminal({ cmd, side, size, onExit? })：打开原生终端面板。
/// 校验 cmd/side/size/onExit 后分配 view_id，内部 spawn pty（复用 spawn 机制）：
/// onChunk 是 eval 工厂构造的桥接闭包 → helix.term_feed(view_id, chunk)（经 UiRequest 路由）；
/// onExit 透传用户回调。入队 OpenTerminal 后返回 view_id（= 面板 id，可 move_panel/term_feed）。
/// pty spawn 仅 Unix（与 js_spawn 的 pty 路径同约束）。
/// 解析 `at`（切分目标）：undefined/null → None；数字 → 十进制串；字符串原样。
fn parse_at(
    opts: &boa_engine::object::JsObject,
    ctx: &mut Context,
    who: &str,
) -> boa_engine::JsResult<Option<String>> {
    let v = opts.get(JsString::from("at"), ctx)?;
    if v.is_undefined() || v.is_null() {
        Ok(None)
    } else if v.is_number() {
        Ok(Some(v.to_string(ctx)?.to_std_string_escaped()))
    } else {
        v.try_js_into::<String>(ctx)
            .map(Some)
            .map_err(|_| crate::js_err(format!("{who}: 'at' must be \"root\" or a group id")))
    }
}

pub(crate) fn js_open_terminal(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    // C-2 检查点:`helix.open_terminal` 会**起 pty 跑命令**(与 `spawn`/`run` 同属 process)。
    // 此前漏在检查点之外 —— 声明了 `permissions` 却没要 process 的插件仍能借此起 shell
    // (能力清单因此有洞)。放在最前面:参数校验失败也不该先付出一次 pty 的代价。
    let opts = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .as_object()
        .ok_or_else(|| crate::js_err("open_terminal: options object required"))?;
    // `cmd`: string（过平台 shell）或 string[]（argv，不经 shell）。
    let cmd_value = opts.get(JsString::from("cmd"), ctx)?;
    let (cmd, argv) = if let Ok(cmd) = cmd_value.clone().try_js_into::<String>(ctx) {
        if cmd.is_empty() {
            return Err(crate::js_err("open_terminal: 'cmd' must not be empty"));
        }
        (cmd, None)
    } else if let Some(array) = cmd_value
        .as_object()
        .and_then(|o| JsArray::from_object(o.clone()).ok())
    {
        let len = array
            .length(ctx)
            .map_err(|_| crate::js_err("open_terminal: 'cmd' array length"))?;
        let mut argv = Vec::with_capacity(len as usize);
        for i in 0..len {
            let arg = array
                .get(i, ctx)
                .and_then(|v| v.try_js_into::<String>(ctx))
                .map_err(|_| crate::js_err("open_terminal: 'cmd' array items must be strings"))?;
            argv.push(arg);
        }
        if argv.is_empty() {
            return Err(crate::js_err("open_terminal: 'cmd' argv must not be empty"));
        }
        (argv.join(" "), Some(argv))
    } else {
        return Err(crate::js_err(
            "open_terminal: 'cmd' must be a string or a string array",
        ));
    };
    let cwd = {
        let v = opts.get(JsString::from("cwd"), ctx)?;
        if v.is_null_or_undefined() {
            None
        } else {
            let s: String = v
                .try_js_into(ctx)
                .map_err(|_| crate::js_err("open_terminal: 'cwd' must be a string"))?;
            (!s.is_empty()).then_some(s)
        }
    };
    // `env`: { NAME: string | null }；null 表示从继承环境里删除。
    let env = {
        let v = opts.get(JsString::from("env"), ctx)?;
        if v.is_null_or_undefined() {
            Vec::new()
        } else {
            let obj = v
                .as_object()
                .ok_or_else(|| crate::js_err("open_terminal: 'env' must be an object"))?;
            let mut env = Vec::new();
            for key in obj.own_property_keys(ctx)? {
                let boa_engine::property::PropertyKey::String(name) = &key else {
                    continue;
                };
                let name = name.to_std_string_escaped();
                let value = obj.get(key, ctx)?;
                if value.is_null_or_undefined() {
                    env.push((name, None));
                } else {
                    let value: String = value.try_js_into(ctx).map_err(|_| {
                        crate::js_err("open_terminal: 'env' values must be strings or null")
                    })?;
                    env.push((name, Some(value)));
                }
            }
            env
        }
    };
    let side: String = opts
        .get(JsString::from("side"), ctx)?
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("open_terminal: 'side' must be a string"))?;
    if !PANEL_SIDES.contains(&side.as_str()) {
        return Err(crate::js_err(format!(
            "open_terminal: unknown side '{side}' (expected right|left|bottom)"
        )));
    }
    let size = {
        let v = opts.get(JsString::from("size"), ctx)?;
        let n: f64 = v
            .try_js_into(ctx)
            .map_err(|_| crate::js_err("open_terminal: 'size' must be a number"))?;
        if !n.is_finite() || n < 1.0 || n > u16::MAX as f64 || n.fract() != 0.0 {
            return Err(crate::js_err(format!(
                "open_terminal: 'size' must be an integer in [1, {}]",
                u16::MAX
            )));
        }
        n as u16
    };
    // `at`：切分目标。缺省 = 在**当前窗口**上切（旧行为）；"root" = 整窗切一刀
    // （新终端跨满整宽/整高）；数字 = 在那个组（容器节点）的区域上切。
    let at = parse_at(&opts, ctx, "open_terminal")?;
    // `embed`：把终端挂进已有插件面板（open_panel 返回值）；不填则维持 split 新叶子。
    let embed = {
        let v = opts.get(JsString::from("embed"), ctx)?;
        if v.is_null_or_undefined() {
            None
        } else {
            let n: f64 = v
                .try_js_into(ctx)
                .map_err(|_| crate::js_err("open_terminal: 'embed' must be a panel id"))?;
            if !n.is_finite() || n < 1.0 || n > u64::MAX as f64 || n.fract() != 0.0 {
                return Err(crate::js_err(
                    "open_terminal: 'embed' must be a positive integer panel id",
                ));
            }
            Some(n as u64)
        }
    };
    let on_exit = opts.get(JsString::from("onExit"), ctx)?;
    let on_exit = on_exit.as_callable().map(|_| on_exit);
    let on_spawn = opts.get(JsString::from("onSpawn"), ctx)?;
    let on_spawn = on_spawn.as_callable().map(|_| on_spawn);

    // 能力查询（而不是 `#[cfg]` 死分支）：Unix 是 POSIX pty，Windows 是 ConPTY。
    // 真跑到别的平台上再报错，理由与替代方案一起给全。
    if !pty::is_supported() {
        let _ = (cmd, argv, cwd, env, side, size, at, on_exit, embed);
        return Err(crate::js_err(
            "open_terminal: 本平台尚未实现伪终端（Windows 需要 ConPTY，Win10 1809+）；\
             同步命令请用 helix.run([...])；详见 docs/api/process-fs.md",
        ));
    }
    {
        let st = crate::host::host_state_rc(ctx);
        let view_id = crate::state::next_terminal_view_id(st.as_ref());
        if crate::state::remote_terminal_in(st.as_ref()) {
            let pty_id = crate::state::next_term_id(st.as_ref());
            crate::state::register_term(st.as_ref(), pty_id, view_id, cmd.clone());
            let owner = crate::permissions::current_owner(st.as_ref())
                .or_else(|| crate::permissions::current_declared(st.as_ref()));
            crate::state::push_ui_request_in(
                st.as_ref(),
                UiRequest::OpenTerminal(OpenTerminalReq {
                    view_id,
                    pty_id,
                    cmd,
                    argv,
                    cwd,
                    env,
                    at,
                    side,
                    size,
                    owner,
                    embed,
                    reuse_key: None,
                }),
            );
            return Ok(JsValue::from(view_id));
        }
        // 桥接闭包经 eval 工厂构造（与 js_lazy 同款）：捕获 view_id，chunk → helix.term_feed
        let factory = ctx
            .eval(Source::from_bytes(
                "(function(vid) { return function(chunk) { helix.term_feed(vid, chunk); }; })",
            ))
            .map_err(|e| crate::js_err(format!("open_terminal: bridge factory: {e}")))?;
        let factory = factory
            .as_callable()
            .and_then(JsFunction::from_object)
            .ok_or_else(|| crate::js_err("open_terminal: internal bridge error"))?;
        let undefined = JsValue::undefined();
        let bridge = factory
            .call(&undefined, &[JsValue::from(view_id)], ctx)
            .map_err(|e| crate::js_err(format!("open_terminal: bridge: {e}")))?;
        // spawn pty（与 js_spawn 的 pty 路径同款）：注册回调/worker/master → 起 worker
        let pty_id = crate::state::next_term_id(st.as_ref());
        // 注册表键用 pty_id（term_kill 按 pty_id 清理）；view_id 是 UI 层/JS 侧句柄
        crate::state::register_term(st.as_ref(), pty_id, view_id, cmd.clone());
        with_terms(st.as_ref(), |m| {
            m.insert(
                pty_id,
                TermCallbacks {
                    on_chunk: bridge,
                    on_exit,
                    on_spawn,
                },
            )
        });
        let (tx, rx) = std::sync::mpsc::channel();
        st.term_workers.borrow_mut().insert(pty_id, tx);
        let (master, slave) = pty::open(pty::TermSize { rows: 24, cols: 80 })
            .map_err(|e| crate::js_err(format!("open_terminal: pty: {e}")))?;
        st.term_masters
            .borrow_mut()
            .insert(pty_id, master.resize_handle());
        let spawn_cmd = match &argv {
            Some(argv) => crate::platform::Cmd::Argv(argv.clone()),
            None => crate::platform::Cmd::Shell(cmd.clone()),
        };
        crate::session_runtime::store_pending_process(
            st.as_ref(),
            pty_id,
            crate::session_runtime::PendingProcess {
                ctrl_rx: rx,
                pty: Some(crate::session_runtime::PendingPty {
                    cwd: cwd.clone(),
                    env: env.clone(),
                    master,
                    slave,
                }),
            },
        );
        crate::session_runtime::push_effect_in(
            st.as_ref(),
            crate::session_runtime::Effect::Process(crate::session_runtime::ProcessEffect::Spawn {
                id: pty_id,
                cmd: crate::session_runtime::ProcessCmd::from(&spawn_cmd),
                pty: true,
            }),
        );
        let owner = crate::permissions::current_owner(crate::host::host_state(ctx))
            .or_else(|| crate::permissions::current_declared(crate::host::host_state(ctx)));
        crate::state::push_ui_request_in(
            crate::host::host_state(ctx),
            UiRequest::OpenTerminal(OpenTerminalReq {
                view_id,
                pty_id,
                cmd,
                argv,
                cwd,
                env,
                at,
                side,
                size,
                owner,
                embed,
                reuse_key: None,
            }),
        );
        Ok(JsValue::from(view_id))
    }
}

/// Spawn the host-side Pty for a terminal opened by an isolated protocol worker.
/// The worker sent `OpenTerminalReq` with a preallocated `pty_id`; the host
/// registers that same id so `PluginTerminal` input/resize/kill all line up.
pub fn ensure_terminal_pty_in(
    st: &HostState,
    view_id: u64,
    pty_id: u64,
    cmd: &str,
    argv: Option<&[String]>,
    cwd: Option<&str>,
    env: &[(String, Option<String>)],
) -> Result<()> {
    if st.term_workers.borrow().contains_key(&pty_id) {
        return Ok(());
    }
    if !pty::is_supported() {
        return Err(anyhow!(
            "open_terminal: 本平台尚未实现伪终端（Windows 需要 ConPTY）"
        ));
    }
    let bridge = crate::state::with_engine_in(st, |engine| -> Result<JsValue> {
        let factory = engine
            .eval(Source::from_bytes(
                "(function(vid) { return function(chunk) { helix.term_feed(vid, chunk); }; })",
            ))
            .map_err(|e| anyhow!("open_terminal: bridge factory: {e}"))?;
        let factory = factory
            .as_callable()
            .and_then(JsFunction::from_object)
            .ok_or_else(|| anyhow!("open_terminal: bridge factory not callable"))?;
        let bridge = factory
            .call(&JsValue::undefined(), &[JsValue::from(view_id)], engine)
            .map_err(|e| anyhow!("open_terminal: bridge: {e}"))?;
        Ok(bridge)
    })?;
    crate::state::register_term(st, pty_id, view_id, cmd.to_string());
    with_terms(st, |m| {
        m.insert(
            pty_id,
            crate::types::TermCallbacks {
                on_chunk: bridge,
                on_exit: None,
                on_spawn: None,
            },
        )
    });
    let (tx, rx) = std::sync::mpsc::channel();
    st.term_workers.borrow_mut().insert(pty_id, tx);
    let (master, slave) = pty::open(pty::TermSize { rows: 24, cols: 80 })
        .map_err(|e| anyhow!("open_terminal: pty: {e}"))?;
    st.term_masters
        .borrow_mut()
        .insert(pty_id, master.resize_handle());
    let spawn_cmd = match argv {
        Some(argv) => crate::platform::Cmd::Argv(argv.to_vec()),
        None => crate::platform::Cmd::Shell(cmd.to_string()),
    };
    crate::session_runtime::store_pending_process(
        st,
        pty_id,
        crate::session_runtime::PendingProcess {
            ctrl_rx: rx,
            pty: Some(crate::session_runtime::PendingPty {
                cwd: cwd.map(str::to_string),
                env: env.to_vec(),
                master,
                slave,
            }),
        },
    );
    crate::session_runtime::push_effect_in(
        st,
        crate::session_runtime::Effect::Process(crate::session_runtime::ProcessEffect::Spawn {
            id: pty_id,
            cmd: crate::session_runtime::ProcessCmd::from(&spawn_cmd),
            pty: true,
        }),
    );
    crate::session_runtime::run_pending_effects(st);
    Ok(())
}

/// 核心侧打开内嵌终端的参数（`:term` / DAP `runInTerminal` 共用）。
pub struct TerminalOpenOptions<'a> {
    /// 展示用命令文本；`argv` 存在时仍作为终端标题/记录。
    pub cmd: &'a str,
    /// argv 形态（不经 shell）；None ⇒ 用 `cmd` 过平台 shell。
    pub argv: Option<&'a [String]>,
    pub cwd: Option<&'a str>,
    pub env: &'a [(String, Option<String>)],
    pub side: &'a str,
    pub size: u16,
    pub at: Option<&'a str>,
    /// 复用键（如 DAP `"dap"`）。
    pub reuse_key: Option<&'a str>,
    /// pty spawn 成功时回调 pid；失败则 `Err(exit_code)`。
    pub on_spawn: Option<SpawnResultCallback>,
}

/// Core `:term [cmd...]` 入口：启动 host pty 并入队 `OpenTerminal`。
/// 与 `helix.open_terminal` 共用同一套 pty/回调/桥接机制，但由核心命令直接调用，
/// 不走 JS 权限属主校验。
pub fn open_terminal_in(
    st: &HostState,
    cmd: &str,
    side: &str,
    size: u16,
    at: Option<&str>,
) -> Result<u64> {
    open_terminal_with_in(
        st,
        TerminalOpenOptions {
            cmd,
            argv: None,
            cwd: None,
            env: &[],
            side,
            size,
            at,
            reuse_key: None,
            on_spawn: None,
        },
    )
}

/// 带 argv/cwd/env 与 spawn 回调的核心终端入口（DAP `runInTerminal` 用）。
pub fn open_terminal_with_in(st: &HostState, opts: TerminalOpenOptions<'_>) -> Result<u64> {
    let TerminalOpenOptions {
        cmd,
        argv,
        cwd,
        env,
        side,
        size,
        at,
        reuse_key,
        on_spawn,
    } = opts;
    if cmd.trim().is_empty() {
        return Err(anyhow!("open_terminal: empty cmd"));
    }
    if let Some(argv) = argv {
        if argv.is_empty() {
            return Err(anyhow!("open_terminal: empty argv"));
        }
    }
    if !matches!(side, "right" | "left" | "bottom") {
        return Err(anyhow!("open_terminal: unknown side '{side}'"));
    }
    if !pty::is_supported() {
        return Err(anyhow!(
            "open_terminal: 本平台尚未实现伪终端（Windows 需要 ConPTY）"
        ));
    }
    let view_id = crate::state::next_terminal_view_id(st);
    let pty_id = crate::state::next_term_id(st);
    let bridge = crate::state::with_engine_in(st, |engine| -> Result<JsValue> {
        let factory = engine
            .eval(Source::from_bytes(
                "(function(vid) { return function(chunk) { helix.term_feed(vid, chunk); }; })",
            ))
            .map_err(|e| anyhow!("open_terminal: bridge factory: {e}"))?;
        let factory = factory
            .as_callable()
            .and_then(JsFunction::from_object)
            .ok_or_else(|| anyhow!("open_terminal: bridge factory not callable"))?;
        let bridge = factory
            .call(&JsValue::undefined(), &[JsValue::from(view_id)], engine)
            .map_err(|e| anyhow!("open_terminal: bridge: {e}"))?;
        Ok(bridge)
    })?;
    crate::state::register_term(st, pty_id, view_id, cmd.to_string());
    crate::state::with_terms(st, |m| {
        m.insert(
            pty_id,
            crate::types::TermCallbacks {
                on_chunk: bridge,
                on_exit: None,
                on_spawn: None,
            },
        )
    });
    let (tx, rx) = std::sync::mpsc::channel();
    st.term_workers.borrow_mut().insert(pty_id, tx);
    let (master, slave) = pty::open(pty::TermSize { rows: 24, cols: 80 })
        .map_err(|e| anyhow!("open_terminal: pty: {e}"))?;
    st.term_masters
        .borrow_mut()
        .insert(pty_id, master.resize_handle());
    if let Some(hook) = on_spawn {
        st.term_spawn_hooks.borrow_mut().insert(pty_id, hook);
    }
    let spawn_cmd = match argv {
        Some(argv) => crate::platform::Cmd::Argv(argv.to_vec()),
        None => crate::platform::Cmd::Shell(cmd.to_string()),
    };
    crate::session_runtime::store_pending_process(
        st,
        pty_id,
        crate::session_runtime::PendingProcess {
            ctrl_rx: rx,
            pty: Some(crate::session_runtime::PendingPty {
                cwd: cwd.map(str::to_string),
                env: env.to_vec(),
                master,
                slave,
            }),
        },
    );
    crate::session_runtime::push_effect_in(
        st,
        crate::session_runtime::Effect::Process(crate::session_runtime::ProcessEffect::Spawn {
            id: pty_id,
            cmd: crate::session_runtime::ProcessCmd::from(&spawn_cmd),
            pty: true,
        }),
    );
    crate::state::push_ui_request_in(
        st,
        UiRequest::OpenTerminal(OpenTerminalReq {
            view_id,
            pty_id,
            cmd: cmd.to_string(),
            argv: argv.map(|argv| argv.to_vec()),
            cwd: cwd.map(str::to_string),
            env: env.to_vec(),
            side: side.to_string(),
            size: size.max(1),
            at: at.map(str::to_string),
            owner: None,
            embed: None,
            reuse_key: reuse_key.map(str::to_string),
        }),
    );
    crate::session_runtime::run_pending_effects(st);
    Ok(view_id)
}

/// helix.term_feed(view_id, chunk)：把 PTY 输出块入队 TermFeed，由 helix-term 按 view_id
/// 找终端层喂进 vte 网格。层不存在时 helix-term 侧丢弃（feed 早于层 push 的竞态）。
pub(crate) fn js_term_feed(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let view_id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("term_feed: view_id must be a number"))?;
    let chunk: String = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("term_feed: chunk must be a string"))?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::TermFeed(TermFeedReq { view_id, chunk }),
    );
    Ok(JsValue::undefined())
}

/// helix.term_show(view_id, visible)：切换终端可见性。
/// 嵌入 `PluginPanel` 的终端隐藏时只是不渲染，pty 继续跑；同 pane host 中 `true`
/// 会把该子终端切为活动并聚焦该 pane；普通终端叶子忽略。
pub(crate) fn js_term_show(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let view_id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("term_show: view_id must be a number"))?;
    let visible: bool = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("term_show: visible must be a boolean"))?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::TermShow(TermShowReq { view_id, visible }),
    );
    Ok(JsValue::undefined())
}
pub(crate) fn js_term_clear(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let view_id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(context),
        UiRequest::TermClear(TermClearReq { view_id }),
    );
    Ok(JsValue::undefined())
}

/// helix.term_save(view_id, path?)：把终端全部内容（scrollback + 屏幕）导出到文件。
/// path 省略/空 → 默认 ~/.cache/helix/term-<view_id>.log（Rust 侧补全）。
pub(crate) fn js_term_save(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let view_id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let path: String = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .unwrap_or_default();
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::TermSave(TermSaveReq { view_id, path }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_resize_term(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let view_id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)?;
    let size: u16 = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(context),
        UiRequest::TermResize(TermResizeReq { view_id, size }),
    );
    Ok(JsValue::undefined())
}
/// 布局树 API：split(dir, {terminal:{cmd}} | {panel:{render,onKey}}) -> leaf_id（预分配）
/// `helix.read_file(path)` → 同步读取文本(**与 `read_dir` 对称**)。
///
/// **为什么需要它**:`helix-js` 原本只有 `read_file_async`(同步的仅 `read_dir`)⇒
/// 插件读文件被迫进异步;而**在命令处理函数里跑异步**会撞上引擎重入
/// (`with_engine_slot` 的 `borrow_mut`)。
/// 有同步版本后,插件管理这类"读—判断—写"的流程可以全程同步,**构造性地**避开那一类 ✗
pub(crate) fn js_read_file(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("read_file: path must be a string"))?;
    // C-2 检查点:读任意文件需要 `fs_read`
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(JsValue::from(JsString::from(text))),
        Err(e) => Err(crate::js_err(format!("read_file('{path}'): {e}"))),
    }
}

/// `helix.write_file(path, text)` → **同步写文本**(与 `read_file`/`read_dir` 对称)。
///
/// **为什么需要它**:`helix-js` 原本只有 `write_file_async` ⇒ 插件的"读—判断—写"流程被迫进异步;
/// 而**异步函数里的 throw 会变成 rejected promise**,在命令/加载上下文里**上不了状态栏** ✗
/// (集成用例 `plugin_js_api_remove_uninstalled` 就是这样卡住的)。
/// 有同步写之后,插件可**全程同步** ⇒ 错误能立即上屏 ✓,且 §14 的引擎重入在**所有**路径消失 ✓
pub(crate) fn js_write_file(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("write_file: path must be a string"))?;
    // C-2 检查点:写文件需要 `fs_write`
    let text: String = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("write_file: text must be a string"))?;
    // 父目录按需创建(与 `helix.write_plugin_file` 同款;manifest 的目录通常已存在)
    if let Some(parent) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match std::fs::write(&path, text) {
        Ok(()) => Ok(JsValue::undefined()),
        Err(e) => Err(crate::js_err(format!("write_file('{path}'): {e}"))),
    }
}

pub(crate) fn js_read_dir(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("read_dir: path must be a string"))?;
    // C-2 检查点:列目录需要 `fs_read`
    // 文件 → **空数组**（"没有子项"），而不是 ENOTDIR 报错：
    // 插件安装要用它区分「这是个文件（单文件安装）」与「路径非法」。
    // 目录不存在 / 权限不足 仍然报错（那才是真的非法路径）。
    let read = std::fs::read_dir(&path);
    let mut entries: Vec<(String, bool, String)> = match read {
        Ok(rd) => rd
            .filter_map(|entry| {
                let entry = entry.ok()?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                let full = entry.path().to_string_lossy().into_owned();
                Some((name, is_dir, full))
            })
            .collect(),
        Err(_) if std::path::Path::new(&path).is_file() => Vec::new(),
        Err(e) => return Err(crate::js_err(format!("read_dir('{path}'): {e}"))),
    };
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let arr = JsArray::new(ctx)?;
    for (name, is_dir, path) in entries {
        let obj = ObjectInitializer::new(ctx)
            .property(
                JsString::from("name"),
                JsValue::from(JsString::from(name)),
                Attribute::all(),
            )
            .property(
                JsString::from("is_dir"),
                JsValue::from(is_dir),
                Attribute::all(),
            )
            .property(
                JsString::from("path"),
                JsValue::from(JsString::from(path)),
                Attribute::all(),
            )
            .build();
        arr.push(JsValue::from(obj), ctx)?;
    }
    Ok(JsValue::from(arr))
}

/// 入队 OpenFile（path 字符串校验；第二参数可选 { row, col } 字符坐标定位）
pub(crate) fn js_open_file(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("open_file: path must be a string"))?;
    let (row, col, scratch) = match args.get(1) {
        Some(obj) if obj.is_object() => {
            let o = obj.as_object().unwrap();
            let row = opt_u16(&o.get(JsString::from("row"), ctx)?, ctx, "row")?;
            let col = opt_u16(&o.get(JsString::from("col"), ctx)?, ctx, "col")?;
            // scratch:打开但不绑定路径(内置内容型插件用,见 types::OpenScratchFile)
            let scratch = o
                .get(JsString::from("scratch"), ctx)?
                .as_boolean()
                .unwrap_or(false);
            (row, col, scratch)
        }
        _ => (None, None, false),
    };
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        if scratch {
            UiRequest::OpenScratchFile(OpenScratchFileReq { path })
        } else {
            UiRequest::OpenFile(OpenFileReq { path, row, col })
        },
    );
    Ok(JsValue::undefined())
}

/// 入队 MovePanel（id 数字 + side 白名单校验）
pub(crate) fn js_move_panel(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("move_panel: id must be a number"))?;
    let side: String = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("move_panel: side must be a string"))?;
    if !PANEL_SIDES.contains(&side.as_str()) {
        return Err(crate::js_err(format!(
            "move_panel: unknown side '{side}' (expected right|left|bottom)"
        )));
    }
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::MovePanel(MovePanelReq { id, side }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_set_buffer_icon(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let undefined = JsValue::undefined();
    let hook = args.first().unwrap_or(&undefined);
    if !hook.is_callable() {
        return Err(crate::js_err("set_buffer_icon: expected a function"));
    }
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_BUFFER_ICON),
    );
    crate::state::with_buffer_icon_hook(crate::host::host_state(ctx), |h| *h = Some(hook.clone()));
    Ok(JsValue::undefined())
}

pub(crate) fn js_set_completion_icon(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let undefined = JsValue::undefined();
    let hook = args.first().unwrap_or(&undefined);
    if !hook.is_callable() {
        return Err(crate::js_err("set_completion_icon: expected a function"));
    }
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_COMPLETION_ICON),
    );
    *crate::host::host_state(ctx)
        .completion_icon_hook
        .borrow_mut() = Some(hook.clone());
    Ok(JsValue::undefined())
}

/// 读对象可选字符串字段：null/undefined → None；非字符串 → Err
pub(crate) fn obj_opt_str(
    obj: &JsObject,
    key: &str,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Option<String>> {
    let v = obj.get(JsString::from(key), ctx)?;
    if v.is_null_or_undefined() {
        return Ok(None);
    }
    let s: String = v
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: '{key}' must be a string")))?;
    Ok(Some(s))
}

/// 读对象可选 u16 字段：null/undefined → None；必须是 [0, u16::MAX] 整数
pub(crate) fn obj_opt_u16(
    obj: &JsObject,
    key: &str,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Option<u16>> {
    let v = obj.get(JsString::from(key), ctx)?;
    if v.is_null_or_undefined() {
        return Ok(None);
    }
    let n: f64 = v
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: '{key}' must be a number")))?;
    if !n.is_finite() || n < 0.0 || n > u16::MAX as f64 || n.fract() != 0.0 {
        return Err(crate::js_err(format!(
            "{api}: '{key}' must be an integer in [0, {}]",
            u16::MAX
        )));
    }
    Ok(Some(n as u16))
}

/// 读对象可选布尔字段：null/undefined → None；非布尔 → Err
pub(crate) fn obj_opt_bool(
    obj: &JsObject,
    key: &str,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Option<bool>> {
    let v = obj.get(JsString::from(key), ctx)?;
    if v.is_null_or_undefined() {
        return Ok(None);
    }
    let b: bool = v
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: '{key}' expects a boolean")))?;
    Ok(Some(b))
}

/// helix.el(type, arg, opts)：构造组件节点数据对象 {type, ...}，实际解析在 render 时递归进行。
/// type 白名单：text（arg=文本字符串，opts={style,width}）/ row、col（arg=子节点数组，opts={gap}）
/// / scroll（arg=子节点数组，opts={height}）。只做浅层校验（子节点对象合法性由 parse_node 递归检查）。
pub(crate) fn js_el(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let api = "helix.el";
    let type_: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: 'type' must be a string")))?;
    let arg = args.get(1).cloned().unwrap_or(JsValue::undefined());
    let opts = args.get(2).filter(|o| !o.is_null_or_undefined());
    // 先收集字段再一次性建对象：builder 持有 &mut ctx，中途再借 ctx 会冲突
    let mut props: Vec<(String, JsValue)> =
        vec![("type".into(), JsString::from(type_.clone()).into())];
    // 每种元素只做"校验 + 收字段",建对象统一在下面(见各 `el_*_props`)
    props.extend(match type_.as_str() {
        "text" => el_text_props(&arg, opts, ctx, api)?,
        "button" => el_button_props(&arg, opts, ctx, api)?,
        "input" => el_input_props(&arg, ctx, api)?,
        "box" => el_box_props(&arg, opts, ctx, api)?,
        "row" | "col" | "scroll" => el_container_props(&arg, opts, ctx, api, &type_)?,
        other => {
            return Err(crate::js_err(format!(
                "{api}: unknown type '{other}' (expected text|row|col|scroll|box|button|input)"
            )));
        }
    });
    let mut builder = ObjectInitializer::new(ctx);
    for (k, v) in props {
        builder.property(JsString::from(k), v, Attribute::all());
    }
    Ok(builder.build().into())
}

/// 选项对象:缺省 ⇒ `Ok(None)`;不是对象 ⇒ 报错(各元素共用同一句文案)
fn el_opts_obj(
    opts: Option<&JsValue>,
    api: &str,
) -> boa_engine::JsResult<Option<boa_engine::JsObject>> {
    match opts {
        Some(o) => match o.as_object() {
            Some(obj) => Ok(Some(obj)),
            None => Err(crate::js_err(format!("{api}: options must be an object"))),
        },
        None => Ok(None),
    }
}

/// 把对象上若干"存在就带上"的字段搬进 props(值解析交给 `parse_node`)
fn take_opt_props(
    obj: &boa_engine::JsObject,
    ctx: &mut Context,
    keys: &[&str],
    props: &mut Vec<(String, JsValue)>,
) -> boa_engine::JsResult<()> {
    for key in keys {
        let v = obj.get(JsString::from(*key), ctx)?;
        if !v.is_null_or_undefined() {
            props.push(((*key).to_string(), v));
        }
    }
    Ok(())
}

/// `helix.el("text", string|segments, {style,width,flex,wrap})`
fn el_text_props(
    arg: &JsValue,
    opts: Option<&JsValue>,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Vec<(String, JsValue)>> {
    // text 可为字符串或富文本段数组([{text, style}, ...]);两者都直通给 parse_node
    if arg.try_js_into::<String>(ctx).is_err()
        && arg
            .try_js_into::<boa_engine::object::builtins::JsArray>(ctx)
            .is_err()
    {
        return Err(crate::js_err(format!(
            "{api}: 'text' expects a string or an array of segments"
        )));
    }
    let mut props = vec![("text".to_string(), arg.clone())];
    if let Some(obj) = el_opts_obj(opts, api)? {
        if let Some(style) = obj_opt_str(&obj, "style", ctx, api)? {
            props.push(("style".into(), JsString::from(style).into()));
        }
        for key in ["width", "flex"] {
            if let Some(v) = obj_opt_u16(&obj, key, ctx, api)? {
                props.push((key.into(), JsValue::from(v)));
            }
        }
        if let Some(wrap) = obj_opt_bool(&obj, "wrap", ctx, api)? {
            props.push(("wrap".into(), JsValue::from(wrap)));
        }
    }
    Ok(props)
}

/// `helix.el("button", label, {id (必填), onPress, onKey, style, width, flex})`
fn el_button_props(
    arg: &JsValue,
    opts: Option<&JsValue>,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Vec<(String, JsValue)>> {
    let mut props = vec![("text".to_string(), arg.clone())];
    let Some(obj) = el_opts_obj(opts, api)? else {
        return Err(crate::js_err(format!(
            "{api}: 'button' requires options with 'id'"
        )));
    };
    let id_val = obj.get(JsString::from("id"), ctx)?;
    if id_val.try_js_into::<String>(ctx).is_err() {
        return Err(crate::js_err(format!(
            "{api}: 'button' requires an 'id' string"
        )));
    }
    props.push(("id".into(), id_val));
    take_opt_props(
        &obj,
        ctx,
        &["onPress", "onKey", "style", "width", "flex"],
        &mut props,
    )?;
    Ok(props)
}

/// `helix.el("input", {id (必填), value, onKey, onPress, width, flex})`
fn el_input_props(
    arg: &JsValue,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Vec<(String, JsValue)>> {
    let obj = arg
        .as_object()
        .ok_or_else(|| crate::js_err(format!("{api}: 'input' expects an options object")))?;
    let id_val = obj.get(JsString::from("id"), ctx)?;
    if id_val.try_js_into::<String>(ctx).is_err() {
        return Err(crate::js_err(format!(
            "{api}: 'input' requires an 'id' string"
        )));
    }
    let mut props = vec![
        ("id".to_string(), id_val),
        ("value".to_string(), obj.get(JsString::from("value"), ctx)?),
    ];
    // ⚠ 白名单漏一项 = 该属性被**静默丢弃**：`onChange`/`multiline` 曾在这里缺席，
    // 于是文档里写的"引擎权威值 + onChange 回写""multiline 换行"从未生效（实测：
    // 弹窗输入框永远拿不到 onChange，值停在初始值）。新增 input 属性务必加进来。
    take_opt_props(
        &obj,
        ctx,
        &[
            "onKey",
            "onPress",
            "onChange",
            "multiline",
            "width",
            "flex",
            "style",
        ],
        &mut props,
    )?;
    Ok(props)
}

/// `helix.el("box", [children], {border, title, style, width, height, flex})`
fn el_box_props(
    arg: &JsValue,
    opts: Option<&JsValue>,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Vec<(String, JsValue)>> {
    let _: JsArray = arg
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: 'box' expects an array of nodes")))?;
    let mut props = vec![("children".to_string(), arg.clone())];
    if let Some(obj) = el_opts_obj(opts, api)? {
        take_opt_props(&obj, ctx, &["border", "title", "style"], &mut props)?;
        for key in ["width", "height", "flex"] {
            if let Some(v) = obj_opt_u16(&obj, key, ctx, api)? {
                props.push((key.into(), JsValue::from(v)));
            }
        }
    }
    Ok(props)
}

/// `helix.el("row"|"col"|"scroll", [children], opts)`
fn el_container_props(
    arg: &JsValue,
    opts: Option<&JsValue>,
    ctx: &mut Context,
    api: &str,
    type_: &str,
) -> boa_engine::JsResult<Vec<(String, JsValue)>> {
    let _: JsArray = arg
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: '{type_}' expects an array of nodes")))?;
    let mut props = vec![("children".to_string(), arg.clone())];
    let Some(obj) = el_opts_obj(opts, api)? else {
        return Ok(props);
    };
    // scroll 用 height/offset;row/col 用 gap/flex
    let is_scroll = type_ == "scroll";
    let size_key = if is_scroll { "height" } else { "gap" };
    if let Some(v) = obj_opt_u16(&obj, size_key, ctx, api)? {
        props.push((size_key.to_string(), JsValue::from(v)));
    }
    let extra_key = if is_scroll { "offset" } else { "flex" };
    if let Some(v) = obj_opt_u16(&obj, extra_key, ctx, api)? {
        props.push((extra_key.to_string(), JsValue::from(v)));
    }
    Ok(props)
}

/// 取走并清空 UI 请求队列
/// 解析 render 返回数组的一个元素：对象（含 text 属性）→ StyledLine{text, style}；字符串 → (text, None)；否则 Err
fn parse_line_item(
    item: &JsValue,
    ctx: &mut Context,
    what: &str,
    i: usize,
) -> boa_engine::JsResult<StyledLine> {
    if let Some(obj) = item.as_object() {
        let text: String = obj
            .get(JsString::from("text"), ctx)?
            .try_js_into(ctx)
            .map_err(|_| {
                crate::js_err(format!(
                    "{what} render line {i}: object must have a string 'text' property"
                ))
            })?;
        let style = obj.get(JsString::from("style"), ctx)?;
        let style = if style.is_null_or_undefined() {
            None
        } else {
            Some(style.try_js_into::<String>(ctx).map_err(|_| {
                crate::js_err(format!("{what} render line {i}: 'style' must be a string"))
            })?)
        };
        Ok(match style {
            Some(style) => StyledLine::styled(text, style),
            None => StyledLine::plain(text),
        })
    } else if let Ok(text) = item.try_js_into::<String>(ctx) {
        Ok(StyledLine::plain(text))
    } else {
        Err(crate::js_err(format!(
            "{what} render line {i} must be a string or an object with 'text'"
        )))
    }
}

/// 把 render 回调返回值转成 keyed `UiNode`：数组 → 每行一个 text 子节点的 Col；
/// 单对象（含 type）→ 组件树。数组也是对象，数组判断在前。what 用于错误消息。
pub(crate) fn content_from_value(
    _st: &HostState,
    value: &JsValue,
    engine: &mut Context,
    id: u64,
    what: &str,
) -> Result<helix_protocol::UiNode> {
    if let Ok(arr) = value.try_js_into::<JsArray>(engine) {
        let len: usize = arr
            .get(JsString::from("length"), engine)
            .map_err(|e| anyhow!("{what} length read failed: {e}"))?
            .try_js_into(engine)
            .map_err(|e| anyhow!("{what} render length invalid: {e}"))?;
        let mut lines = Vec::with_capacity(len);
        for i in 0..len {
            let item = arr
                .get(i, engine)
                .map_err(|e| anyhow!("{what} render line {i} read failed: {e}"))?;
            let line = parse_line_item(&item, engine, what, i)
                .map_err(|e| anyhow!("{what} render failed: {e}"))?;
            let spans: Vec<helix_protocol::UiTextSpan> = line
                .spans
                .into_iter()
                .map(|span| helix_protocol::UiTextSpan {
                    text: span.text,
                    style: span.style,
                })
                .collect();
            let key = format!("root/line{i}");
            let kind = if spans.len() <= 1 {
                helix_protocol::UiNodeKind::Text {
                    text: spans
                        .first()
                        .map(|span| span.text.clone())
                        .unwrap_or_default(),
                    style: spans.first().and_then(|span| span.style.clone()),
                }
            } else {
                helix_protocol::UiNodeKind::RichText { spans }
            };
            lines.push(helix_protocol::UiNode::new(key, kind));
        }
        Ok(
            helix_protocol::UiNode::new("root", helix_protocol::UiNodeKind::Col { gap: 0 })
                .with_children(lines),
        )
    } else if let Some(obj) = value.as_object() {
        let has_type = obj
            .has_own_property(JsString::from("type"), engine)
            .map_err(|e| anyhow!("{what} type read failed: {e}"))?;
        if has_type {
            parse_node(value, engine, id, what, "root")
                .map_err(|e| anyhow!("{what} render failed: {e}"))
        } else {
            Err(anyhow!(
                "{what} render must return an array of strings/styled objects, or a node object with 'type'"
            ))
        }
    } else {
        Err(anyhow!(
            "{what} render must return an array of strings/styled objects, or a node object with 'type'"
        ))
    }
}

/// 调 JS render 回调，返回 keyed `UiNode` 树（数组 → 行 Col；单节点对象 → 组件树）。
/// 只在显式刷新/组件渲染边界调用，不是绘制路径入口。
fn evaluate_surface_node(
    st: &HostState,
    id: u64,
    width: u16,
    height: u16,
    focus: Option<&str>,
    previous: Option<helix_protocol::UiNode>,
) -> std::result::Result<helix_protocol::UiNode, String> {
    if let Some(content) = crate::dialog::native_dialog_content(st, id, (width, height)) {
        return Ok(content);
    }
    crate::state::with_engine_in(st, |engine| {
        let render = crate::state::with_popups(st, |p| p.get(&id).map(|cb| cb.render.clone()))
            .ok_or_else(|| format!("popup {id} not open"))?;
        let ctx_obj = ObjectInitializer::new(engine)
            .property(JsString::from("width"), width, Attribute::all())
            .property(JsString::from("height"), height, Attribute::all())
            .build();
        let func = render
            .as_callable()
            .and_then(JsFunction::from_object)
            .ok_or_else(|| format!("popup {id} render is not a function"))?;
        let undefined = JsValue::undefined();
        // render(focus, ctx)：focus 为当前焦点节点 id（JS 侧据此渲染焦点样式）
        let focus_arg = match focus {
            Some(f) => JsValue::from(JsString::from(f.to_string())),
            None => JsValue::null(),
        };
        let value: JsValue = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::popup(id),
            || func.call(&undefined, &[focus_arg, JsValue::from(ctx_obj)], engine),
        )
        .map_err(|e| format!("popup {id} render failed: {e}"))?;

        // 脏渲染协议(插件声明式):返回**显式 `null`** = "自上次以来无变化" ⇒ 复用上次解析好的
        // Content,跳过本次转换与分配。⚠️ 只认 `null`:`undefined` 仍按原样报错。
        if value.is_null() {
            return previous.ok_or_else(|| {
                format!(
                    "popup {id} render returned null, but there is no previous content \
                     to reuse —— 脏协议里 null 意为\"无变化\",首次(或内容被清空后)必须真的给出内容"
                )
            });
        }
        content_from_value(st, &value, engine, id, &format!("popup {id}"))
            .map_err(|e| format!("{e:#}"))
    })
}

/// 组件渲染入口（`set_component_render` 钩子，例如 tabbar/终端标题条）。
pub fn render_component(
    st: &HostState,
    id: u64,
    width: u16,
    height: u16,
    focus: Option<&str>,
) -> Result<helix_protocol::UiNode> {
    let previous = crate::state::with_popups(st, |p| p.get(&id).and_then(|cb| cb.last.clone()));
    let content = evaluate_surface_node(st, id, width, height, focus, previous)
        .map_err(anyhow::Error::msg)?;
    crate::state::with_popups(st, |p| {
        if let Some(cb) = p.get_mut(&id) {
            cb.last = Some(content.clone());
        }
    });
    Ok(content)
}

/// 同 [`render_component`],但**允许命中"跳过 JS 调用"的缓存** —— 仅当该 id 注册时声明过
/// `{ pure: true }`(渲染只依赖宿主传入的输入)。
///
/// `signature` 必须覆盖**调用方喂给该渲染器的全部输入**(例如 picker 的状态摘要字符串);
/// 宿主另把 `width/height/focus` 一起算进键。命中 ⇒ 直接返回上次解析好的 Content,**不调 JS**。
/// 未声明 `pure` ⇒ 退化为逐帧真渲染(与 `render_component` 完全一致)。
pub fn render_component_cached(
    st: &HostState,
    id: u64,
    width: u16,
    height: u16,
    focus: Option<&str>,
    signature: &str,
) -> Result<helix_protocol::UiNode> {
    let pure = crate::state::with_popups(st, |p| p.get(&id).map(|cb| cb.pure).unwrap_or(false));
    if !pure {
        return render_component(st, id, width, height, focus);
    }
    // 键 = 尺寸 + focus + 调用方签名;分隔符用 \u{1}(普通 `|` 可能出现在签名里)
    const SEP: char = '\u{1}';
    let key = format!(
        "{width}x{height}{SEP}{}{SEP}{signature}",
        focus.unwrap_or("")
    );
    let hit = crate::state::with_popups(st, |p| {
        p.get(&id).and_then(|cb| match (&cb.last_key, &cb.last) {
            (Some(k), Some(c)) if k == &key => Some(c.clone()),
            _ => None,
        })
    });
    if let Some(content) = hit {
        return Ok(content);
    }
    let content = render_component(st, id, width, height, focus)?;
    crate::state::with_popups(st, |p| {
        if let Some(cb) = p.get_mut(&id) {
            cb.last_key = Some(key);
            cb.last = Some(content.clone());
        }
    });
    Ok(content)
}

/// 该 id 是否注册了渲染回调(**只查注册表,不调 JS**)。
pub fn has_component_render_in(st: &HostState, id: u64) -> bool {
    crate::state::with_popups(st, |p| {
        p.get(&id)
            .map(|cb| cb.render.as_callable().is_some())
            .unwrap_or(false)
    })
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn has_component_render(id: u64) -> bool {
    crate::state::try_with_popups(|p| {
        p.get(&id)
            .map(|cb| cb.render.as_callable().is_some())
            .unwrap_or(false)
    })
    .unwrap_or(false)
}

/// 当前仍然打开的 popup/panel 表面 id（升序）；组件钩子不计入。
pub fn popup_ids_in(st: &HostState) -> Vec<u64> {
    let mut ids = crate::state::with_popups(st, |p| {
        p.iter()
            .filter(|(_, cb)| cb.is_surface)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>()
    });
    ids.sort_unstable();
    ids
}

fn viewport_frame_key(width: u16, height: u16, focus: Option<&str>) -> String {
    format!("{width}x{height}\u{1}{}", focus.unwrap_or(""))
}

/// 绘制路径读取的最近一次表面帧快照（不执行 JS）。
#[derive(Clone, Debug)]
pub struct SurfaceFrame {
    pub revision: u64,
    pub tree: Option<helix_protocol::UiNode>,
    pub error: Option<String>,
}

pub fn cached_surface_frame_in(st: &HostState, id: u64) -> Option<SurfaceFrame> {
    crate::state::with_popups(st, |p| {
        p.get(&id).and_then(|cb| {
            cb.frame.as_ref().map(|frame| SurfaceFrame {
                revision: frame.revision,
                tree: frame.tree.clone(),
                error: frame.error.clone(),
            })
        })
    })
}

/// 记录表面实际视口/焦点；返回是否发生变化。变化会在下一次刷新边界触发重新求值。
pub fn note_surface_viewport_in(
    st: &HostState,
    id: u64,
    width: u16,
    height: u16,
    focus: Option<&str>,
) -> bool {
    let next = (width, height, focus.map(str::to_string));
    crate::state::with_popups(st, |p| {
        let Some(cb) = p.get_mut(&id) else {
            return false;
        };
        let changed = cb.viewport.as_ref() != Some(&next);
        if changed {
            cb.viewport = Some(next);
        }
        changed
    })
}

/// 显式标记某表面在下个刷新边界重新求值（用于非 JS 状态变化，如原生对话框导航）。
pub fn mark_surface_dirty_in(st: &HostState, id: u64) {
    crate::state::with_popups(st, |p| {
        if let Some(cb) = p.get_mut(&id) {
            cb.dirty = true;
        }
    });
}

/// 更新表面的焦点输入（不改变已记录的视口尺寸）；变化时标脏。
pub fn note_surface_focus_in(st: &HostState, id: u64, focus: Option<&str>) -> bool {
    let (vw, vh) = crate::viewport_snapshot_in(st);
    crate::state::with_popups(st, |p| {
        let Some(cb) = p.get_mut(&id) else {
            return false;
        };
        let (w, h, _) = cb
            .viewport
            .clone()
            .unwrap_or_else(|| (vw.max(1), vh.max(1), None));
        let next = (w, h, focus.map(str::to_string));
        if cb.viewport.as_ref() == Some(&next) {
            return false;
        }
        cb.viewport = Some(next);
        cb.dirty = true;
        true
    })
}

/// 在状态变化/动作处理后求值一个表面并写入帧缓存。
/// 返回最新树；失败时保留上一棵好树并记录错误。
pub fn refresh_surface_frame_in(
    st: &HostState,
    id: u64,
    width: u16,
    height: u16,
    focus: Option<&str>,
) -> std::result::Result<helix_protocol::UiNode, String> {
    let key = viewport_frame_key(width, height, focus);
    let previous = crate::state::with_popups(st, |p| {
        p.get(&id)
            .and_then(|cb| cb.frame.as_ref().and_then(|f| f.tree.clone()))
    });
    let result = evaluate_surface_node(st, id, width, height, focus, previous);
    let epoch = st.js_epoch.get();
    crate::state::with_popups(st, |p| {
        let Some(cb) = p.get_mut(&id) else {
            return;
        };
        let prev = cb.frame.clone();
        let prev_rev = prev.as_ref().map(|f| f.revision).unwrap_or(0);
        match &result {
            Ok(tree) => {
                let tree_changed = prev.as_ref().and_then(|f| f.tree.as_ref()) != Some(tree);
                let changed = tree_changed
                    || prev
                        .as_ref()
                        .is_none_or(|f| f.tree.is_none() || f.error.is_some());
                let rev = if changed {
                    prev_rev.saturating_add(1)
                } else {
                    prev_rev
                };
                cb.frame = Some(CachedSurfaceFrame {
                    viewport_key: key,
                    tree: Some(tree.clone()),
                    error: None,
                    revision: rev,
                });
            }
            Err(error) => {
                let prev_tree = prev.as_ref().and_then(|f| f.tree.clone());
                let changed = prev.as_ref().is_none_or(|f| {
                    f.error.as_deref() != Some(error.as_str()) || f.viewport_key != key
                });
                let rev = if changed {
                    prev_rev.saturating_add(1)
                } else {
                    prev_rev
                };
                cb.frame = Some(CachedSurfaceFrame {
                    viewport_key: key,
                    tree: prev_tree,
                    error: Some(error.clone()),
                    revision: rev,
                });
            }
        }
        cb.dirty = false;
        cb.refreshed_epoch = epoch;
    });
    result
}

/// 刷新所有陈旧表面（JS 状态变化或视口/焦点变化）。返回是否求值过任何表面。
pub fn refresh_surface_frames_in(st: &HostState) -> bool {
    let ids = popup_ids_in(st);
    let epoch = st.js_epoch.get();
    let mut any = false;
    for id in ids {
        let Some((width, height, focus, stale)) = crate::state::with_popups(st, |p| {
            p.get(&id).filter(|cb| cb.is_surface).map(|cb| {
                let (width, height, focus) = cb.viewport.clone().unwrap_or_else(|| {
                    let (vw, vh) = crate::viewport_snapshot_in(st);
                    (vw.max(1), vh.max(1), None)
                });
                let key = viewport_frame_key(width, height, focus.as_deref());
                let stale = cb.dirty
                    || cb.refreshed_epoch != epoch
                    || cb
                        .frame
                        .as_ref()
                        .map(|f| f.viewport_key != key)
                        .unwrap_or(true);
                (width, height, focus, stale)
            })
        }) else {
            continue;
        };
        if !stale {
            continue;
        }
        let _ = refresh_surface_frame_in(st, id, width, height, focus.as_deref());
        any = true;
    }
    let final_epoch = st.js_epoch.get();
    crate::state::with_popups(st, |p| {
        for cb in p.values_mut() {
            if cb.is_surface {
                cb.refreshed_epoch = final_epoch;
            }
        }
    });
    any
}

/// 递归解析节点对象 → keyed `UiNode`。type 白名单 + 字段校验（text 必需；style/width/gap/height 可选）。
/// key 优先取节点 `id`，否则用树路径（`root/0/1`）；what 用于错误消息。
fn parse_node(
    value: &JsValue,
    ctx: &mut Context,
    view_id: u64,
    what: &str,
    key_path: &str,
) -> boa_engine::JsResult<helix_protocol::UiNode> {
    let api = format!("{what} render");
    let obj = value
        .as_object()
        .ok_or_else(|| crate::js_err(format!("{api}: node must be an object with 'type'")))?;
    let type_: String = obj
        .get(JsString::from("type"), ctx)?
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: node 'type' must be a string")))?;
    match type_.as_str() {
        "text" => node_text(&obj, ctx, view_id, &api, key_path),
        "row" | "col" => {
            let id = obj_opt_str(&obj, "id", ctx, &api)?;
            let key = id.unwrap_or_else(|| key_path.to_string());
            let children = parse_children(&obj, ctx, view_id, what, &key)?;
            let gap = obj_opt_u16(&obj, "gap", ctx, &api)?.unwrap_or(0);
            let layout = helix_protocol::UiNodeLayout {
                width: None,
                flex: obj_opt_u16(&obj, "flex", ctx, &api)?,
                wrap: false,
                multiline: false,
            };
            let kind = if type_ == "row" {
                helix_protocol::UiNodeKind::Row { gap }
            } else {
                helix_protocol::UiNodeKind::Col { gap }
            };
            Ok(helix_protocol::UiNode::new(key, kind)
                .with_layout(layout)
                .with_children(children))
        }
        "box" => node_box(&obj, ctx, view_id, what, &api, key_path),
        "scroll" => {
            let id = obj_opt_str(&obj, "id", ctx, &api)?;
            let key = id.unwrap_or_else(|| key_path.to_string());
            let children = parse_children(&obj, ctx, view_id, what, &key)?;
            let height = obj_opt_u16(&obj, "height", ctx, &api)?.unwrap_or(0);
            let offset = obj_opt_u16(&obj, "offset", ctx, &api)?;
            Ok(helix_protocol::UiNode::new(
                key,
                helix_protocol::UiNodeKind::Scroll { height, offset },
            )
            .with_children(children))
        }
        "button" => {
            let node_id: String = obj
                .get(JsString::from("id"), ctx)?
                .try_js_into(ctx)
                .map_err(|_| {
                    crate::js_err(format!("{api}: button node must have a string 'id'"))
                })?;
            let label = parse_text_spans(&obj, ctx, &api)?;
            let label_text = label
                .iter()
                .map(|span| span.text.as_str())
                .collect::<String>();
            register_node_handlers(&obj, ctx, view_id, Some(&node_id))?;
            let layout = helix_protocol::UiNodeLayout {
                width: obj_opt_u16(&obj, "width", ctx, &api)?,
                flex: obj_opt_u16(&obj, "flex", ctx, &api)?,
                wrap: false,
                multiline: false,
            };
            let style = obj_opt_str(&obj, "style", ctx, &api)?;
            let disabled = obj_opt_bool(&obj, "disabled", ctx, &api)?.unwrap_or(false);
            Ok(helix_protocol::UiNode::new(
                node_id,
                helix_protocol::UiNodeKind::Button {
                    label: label_text,
                    disabled,
                    style,
                },
            )
            .with_layout(layout))
        }
        "input" => node_input(&obj, ctx, view_id, &api),
        other => Err(crate::js_err(format!(
            "{api}: unknown node type '{other}' (expected text|row|col|scroll|button|input)"
        ))),
    }
}

/// `text` 节点:字符串或富文本段数组 → `Text` / `RichText`
fn node_text(
    obj: &boa_engine::JsObject,
    ctx: &mut Context,
    view_id: u64,
    api: &str,
    key_path: &str,
) -> boa_engine::JsResult<helix_protocol::UiNode> {
    let spans = parse_text_spans(obj, ctx, api)?;
    let width = obj_opt_u16(obj, "width", ctx, api)?;
    let node_id = obj_opt_str(obj, "id", ctx, api)?;
    register_node_handlers(obj, ctx, view_id, node_id.as_deref())?;
    let flex = obj_opt_u16(obj, "flex", ctx, api)?;
    let wrap = obj_opt_bool(obj, "wrap", ctx, api)?.unwrap_or(false);
    let key = node_id.unwrap_or_else(|| key_path.to_string());
    let kind = if spans.len() <= 1 {
        helix_protocol::UiNodeKind::Text {
            text: spans
                .first()
                .map(|span| span.text.clone())
                .unwrap_or_default(),
            style: spans.first().and_then(|span| span.style.clone()),
        }
    } else {
        helix_protocol::UiNodeKind::RichText { spans }
    };
    Ok(
        helix_protocol::UiNode::new(key, kind).with_layout(helix_protocol::UiNodeLayout {
            width,
            flex,
            wrap,
            multiline: false,
        }),
    )
}

/// `box` 节点:children + 边框/标题/尺寸
fn node_box(
    obj: &boa_engine::JsObject,
    ctx: &mut Context,
    view_id: u64,
    what: &str,
    api: &str,
    key_path: &str,
) -> boa_engine::JsResult<helix_protocol::UiNode> {
    let id = obj_opt_str(obj, "id", ctx, api)?;
    let key = id.unwrap_or_else(|| key_path.to_string());
    let children = parse_children(obj, ctx, view_id, what, &key)?;
    let border = match obj_opt_str(obj, "border", ctx, api)? {
        Some(s) => {
            if !matches!(s.as_str(), "plain" | "round" | "double" | "thick" | "none") {
                return Err(crate::js_err(format!(
                    "{api}: box 'border' must be plain|round|double|thick|none"
                )));
            }
            Some(s)
        }
        None => Some("plain".to_string()),
    };
    let style = obj_opt_str(obj, "style", ctx, api)?;
    let title = {
        let v = obj.get(JsString::from("title"), ctx)?;
        if v.is_null_or_undefined() {
            Vec::new()
        } else if let Ok(s) = v.try_js_into::<String>(ctx) {
            vec![helix_protocol::UiTextSpan {
                text: s,
                style: style.clone(),
            }]
        } else {
            let arr = v
                .try_js_into::<boa_engine::object::builtins::JsArray>(ctx)
                .map_err(|_| {
                    crate::js_err(format!(
                        "{api}: box 'title' must be a string or segment array"
                    ))
                })?;
            let len: usize = arr.get(JsString::from("length"), ctx)?.try_js_into(ctx)?;
            let mut spans = Vec::new();
            for i in 0..len {
                let item = arr.get(i, ctx)?;
                let o = item.as_object().ok_or_else(|| {
                    crate::js_err(format!("{api}: box title segments must be objects"))
                })?;
                let t: String = o
                    .get(JsString::from("text"), ctx)?
                    .try_js_into(ctx)
                    .map_err(|_| crate::js_err(format!("{api}: title segment needs 'text'")))?;
                spans.push(helix_protocol::UiTextSpan {
                    text: t,
                    style: obj_opt_str(&o, "style", ctx, api)?.or_else(|| style.clone()),
                });
            }
            spans
        }
    };
    let layout = helix_protocol::UiNodeLayout {
        width: None,
        flex: obj_opt_u16(obj, "flex", ctx, api)?,
        wrap: false,
        multiline: false,
    };
    Ok(helix_protocol::UiNode::new(
        key,
        helix_protocol::UiNodeKind::Box {
            border,
            title,
            style,
            width: obj_opt_u16(obj, "width", ctx, api)?,
            height: obj_opt_u16(obj, "height", ctx, api)?,
        },
    )
    .with_layout(layout)
    .with_children(children))
}

/// `input` 节点:引擎权威的输入状态(首次用 JS 传值初始化,之后以宿主状态为准)
fn node_input(
    obj: &boa_engine::JsObject,
    ctx: &mut Context,
    view_id: u64,
    api: &str,
) -> boa_engine::JsResult<helix_protocol::UiNode> {
    let node_id: String = obj
        .get(JsString::from("id"), ctx)?
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: input node must have a string 'id'")))?;
    let js_value: String = obj
        .get(JsString::from("value"), ctx)?
        .try_js_into(ctx)
        .unwrap_or_default();
    let width = obj_opt_u16(obj, "width", ctx, api)?;
    register_node_handlers(obj, ctx, view_id, Some(&node_id))?;
    let flex = obj_opt_u16(obj, "flex", ctx, api)?;
    let multiline_param = obj_opt_bool(obj, "multiline", ctx, api)?.unwrap_or(false);
    let st = crate::host::host_state(ctx);
    let (value, cursor, multiline) = {
        crate::input::with_input_states(st, |m| match m.entry((view_id, node_id.clone())) {
            std::collections::hash_map::Entry::Occupied(e) => {
                let s = e.get();
                (s.value.clone(), s.cursor, s.multiline)
            }
            std::collections::hash_map::Entry::Vacant(e) => {
                let c = js_value.chars().count();
                e.insert(InputState {
                    value: js_value.clone(),
                    cursor: c,
                    multiline: multiline_param,
                });
                (js_value.clone(), c, multiline_param)
            }
        })
    };
    let style = obj_opt_str(obj, "style", ctx, api)?;
    Ok(helix_protocol::UiNode::new(
        node_id,
        helix_protocol::UiNodeKind::Input {
            value,
            cursor,
            focused: false,
            style,
        },
    )
    .with_layout(helix_protocol::UiNodeLayout {
        width,
        flex,
        wrap: false,
        multiline,
    }))
}

/// 解析富文本段数组 [{text, style}, ...] 或字符串 → `Vec<UiTextSpan>`
fn parse_text_spans(
    obj: &boa_engine::JsObject,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<Vec<helix_protocol::UiTextSpan>> {
    let text_val = obj.get(JsString::from("text"), ctx)?;
    let node_style = obj_opt_str(obj, "style", ctx, api)?;
    if let Ok(s) = text_val.try_js_into::<String>(ctx) {
        Ok(vec![helix_protocol::UiTextSpan {
            text: s,
            style: node_style,
        }])
    } else if let Ok(arr) = text_val.try_js_into::<boa_engine::object::builtins::JsArray>(ctx) {
        let mut spans = Vec::new();
        let len: usize = arr.get(JsString::from("length"), ctx)?.try_js_into(ctx)?;
        for i in 0..len {
            let item = arr.get(i, ctx)?;
            let seg_obj = item.as_object().ok_or_else(|| {
                crate::js_err(format!(
                    "{api}: rich text segments must be objects with 'text'"
                ))
            })?;
            let t: String = seg_obj
                .get(JsString::from("text"), ctx)?
                .try_js_into(ctx)
                .map_err(|_| {
                    crate::js_err(format!(
                        "{api}: rich text segment must have a string 'text'"
                    ))
                })?;
            let st = obj_opt_str(&seg_obj, "style", ctx, api)?;
            spans.push(helix_protocol::UiTextSpan { text: t, style: st });
        }
        Ok(spans)
    } else {
        Err(crate::js_err(format!(
            "{api}: 'text' must be a string or an array of segments"
        )))
    }
}

/// 注册节点事件处理器（id + onPress/onKey 存在时）：存 NODE_HANDLERS[(view_id, node_id)]
fn register_node_handlers(
    obj: &boa_engine::JsObject,
    ctx: &mut Context,
    view_id: u64,
    node_id: Option<&str>,
) -> boa_engine::JsResult<()> {
    let Some(node_id) = node_id else {
        return Ok(());
    };
    let on_press = obj.get(JsString::from("onPress"), ctx)?;
    let on_key = obj.get(JsString::from("onKey"), ctx)?;
    let on_change = obj.get(JsString::from("onChange"), ctx)?;
    if on_press.as_callable().is_none()
        && on_key.as_callable().is_none()
        && on_change.as_callable().is_none()
    {
        return Ok(());
    }
    // 注册期绑定属主:节点属于**这个视图的注册者**。
    // 取 popup 的绑定而不是 `current_owner()`:节点树是在 render 回调**返回之后**才解析的
    // (`content_from_value`),那时 `with_callback_owner` 的作用域已经退出 ⇒ current 是 None。
    if let Some(owner) = crate::permissions::callback_owner(
        crate::host::host_state(ctx),
        &crate::permissions::CbKey::popup(view_id),
    ) {
        crate::permissions::bind_callback_to(
            crate::host::host_state(ctx),
            crate::permissions::CbKey::node(view_id, node_id),
            &owner,
        );
    }
    crate::state::with_node_handlers(crate::host::host_state(ctx), |map| {
        map.insert(
            (view_id, node_id.to_string()),
            NodeHandlers {
                on_press: on_press.as_callable().map(|_| on_press),
                on_key: on_key.as_callable().map(|_| on_key),
                on_change: on_change.as_callable().map(|_| on_change),
            },
        );
    });
    Ok(())
}

/// 解析容器节点的 children 数组：每项必须是节点对象（递归 parse_node）
fn parse_children(
    obj: &JsObject,
    ctx: &mut Context,
    view_id: u64,
    what: &str,
    parent_key: &str,
) -> boa_engine::JsResult<Vec<helix_protocol::UiNode>> {
    let api = format!("{what} render");
    let v = obj.get(JsString::from("children"), ctx)?;
    let arr: JsArray = v.try_js_into(ctx).map_err(|_| {
        crate::js_err(format!(
            "{api}: container node must have an array 'children'"
        ))
    })?;
    let len: usize = arr
        .get(JsString::from("length"), ctx)?
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{api}: children length invalid")))?;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let item = arr
            .get(i, ctx)
            .map_err(|_| crate::js_err(format!("{api}: children[{i}] read failed")))?;
        out.push(parse_node(
            &item,
            ctx,
            view_id,
            what,
            &format!("{parent_key}/{i}"),
        )?);
    }
    Ok(out)
}

/// 调 JS onKey 回调（第二个参数是可编辑的 doc 快照）。
/// 未注册 onKey 或缺省时：Esc→Close，其他→Ignore。
pub fn popup_key(
    st: &HostState,
    id: u64,
    key: &PluginKey,
    ctx: &CommandContext,
) -> Result<PopupKeyResult> {
    crate::host::invalidate_render_hook_caches(st);
    crate::state::with_engine_in(st, |engine| {
        let callbacks = crate::state::with_popups(st, |p| p.get(&id).cloned())
            .ok_or_else(|| anyhow!("popup {id} not open"))?;
        // ── B 阶段：**先问作用域，再调 JS** ──
        // `passthrough` 里声明的键（`C-w`/`C-p`/`:` 这类全局前缀）永远交回编辑器：
        // popup 是模态层，不这样做用户按 `:` 会"莫名其妙没反应"。
        let scope = callbacks.key_scope.clone();
        let mut passthrough = false;
        if let Some(scope) = scope.as_deref() {
            let kid = crate::keymap_scope::KeyId {
                name: crate::keymap_scope::KeyId::normalize_for(&key.name),
                ctrl: key.ctrl,
                alt: key.alt,
                shift: key.shift,
            };
            if crate::keymap_scope::is_passthrough(st, scope, &kid) {
                // Space 也要先给 onKey：REPL / 断点页需要在输入框或当前行消费它。
                // 如果 onKey 没有明确处理，下面再按 passthrough 语义交回编辑器。
                let is_space = key.name == " " || key.name.eq_ignore_ascii_case("space");
                if !is_space {
                    return Ok(PopupKeyResult::Ignored);
                }
                passthrough = true;
            }
        }
        let gives_back = scope
            .as_deref()
            .map(|s| crate::keymap_scope::gives_back_unmapped(st, s))
            .unwrap_or(false);
        let Some(on_key) = callbacks.on_key else {
            return Ok(if key.name == "Esc" {
                PopupKeyResult::Close
            } else {
                PopupKeyResult::Ignored
            });
        };
        let func = on_key
            .as_callable()
            .and_then(JsFunction::from_object)
            .ok_or_else(|| anyhow!("popup {id} onKey is not a function"))?;
        let key_obj = ObjectInitializer::new(engine)
            .property(
                JsString::from("name"),
                JsString::from(key.name.clone()),
                Attribute::all(),
            )
            .property(JsString::from("shift"), key.shift, Attribute::all())
            .property(JsString::from("ctrl"), key.ctrl, Attribute::all())
            .property(JsString::from("alt"), key.alt, Attribute::all())
            .build();
        let doc = doc_to_js(ctx, engine).map_err(|e| anyhow!("failed to build popup doc: {e}"))?;
        let undefined = JsValue::undefined();
        let value: JsValue = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::popup(id),
            || func.call(&undefined, &[JsValue::from(key_obj), doc], engine),
        )
        .map_err(|e| anyhow!("popup {id} onKey failed: {e}"))?;
        let s: Option<String> = value.try_js_into(engine).ok();
        Ok(match s.as_deref() {
            Some("close") => PopupKeyResult::Close,
            Some("handled") => PopupKeyResult::Handled,
            Some("ignore") => PopupKeyResult::Ignored,
            // 未识别返回值：默认"消费"（安全默认）；声明了 `swallow: "unmapped"` 的
            // 作用域则交回编辑器（面板非模态时这才是对的语义）
            _ if gives_back || passthrough => PopupKeyResult::Ignored,
            _ => PopupKeyResult::Handled,
        })
    })
}

/// 该弹窗/面板绑定的**键位作用域**（B 阶段：状态栏徽标 `FILETREE` 与 Esc 兜底用）。
pub fn popup_key_scope_in(st: &crate::host::HostState, id: u64) -> Option<String> {
    crate::state::with_popups(st, |p| p.get(&id).and_then(|cb| cb.key_scope.clone()))
}

/// 同上，走"当前宿主"解析（测试用；无宿主 ⇒ `None`，不为了回答问题而建宿主）。
#[cfg(test)]
pub fn popup_key_scope(id: u64) -> Option<String> {
    crate::host::try_with_host_ref(|h| popup_key_scope_in(h.state(), id)).flatten()
}

/// 面板是否注册了 onKey 回调。helix-term 侧据此决定是否把按键交给 popup_key：
/// 无 onKey 的面板缺省全 Ignore（事件穿透），不调 popup_key（其缺省 Esc→Close 语义不适用于面板）。
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn panel_has_onkey(id: u64) -> bool {
    crate::state::with_popups_current(|p| p.get(&id).map(|cb| cb.on_key.is_some()).unwrap_or(false))
}

/// 显式宿主版：[`panel_has_onkey`] 的 `ctx` 路径。
///
/// **有 `cx` 的地方必须用这个**：`panel_has_onkey` 走的是"隐式活性宿主"解析，
/// 那个解析在没有 active host 时会建一个**新的默认宿主** ⇒ 查的是另一张表
/// （真实现象：面板明明还活着，按键时被判成僵尸、连带 `close_panel_state` 把真表里的兄弟条目也清掉）。
pub fn panel_has_onkey_in(st: &crate::host::HostState, id: u64) -> bool {
    crate::state::with_popups(st, |p| {
        p.get(&id).map(|cb| cb.on_key.is_some()).unwrap_or(false)
    })
}

/// 显式宿主版：[`popup_exists`] 的 `ctx` 路径。
pub fn popup_exists_in(st: &crate::host::HostState, id: u64) -> bool {
    crate::state::with_popups(st, |p| p.contains_key(&id))
}

/// Whether a panel with this id is still registered on this host.
pub fn panel_exists_in(st: &crate::host::HostState, id: u64) -> bool {
    crate::state::with_open_panels(st, |panels| panels.contains(&id))
}

/// 面板/弹窗是否在 JS 注册表（存在但无 onKey 与完全丢失区分：僵尸面板检测用）
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn popup_exists(id: u64) -> bool {
    crate::state::try_with_popups(|p| p.contains_key(&id)).unwrap_or(false)
}

/// 显式会话版本：关闭弹窗。
pub fn close_popup_in(st: &crate::host::HostState, id: u64) -> Result<()> {
    crate::input::clear_popup_inputs_in(st, id);
    crate::state::with_engine_in(st, |engine| {
        let callbacks = crate::state::with_popups(st, |p| p.remove(&id));
        let Some(callbacks) = callbacks else {
            return Ok(());
        };
        // 注册表项没了 ⇒ 属主绑定也该没(避免 id 复用带错属主)
        crate::permissions::forget_callback(st, &crate::permissions::CbKey::popup(id));
        if let Some(on_close) = callbacks.on_close {
            let func = on_close
                .as_callable()
                .and_then(JsFunction::from_object)
                .ok_or_else(|| anyhow!("popup {id} onClose is not a function"))?;
            let undefined = JsValue::undefined();
            let _: JsValue = crate::permissions::with_callback_owner(
                st,
                &crate::permissions::CbKey::popup(id),
                || func.call(&undefined, &[], engine),
            )
            .map_err(|e| anyhow!("popup {id} onClose failed: {e}"))?;
        }
        Ok(())
    })
}

/// 旧隐式入口（测试用）：关闭弹窗。
#[cfg(test)]
pub fn close_popup(id: u64) -> Result<()> {
    crate::host::with_host_ref_or_init(|h| close_popup_in(h.state(), id))
}

/// 显式会话版本：面板状态清理。
pub fn close_panel_state_in(st: &crate::host::HostState, id: u64) {
    let _ = close_popup_in(st, id);
    crate::state::with_open_panels(st, |p| p.retain(|x| *x != id));
    if crate::state::last_panel_id(st) == Some(id) {
        crate::state::set_last_panel_id(st, None);
    }
}

/// 旧隐式入口（测试用）：面板状态清理。
#[cfg(test)]
pub fn close_panel_state(id: u64) {
    crate::host::with_host_ref_or_init(|h| close_panel_state_in(h.state(), id));
}

/// 显式会话版本：入队关闭最近一次 open_panel 的面板。
pub fn close_last_panel_in(st: &crate::host::HostState) -> Result<()> {
    let id = crate::state::last_panel_id(st).ok_or_else(|| anyhow!("no panel open"))?;
    crate::state::set_last_panel_id(st, None);
    crate::state::push_ui_request_in(st, UiRequest::ClosePanel(ClosePanelReq { id }));
    Ok(())
}

/// 旧隐式入口（测试用）：入队关闭最近一次 open_panel 的面板。
#[cfg(test)]
pub fn close_last_panel() -> Result<()> {
    crate::host::with_host_ref_or_init(|h| close_last_panel_in(h.state()))
}

/// Internal SDK bridge used by `sdk_prelude.js` to register declarative
/// templates. Plugins should use `definePlugin({ templates })` or
/// `plugin.setTemplate(kind, fn)`; this global is not a public plugin API.
pub(crate) fn js_register_template(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let kind: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err("__helix_template: kind must be a string"))?;
    let rest = args.get(1..).unwrap_or(&[]);
    match kind.as_str() {
        "prompt" => crate::prompt_template::js_register_prompt_template(
            &JsValue::undefined(),
            rest,
            context,
        ),
        "picker" => crate::picker_template::js_register_picker_template(
            &JsValue::undefined(),
            rest,
            context,
        ),
        "statusline" => js_register_statusline_template(&JsValue::undefined(), rest, context),
        "keymapHint" => js_register_keymap_hint_template(&JsValue::undefined(), rest, context),
        other => Err(crate::js_err(format!(
            "__helix_template: unknown template kind '{other}'"
        ))),
    }
}

pub(crate) fn js_register_statusline_template(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let arg = args.first().cloned().unwrap_or(JsValue::null());
    // 第二参 { replace: true }：整个状态栏由 JS 控制（left/right 分栏）
    let mut replace = false;
    if let Some(opts) = args.get(1).and_then(|o| o.as_object()) {
        if let Ok(v) = opts.get(JsString::from("replace"), context) {
            replace = v.try_js_into::<bool>(context).unwrap_or(false);
        }
        // zones: [左, 中, 右] 区域比例（replace 模式；缺省 1:1:1）
        if let Ok(z) = opts.get(JsString::from("zones"), context) {
            if let Some(arr) = z
                .as_object()
                .and_then(|o| boa_engine::object::builtins::JsArray::from_object(o.clone()).ok())
            {
                let mut zones = [1u16, 1, 1];
                let mut ok = true;
                for (i, slot) in zones.iter_mut().enumerate() {
                    if let Ok(item) = arr.get(i as u64, context) {
                        match item.try_js_into::<f64>(context) {
                            Ok(n) if n >= 0.0 && n <= u16::MAX as f64 && n.fract() == 0.0 => {
                                *slot = n as u16;
                            }
                            _ => {
                                ok = false;
                                break;
                            }
                        }
                    }
                }
                if ok {
                    crate::state::store_statusline_zones(crate::host::host_state(context), zones);
                }
            }
        }
    }
    if arg.is_null_or_undefined() {
        let st = crate::host::host_state(context);
        with_statusline_hook(st, |h| *h = None);
        *st.statusline_cache.borrow_mut() = None;
        crate::state::store_statusline_replace(st, false);
    } else if arg.as_callable().is_some() {
        // 注册期绑定属主(状态栏钩子在每帧路径上跑,属主必须是注册它的插件)
        crate::permissions::bind_callback(
            crate::host::host_state(context),
            crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_STATUSLINE),
        );
        let st = crate::host::host_state(context);
        with_statusline_hook(st, |h| *h = Some(arg));
        *st.statusline_cache.borrow_mut() = None;
        crate::state::store_statusline_replace(st, replace);
    } else {
        return Err(crate::js_err(
            "statusline template: expected a function or null",
        ));
    }
    Ok(JsValue::undefined())
}

/// 外部状态栏段:段名白名单。
///
/// 为什么卡这个:状态栏是**每帧**渲染的,而段名同时出现在两处(`config.toml` 的列表与
/// `helix.register_statusline_segment` 的入参)。只要两边一致就对得上 —— 但回车/空格/引号
/// 会让"看到的字"与"注册的字"不一致(静默不匹配 = 用户以为配了)。
fn statusline_segment_name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

/// `helix.register_statusline_segment(name, fn|null)`
///
/// 存在的理由：`statusline` 插件的段是**闭集**(它自己的 `SEGMENTS` 常量)，而 `statusline template`
/// 的追加模式会被 `replace: true` 短路 ⇒ 别的插件没法往状态栏加段。这道口子把"段表"拆成两半：
/// 内置段在渲染方(插件)里，外部段注册到这里，渲染方按段名取。
///
/// **内置段名优先**：核心不做名字空间隔离，同名时渲染方用内置实现（文档已写明）。
pub(crate) fn js_register_statusline_segment(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    const API: &str = "helix.register_statusline_segment";
    let name: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err(format!("{API}: name must be a string")))?;
    if !statusline_segment_name_ok(&name) {
        return Err(crate::js_err(format!(
            "{API}: name must match [A-Za-z0-9_.:-]{{1,64}}, got {name:?}"
        )));
    }
    let f = args.get(1).cloned().unwrap_or(JsValue::null());
    let st = crate::host::host_state(context);
    let key = crate::permissions::CbKey::statusline_segment(&name);
    if f.is_null_or_undefined() {
        crate::state::with_statusline_segments(st, |m| m.remove(&name));
        crate::permissions::forget_callback(crate::host::host_state(context), &key);
    } else if f.as_callable().is_some() {
        // 注册期绑定属主:段函数在**每帧**路径上跑,卸载时按属主回收(同 `statusline template`)
        crate::permissions::bind_callback(crate::host::host_state(context), key);
        crate::state::with_statusline_segments(st, |m| {
            m.insert(name, f);
        });
    } else {
        return Err(crate::js_err(format!(
            "{API}: second arg must be a function or null"
        )));
    }
    Ok(JsValue::undefined())
}

/// `helix.statusline_segment(name, ctx)` —— 只由**渲染方**(`statusline` 插件)调用。
///
/// `ctx` 是渲染方手里那个对象**原样**转交(不做 `StatuslineCtx` 的来回转换 —— 段函数看到的
/// 字段与状态栏钩子完全一致)。返回值由渲染方当段结果用(字符串/分段数组都有)。
///
/// 两条错语义刻意不同：
/// - **名字不存在 ⇒ 抛错**：渲染方要能区分"段名拼错"与"本帧没有内容"(拼错要显示 `!name`)；
/// - **段函数抛错 ⇒ 返回 null**：状态栏是每帧渲染的，单个外部插件的 bug 不能把整条状态栏拖没。
pub(crate) fn js_statusline_segment(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    const API: &str = "helix.statusline_segment";
    let name: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(context)
        .map_err(|_| crate::js_err(format!("{API}: name must be a string")))?;
    let st = crate::host::host_state(context);
    let Some(hook) = crate::state::with_statusline_segments(st, |m| m.get(&name).cloned()) else {
        return Err(crate::js_err(format!(
            "{API}: no segment registered as {name:?}"
        )));
    };
    let Some(func) = hook.as_callable().and_then(JsFunction::from_object) else {
        return Ok(JsValue::null());
    };
    let ctx_obj = args.get(1).cloned().unwrap_or(JsValue::undefined());
    // 段的属主作用域:段里再注册的回调(如 `helix.on`)绑到**注册方**,不是渲染方
    let host_state = crate::host::host_state_rc(context);
    let value = crate::permissions::with_callback_owner(
        host_state.as_ref(),
        &crate::permissions::CbKey::statusline_segment(&name),
        || func.call(&JsValue::undefined(), &[ctx_obj], context),
    );
    match value {
        Ok(v) => Ok(v),
        Err(err) => {
            crate::state::js_dbg(format_args!("{API} {name}: {err:?}"));
            Ok(JsValue::null())
        }
    }
}

/// 调状态栏钩子；返回分段（每段可带 theme scope）。
/// 回调返回 null/undefined → None；字符串 → 单段；数组 [{text, style?} | "str", ...] → 多段。
/// keymap 前缀提示注册（模板桥 `keymapHint`；null 清除）。
/// 回调 fn(ctx) → 多行文本(显示提示)| null(不显示);ctx = {title, entries:[{keys, doc}]}。
/// 未注册回调 → Rust 内置 Info 兜底。
pub(crate) fn js_register_keymap_hint_template(
    _this: &JsValue,
    args: &[JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let arg = args.first().cloned().unwrap_or(JsValue::null());
    if !arg.is_null() {
        crate::permissions::bind_callback(
            crate::host::host_state(context),
            crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_KEYMAP_HINT),
        );
    }
    let st = crate::host::host_state(context);
    *st.keymap_hint_hook.borrow_mut() = if arg.is_null() { None } else { Some(arg) };
    *st.keymap_hint_cache.borrow_mut() = None;
    Ok(JsValue::undefined())
}

/// `keymap hint template` 回调的返回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeymapHint {
    /// 画一个 Info 框(文本 + 位置字符串)
    Text { text: String, position: String },
    /// **什么都不画**。给"把提示放进状态栏/面板页脚"的形态用
    /// (which-key 的 `mode = "line"`:自己 `echo` 一行摘要,浮层一个格子都不占)。
    Hide,
}

/// 一条传给 `keymap hint template` 的前缀条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapHintEntry {
    pub keys: String,
    pub doc: String,
    pub command: Option<String>,
    pub owner: Option<String>,
    pub kind: &'static str,
}

fn hint_entry_object(entry: &KeymapHintEntry, engine: &mut boa_engine::Context) -> JsValue {
    let opt = |value: &Option<String>| match value {
        Some(text) => JsValue::from(JsString::from(text.as_str())),
        None => JsValue::null(),
    };
    JsValue::from(
        ObjectInitializer::new(engine)
            .property(
                JsString::from("keys"),
                JsValue::from(JsString::from(entry.keys.as_str())),
                Attribute::all(),
            )
            .property(
                JsString::from("doc"),
                JsValue::from(JsString::from(entry.doc.as_str())),
                Attribute::all(),
            )
            .property(
                JsString::from("command"),
                opt(&entry.command),
                Attribute::all(),
            )
            .property(JsString::from("owner"), opt(&entry.owner), Attribute::all())
            .property(
                JsString::from("kind"),
                JsValue::from(JsString::from(entry.kind)),
                Attribute::all(),
            )
            .build(),
    )
}

/// 兼容旧入口：只有 keys/doc。
pub fn keymap_hint_in(
    st: &crate::host::HostState,
    title: &str,
    entries: &[(String, String)],
) -> Option<KeymapHint> {
    let entries: Vec<KeymapHintEntry> = entries
        .iter()
        .map(|(keys, doc)| KeymapHintEntry {
            keys: keys.clone(),
            doc: doc.clone(),
            command: None,
            owner: None,
            kind: "command",
        })
        .collect();
    keymap_hint_ctx_in(st, title, None, None, &entries)
}

/// 旧隐式入口（测试用）：只有 keys/doc。
#[cfg(test)]
pub fn keymap_hint(title: &str, entries: &[(String, String)]) -> Option<KeymapHint> {
    crate::host::try_with_host_ref(|h| keymap_hint_in(h.state(), title, entries)).flatten()
}

/// Signature of the keymap hint template input, including config/theme
/// revisions when a host state is available.
pub fn keymap_hint_signature(
    st: Option<&crate::host::HostState>,
    title: &str,
    mode: Option<&str>,
    prefix: Option<&str>,
    entries: &[KeymapHintEntry],
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    title.hash(&mut h);
    mode.hash(&mut h);
    prefix.hash(&mut h);
    for entry in entries {
        entry.keys.hash(&mut h);
        entry.doc.hash(&mut h);
        entry.command.hash(&mut h);
        entry.owner.hash(&mut h);
        entry.kind.hash(&mut h);
    }
    let mut signature = h.finish();
    if let Some(st) = st {
        signature ^=
            st.config_revision.get().rotate_left(17) ^ st.theme_revision.get().rotate_left(33);
    }
    signature
}

/// Read the cached keymap hint template result without executing JS.
pub fn cached_keymap_hint_ctx_in(
    st: &crate::host::HostState,
    title: &str,
    mode: Option<&str>,
    prefix: Option<&str>,
    entries: &[KeymapHintEntry],
) -> crate::types::TemplateLookup<KeymapHint> {
    if !keymap_hint_registered_in(st) {
        return crate::types::TemplateLookup {
            value: None,
            fresh: true,
        };
    }
    let signature = keymap_hint_signature(Some(st), title, mode, prefix, entries);
    match &*st.keymap_hint_cache.borrow() {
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

/// Evaluate the keymap hint template now and update the cache.
pub fn evaluate_keymap_hint_ctx_in(
    st: &crate::host::HostState,
    title: &str,
    mode: Option<&str>,
    prefix: Option<&str>,
    entries: &[KeymapHintEntry],
) -> Option<KeymapHint> {
    if !keymap_hint_registered_in(st) {
        return None;
    }
    let signature = keymap_hint_signature(Some(st), title, mode, prefix, entries);
    if let Some((cached_signature, cached)) = &*st.keymap_hint_cache.borrow() {
        if *cached_signature == signature {
            return cached.clone();
        }
    }
    let hint = keymap_hint_ctx_uncached(st, title, mode, prefix, entries);
    *st.keymap_hint_cache.borrow_mut() = Some((signature, hint.clone()));
    hint
}

pub fn keymap_hint_ctx_in(
    st: &crate::host::HostState,
    title: &str,
    mode: Option<&str>,
    prefix: Option<&str>,
    entries: &[KeymapHintEntry],
) -> Option<KeymapHint> {
    evaluate_keymap_hint_ctx_in(st, title, mode, prefix, entries)
}

fn keymap_hint_ctx_uncached(
    st: &crate::host::HostState,
    title: &str,
    mode: Option<&str>,
    prefix: Option<&str>,
    entries: &[KeymapHintEntry],
) -> Option<KeymapHint> {
    let hook = crate::state::with_keymap_hint_hook(st, |h| h.clone())?;
    let func = hook.as_callable().and_then(JsFunction::from_object)?;
    crate::state::with_engine_in(st, |engine| {
        let undefined = JsValue::undefined();
        let entries_arr = JsArray::new(engine).expect("JsArray::new");
        for entry in entries {
            let item = hint_entry_object(entry, engine);
            let _ = entries_arr.push(item, engine);
        }
        let ctx_obj = ObjectInitializer::new(engine)
            .property(
                JsString::from("title"),
                JsValue::from(JsString::from(title)),
                Attribute::all(),
            )
            .property(
                JsString::from("mode"),
                mode.map(|mode| JsValue::from(JsString::from(mode)))
                    .unwrap_or_else(JsValue::null),
                Attribute::all(),
            )
            .property(
                JsString::from("prefix"),
                prefix
                    .map(|prefix| JsValue::from(JsString::from(prefix)))
                    .unwrap_or_else(JsValue::null),
                Attribute::all(),
            )
            .property(
                JsString::from("entries"),
                JsValue::from(entries_arr),
                Attribute::all(),
            )
            .build();
        let Ok(ret) = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_KEYMAP_HINT),
            || func.call(&undefined, &[JsValue::from(ctx_obj)], engine),
        ) else {
            return None;
        };
        if ret.is_null_or_undefined() {
            return None;
        }
        // 字符串 → 默认位置
        if let Ok(s) = ret.clone().try_js_into::<String>(engine) {
            return Some(KeymapHint::Text {
                text: s,
                position: "bottom-right".to_string(),
            });
        }
        let obj = ret.as_object()?;
        // {hide: true} ⇒ 一个格子都不画
        if let Ok(hide) = obj
            .get(JsString::from("hide"), engine)
            .and_then(|v| v.try_js_into::<bool>(engine))
        {
            if hide {
                return Some(KeymapHint::Hide);
            }
        }
        // {text, position}
        let text: String = obj
            .get(JsString::from("text"), engine)
            .ok()?
            .try_js_into(engine)
            .ok()?;
        let position: String = obj
            .get(JsString::from("position"), engine)
            .ok()
            .and_then(|v| v.try_js_into::<String>(engine).ok())
            .unwrap_or_else(|| "bottom-right".to_string());
        Some(KeymapHint::Text { text, position })
    })
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn keymap_hint_ctx(
    title: &str,
    mode: Option<&str>,
    prefix: Option<&str>,
    entries: &[KeymapHintEntry],
) -> Option<KeymapHint> {
    crate::host::with_host_ref_or_init(|h| {
        keymap_hint_ctx_in(h.state(), title, mode, prefix, entries)
    })
}

/// Whether a keymap hint hook is currently registered on this host (no evaluation).
pub fn keymap_hint_registered_in(st: &HostState) -> bool {
    crate::state::with_keymap_hint_hook(st, |hook| hook.is_some())
}

/// Whether a statusline hook is currently registered on this host (no evaluation).
pub fn statusline_hook_registered_in(st: &HostState) -> bool {
    crate::state::with_statusline_hook(st, |hook| hook.is_some())
}

/// Read the cached statusline template result without executing JS.
pub fn cached_statusline_parts_in(
    st: &HostState,
    ctx: &StatuslineCtx,
) -> crate::types::TemplateLookup<Vec<StatuslinePart>> {
    if !statusline_hook_registered_in(st) {
        return crate::types::TemplateLookup {
            value: None,
            fresh: true,
        };
    }
    let signature = ctx.signature();
    match &*st.statusline_cache.borrow() {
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

/// Evaluate the statusline template now and update the cache.
pub fn evaluate_statusline_parts_in(
    st: &HostState,
    ctx: &StatuslineCtx,
) -> Option<Vec<StatuslinePart>> {
    if !statusline_hook_registered_in(st) {
        return None;
    }
    let signature = ctx.signature();
    if let Some((cached_signature, cached)) = &*st.statusline_cache.borrow() {
        if *cached_signature == signature {
            return cached.clone();
        }
    }
    let parts = statusline_parts_uncached(st, ctx);
    *st.statusline_cache.borrow_mut() = Some((signature, parts.clone()));
    parts
}

pub fn statusline_parts(st: &HostState, ctx: &StatuslineCtx) -> Option<Vec<StatuslinePart>> {
    evaluate_statusline_parts_in(st, ctx)
}

fn statusline_parts_uncached(st: &HostState, ctx: &StatuslineCtx) -> Option<Vec<StatuslinePart>> {
    let hook = crate::state::with_statusline_hook(st, |h| h.clone())?;
    crate::state::with_engine_in(st, |engine| {
        let func = hook.as_callable().and_then(JsFunction::from_object)?;
        let ctx_obj = statusline_ctx_object(ctx, engine);
        let undefined = JsValue::undefined();
        let value: JsValue = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_STATUSLINE),
            || func.call(&undefined, &[JsValue::from(ctx_obj)], engine),
        )
        .ok()?;
        statusline_value_to_parts(&value, engine)
    })
}

/// 回调 `ctx` 对象:先按"基础 / 诊断 / 布局"三组收集,再一次性 build
/// (字段顺序无关;分组只为每段都短到能一眼看完)
fn statusline_ctx_object(ctx: &StatuslineCtx, engine: &mut Context) -> boa_engine::JsObject {
    let mut props: Vec<(&'static str, JsValue)> = Vec::new();
    statusline_ctx_core(ctx, engine, &mut props);
    statusline_ctx_diags(ctx, &mut props);
    statusline_ctx_layout(ctx, &mut props);
    let mut builder = ObjectInitializer::new(engine);
    for (k, v) in props {
        builder.property(JsString::from(k), v, Attribute::all());
    }
    builder.build()
}

/// 基础:光标 / 路径 / 模式 / 选区 / 编码
fn statusline_ctx_core(
    ctx: &StatuslineCtx,
    engine: &mut Context,
    props: &mut Vec<(&'static str, JsValue)>,
) {
    let cursor = ObjectInitializer::new(engine)
        .property(
            JsString::from("row"),
            JsValue::from(ctx.cursor.0 as f64),
            Attribute::all(),
        )
        .property(
            JsString::from("col"),
            JsValue::from(ctx.cursor.1 as f64),
            Attribute::all(),
        )
        .build();
    let opt_str = |v: &Option<String>| match v {
        Some(s) => JsValue::from(JsString::from(s.clone())),
        None => JsValue::null(),
    };
    props.push(("path", opt_str(&ctx.path.clone().map(|p| p.to_string()))));
    props.push(("mode", JsValue::from(JsString::from(ctx.mode.clone()))));
    props.push(("cursor", JsValue::from(cursor)));
    props.push(("total_lines", JsValue::from(ctx.total_lines as f64)));
    props.push(("modified", JsValue::from(ctx.modified)));
    props.push(("selections", JsValue::from(ctx.selections as f64)));
    props.push((
        "selections_primary",
        JsValue::from(ctx.selections_primary as f64),
    ));
    props.push(("read_only", JsValue::from(ctx.read_only)));
    props.push((
        "encoding",
        JsValue::from(JsString::from(ctx.encoding.clone())),
    ));
    props.push((
        "line_ending",
        JsValue::from(JsString::from(ctx.line_ending.clone())),
    ));
    props.push(("register", opt_str(&ctx.register)));
    props.push((
        "primary_selection_length",
        JsValue::from(ctx.primary_selection_length as f64),
    ));
    props.push((
        "indent_style",
        JsValue::from(JsString::from(ctx.indent_style.clone())),
    ));
    props.push(("file_type", opt_str(&ctx.file_type)));
    props.push(("cwd", JsValue::from(JsString::from(ctx.cwd.clone()))));
    props.push(("debug", opt_str(&ctx.debug)));
    props.push(("git_branch", opt_str(&ctx.git_branch)));
    props.push((
        "input_badges",
        JsValue::from(JsString::from(ctx.input_badges.clone())),
    ));
    let proc_stats = match ctx.proc_stats {
        Some(p) => {
            let obj = ObjectInitializer::new(engine)
                .property(
                    JsString::from("cpu_ms"),
                    JsValue::from(p.cpu_ms.unwrap_or(0) as f64),
                    Attribute::all(),
                )
                .property(
                    JsString::from("rss_kb"),
                    JsValue::from(p.rss_kb.unwrap_or(0) as f64),
                    Attribute::all(),
                )
                .build();
            JsValue::from(obj)
        }
        None => JsValue::null(),
    };
    props.push(("proc_stats", proc_stats));
    props.push(("config_revision", JsValue::from(ctx.config_revision as f64)));
    props.push(("theme_revision", JsValue::from(ctx.theme_revision as f64)));
}

/// 诊断与状态提示(工作区计数 / spinner / code action 提示)
fn statusline_ctx_diags(ctx: &StatuslineCtx, props: &mut Vec<(&'static str, JsValue)>) {
    props.push(("code_action_hint", JsValue::from(ctx.code_action_hint)));
    props.push((
        "workspace_diagnostics_error",
        JsValue::from(ctx.workspace_diagnostics_error as f64),
    ));
    props.push((
        "workspace_diagnostics_warning",
        JsValue::from(ctx.workspace_diagnostics_warning as f64),
    ));
    props.push((
        "workspace_diagnostics_info",
        JsValue::from(ctx.workspace_diagnostics_info as f64),
    ));
    props.push((
        "workspace_diagnostics_hint",
        JsValue::from(ctx.workspace_diagnostics_hint as f64),
    ));
    props.push(match &ctx.spinner {
        Some(s) => ("spinner", JsValue::from(JsString::from(s.clone()))),
        None => ("spinner", JsValue::null()),
    });
    props.push((
        "diagnostics_error",
        JsValue::from(ctx.diagnostics_error as f64),
    ));
    props.push((
        "diagnostics_warning",
        JsValue::from(ctx.diagnostics_warning as f64),
    ));
}

/// 布局:窗口模式 / 活动叶子
fn statusline_ctx_layout(ctx: &StatuslineCtx, props: &mut Vec<(&'static str, JsValue)>) {
    props.push(("window_mode", JsValue::from(ctx.window_mode)));
    props.push((
        "active_leaf_type",
        JsValue::from(JsString::from(ctx.active_leaf_type.clone())),
    ));
    props.push(match &ctx.active_leaf_path {
        Some(p) => ("active_leaf_path", JsValue::from(JsString::from(p.clone()))),
        None => ("active_leaf_path", JsValue::null()),
    });
}

/// 回调返回值 → 多段:数组(字符串 或 `{text, style?, zone?/right?}`)或多行字符串
fn statusline_value_to_parts(value: &JsValue, engine: &mut Context) -> Option<Vec<StatuslinePart>> {
    if value.is_null_or_undefined() {
        return None;
    }
    if let Some(obj) = value.as_object() {
        if let Ok(arr) = boa_engine::object::builtins::JsArray::from_object(obj) {
            let mut parts = Vec::new();
            let len: u64 = arr.length(engine).unwrap_or(0);
            for i in 0..len {
                if let Ok(item) = arr.get(i, engine) {
                    if let Ok(text) = item.try_js_into::<String>(engine) {
                        parts.push(StatuslinePart {
                            text,
                            style: None,
                            zone: None,
                        });
                    } else if let Some(seg) = item.as_object() {
                        parts.extend(statusline_part_from_segment(&seg, engine));
                    }
                }
            }
            return Some(parts);
        }
    }
    // 字符串 → 单段
    match value.try_js_into::<String>(engine) {
        Ok(text) => Some(vec![StatuslinePart {
            text,
            style: None,
            zone: None,
        }]),
        Err(_) => None,
    }
}

/// `{ text, style?, zone? }` → 一段(`right: true` 是 `zone: "right"` 的旧写法)
fn statusline_part_from_segment(
    seg: &boa_engine::JsObject,
    engine: &mut Context,
) -> Option<StatuslinePart> {
    let text: String = seg
        .get(JsString::from("text"), engine)
        .and_then(|v| v.try_js_into::<String>(engine))
        .ok()?;
    let style = seg
        .get(JsString::from("style"), engine)
        .ok()
        .and_then(|v| v.try_js_into::<String>(engine).ok());
    let zone = seg
        .get(JsString::from("zone"), engine)
        .ok()
        .and_then(|v| v.try_js_into::<String>(engine).ok());
    let right = seg
        .get(JsString::from("right"), engine)
        .ok()
        .and_then(|v| v.try_js_into::<bool>(engine).ok())
        .unwrap_or(false);
    let zone = match zone.as_deref() {
        Some("center") => Some("center".to_string()),
        Some("right") => Some("right".to_string()),
        _ if right => Some("right".to_string()),
        _ => None,
    };
    Some(StatuslinePart { text, style, zone })
}

/// 当前打开的终端列表：[{ view_id, cmd }]（注册表在 Rust 侧，reload 后仍准确）
pub(crate) fn js_term_list(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let arr = boa_engine::object::builtins::JsArray::new(ctx)?;
    for (view_id, cmd) in crate::state::list_terms(crate::host::host_state(ctx)) {
        let item = ObjectInitializer::new(ctx)
            .property(
                JsString::from("view_id"),
                JsValue::from(view_id),
                Attribute::all(),
            )
            .property(
                JsString::from("cmd"),
                JsValue::from(JsString::from(cmd)),
                Attribute::all(),
            )
            .build();
        arr.push(item, ctx)
            .map_err(|_| crate::js_err("helix.term_list: push"))?;
    }
    Ok(arr.into())
}

/// 按 view_id 关闭指定终端（UI 请求：helix-term 移除对应叶子并杀 pty）
pub(crate) fn js_term_close(
    _this: &JsValue,
    args: &[JsValue],
    _ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let Some(v) = args.first() else {
        return Err(crate::js_err("helix.term_close: expected view_id"));
    };
    let view_id: f64 = v
        .try_js_into(_ctx)
        .map_err(|_| crate::js_err("helix.term_close: view_id must be a number"))?;
    if view_id < 0.0 || view_id.fract() != 0.0 {
        return Err(crate::js_err(
            "helix.term_close: view_id must be a non-negative integer",
        ));
    }
    crate::state::push_ui_request_in(
        crate::host::host_state(_ctx),
        crate::types::UiRequest::TermClose(TermCloseReq {
            view_id: view_id as u64,
        }),
    );
    Ok(JsValue::undefined())
}

/// 调 bufferline 图标钩子；未注册 / 返回 null / 报错 → None。
pub fn bufferline_icon(st: &HostState, path: Option<&str>) -> Option<String> {
    crate::state::with_engine_in(st, |engine| {
        let hook = crate::state::with_buffer_icon_hook(st, |h| h.clone());
        let hook = hook?;
        let func = hook.as_callable().and_then(JsFunction::from_object)?;
        let arg = match path {
            Some(p) => JsValue::from(JsString::from(p)),
            None => JsValue::null(),
        };
        let undefined = JsValue::undefined();
        let value: JsValue = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_BUFFER_ICON),
            || func.call(&undefined, &[arg], engine),
        )
        .ok()?;
        value.try_js_into::<String>(engine).ok()
    })
}

/// 显式宿主：调补全 kind 图标钩子；kind 0 短路返回 None；未注册/抛错 → None。
pub fn completion_kind_icon_in(st: &crate::host::HostState, kind: u8) -> Option<String> {
    if kind == 0 {
        return None;
    }
    let hook = crate::state::with_completion_icon_hook(st, |h| h.clone())?;
    crate::state::with_engine_in(st, |engine| {
        let func = hook.as_callable().and_then(JsFunction::from_object)?;
        let arg = JsValue::from(kind);
        let undefined = JsValue::undefined();
        let value: JsValue = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_COMPLETION_ICON),
            || func.call(&undefined, &[arg], engine),
        )
        .ok()?;
        let s: String = value.try_js_into(engine).ok()?;
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    })
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn completion_kind_icon(kind: u8) -> Option<String> {
    if kind == 0 {
        return None;
    }
    crate::init();
    crate::host::with_host_ref(|h| completion_kind_icon_in(h.state(), kind))
}

/// 补全行渲染钩子注册：helix.set_completion_render(fn)。
pub(crate) fn js_set_completion_render(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let undefined = JsValue::undefined();
    let hook = args.first().unwrap_or(&undefined);
    if !hook.is_callable() {
        return Err(crate::js_err("set_completion_render: expected a function"));
    }
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_COMPLETION_RENDER),
    );
    *crate::host::host_state(ctx)
        .completion_render_hook
        .borrow_mut() = Some(hook.clone());
    Ok(JsValue::undefined())
}

/// 调用补全行渲染钩子；未注册 / 抛错 / 返回不可用内容 → Err（调用方回退原生两列）。
/// ctx 对象：{ label, kind, kindNum, provider, detail, deprecated, matchIndices }。
/// 返回 Content：数组 → Lines；对象含 type → Tree（与 render_popup 同语义）。
#[allow(clippy::too_many_arguments)]
pub fn render_completion_row_in(
    st: &crate::host::HostState,
    label: &str,
    kind: &str,
    kind_num: u8,
    provider: &str,
    detail: Option<&str>,
    deprecated: bool,
    match_indices: &[u32],
) -> Result<helix_protocol::UiNode> {
    let hook = crate::state::with_completion_render_hook(st, |h| h.clone())
        .ok_or_else(|| anyhow!("completion render hook not registered"))?;
    crate::state::with_engine_in(st, |engine| {
        let func = hook
            .as_callable()
            .and_then(JsFunction::from_object)
            .ok_or_else(|| anyhow!("completion render hook is not a function"))?;
        let match_indices_arr = JsArray::new(engine).expect("JsArray::new");
        for i in match_indices {
            match_indices_arr
                .push(JsValue::from(*i as f64), engine)
                .map_err(|e| anyhow!("completion render matchIndices push failed: {e}"))?;
        }
        let ctx_obj = ObjectInitializer::new(engine)
            .property(
                JsString::from("label"),
                JsValue::from(JsString::from(label.to_string())),
                Attribute::all(),
            )
            .property(
                JsString::from("kind"),
                JsValue::from(JsString::from(kind.to_string())),
                Attribute::all(),
            )
            .property(
                JsString::from("kindNum"),
                JsValue::from(kind_num as f64),
                Attribute::all(),
            )
            .property(
                JsString::from("provider"),
                JsValue::from(JsString::from(provider.to_string())),
                Attribute::all(),
            )
            .property(
                JsString::from("detail"),
                match detail {
                    Some(d) => JsValue::from(JsString::from(d.to_string())),
                    None => JsValue::null(),
                },
                Attribute::all(),
            )
            .property(
                JsString::from("deprecated"),
                JsValue::from(deprecated),
                Attribute::all(),
            )
            .property(
                JsString::from("matchIndices"),
                JsValue::from(match_indices_arr),
                Attribute::all(),
            )
            .build();
        let undefined = JsValue::undefined();
        let value: JsValue = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::hook(crate::permissions::CB_HOOK_COMPLETION_RENDER),
            || func.call(&undefined, &[JsValue::from(ctx_obj)], engine),
        )
        .map_err(|e| anyhow!("completion render hook failed: {e}"))?;
        // 补全行不做节点交互:解析组件树时节点处理器注册到 id 0 空间(无实际交互,content_to_row 也只消费 Lines)
        content_from_value(st, &value, engine, 0, "completion row")
    })
}

/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn render_completion_row(
    label: &str,
    kind: &str,
    kind_num: u8,
    provider: &str,
    detail: Option<&str>,
    deprecated: bool,
    match_indices: &[u32],
) -> Result<helix_protocol::UiNode> {
    crate::init();
    crate::host::with_host_ref(|h| {
        render_completion_row_in(
            h.state(),
            label,
            kind,
            kind_num,
            provider,
            detail,
            deprecated,
            match_indices,
        )
    })
}

#[cfg(test)]
mod tests {
    use crate::types::{OpenPopupReq, UiRequest};

    #[test]
    fn completion_icon_hook() {
        let _guard = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        // 未注册 → None
        assert!(crate::popup::completion_kind_icon(7).is_none());
        // 注册后返回图标；kind 参数透传
        crate::load_script(
            r#"
            helix.set_completion_icon((kind) => "i" + kind);
            "#,
        )
        .unwrap();
        assert_eq!(crate::popup::completion_kind_icon(7).as_deref(), Some("i7"));
        // 返回空串 → None（回退）
        crate::load_script(
            r#"
            helix.set_completion_icon((kind) => kind === 7 ? "" : "x");
            "#,
        )
        .unwrap();
        assert!(crate::popup::completion_kind_icon(7).is_none());
        // 抛错 → None
        crate::load_script(
            r#"
            helix.set_completion_icon((kind) => { throw new Error("boom"); });
            "#,
        )
        .unwrap();
        assert!(crate::popup::completion_kind_icon(7).is_none());
        // 缺参/非函数 → JS 报错
        assert!(crate::load_script(r#"helix.set_completion_icon("x");"#).is_err());
        // kind 0 短路:不调钩子,即使钩子对 0 有返回也回退
        crate::load_script(r#"helix.set_completion_icon((kind) => "z");"#).unwrap();
        assert!(crate::popup::completion_kind_icon(0).is_none());
        // 收尾重注册无害钩子(避免 thread_local 残留抛错钩子影响后续断言)
        crate::load_script(r#"helix.set_completion_icon((kind) => "");"#).unwrap();
    }

    #[test]
    fn completion_render_hook() {
        let _guard = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        // 未注册 → Err(调用方回退原生两列)
        assert!(
            crate::popup::render_completion_row("foo", "method", 2, "lsp", None, false, &[])
                .is_err()
        );
        // 注册后 → 行文本(ctx 字段透传)
        crate::load_script(
            r#"helix.set_completion_render((ctx) => [{ type: "text", text: ctx.label + "|" + ctx.provider, style: "ui.completion" }]);"#,
        )
        .unwrap();
        let content =
            crate::popup::render_completion_row("foo", "method", 2, "lsp", None, false, &[0, 1])
                .unwrap();
        fn text_of(node: &helix_protocol::UiNode, out: &mut String) {
            match &node.kind {
                helix_protocol::UiNodeKind::Text { text, .. } => out.push_str(text),
                helix_protocol::UiNodeKind::RichText { spans } => {
                    for span in spans {
                        out.push_str(&span.text);
                    }
                }
                _ => {}
            }
            for child in &node.children {
                text_of(child, out);
            }
        }
        let mut joined = String::new();
        text_of(&content, &mut joined);
        assert_eq!(joined, "foo|lsp");
        // 抛错 → Err(回退原生两列)
        crate::load_script(r#"helix.set_completion_render(() => { throw new Error("x"); });"#)
            .unwrap();
        assert!(
            crate::popup::render_completion_row("foo", "method", 2, "lsp", None, false, &[])
                .is_err()
        );
        // 收尾重注册无害钩子(避免 thread_local 残留抛错钩子影响后续断言)
        crate::load_script(r#"helix.set_completion_render(() => []);"#).unwrap();
    }

    /// v2 弹窗:position:"center" + width/height "NN%" + layer → OpenPopup{center:true,
    /// size_pct:Some((w,h)), layer} 且 px width/height/position 均为 None
    #[test]
    fn popup_surface_v2_center_pct_layer() {
        let _guard = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        crate::load_script(
            r#"
        __helix_open_surface("popup", { render: () => ["x"], width: "78%", height: "75%", position: "center", layer: "arsenal" });
        "#,
        )
        .unwrap();
        let reqs = crate::take_ui_requests();
        assert_eq!(reqs.len(), 1);
        match &reqs[0] {
            UiRequest::OpenPopup(OpenPopupReq {
                id: _,
                scope: _,
                esc_blur: _,
                native: _,
                width,
                height,
                position,
                layer,
                center,
                bottom: _,
                keep_pane_mode: _,
                delegate_unhandled: _,
                size_pct,
            }) => {
                assert_eq!(*width, None);
                assert_eq!(*height, None);
                assert_eq!(*position, None);
                assert_eq!(layer, "arsenal");
                assert!(*center);
                assert_eq!(*size_pct, Some((78, 75)));
            }
            other => panic!("expected OpenPopup, got {other:?}"),
        }
    }

    /// `delegate_unhandled`：which-key 的居中分页浮层需要“未消费键透传”。
    #[test]
    fn popup_surface_delegate_unhandled_flag() {
        let _guard = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        crate::load_script(
            r#"__helix_open_surface("popup", { render: () => ["x"], delegate_unhandled: true });"#,
        )
        .unwrap();
        let reqs = crate::take_ui_requests();
        match &reqs[0] {
            UiRequest::OpenPopup(OpenPopupReq {
                delegate_unhandled, ..
            }) => assert_eq!(*delegate_unhandled, Some(true), "显式 true 应透传到请求"),
            other => panic!("expected OpenPopup, got {other:?}"),
        }
        assert!(crate::load_script(
            r#"__helix_open_surface("popup", { render: () => [], delegate_unhandled: "yes" });"#
        )
        .is_err());
    }

    /// v2 校验失败路径:任一非法 → 整体报错且不产生任何 UI 请求(无半注册)
    #[test]
    fn popup_surface_v2_validation_failures() {
        let _guard = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        // 数字宽高但尺寸为无 % 的非数字字符串
        assert!(crate::load_script(
            r#"__helix_open_surface("popup", { render: () => [], width: "78" });"#
        )
        .is_err());
        // position 非对象非 "center" 字符串
        assert!(crate::load_script(
            r#"__helix_open_surface("popup", { render: () => [], position: 42 });"#
        )
        .is_err());
        assert!(crate::load_script(
            r#"__helix_open_surface("popup", { render: () => [], position: "left" });"#
        )
        .is_err());
        // anchor(对象 position) + % → 拒绝(百分比仅 center 模式)
        assert!(
            crate::load_script(
                r#"__helix_open_surface("popup", { render: () => [], width: "78%", height: "75%", position: { row: 0, col: 0 } });"#
            )
            .is_err()
        );
        // 仅单轴 % → 拒绝(须两轴成对)
        assert!(crate::load_script(
            r#"__helix_open_surface("popup", { render: () => [], width: "78%", position: "center" });"#
        )
        .is_err());
        // % 越界(0 / >100 / 非整数)
        assert!(
            crate::load_script(
                r#"__helix_open_surface("popup", { render: () => [], width: "0%", height: "50%", position: "center" });"#
            )
            .is_err()
        );
        assert!(
            crate::load_script(
                r#"__helix_open_surface("popup", { render: () => [], width: "101%", height: "50%", position: "center" });"#
            )
            .is_err()
        );
        assert!(
            crate::load_script(
                r#"__helix_open_surface("popup", { render: () => [], width: "7.5%", height: "50%", position: "center" });"#
            )
            .is_err()
        );
        // layer 非字符串
        assert!(crate::load_script(
            r#"__helix_open_surface("popup", { render: () => [], layer: 7 });"#
        )
        .is_err());
        // 以上失败都不应留下任何请求
        assert!(crate::take_ui_requests().is_empty());
    }

    /// 兼容:旧调用(px + {row,col},无 layer) → 缺省 layer="plugin-popup"、center:false、
    /// size_pct:None,width/height/position 原值透传(行为与 v1 完全一致)
    #[test]
    fn popup_surface_legacy_call_unchanged() {
        let _guard = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        crate::load_script(
            r#"
        __helix_open_surface("popup", { render: () => ["x"], width: 10, height: 5, position: { row: 0, col: 0 } });
        "#,
        )
        .unwrap();
        let reqs = crate::take_ui_requests();
        assert_eq!(reqs.len(), 1);
        match &reqs[0] {
            UiRequest::OpenPopup(OpenPopupReq {
                id: _,
                scope: _,
                esc_blur: _,
                native: _,
                width,
                height,
                position,
                layer,
                center,
                bottom: _,
                keep_pane_mode: _,
                delegate_unhandled: _,
                size_pct,
            }) => {
                assert_eq!(*width, Some(10));
                assert_eq!(*height, Some(5));
                assert_eq!(*position, Some((0, 0)));
                assert_eq!(layer, "plugin-popup");
                assert!(!*center);
                assert_eq!(*size_pct, None);
            }
            other => panic!("expected OpenPopup, got {other:?}"),
        }
    }
}
