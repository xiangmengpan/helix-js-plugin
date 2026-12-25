//! server manager 行数据回传(term → JS)：`helix.server.rows(cb)` 入队
//! `UiRequest::ServerListRows{id}`；term 侧在 apply 时算好行、经 [`deliver`]
//! 在主线程回调 cb(rows)。回调注册表在编辑器主线程（与 watch.rs 同哲学，
//! 但 push/deliver 都发生在主线程，无需跨线程通道）。
//!
//! 行对象：{ name, kind, languages: [...], installed, version, installable }

use anyhow::{anyhow, Result};
use boa_engine::object::builtins::{JsArray, JsFunction};
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsString, JsValue};
use std::collections::HashMap;

use crate::host::HostState;
use crate::types::{HelixServersSnapshot, ServerListRowsReq, UiRequest};

/// server rows 一次性回调 id 计数器(T0:原 thread_local `NEXT_ID` ⇒ 宿主字段)
fn next_id_in(st: &HostState) -> u64 {
    let c = &st.next_server_row_id;
    let v = c.get();
    c.set(v + 1);
    v
}

fn with_callbacks_in<T>(st: &HostState, f: impl FnOnce(&mut HashMap<u64, JsValue>) -> T) -> T {
    f(&mut st.server_rows_callbacks.borrow_mut())
}

/// `helix.server.rows(cb)`：注册一次性回调并请求当前行数据；返回 request id。
pub(crate) fn js_server_rows(
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> boa_engine::JsResult<JsValue> {
    // B1:行数据会探测已装工具的版本(`<bin> --version` 起子进程)⇒ 同一能力。
    let cb = args.first().cloned().unwrap_or(JsValue::undefined());
    if cb.as_callable().is_none() {
        return Err(crate::js_err(
            "helix.server.rows: callback function required",
        ));
    }
    let st = crate::host::host_state(ctx);
    let id = next_id_in(st);
    crate::permissions::bind_callback(
        crate::host::host_state(ctx),
        crate::permissions::CbKey::server_rows(id),
    );
    with_callbacks_in(st, |m| {
        m.insert(id, cb);
    });
    crate::state::push_ui_request_in(st, UiRequest::ServerListRows(ServerListRowsReq { id }));
    Ok(JsValue::from(id))
}

/// `Option<String>` → JS 字符串 / `null`(行对象里 5 个可空字段共用)
fn opt_str(v: &Option<String>) -> JsValue {
    match v {
        Some(s) => JsValue::from(JsString::from(s.clone())),
        None => JsValue::null(),
    }
}

/// 一行 server 数据 → JS 对象(languages 是字符串数组;可空字段走 `opt_str`)
fn row_to_js(row: &HelixServersSnapshot, engine: &mut Context) -> Result<JsValue> {
    let langs = JsArray::new(engine).map_err(|e| anyhow!("JsArray::new: {e}"))?;
    for l in &row.languages {
        langs
            .push(JsValue::from(JsString::from(l.clone())), engine)
            .map_err(|e| anyhow!("row langs build: {e}"))?;
    }
    // 先把 requires / missing_requires 两个数组建好（ObjectInitializer 期间不能再借 engine）
    let reqs = JsArray::new(engine).map_err(|e| anyhow!("JsArray::new: {e}"))?;
    for x in &row.requires {
        reqs.push(JsValue::from(JsString::from(x.clone())), engine)
            .map_err(|e| anyhow!("row requires build: {e}"))?;
    }
    let missing = JsArray::new(engine).map_err(|e| anyhow!("JsArray::new: {e}"))?;
    for x in &row.missing_requires {
        missing
            .push(JsValue::from(JsString::from(x.clone())), engine)
            .map_err(|e| anyhow!("row missing build: {e}"))?;
    }
    let item = ObjectInitializer::new(engine)
        .property(
            JsString::from("name"),
            JsValue::from(JsString::from(row.name.clone())),
            Attribute::all(),
        )
        .property(
            JsString::from("kind"),
            JsValue::from(JsString::from(row.kind.clone())),
            Attribute::all(),
        )
        .property(
            JsString::from("languages"),
            JsValue::from(langs),
            Attribute::all(),
        )
        .property(
            JsString::from("installed"),
            JsValue::from(row.installed),
            Attribute::all(),
        )
        .property(
            JsString::from("local"),
            JsValue::from(row.local),
            Attribute::all(),
        )
        .property(
            JsString::from("version"),
            opt_str(&row.version),
            Attribute::all(),
        )
        .property(
            JsString::from("description"),
            JsValue::from(JsString::from(row.description.clone())),
            Attribute::all(),
        )
        .property(
            JsString::from("homepage"),
            opt_str(&row.homepage),
            Attribute::all(),
        )
        .property(
            JsString::from("installable"),
            JsValue::from(row.installable),
            Attribute::all(),
        )
        .property(
            JsString::from("upgradable"),
            JsValue::from(row.upgradable),
            Attribute::all(),
        )
        .property(
            JsString::from("needs_version"),
            JsValue::from(row.needs_version),
            Attribute::all(),
        )
        .property(
            JsString::from("requires"),
            JsValue::from(reqs.clone()),
            Attribute::all(),
        )
        .property(
            JsString::from("missing_requires"),
            JsValue::from(missing.clone()),
            Attribute::all(),
        )
        .property(JsString::from("bin"), opt_str(&row.bin), Attribute::all())
        .property(
            JsString::from("source"),
            opt_str(&row.source),
            Attribute::all(),
        )
        .property(
            JsString::from("availability"),
            JsValue::from(JsString::from(match &row.availability {
                helix_protocol::ui::ServerAvailability::Managed => "managed".to_string(),
                helix_protocol::ui::ServerAvailability::Local => "local".to_string(),
                helix_protocol::ui::ServerAvailability::Missing => "missing".to_string(),
                helix_protocol::ui::ServerAvailability::Blocked { reason } => {
                    format!("blocked:{reason}")
                }
            })),
            Attribute::all(),
        )
        .build();
    Ok(JsValue::from(item))
}

/// 显式会话版本：term 侧回投行数据。
pub fn deliver_in(st: &HostState, id: u64, rows: Vec<HelixServersSnapshot>) -> Result<()> {
    crate::state::with_engine_in(st, |engine| -> Result<()> {
        let cb = with_callbacks_in(st, |m| m.get(&id).cloned());
        let Some(cb) = cb else {
            return Ok(());
        };
        let func = cb
            .as_callable()
            .and_then(JsFunction::from_object)
            .ok_or_else(|| anyhow!("server rows {id} callback not callable"))?;
        let arr = JsArray::new(engine).map_err(|e| anyhow!("JsArray::new: {e}"))?;
        for r in &rows {
            let item = row_to_js(r, engine)?;
            arr.push(item, engine)
                .map_err(|e| anyhow!("row build: {e}"))?;
        }
        let call_result = crate::permissions::with_callback_owner(
            st,
            &crate::permissions::CbKey::server_rows(id),
            || func.call(&JsValue::undefined(), &[JsValue::from(arr)], engine),
        )
        .map(|_| ())
        .map_err(|e| anyhow!("server rows {id} callback failed: {e}"));
        with_callbacks_in(st, |m| {
            m.remove(&id);
        });
        call_result
    })
}

/// term 侧回投行数据(主线程 apply 阶段调用):查回调 → 构造行数组 → 调 cb → 移除回调。
/// 旧隐式入口（测试用）。
#[cfg(test)]
pub fn deliver(id: u64, rows: Vec<HelixServersSnapshot>) -> Result<()> {
    crate::host::with_host_ref_or_init(|h| deliver_in(h.state(), id, rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::take_ui_requests;

    #[test]
    fn rows_request_pushes_ui_request_and_callback_receives_data() {
        let _g = crate::tests::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::init();
        // 缺参报错
        assert!(crate::load_script(r#"helix.server.rows();"#).is_err());
        crate::state::take_ui_requests(); // 清空
        crate::load_script(
            r#"
            helix.register_command("sm-rows", () => {
                helix.server.rows((rows) => {
                    helix.echo("rows:" + rows.length + ":" + rows[0].name + ":" + rows[0].installed + ":" + rows[0].version + ":" + rows[0].upgradable + ":" + rows[0].needs_version + ":" + rows[0].bin + ":" + rows[0].source);
                });
            });
            "#,
        )
        .unwrap();
        let ctx = crate::CommandContext {
            docs: vec![],
            path: None,
            text: String::new(),
            cursor: (0, 0),
            selection: ((0, 0), (0, 0)),
        };
        assert!(
            crate::host::with_state_or_init(|st| crate::run_command(st, "sm-rows", &ctx)).unwrap()
        );
        let reqs = take_ui_requests();
        let id = match &reqs[0] {
            UiRequest::ServerListRows(ServerListRowsReq { id }) => *id,
            other => panic!("expected ServerListRows, got {other:?}"),
        };
        deliver(
            id,
            vec![HelixServersSnapshot {
                name: "rust-analyzer".into(),
                kind: "lsp".into(),
                languages: vec!["rust".into()],
                availability: helix_protocol::ui::ServerAvailability::Managed,
                installed: true,
                local: false,
                version: Some("rust-analyzer 1.2.3".into()),
                description: "".into(),
                homepage: None,
                installable: true,
                upgradable: true,
                needs_version: false,
                requires: Vec::new(),
                missing_requires: Vec::new(),
                bin: Some("/m/bin/ra".into()),
                source: Some("https://x/v{version}/ra.gz".into()),
            }],
        )
        .unwrap();
        assert_eq!(
            crate::take_messages(),
            vec!["rows:1:rust-analyzer:true:rust-analyzer 1.2.3:true:false:/m/bin/ra:https://x/v{version}/ra.gz"]
        );
        // 一次性:再次 deliver 同 id 无回调,静默跳过
        deliver(id, Vec::new()).unwrap();
    }
}
