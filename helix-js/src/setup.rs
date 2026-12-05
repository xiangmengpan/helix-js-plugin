//! `init.js` 的**声明式配置入口**（bootstrap 阶段）。
//!
//! 用户在 `~/.config/helix/init.js` 里可以写：
//!
//! ```js
//! helix.setup({ editor: { scrolloff: 9 }, ... });
//! ```
//!
//! 这段代码在**编辑器创建之前**由 `Config::load_default` 用本模块的**最小 boa 上下文**
//! 求值一次：只注册 `helix.setup`（收集 JSON）/ `helix.start` / `helix.load`（占位），
//! 不加载插件运行时、不碰线程局部状态。收集结果交给 helix-term 合并到已解析的
//! `config.toml` 之上（init.js 优先）。
//!
//! 之后真正的 JS 宿主会**再次**求值同一个 init.js。为避免第二次求值因为
//! `helix.setup` 不存在而抛错，真实运行时里也挂了一个 **no-op**（见 `lib.rs` 的
//! `build_engine`）；它刻意**不**进入公共 API 表（`api.rs`），因为那会要求同步
//! d.ts / docs / 运行时副本，而这里它只是 bootstrap 的兼容垫片。

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsString, JsValue, NativeFunction, Source};

/// bootstrap 阶段收集到的 setup 值（多次 `helix.setup` 调用深合并后的结果）。
pub type SetupSlot = Rc<RefCell<Option<serde_json::Value>>>;

/// 读取并求值 `path`（通常是 `~/.config/helix/init.js`）。
///
/// - 文件不存在 ⇒ `Ok(None)`；
/// - 文件存在但没有任何 `helix.setup(...)` 调用 ⇒ `Ok(None)`；
/// - 有调用 ⇒ `Ok(Some(合并后的对象))`；
/// - 求值 / 参数 / JSON 转换失败 ⇒ `Err(带 JS 错误的说明)`。
pub fn load_init_setup(path: &Path) -> Result<Option<serde_json::Value>, String> {
    let src = match std::fs::read(path) {
        Ok(src) => src,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("init.js setup: 读不到 {}: {err}", path.display())),
    };

    // 没有 `helix.setup` 字样的文件完全不求值：init.js 同时也是**插件入口**，
    // 里面可能有任意运行期 API（echo/map/define_config…）。bootstrap 上下文只认识
    // setup/start/load，求值它只会制造假错误。没有 setup 时行为与改造前完全一致。
    if !src
        .windows(b"helix.setup".len())
        .any(|window| window == b"helix.setup")
    {
        return Ok(None);
    }

    let mut ctx = Context::default();
    let slot: SetupSlot = Rc::new(RefCell::new(None));
    ctx.insert_data(Rc::clone(&slot));
    register_bootstrap_helix(&mut ctx)
        .map_err(|e| format!("init.js setup: 注册 helix 对象失败: {e}"))?;

    ctx.eval(Source::from_bytes(&src))
        .map_err(|e| format!("init.js setup: 求值 {} 失败: {e}", path.display()))?;

    let result = slot.borrow().clone();
    Ok(result)
}

/// 在最小上下文里建 `helix`：只挂 bootstrap 需要的三个函数。
fn register_bootstrap_helix(ctx: &mut Context) -> boa_engine::JsResult<()> {
    let attr = Attribute::READONLY | Attribute::NON_ENUMERABLE;
    let mut builder = ObjectInitializer::new(ctx);
    builder.function(
        NativeFunction::from_fn_ptr(js_setup),
        JsString::from("setup"),
        1,
    );
    builder.function(
        NativeFunction::from_fn_ptr(js_noop),
        JsString::from("start"),
        1,
    );
    builder.function(
        NativeFunction::from_fn_ptr(js_noop),
        JsString::from("load"),
        1,
    );
    let helix = builder.build();
    ctx.register_global_property(JsString::from("helix"), helix, attr)
}

/// `helix.setup(value)`：要求对象；多次调用深合并（对象递归，数组整体替换，后者胜）。
fn js_setup(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> boa_engine::JsResult<JsValue> {
    let value = args.first().cloned().unwrap_or_else(JsValue::undefined);
    let is_plain_object = value.as_object().is_some_and(|object| !object.is_array());
    if !is_plain_object {
        return Err(crate::js_err("helix.setup: expected an object"));
    }
    let json = value
        .to_json(ctx)
        .map_err(|e| crate::js_err(format!("helix.setup: {e}")))?
        .ok_or_else(|| crate::js_err("helix.setup: value is not JSON-serializable"))?;

    let slot = ctx
        .get_data::<SetupSlot>()
        .cloned()
        .ok_or_else(|| crate::js_err("helix.setup: internal bootstrap state missing"))?;
    let mut slot = slot.borrow_mut();
    match slot.as_mut() {
        Some(existing) => deep_merge(existing, json),
        None => *slot = Some(json),
    }
    Ok(JsValue::undefined())
}

/// `helix.start(...)` / `helix.load(...)`：bootstrap 阶段的占位，不做事。
fn js_noop(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    Ok(JsValue::undefined())
}

/// 真实运行时里的 `helix.setup` 空实现。
///
/// 同一个 init.js 会在宿主建好后被完整求值一次；那时 `setup` 已经由 helix-term
/// 在启动前消费过，再执行一遍不应改变任何状态，也不应抛错。
pub(crate) fn js_runtime_setup_noop(
    _this: &JsValue,
    _args: &[JsValue],
    _ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    Ok(JsValue::undefined())
}

/// JSON 深合并：两侧都是对象时逐键递归；其它情况（含数组）由 `overlay` 整体覆盖。
///
/// 这是 `helix.setup` 多次调用与 helix-term 叠加 setup 的共同语义：
/// **后者胜**，对象递归，数组替换。
pub fn deep_merge(base: &mut serde_json::Value, overlay: serde_json::Value) {
    match (base, overlay) {
        (serde_json::Value::Object(base_map), serde_json::Value::Object(overlay_map)) => {
            for (key, value) in overlay_map {
                match base_map.get_mut(&key) {
                    Some(existing) => deep_merge(existing, value),
                    None => {
                        base_map.insert(key, value);
                    }
                }
            }
        }
        (base, overlay) => *base = overlay,
    }
}
