//! fs-watcher 模块：`helix.watch(path, cb)` / `helix.unwatch(id)`。
//! JS 侧：校验参数、注册回调（watcher id → JsValue）、入队 UiRequest::Watch/Unwatch；
//! helix-term 侧建 notify watcher，变更经 `push_watch_event` 投递回本模块的通道，
//! 主线程 `drain_watch_events` + `resolve_watch_events` 调 JS 回调（events 数组）。

use anyhow::{anyhow, Result};
use boa_engine::object::builtins::{JsArray, JsFunction};
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsString, JsValue};
use std::collections::HashMap;

use crate::host::HostState;
use crate::types::{UiRequest, UnwatchReq, WatchChange, WatchEvent, WatchReq};

/// 事件通道：存 `HostState.watch_channel`（按会话隔离）。
/// 发送端在 `js_watch` 入队时随 `WatchReq` 交给 helix-term，notify/防抖线程直接用
/// 该 `Sender` 投递；接收端由主线程 drain，不再依赖进程级全局通道。
fn ensure_watch_channel_in(st: &HostState) -> std::sync::mpsc::Sender<WatchEvent> {
    let mut slot = st.watch_channel.borrow_mut();
    if slot.is_none() {
        let (tx, rx) = std::sync::mpsc::channel();
        *slot = Some((tx, rx));
    }
    slot.as_ref().unwrap().0.clone()
}

#[cfg(test)]
fn ensure_watch_channel() -> std::sync::mpsc::Sender<WatchEvent> {
    crate::host::with_host_ref_or_init(|h| ensure_watch_channel_in(h.state()))
}

// 持有 JsValue：线程退出时内容泄漏（与 CONTEXT 同哲学，见 state.rs 顶部注释）

fn with_watch_callbacks_in<T>(
    st: &HostState,
    f: impl FnOnce(&mut HashMap<u64, JsValue>) -> T,
) -> T {
    f(&mut st.watch_callbacks.borrow_mut())
}

#[cfg(test)]
fn with_watch_callbacks<T>(f: impl FnOnce(&mut HashMap<u64, JsValue>) -> T) -> T {
    crate::host::with_host_ref_or_init(|h| with_watch_callbacks_in(h.state(), f))
}

/// watcher id 计数器(T0:原 thread_local `NEXT_WATCH_ID` ⇒ 宿主字段)
fn next_watch_id_in(st: &HostState) -> u64 {
    let c = &st.next_watch_id;
    let v = c.get();
    c.set(v + 1);
    v
}

/// 供 helix-term 的 notify 回调线程投递 watcher 事件（任意线程可调）。
/// 无对应回调（已 unwatch / 未知 id）时事件仍入队，resolve 时按 id 查不到回调即跳过。
#[cfg(test)]
pub fn push_watch_event(id: u64, kind: &str, path: String) {
    let sender = ensure_watch_channel();
    send_watch_event(&sender, id, kind, path);
}

/// 用调用方持有的发送端投递一条 watcher 事件（notify 线程没有宿主，用 `WatchReq` 带来的 sender）。
pub fn send_watch_event(
    sender: &std::sync::mpsc::Sender<WatchEvent>,
    id: u64,
    kind: &str,
    path: String,
) {
    let _ = sender.send(WatchEvent::Changed(
        id,
        vec![WatchChange {
            kind: kind.to_string(),
            path,
        }],
    ));
}

/// Deliver one host-forwarded watcher batch straight to its JS callback.
pub fn deliver_watch_event_in(st: &HostState, id: u64, changes: Vec<WatchChange>) -> Result<()> {
    let sender = ensure_watch_channel_in(st);
    let _ = sender.send(WatchEvent::Changed(id, changes));
    resolve_watch_events_in(st)
}

/// 显式会话版本：取走全部待处理 watcher 事件（主线程轮询用；幂等）
pub(crate) fn drain_watch_events_in(st: &HostState) -> Vec<WatchEvent> {
    let mut events = Vec::new();
    let mut slot = st.watch_channel.borrow_mut();
    if let Some((_tx, rx)) = slot.as_mut() {
        while let Ok(e) = rx.try_recv() {
            events.push(e);
        }
    }
    events
}

/// 显式会话版本：把待处理 watcher 事件投递到对应 id 的 JS 回调。
pub fn resolve_watch_events_in(st: &HostState) -> Result<()> {
    let events = drain_watch_events_in(st);
    let mut first_error = None;
    for event in events {
        let WatchEvent::Changed(id, changes) = event;
        let outcome = crate::host::with_engine_in(st, |engine| -> Result<()> {
            let cb = with_watch_callbacks_in(st, |m| m.get(&id).cloned());
            let Some(cb) = cb else { return Ok(()) };
            let func = cb
                .as_callable()
                .and_then(JsFunction::from_object)
                .ok_or_else(|| anyhow!("watch {id} callback not callable"))?;
            let arr = JsArray::new(engine).expect("JsArray::new");
            for c in &changes {
                let item = ObjectInitializer::new(engine)
                    .property(
                        JsString::from("kind"),
                        JsValue::from(JsString::from(c.kind.clone())),
                        Attribute::all(),
                    )
                    .property(
                        JsString::from("path"),
                        JsValue::from(JsString::from(c.path.clone())),
                        Attribute::all(),
                    )
                    .build();
                arr.push(item, engine)
                    .map_err(|e| anyhow!("watch {id} event build failed: {e}"))?;
            }
            let _: JsValue = crate::permissions::with_callback_owner(
                st,
                &crate::permissions::CbKey::watch(id),
                || func.call(&JsValue::undefined(), &[JsValue::from(arr)], engine),
            )
            .map_err(|e| anyhow!("watch {id} callback failed: {e}"))?;
            Ok(())
        });
        if let Err(err) = outcome {
            if first_error.is_none() {
                first_error = Some(err);
            }
        }
    }
    match first_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// 把全部待处理 watcher 事件投递到对应 id 的 JS 回调。
/// 回调签名：(events) → events: [{kind, path}, ...]（设计文档 §2）。
/// 无回调（已 unwatch / 未知 id）→ 静默跳过；回调执行失败 → Err。
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn resolve_watch_events() -> Result<()> {
    crate::host::with_host_ref_or_init(|h| resolve_watch_events_in(h.state()))
}

/// 注册 watcher：`helix.watch(path, cb)` → watcher id。
/// 回调注册进 WATCH_CALLBACKS，请求入队 UiRequest::Watch（helix-term 建 notify watcher）。
pub(crate) fn js_watch(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    // C-2 检查点:监听目录 = 读访问(能看出文件何时出现/改名)⇒ 同属 `fs_read`
    let path: String = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("helix.watch: path must be a string"))?;
    if path.is_empty() {
        return Err(crate::js_err("helix.watch: path must not be empty"));
    }
    let cb = args.get(1).cloned().unwrap_or(JsValue::undefined());
    if cb.as_callable().is_none() {
        return Err(crate::js_err("helix.watch: callback must be a function"));
    }
    let st = crate::host::host_state(ctx);
    let id = next_watch_id_in(st);
    // 注册期绑定属主:文件变化回调可能在任意时刻跑(不在任何命令/事件上下文里)
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::watch(id),
    );
    with_watch_callbacks_in(st, |m| {
        m.insert(id, cb);
    });
    let sender = ensure_watch_channel_in(st);
    crate::state::push_ui_request_in(st, UiRequest::Watch(WatchReq { id, path, sender }));
    Ok(JsValue::from(id))
}

/// 停止 watcher：`helix.unwatch(id)` —— 移除回调 + 入队 UiRequest::Unwatch。
pub(crate) fn js_unwatch(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: u64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("helix.unwatch: id must be a number"))?;
    let st = crate::host::host_state(ctx);
    with_watch_callbacks_in(st, |m| {
        m.remove(&id);
    });
    crate::state::push_ui_request_in(st, UiRequest::Unwatch(UnwatchReq { id }));
    Ok(JsValue::undefined())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{take_ui_requests, with_engine};
    use boa_engine::Source;
    use std::sync::Mutex;

    // 多个测试共享全局运行时（WATCH_CALLBACKS/UI_REQUESTS），锁串行化
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn test_ctx() -> Context {
        crate::init();
        let mut c = Context::default();
        c.insert_data(crate::host::current_state_rc());
        c
    }

    fn eval_fn(src: &str) -> JsValue {
        crate::host::with_engine(|engine| engine.eval(Source::from_bytes(src)).unwrap())
    }

    /// 参数校验：非字符串路径 / 空路径 / 回调非函数 → Err
    #[test]
    fn watch_validates_args() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = test_ctx();
        assert!(
            js_watch(&JsValue::undefined(), &[JsValue::from(42)], &mut c).is_err(),
            "路径非字符串 → Err"
        );
        assert!(
            js_watch(
                &JsValue::undefined(),
                &[JsValue::from(JsString::from(""))],
                &mut c
            )
            .is_err(),
            "空路径 → Err"
        );
        assert!(
            js_watch(
                &JsValue::undefined(),
                &[JsValue::from(JsString::from("/tmp/hx")), JsValue::from(7)],
                &mut c
            )
            .is_err(),
            "回调非函数 → Err"
        );
        assert!(
            js_unwatch(
                &JsValue::undefined(),
                &[JsValue::from(JsString::from("x"))],
                &mut c
            )
            .is_err(),
            "unwatch 非数字 → Err"
        );
    }

    /// 注册：返回数字 id；回调入注册表；入队 UiRequest::Watch(id, path)
    #[test]
    fn watch_registers_and_enqueues() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = test_ctx();
        let cb = c.eval(Source::from_bytes("() => {}")).unwrap();
        let ret = js_watch(
            &JsValue::undefined(),
            &[JsValue::from(JsString::from("/tmp/hx-watch")), cb],
            &mut c,
        )
        .unwrap();
        let id = ret.as_number().unwrap() as u64;
        assert!(id >= 1, "watch 返回递增 id");
        assert!(with_watch_callbacks(|m| m.contains_key(&id)), "回调已注册");
        let reqs = take_ui_requests();
        assert!(
            reqs.iter()
                .any(|r| matches!(r, UiRequest::Watch(WatchReq { id: i, path, .. }) if *i == id && path == "/tmp/hx-watch")),
            "入队 UiRequest::Watch"
        );
    }

    /// push_watch_event → resolve：回调收到 [{kind, path}] 数组；
    /// 未注册 id 静默跳过；resolve 幂等。
    #[test]
    fn watch_resolve_delivers_events() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        let cb = eval_fn(
            r#"(events) => { globalThis.__got = (globalThis.__got || "") + events.length + ":" + events[0].kind + ":" + events[0].path + ";"; }"#,
        );
        with_watch_callbacks(|m| {
            m.insert(1, cb);
        });
        push_watch_event(1, "modify", "/tmp/hx/a.txt".to_string());
        push_watch_event(1, "create", "/tmp/hx/b.txt".to_string());
        assert!(resolve_watch_events().is_ok());
        with_engine(|engine| {
            let got = engine
                .global_object()
                .get(JsString::from("__got"), engine)
                .unwrap();
            assert_eq!(
                got.as_string().unwrap().to_std_string_escaped(),
                "1:modify:/tmp/hx/a.txt;1:create:/tmp/hx/b.txt;",
                "按入队顺序逐条回调"
            );
        });
        // 未注册回调的 id → 静默跳过
        push_watch_event(999, "delete", "/tmp/hx/c.txt".to_string());
        assert!(resolve_watch_events().is_ok());
        // 空队列 → no-op
        assert!(resolve_watch_events().is_ok());
    }

    /// unwatch：移除回调 + 入队 UiRequest::Unwatch
    #[test]
    fn unwatch_removes_and_enqueues() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = test_ctx();
        let cb = c.eval(Source::from_bytes("() => {}")).unwrap();
        let ret = js_watch(
            &JsValue::undefined(),
            &[JsValue::from(JsString::from("/tmp/hx-unwatch")), cb],
            &mut c,
        )
        .unwrap();
        let id = ret.as_number().unwrap() as u64;
        assert!(with_watch_callbacks(|m| m.contains_key(&id)));
        js_unwatch(&JsValue::undefined(), &[JsValue::from(id)], &mut c).unwrap();
        assert!(!with_watch_callbacks(|m| m.contains_key(&id)), "回调已移除");
        let reqs = take_ui_requests();
        assert!(
            reqs.iter()
                .any(|r| matches!(r, UiRequest::Unwatch(UnwatchReq { id: i }) if *i == id)),
            "入队 UiRequest::Unwatch"
        );
    }
}
