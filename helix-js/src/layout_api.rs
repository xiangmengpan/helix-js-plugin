//! `helix.pane.*` / `helix.layout.*` 等 JS 命名空间的 Rust 实现(JS 桥接层)。
//!
//! 文件名叫 `layout_api.rs` 而不是 `layout.rs`:仓库里另有两处 `layout.rs`
//! (`helix-tui/src/layout.rs` 纯几何切分、`helix-term/src/ui/layout.rs` 编辑器布局树),
//! 同名会让 review 与检索必须靠路径消歧。对照表见 `docs/architecture.md`「模块地图」。
//!
//! 注意:本文件里的 `layout_*` Rust 入口(`layout_save/load/list/delete`)
//! 由核心 `:layout` 命令使用；JS 侧 `helix.layout.*` 共用同一套内核与目录。
use crate::js_err;

use boa_engine::{Context, JsError, JsString, JsValue};

use crate::host::{host_state, HostState};
use crate::popup::{obj_opt_str, obj_opt_u16};

use crate::state::with_popups;

use crate::types::*;

/// `helix.pane.open({place, content})` —— 统一创建入口（核心实现，替代 `pane-open` 插件）。
pub(crate) fn js_pane_open(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let opts = args
        .first()
        .and_then(JsValue::as_object)
        .ok_or_else(|| crate::js_err("helix.pane.open: requires {place, content}"))?;
    let raw_place: String = match opts.get(JsString::from("place"), ctx)? {
        v if v.is_null_or_undefined() => "right".to_string(),
        v => v
            .try_js_into(ctx)
            .map_err(|_| crate::js_err("helix.pane.open: place must be a string"))?,
    };
    let place = match raw_place.as_str() {
        "below" => "bottom".to_string(),
        "above" => "top".to_string(),
        _ => raw_place,
    };
    if !["right", "left", "top", "bottom"].contains(&place.as_str()) {
        return Err(crate::js_err(format!(
            "helix.pane.open: unknown place '{place}'"
        )));
    }
    let content = opts.get(JsString::from("content"), ctx)?;
    let content = if content.is_null_or_undefined() {
        boa_engine::object::ObjectInitializer::new(ctx)
            .build()
            .into()
    } else {
        content
    };
    // 统一入口 = 既有 split 的形状收敛；返回 undefined（创建在下一帧可见）。
    js_split(
        &JsValue::undefined(),
        &[JsValue::from(JsString::from(place)), content],
        ctx,
    )?;
    Ok(JsValue::undefined())
}

pub(crate) fn js_split(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let dir: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    if !["right", "left", "top", "bottom"].contains(&dir.as_str()) {
        return Err(crate::js_err(format!("helix.split: unknown dir '{dir}'")));
    }
    let opts = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .as_object()
        .ok_or_else(|| crate::js_err("helix.split: opts object required"))?;
    // 新叶子预分配 id（面板回调注册在 POPUPS 下）
    let id = crate::state::next_terminal_view_id(crate::host::host_state(ctx));
    let (kind, cmd, size) =
        if let Some(term) = opts.get(JsString::from("terminal"), ctx)?.as_object() {
            let cmd: String = term.get(JsString::from("cmd"), ctx)?.try_js_into(ctx)?;
            let size: u16 = obj_opt_u16(&term, "size", ctx, "helix.split")?.unwrap_or(30);
            ("terminal".to_string(), Some(cmd), size)
        } else if let Some(panel) = opts.get(JsString::from("panel"), ctx)?.as_object() {
            let render = panel.get(JsString::from("render"), ctx)?;
            if render.as_callable().is_none() {
                return Err(crate::js_err(
                    "helix.split: panel render must be a function",
                ));
            }
            let on_key = panel.get(JsString::from("onKey"), ctx)?;
            // B 阶段：`helix.split(.., {panel:{render,onKey,scope}})` 同样可绑作用域
            let key_scope: Option<String> = panel
                .get(JsString::from("scope"), ctx)
                .ok()
                .filter(|v| !v.is_null_or_undefined())
                .and_then(|v| v.try_js_into::<String>(ctx).ok());
            let size: u16 = obj_opt_u16(&panel, "size", ctx, "helix.split")?.unwrap_or(30);
            let (view_w, view_h) = crate::viewport_snapshot_in(crate::host::host_state(ctx));
            crate::permissions::bind_callback(
                crate::host::host_state(ctx),
                crate::permissions::CbKey::popup(id),
            );
            with_popups(crate::host::host_state(ctx), |p| {
                p.insert(
                    id,
                    PopupCallbacks {
                        render,
                        on_key: on_key.as_callable().map(|_| on_key),
                        on_close: None,
                        key_scope: key_scope.clone(),
                        native: None,
                        frame: None,
                        viewport: Some((view_w.max(1), view_h.max(1), None)),
                        refreshed_epoch: 0,
                        dirty: true,
                    },
                )
            });
            ("panel".to_string(), None, size)
        } else {
            return Err(crate::js_err(
                "helix.split: opts must have 'terminal' or 'panel'",
            ));
        };
    // `at`: "root" = 整窗切一刀（新 pane 跨满整宽/整高），或一个组 id 的十进制串
    let at_js = opts.get(JsString::from("at"), ctx)?;
    let at = if at_js.is_undefined() || at_js.is_null() {
        None
    } else if at_js.is_number() {
        Some(at_js.to_string(ctx)?.to_std_string_escaped())
    } else {
        Some(at_js.try_js_into::<String>(ctx)?)
    };
    let owner = crate::permissions::current_owner(crate::host::host_state(ctx))
        .or_else(|| crate::permissions::current_declared(crate::host::host_state(ctx)));
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::SplitLeaf(SplitLeafReq {
            id,
            dir,
            kind,
            cmd,
            size,
            at,
            owner,
        }),
    );
    Ok(JsValue::from(id))
}

pub(crate) fn js_buffer_open(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    if path.trim().is_empty() {
        return Err(crate::js_err(
            "helix.buffer_open: path must be a non-empty string",
        ));
    }
    let split = if let Some(opts) = args.get(1).unwrap_or(&JsValue::undefined()).as_object() {
        let s = obj_opt_str(&opts, "split", ctx, "helix.buffer_open")?;
        match s.as_deref() {
            Some("h") | Some("v") => s,
            Some(other) => {
                return Err(crate::js_err(format!(
                    "helix.buffer_open: split must be 'h' or 'v', got '{other}'"
                )));
            }
            None => None,
        }
    } else {
        None
    };
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::OpenBufferLeaf(OpenBufferLeafReq { path, split }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_close_leaf(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::CloseLeaf(CloseLeafReq { id }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_zoom_leaf(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ZoomLeaf(ZoomLeafReq { id }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_unzoom(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    crate::state::push_ui_request_in(crate::host::host_state(_ctx), UiRequest::Unzoom);
    Ok(JsValue::undefined())
}

pub(crate) fn js_resize_leaf(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let ratio: f64 = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ResizeLeaf(ResizeLeafReq {
            id,
            ratio: ratio as f32,
        }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_focus_leaf(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::FocusLeaf(FocusLeafReq { id }),
    );
    Ok(JsValue::undefined())
}

/// `helix.set_register(text, register?)`：写寄存器（默认未命名寄存器 `"`）。
///
/// 为什么需要:插件拿不到剪贴板/寄存器（"复制这个变量的值"这种操作做不了）。
pub(crate) fn js_set_register(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let text: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("set_register: 'text' must be a string"))?;
    let register = args
        .get(1)
        .map(|v| v.try_js_into::<String>(ctx))
        .transpose()
        .map_err(|_| crate::js_err("set_register: 'register' must be a string"))?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::SetRegister(SetRegisterReq { text, register }),
    );
    Ok(JsValue::undefined())
}

/// `helix.set_readonly(on, all?)`：切换强制只读（`Document::apply` / `:write` 都检查）。
pub(crate) fn js_set_readonly(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let on: bool = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("set_readonly: 'on' must be a boolean"))?;
    let all = args
        .get(1)
        .map(|v| v.try_js_into::<bool>(ctx))
        .transpose()
        .map_err(|_| crate::js_err("set_readonly: 'all' must be a boolean"))?
        .unwrap_or(false);
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::SetReadonly(SetReadonlyReq { on, all }),
    );
    Ok(JsValue::undefined())
}

/// `helix.pane.focus_panel(id)`：按**面板实例 id**（`open_panel` 的返回值）聚焦。
pub(crate) fn js_focus_panel(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::FocusPanel(FocusPanelReq { id }),
    );
    Ok(JsValue::undefined())
}

/// helix.layout_resize(id, "h"|"v", delta)：方向感知调整叶子份额。
/// delta>0 增大该叶子（clamp 0.05~0.95）；方向与直接父 Split 不匹配则不生效。
pub(crate) fn js_resize_leaf_dir(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let dir: String = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    if dir != "h" && dir != "v" {
        return Err(crate::js_err("layout_resize: dir must be 'h' or 'v'"));
    }
    let delta: f64 = args
        .get(2)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::ResizeLeafDir(ResizeLeafDirReq {
            id,
            dir,
            delta: delta as f32,
        }),
    );
    Ok(JsValue::undefined())
}

/// helix.layout_swap(id1, id2)：交换两个叶子的内容（组件引用互换）
pub(crate) fn js_swap_leaves(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id1: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let id2: u64 = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::SwapLeaves(SwapLeavesReq { id1, id2 }),
    );
    Ok(JsValue::undefined())
}

/// helix.pane.minimize(id, minimized)：最小化/恢复叶子（不占布局，渲染为底部标题横条）
pub(crate) fn js_minimize_leaf(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let minimized: bool = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::MinimizeLeaf(MinimizeLeafReq { id, minimized }),
    );
    Ok(JsValue::undefined())
}

/// 方向统一解析：left/right/up/down → (dir, first_side)。
fn parse_dir(dir: &str) -> Option<(String, bool)> {
    match dir {
        "left" => Some(("h".into(), true)),
        "right" => Some(("h".into(), false)),
        "up" => Some(("v".into(), true)),
        "down" => Some(("v".into(), false)),
        _ => None,
    }
}

/// helix.pane.focus_dir(id, "left"|"right"|"up"|"down")：聚焦方向邻居
pub(crate) fn js_focus_leaf_dir(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let dir: String = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    if parse_dir(&dir).is_none() {
        return Err(crate::js_err(
            "layout_focus: dir must be left/right/up/down",
        ));
    }
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::FocusLeafDir(FocusLeafDirReq { id, dir }),
    );
    Ok(JsValue::undefined())
}

/// helix.pane.move(id, "left"|...)：与方向邻居交换内容
pub(crate) fn js_swap_leaf_dir(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let dir: String = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let Some(_) = parse_dir(&dir) else {
        return Err(crate::js_err(
            "layout_swap_dir: dir must be left/right/up/down",
        ));
    };
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::SwapLeafDir(SwapLeafDirReq { id, dir }),
    );
    Ok(JsValue::undefined())
}

/// helix.pane.equalize(id)：叶子所在 Split 恢复 50/50
pub(crate) fn js_equalize_leaf(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::EqualizeLeaf(EqualizeLeafReq { id }),
    );
    Ok(JsValue::undefined())
}

/// `helix.pane.move_into(id, {at, dir, size})`：把已有 pane 搬到指定位置。
///
/// `at` 同 `helix.split`：缺省/`"root"` = 整窗边缘，数字 = 组（容器节点）id。
/// 用来"事后修形"：`ed1 | (ed2/term)` 里那个半宽 term → `move_into(term, {at:"root"})`
/// 就变成横跨整宽的地板。
pub(crate) fn js_pane_move_into(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let opts = args.get(1).unwrap_or(&JsValue::undefined()).as_object();
    let dir = match &opts {
        Some(o) => obj_opt_str(o, "dir", ctx, "helix.pane.move_into")?,
        None => None,
    };
    let size = match &opts {
        Some(o) => obj_opt_u16(o, "size", ctx, "helix.pane.move_into")?,
        None => None,
    };
    let at = match &opts {
        Some(o) => {
            let v = o.get(JsString::from("at"), ctx)?;
            if v.is_undefined() || v.is_null() {
                None
            } else if v.is_number() {
                Some(v.to_string(ctx)?.to_std_string_escaped())
            } else {
                Some(v.try_js_into::<String>(ctx)?)
            }
        }
        None => None,
    };
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::PaneMoveInto(PaneMoveIntoReq {
            id,
            at,
            dir: dir.unwrap_or_else(|| "bottom".to_string()),
            size: size.unwrap_or(10),
        }),
    );
    Ok(JsValue::undefined())
}

/// helix.pane.fix(id, fixed)：设置/取消叶子 fixed 标记
/// （fixed 叶子不被 swap/resize/close/minimize/equalize，可被焦点穿过）
pub(crate) fn js_layout_fix(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: f64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("layout_fix: id must be a number"))?;
    if id < 0.0 || id.fract() != 0.0 {
        return Err(crate::js_err(
            "layout_fix: id must be a non-negative integer",
        ));
    }
    let fixed: bool = args
        .get(1)
        .cloned()
        .unwrap_or(JsValue::from(false))
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("layout_fix: fixed must be a boolean"))?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::LayoutFix(LayoutFixReq {
            id: id as u64,
            fixed,
        }),
    );
    Ok(JsValue::undefined())
}

/// JSON.parse 公共路径（不经 eval 字符串转义——Debug 格式的 \" 双重转义会让 JSON.parse 报错）
pub(crate) fn js_json_parse(
    json: String,
    ctx: &mut Context,
    api: &str,
) -> boa_engine::JsResult<JsValue> {
    let json_global = ctx.global_object().get(JsString::from("JSON"), ctx)?;
    let parse = json_global
        .as_object()
        .ok_or_else(|| crate::js_err(format!("{api}: JSON missing")))?
        .get(JsString::from("parse"), ctx)?;
    let parse = parse
        .as_callable()
        .ok_or_else(|| crate::js_err(format!("{api}: JSON.parse missing")))?;
    parse
        .call(&json_global, &[JsValue::from(JsString::from(json))], ctx)
        .map_err(|e| crate::js_err(format!("{api}: {e}")))
}

/// 读取最近一次布局树序列化（helix-term 树变更时缓存；可能滞后一个操作）
/// 布局 JSON + 折叠态（`{"folds": {"<path>": [[start,end],...]}}`）。
///
/// **为什么要并进去**：`:layout save/load` 存的是 `helix.layout.get()` 的整份 JSON
/// ⇒ 折叠态只要出现在这里，就自动跟着命名布局一起存/取；否则它只能靠
/// `fold-state.json`（按文件、与布局无关）另存一份。
fn layout_json_with_folds_in(st: &HostState) -> String {
    let layout = crate::state::layout_json_in(st);
    if layout.is_empty() {
        return layout;
    }
    let folds = crate::state::layout_folds_json_in(st);
    if folds.is_empty() {
        return layout;
    }
    let (Ok(mut dump), Ok(folds)) = (
        serde_json::from_str::<serde_json::Value>(&layout),
        serde_json::from_str::<serde_json::Value>(&folds),
    ) else {
        return layout;
    };
    if let Some(obj) = dump.as_object_mut() {
        obj.insert("folds".to_string(), folds);
    }
    dump.to_string()
}

pub(crate) fn js_get_layout(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let json = layout_json_with_folds_in(host_state(ctx));
    if json.is_empty() {
        return Ok(JsValue::null());
    }
    js_json_parse(json, ctx, "get_layout")
}

/// `helix.pane.float(id)` —— 把叶子浮动起来(平铺 → 浮窗)。
/// 命名取自 zellij 插件 API 的 `float_multiple_panes` / `embed_multiple_panes`:
/// 它的词汇是 float / embed,比自造的 "set_place" 更贴用户预期。
pub(crate) fn js_pane_float(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    pane_place_req(args, ctx, "pane.float", true)
}

/// `helix.pane.embed(id)` —— 把浮动的叶子收回平铺(浮窗 → 平铺)。
pub(crate) fn js_pane_embed(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    pane_place_req(args, ctx, "pane.embed", false)
}

/// float/embed 共用的参数解析 + 请求入队
fn pane_place_req(
    args: &[JsValue],
    ctx: &mut Context,
    who: &str,
    float: bool,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let req = if float {
        UiRequest::PaneFloat(PaneFloatReq { id })
    } else {
        UiRequest::PaneEmbed(PaneEmbedReq { id })
    };
    let _ = who;
    crate::state::push_ui_request_in(crate::host::host_state(ctx), req);
    Ok(JsValue::undefined())
}

/// pane 清单:helix.pane.list() → `[{id, place, focused, fixed, pinned, z?, rect?}]`。
/// place 取 `tiled` / `rail` / `float` —— 浮窗在这里也能看到了(之前 get_layout 看不到)。
pub(crate) fn js_pane_list(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let json = crate::state::panes_json_in(host_state(ctx));
    if json.is_empty() {
        let parsed = js_json_parse("{\"panes\":[]}".to_string(), ctx, "pane.list")?;
        let obj = parsed
            .as_object()
            .ok_or_else(|| crate::js_err("pane.list: 解析失败（返回值不是对象）"))?;
        return obj
            .get(JsString::from("panes"), ctx)
            .map_err(|_| crate::js_err("pane.list: 解析失败"));
    }
    let parsed = js_json_parse(json, ctx, "pane.list")?;
    let obj = parsed
        .as_object()
        .ok_or_else(|| crate::js_err("pane.list: 解析失败（返回值不是对象）"))?;
    obj.get(JsString::from("panes"), ctx)
        .map_err(|_| crate::js_err("pane.list: 解析失败"))
}

/// `helix.pane.raise(id)` —— 把浮动 pane 提到最上层(仅浮窗有意义;非浮窗是无操作)
pub(crate) fn js_pane_raise(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::PaneRaise(PaneRaiseReq { id }),
    );
    Ok(JsValue::undefined())
}

/// `helix.pane.pin(id, on)` —— pin(置顶)/取消。**`on` 必须显式给出**:
/// 隐式取反要先读快照,而快照可能落后一帧 → 连续调用会抖动。
pub(crate) fn js_pane_pin(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let on: bool = args
        .get(1)
        .ok_or_else(|| crate::js_err("helix.pane.pin: 需要显式 on(true/false);不隐式取反"))?
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::PanePin(PanePinReq { id, on }),
    );
    Ok(JsValue::undefined())
}

/// `helix.stack.create(id)` —— 与**兄弟窗**建组(锚 = `id`)。
/// 规格 A.7:非兄弟无法堆叠(排除一个不会让另一个占满原区域,轮转会跳位置),
/// 所以这是"无效操作"而不是"报错" —— 结果在下一帧可见(与 float/close 等一致)。
pub(crate) fn js_stack_create(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::StackCreate(StackCreateReq { id }),
    );
    Ok(JsValue::undefined())
}

/// `helix.stack.activate(id, member)` —— 让 `member` 成为当前显示的那个(轮转)。
pub(crate) fn js_stack_activate(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    let member: u64 = args
        .get(1)
        .ok_or_else(|| crate::js_err("helix.stack.activate: 需要 member(要显示的那个成员)"))?
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::StackActivate(StackActivateReq { id, member }),
    );
    Ok(JsValue::undefined())
}

/// `helix.stack.remove(id)` —— 把叶子摘出组(组剩 1 个则解散)
pub(crate) fn js_stack_remove(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::StackRemove(StackRemoveReq { id }),
    );
    Ok(JsValue::undefined())
}

/// `helix.stack.list()` —— 当前所有堆叠组:`[{anchor, members}]`。
/// 复用 `pane.list()` 的同一份快照(其中每个平铺叶带 `stack` 成员数组),
/// 所以与 pane 视图永不失配;按锚 id 去重(组内每个成员都会报同一份 members)。
pub(crate) fn js_stack_list(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let json = crate::state::panes_json_in(host_state(ctx));
    let mut seen = std::collections::HashSet::new();
    let mut groups: Vec<serde_json::Value> = Vec::new();
    if !json.is_empty() {
        let v: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
        if let Some(arr) = v.get("panes").and_then(|p| p.as_array()) {
            for e in arr {
                let Some(m) = e.get("stack").and_then(|s| s.as_array()) else {
                    continue;
                };
                if m.len() < 2 {
                    continue;
                }
                let Some(anchor) = m.first().and_then(|x| x.as_u64()) else {
                    continue;
                };
                if !seen.insert(anchor) {
                    continue; // 组内每个成员都报同一份 members,按锚去重
                }
                groups.push(serde_json::json!({ "anchor": anchor, "members": m }));
            }
        }
    }
    let parsed = js_json_parse(
        serde_json::json!({ "stacks": groups }).to_string(),
        ctx,
        "stack.list",
    )?;
    let obj = parsed
        .as_object()
        .ok_or_else(|| crate::js_err("stack.list: 解析失败（返回值不是对象）"))?;
    obj.get(JsString::from("stacks"), ctx)
        .map_err(|_| crate::js_err("stack.list: 解析失败"))
}

/// `helix.pane.info(id)` —— 单个 pane 的信息(找不到 → `null`)。
/// **复用 `pane.list()` 的同一份快照**,不新增任何 Rust 侧状态、不等下一帧。
pub(crate) fn js_pane_info(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let want: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("helix.pane.info: id must be a number"))?;
    let arr = js_pane_list(&JsValue::undefined(), &[], ctx)?;
    let Some(arr) = arr.as_object() else {
        return Ok(JsValue::null());
    };
    let len: u64 = arr.get(JsString::from("length"), ctx)?.try_js_into(ctx)?;
    for i in 0..len {
        let item = arr.get(i, ctx)?;
        if let Some(o) = item.as_object() {
            if let Ok(idv) = o.get(JsString::from("id"), ctx) {
                if idv
                    .try_js_into::<u64>(ctx)
                    .map(|id| id == want)
                    .unwrap_or(false)
                {
                    return Ok(item);
                }
            }
        }
    }
    Ok(JsValue::null())
}

/// 当前平级模式:helix.pane_mode.current() → "Normal"|"Locked"|"Pane"|…
pub(crate) fn js_pane_mode_current(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let json = crate::state::pane_mode_json_in(host_state(ctx));
    if json.is_empty() {
        return Ok(JsValue::from(JsString::from("Normal")));
    }
    let obj = js_json_parse(json, ctx, "pane_mode.current")?;
    Ok(obj
        .as_object()
        .and_then(|o| o.get(JsString::from("mode"), ctx).ok())
        .unwrap_or_else(|| JsValue::from(JsString::from("Normal"))))
}

/// 当前模式（含子前缀）的键位表:
/// `helix.pane_mode.keymap() → {mode, title, keys:[{key,desc,desc_en,enabled,reason?,reason_en?}]}`。
/// `desc` 中文、`desc_en` 英文；条目由 Rust 侧单一来源提供,插件(which-key)不必再硬编码。
pub(crate) fn js_pane_mode_keymap(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let json = crate::state::pane_mode_json_in(host_state(ctx));
    if json.is_empty() {
        return js_json_parse(
            "{\"mode\":\"Normal\",\"keys\":[]}".to_string(),
            ctx,
            "pane_mode.keymap",
        );
    }
    js_json_parse(json, ctx, "pane_mode.keymap")
}

/// 组件状态只读:helix.get_component_state(id) → 对象(未注册 → null)。
/// 状态由 Rust 组件经 JSON 字符串提供(register_component_state),JS 视图层据此画外观。
/// 打开文档列表:helix.buffer.list() → [{id, path, name, dirty, language}] (只读快照)。
/// BUFFERS JSON 形如 {"current": id, "buffers": [...]}
pub(crate) fn js_buffers(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let json = crate::state::buffers_json_in(host_state(ctx));
    if json.is_empty() {
        return Ok(JsValue::null());
    }
    let parsed = js_json_parse(json, ctx, "buffers")?;
    let Some(obj) = parsed.as_object() else {
        return Ok(JsValue::null());
    };
    obj.get(JsString::from("buffers"), ctx)
}

/// 当前文档 id:helix.buffer.current()
pub(crate) fn js_current_buffer(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let json = crate::state::buffers_json_in(host_state(ctx));
    if json.is_empty() {
        return Ok(JsValue::undefined());
    }
    let parsed = js_json_parse(json, ctx, "current_buffer")?;
    let Some(obj) = parsed.as_object() else {
        return Ok(JsValue::undefined());
    };
    obj.get(JsString::from("current"), ctx)
}

/// 聚焦指定文档:helix.buffer.focus(id) — 当前 view 切换到该文档
pub(crate) fn js_focus_buffer(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("focus_buffer: id must be a number"))?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::FocusBuffer(FocusBufferReq { id }),
    );
    Ok(JsValue::undefined())
}

/// `helix.fold.list()` —— 当前文档的折叠快照（helix-term 每帧推来）。
///
/// 形如 `[{start_line, end_line, hidden_lines}]`（0-based，`end_line` **不含**）。
pub(crate) fn js_fold_list(
    _this: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let json = crate::state::folds_json_in(host_state(ctx));
    if json.is_empty() {
        return Ok(JsValue::null());
    }
    js_json_parse(json, ctx, "fold.list")
}

fn fold_line_req(
    args: &[JsValue],
    ctx: &mut Context,
    name: &str,
) -> boa_engine::JsResult<FoldLineReq> {
    let line: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err(format!("{name}: line must be a number")))?;
    Ok(FoldLineReq {
        line: line as usize,
    })
}

/// `helix.fold.open(line)`：展开该行所在的折叠。
pub(crate) fn js_fold_open(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let req = fold_line_req(args, ctx, "fold.open")?;
    crate::state::push_ui_request_in(crate::host::host_state(ctx), UiRequest::FoldOpen(req));
    Ok(JsValue::undefined())
}

/// `helix.fold.close(line)`：把该行所在的块折上。
pub(crate) fn js_fold_close(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let req = fold_line_req(args, ctx, "fold.close")?;
    crate::state::push_ui_request_in(crate::host::host_state(ctx), UiRequest::FoldClose(req));
    Ok(JsValue::undefined())
}

/// `helix.fold.toggle(line)`：该行有折叠就开，没有就折。
pub(crate) fn js_fold_toggle(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let req = fold_line_req(args, ctx, "fold.toggle")?;
    crate::state::push_ui_request_in(crate::host::host_state(ctx), UiRequest::FoldToggle(req));
    Ok(JsValue::undefined())
}

/// `helix.fold.open_all()`：全部展开。
pub(crate) fn js_fold_open_all(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    crate::state::push_ui_request_in(crate::host::host_state(_ctx), UiRequest::FoldOpenAll);
    Ok(JsValue::undefined())
}

/// `helix.fold.close_all()`：按 `fold-method` 折全部（与 `zM` 同一份实现）。
pub(crate) fn js_fold_close_all(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    crate::state::push_ui_request_in(crate::host::host_state(_ctx), UiRequest::FoldCloseAll);
    Ok(JsValue::undefined())
}

/// 重排当前 pane 的 bufferline：helix.buffer.move(id, to) —— 把文档 `id` 移到活动编辑
/// view 的 `pane_buffers` 第 `to` 位（0-based；越界 clamp 到末尾）。
///
/// 与 `:buffer-move-left/right` 共用同一份 per-pane 列表顺序 ⇒ 下一帧该 pane 的
/// bufferline / `:buffer-next` 自动一致；`buffer.list()` 仍返回全局打开文档快照。
pub(crate) fn js_move_buffer(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("buffer.move: id must be a number"))?;
    let to: u64 = args
        .get(1)
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("buffer.move: to must be a number"))?;
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::MoveBuffer(MoveBufferReq {
            id,
            to: to as usize,
        }),
    );
    Ok(JsValue::undefined())
}

pub(crate) fn js_get_component_state(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("get_component_state: id must be a number"))?;
    let Some(json) = crate::state::get_component_state_json(crate::host::host_state(ctx), id)
    else {
        return Ok(JsValue::null());
    };
    js_json_parse(json, ctx, "get_component_state")
}

/// 恢复布局树：序列化传入的布局对象为 JSON，宿主据此重建
pub(crate) fn js_restore_layout(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let dump = args.first().cloned().unwrap_or(JsValue::undefined());
    if dump.is_null_or_undefined() {
        return Err(crate::js_err(
            "helix.restore_layout: layout object required",
        ));
    }
    // 用 `JsValue::to_json` 序列化传入对象。
    //
    // 早先这里是 `ctx.eval("JSON.stringify(arguments[0])")` —— 只在**顶层脚本**里成立：
    // 从插件命令回调里调 `helix.layout.restore(dump)` 会炸
    // `ReferenceError: arguments is not defined`（实测，`layout_get_carries_folds…` 抓到的）。
    let json: String = dump
        .to_json(ctx)
        .map_err(|e| crate::js_err(format!("restore_layout: {e}")))?
        .map(|v| v.to_string())
        .unwrap_or_else(|| "null".to_string());
    crate::state::push_ui_request_in(
        crate::host::host_state(ctx),
        UiRequest::CacheLayout(CacheLayoutReq { text: json }),
    );
    Ok(JsValue::undefined())
}

// ══════════════════════════════════════════════════════════════
// 布局文件持久化(`helix.layout.save/load/list/delete`,规格 ③)
//
// 纯函数内核 + 薄 JS 包装:内核只吃 `dir`,所以单测能用 tempdir 直接构造,
// 不必碰全局 OnceLock(同 `resolve_in` / `plugin_roots_for` 的做法)。
// ══════════════════════════════════════════════════════════════

/// 名字 → 文件路径。**只允许 `[A-Za-z0-9_-]`** —— 否则 `../x` 能写出目录外。
fn layout_path_in(dir: &std::path::Path, name: &str) -> Result<std::path::PathBuf, String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!(
            "非法的布局名 {name:?}:只允许字母/数字/下划线/连字符"
        ));
    }
    Ok(dir.join(format!("{name}.json")))
}

fn layout_save_in(dir: &std::path::Path, name: &str, json: &str) -> Result<(), String> {
    let path = layout_path_in(dir, name)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("建目录 {}: {e}", dir.display()))?;
    std::fs::write(&path, json).map_err(|e| format!("写 {}: {e}", path.display()))
}

fn layout_load_in(dir: &std::path::Path, name: &str) -> Result<String, String> {
    let path = layout_path_in(dir, name)?;
    std::fs::read_to_string(&path).map_err(|e| format!("读 {}: {e}", path.display()))
}

/// 列出已保存的布局名(按字典序;目录不存在 → 空)
fn layout_list_in(dir: &std::path::Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                return None;
            }
            p.file_stem().and_then(|s| s.to_str()).map(str::to_string)
        })
        .collect();
    out.sort();
    out
}

fn layout_delete_in(dir: &std::path::Path, name: &str) -> Result<bool, String> {
    let path = layout_path_in(dir, name)?;
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("删 {}: {e}", path.display())),
    }
}

fn want_dir_in(st: &crate::host::HostState) -> Result<&'static std::path::Path, JsError> {
    crate::state::layouts_dir(st)
        .map(|p| p.as_path())
        .ok_or_else(|| js_err("布局目录未设置(helix-term 启动时应设置)"))
}

/// 显式会话版本：核心 `:layout save`。
pub fn layout_save_with(st: &crate::host::HostState, name: &str) -> Result<(), String> {
    let json = layout_json_with_folds_in(st);
    if json.is_empty() {
        return Err("还没有布局快照(需编辑器先渲染过至少一帧)".to_string());
    }
    layout_save_in(layout_dir_in(st)?, name, &json)
}

/// 核心 `:layout save <name>` 用；与 `helix.layout.save` 共用同一内核。
#[cfg(test)]
pub fn layout_save(name: &str) -> Result<(), String> {
    crate::host::with_host_ref_or_init(|h| layout_save_with(h.state(), name))
}

/// 显式会话版本：核心 `:layout load`。
pub fn layout_load_with(st: &crate::host::HostState, name: &str) -> Result<(), String> {
    let json = layout_load_in(layout_dir_in(st)?, name)?;
    crate::state::push_ui_request_in(st, UiRequest::CacheLayout(CacheLayoutReq { text: json }));
    Ok(())
}

/// 核心 `:layout load <name>` 用；与 `helix.layout.load` 走同一条 `CacheLayout` 通道。
#[cfg(test)]
pub fn layout_load(name: &str) -> Result<(), String> {
    crate::host::with_host_ref_or_init(|h| layout_load_with(h.state(), name))
}

fn layout_dir_in(st: &crate::host::HostState) -> Result<&'static std::path::Path, String> {
    crate::state::layouts_dir(st)
        .map(|p| p.as_path())
        .ok_or_else(|| "布局目录未设置(helix-term 启动时应设置)".to_string())
}

/// 显式会话版本：核心 `:layout list`。
pub fn layout_list_with(st: &crate::host::HostState) -> Vec<String> {
    match crate::state::layouts_dir(st) {
        Some(dir) => layout_list_in(dir),
        None => Vec::new(),
    }
}

/// 核心 `:layout list` 用。
#[cfg(test)]
pub fn layout_list() -> Vec<String> {
    crate::host::with_host_ref_or_init(|h| layout_list_with(h.state()))
}

/// 显式会话版本：核心 `:layout delete`。
pub fn layout_delete_with(st: &crate::host::HostState, name: &str) -> Result<bool, String> {
    layout_delete_in(layout_dir_in(st)?, name)
}

/// 核心 `:layout delete <name>` 用；不存在返回 false。
#[cfg(test)]
pub fn layout_delete(name: &str) -> Result<bool, String> {
    crate::host::with_host_ref_or_init(|h| layout_delete_with(h.state(), name))
}

fn arg_name(args: &[JsValue], ctx: &mut Context, who: &str) -> Result<String, JsError> {
    args.first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| js_err(format!("{who}: name must be a string")))
}

/// `helix.layout.save(name)` —— 把当前布局快照写成 `<config>/layouts/<name>.json`
pub(crate) fn js_layout_save(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name = arg_name(args, ctx, "helix.layout.save")?;
    let st = crate::host::host_state_rc(ctx);
    let json = layout_json_with_folds_in(st.as_ref());
    if json.is_empty() {
        return Err(js_err(
            "helix.layout.save: 还没有布局快照(需编辑器先渲染过至少一帧)",
        ));
    }
    layout_save_in(want_dir_in(st.as_ref())?, &name, &json).map_err(js_err)?;
    Ok(JsValue::from(true))
}

/// `helix.layout.load(name)` —— 读文件并应用(与 `restore` 同一条通道)
pub(crate) fn js_layout_load(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name = arg_name(args, ctx, "helix.layout.load")?;
    let st = crate::host::host_state_rc(ctx);
    let json = layout_load_in(want_dir_in(st.as_ref())?, &name).map_err(js_err)?;
    crate::state::push_ui_request_in(
        st.as_ref(),
        UiRequest::CacheLayout(CacheLayoutReq { text: json }),
    );
    Ok(JsValue::from(true))
}

/// `helix.layout.list()` —— 已保存的布局名
pub(crate) fn js_layout_list(
    _t: &JsValue,
    _args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let names = match crate::state::layouts_dir(crate::host::host_state(ctx)) {
        Some(dir) => layout_list_in(dir),
        None => Vec::new(),
    };
    let arr = boa_engine::object::builtins::JsArray::new(ctx)?;
    for (i, n) in names.iter().enumerate() {
        let _ = arr.set(i, JsValue::from(JsString::from(n.as_str())), false, ctx);
    }
    Ok(arr.into())
}

/// `helix.layout.delete(name)` —— 删除;不存在返回 false
pub(crate) fn js_layout_delete(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let name = arg_name(args, ctx, "helix.layout.delete")?;
    let st = crate::host::host_state_rc(ctx);
    Ok(JsValue::from(
        layout_delete_in(want_dir_in(st.as_ref())?, &name).map_err(js_err)?,
    ))
}

#[cfg(test)]
mod layout_file_tests {
    use super::*;

    /// save → list → load → delete 全程(用 tempdir,不碰全局)
    #[test]
    fn save_list_load_delete_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        assert!(layout_list_in(d).is_empty(), "空目录 → 空列表");

        layout_save_in(d, "dev", r#"{"tree":{"type":"leaf","id":0}}"#).unwrap();
        layout_save_in(d, "aaa", r#"{"tree":{"type":"leaf","id":1}}"#).unwrap();
        assert_eq!(layout_list_in(d), vec!["aaa", "dev"], "按字典序");
        assert!(layout_load_in(d, "dev").unwrap().contains("\"id\":0"));

        assert!(layout_delete_in(d, "dev").unwrap(), "删除已存在 → true");
        assert!(!layout_delete_in(d, "dev").unwrap(), "再删 → false");
        assert_eq!(layout_list_in(d), vec!["aaa"]);
    }

    /// 名字校验:路径穿越必须被挡住(否则能写出目录外)
    #[test]
    fn rejects_path_traversal_and_bad_names() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["../escape", "a/b", "", "a b", "a.b", ".."] {
            assert!(
                layout_save_in(dir.path(), bad, "{}").is_err(),
                "应拒绝坏名字: {bad:?}"
            );
        }
        // 合法的都接受
        for ok in ["dev", "my-layout", "layout_1", "A9"] {
            assert!(layout_save_in(dir.path(), ok, "{}").is_ok(), "应接受: {ok}");
        }
    }
}
