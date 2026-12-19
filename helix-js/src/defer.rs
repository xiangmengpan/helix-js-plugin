//! `helix.defer(fn, ms)` —— 极小的单线程定时器。
//!
//! 为什么需要它：JS 侧没有 `setTimeout`，而 filetree 的 `rg` 内容搜索需要在连续
//! 输入时防抖（否则每敲一个字都 spawn 一次 `rg`）。这里只做“下几帧内到期就执行”，
//! 不引入线程/事件循环：`pump_jobs()` 每帧顺手扫一遍到期任务。
//!
//! 任务保存**注册时的插件属主**，执行时恢复 owner —— 回调里的 `helix.read_dir` 等
//! 受保护 API 才不会因“没有插件上下文”被拒。卸载插件时其定时任务一并丢弃。

use std::time::{Duration, Instant};

use boa_engine::{Context, JsValue};

use crate::host::HostState;
use crate::permissions;

pub(crate) struct DeferredJob {
    pub id: u64,
    pub due: Instant,
    pub func: JsValue,
    pub owner: Option<String>,
}

/// `helix.defer(fn, ms)` → 任务 id（传给 `cancel_defer` 取消）。
pub(crate) fn js_defer(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let func = args.first().cloned().unwrap_or(JsValue::undefined());
    if !func.is_callable() {
        return Err(crate::js_err(
            "helix.defer: first argument must be a function",
        ));
    }
    let ms: f64 = args
        .get(1)
        .unwrap_or(&JsValue::from(0.0))
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("helix.defer: delay must be a number"))?;
    if !ms.is_finite() || ms < 0.0 {
        return Err(crate::js_err(
            "helix.defer: delay must be a finite number >= 0",
        ));
    }
    let owner = permissions::current_owner(crate::host::host_state(ctx));
    let st = crate::host::host_state(ctx);
    let id = {
        let id = st.next_defer_id.get();
        st.next_defer_id.set(id + 1);
        st.deferred.borrow_mut().push(DeferredJob {
            id,
            due: Instant::now() + Duration::from_millis(ms.min(u32::MAX as f64) as u64),
            func,
            owner,
        });
        id
    };
    Ok(JsValue::from(id as f64))
}

/// `helix.cancel_defer(id)` → 是否真的删掉了一个任务。
pub(crate) fn js_cancel_defer(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    let id: f64 = args
        .first()
        .unwrap_or(&JsValue::undefined())
        .try_js_into(ctx)
        .map_err(|_| crate::js_err("helix.cancel_defer: id must be a number"))?;
    if !id.is_finite() || id < 0.0 {
        return Ok(JsValue::from(false));
    }
    let id = id as u64;
    let removed = {
        let mut q = crate::host::host_state(ctx).deferred.borrow_mut();
        let before = q.len();
        q.retain(|j| j.id != id);
        q.len() != before
    };
    Ok(JsValue::from(removed))
}

/// 执行所有已到期任务。由 `JsHost::pump_jobs` 每帧调用；空队列时零开销。
pub(crate) fn pump_due(st: &HostState) -> anyhow::Result<()> {
    let now = Instant::now();
    let mut due = Vec::new();
    {
        let mut q = st.deferred.borrow_mut();
        let mut i = 0;
        while i < q.len() {
            if q[i].due <= now {
                due.push(q.remove(i));
            } else {
                i += 1;
            }
        }
    }
    for job in due {
        let prev = permissions::set_current_owner(st, job.owner.as_deref());
        let result = crate::host::with_engine_in(st, |engine| {
            let func = job
                .func
                .as_object()
                .ok_or_else(|| "deferred value is not callable".to_string())?;
            func.call(&JsValue::undefined(), &[], engine)
                .map(|_| ())
                .map_err(|e| e.to_string())
        });
        permissions::set_current_owner(st, prev.as_deref());
        if let Err(e) = result {
            crate::state::js_dbg(format_args!("helix.defer callback failed: {e}"));
        }
    }
    Ok(())
}
