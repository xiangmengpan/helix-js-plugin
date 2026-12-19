// cursor-move / selection-change 事件 emit(白名单已含两事件名,见 commands.rs)。
// 参数形状见 docs/superpowers/specs/2026-08-15-cursor-move-design.md:
//   cursor-move:      (docId, { row, col, mode })
//   selection-change: (docId, { count, primary: {row, col} })

use crate::host::HostState;
use boa_engine::object::builtins::JsFunction;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsString, JsValue};

use crate::types::{BusHeader, CursorMovePayload, EventPayload, SelectionChangePayload};

/// 构造 {row, col, mode} 对象调用 "cursor-move" handler(参数 [docId, ev])。
/// 返回 true=有 handler 被调用;false=无 handler/空(零开销,无副作用)。
pub fn emit_cursor_move(st: &HostState, doc_id: u64, row: usize, col: usize, mode: &str) -> bool {
    let handlers = crate::state::with_event_handlers(st, |h| h.get("cursor-move").cloned());
    let Some(handlers) = handlers else {
        return false;
    };
    if handlers.is_empty() {
        return false;
    }
    crate::state::with_engine_in(st, |engine| {
        let ev = ObjectInitializer::new(engine)
            .property(JsString::from("row"), JsValue::from(row), Attribute::all())
            .property(JsString::from("col"), JsValue::from(col), Attribute::all())
            .property(
                JsString::from("mode"),
                JsValue::from(JsString::from(mode)),
                Attribute::all(),
            )
            .build();
        let mut args = vec![JsValue::from(doc_id), JsValue::from(ev)];
        // B-1:具名 payload 追加为最后一个参数(位置参数不变)
        if let Ok(p) = crate::commands::payload_js(
            engine,
            &EventPayload::CursorMove(CursorMovePayload {
                hdr: BusHeader::new("cursor-move"),
                doc_id,
                row,
                col,
                mode: mode.to_string(),
            }),
        ) {
            args.push(p);
        }
        call_handlers(&handlers, &args, engine)
    })
}

/// 构造 {count, primary: {row, col}} 对象调用 "selection-change" handler。
/// 返回 true=有 handler 被调用;false=无 handler/空。
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn emit_selection_change(
    doc_id: u64,
    count: usize,
    primary_row: usize,
    primary_col: usize,
) -> bool {
    crate::host::with_host_ref_or_init(|h| {
        emit_selection_change_in(h.state(), doc_id, count, primary_row, primary_col)
    })
}

/// 显式会话版本：`selection-change` 事件。
pub fn emit_selection_change_in(
    st: &HostState,
    doc_id: u64,
    count: usize,
    primary_row: usize,
    primary_col: usize,
) -> bool {
    let handlers = crate::state::with_event_handlers(st, |h| h.get("selection-change").cloned());
    let Some(handlers) = handlers else {
        return false;
    };
    if handlers.is_empty() {
        return false;
    }
    crate::state::with_engine_in(st, |engine| {
        let primary = ObjectInitializer::new(engine)
            .property(
                JsString::from("row"),
                JsValue::from(primary_row),
                Attribute::all(),
            )
            .property(
                JsString::from("col"),
                JsValue::from(primary_col),
                Attribute::all(),
            )
            .build();
        let ev = ObjectInitializer::new(engine)
            .property(
                JsString::from("count"),
                JsValue::from(count),
                Attribute::all(),
            )
            .property(JsString::from("primary"), primary, Attribute::all())
            .build();
        let mut args = vec![JsValue::from(doc_id), JsValue::from(ev)];
        // B-1:具名 payload 追加为最后一个参数(位置参数不变)
        if let Ok(p) = crate::commands::payload_js(
            engine,
            &EventPayload::SelectionChange(SelectionChangePayload {
                hdr: BusHeader::new("selection-change"),
                doc_id,
                count,
                primary: (primary_row, primary_col).into(),
            }),
        ) {
            args.push(p);
        }
        call_handlers(&handlers, &args, engine)
    })
}

/// 按注册顺序调用 handler;任一调用成功即 true(与 emit_component_event 同构)。
fn call_handlers(handlers: &[JsValue], args: &[JsValue], engine: &mut Context) -> bool {
    let undefined = JsValue::undefined();
    for handler in handlers {
        let Some(func) = handler.as_callable().and_then(JsFunction::from_object) else {
            continue;
        };
        if func.call(&undefined, args, engine).is_ok() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{commands::load_script, state::take_messages};
    use std::sync::Mutex;

    // 多个测试共享全局运行时(与 lib.rs tests 同模式),锁串行化
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn cursor_move_emits_row_col_mode() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        load_script(
            r#"
            helix.on("cursor-move", (docId, ev) => {
                helix.echo("m:" + docId + ":" + ev.row + ":" + ev.col + ":" + ev.mode);
            });
            "#,
        )
        .unwrap();
        crate::host::with_state_or_init(|st| assert!(emit_cursor_move(st, 7, 3, 11, "insert")));
        assert_eq!(take_messages(), vec!["m:7:3:11:insert"]);
    }

    #[test]
    fn selection_change_emits_count_and_primary() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        load_script(
            r#"
            helix.on("selection-change", (docId, ev) => {
                helix.echo("s:" + docId + ":" + ev.count + ":" + ev.primary.row + ":" + ev.primary.col);
            });
            "#,
        )
        .unwrap();
        assert!(emit_selection_change(9, 2, 5, 8));
        assert_eq!(take_messages(), vec!["s:9:2:5:8"]);
    }

    #[test]
    fn no_handler_returns_false_without_side_effect() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::init();
        // 未注册任何 handler:直接返回 false,不 panic、无消息
        crate::host::with_state_or_init(|st| assert!(!emit_cursor_move(st, 1, 0, 0, "normal")));
        assert!(!emit_selection_change(1, 1, 0, 0));
        assert!(take_messages().is_empty());
    }
}
