//! `helix.command.*` 的 Phase 3 测试：native 清单、JS 定义/覆盖/执行。

use super::*;

fn ctx() -> CommandContext {
    CommandContext {
        docs: vec![],
        path: None,
        text: String::new(),
        cursor: (0, 0),
        selection: ((0, 0), (0, 0)),
    }
}

fn cache_native(json: &str) {
    crate::host::with_state_or_init(|st| crate::state::cache_native_commands(st, json));
}

#[test]
fn native_commands_are_listed_and_aliased() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache_native(
        r#"{"commands":[
            {"name":"write","kind":"typed","source":"native","doc":"Write buffer","aliases":["w"]},
            {"name":"goto_line","kind":"static","source":"native","doc":"Goto line","aliases":[]}
        ]}"#,
    );
    crate::host::with_state_or_init(|st| {
        crate::state::with_registry(st, |registry| {
            registry.insert("__mapped_0".to_string(), boa_engine::JsValue::undefined());
        });
    });
    load_script(
        r#"
    helix.register_command("cmd-native", () => {
        const list = helix.command.list();
        const write = helix.command.get("write");
        const alias = helix.command.get("w");
        const missing = helix.command.get("missing");
        const hidden = list.some((c) => c.name.startsWith("__mapped_"));
        helix.echo(
            "n:" + list.length +
            " write:" + write.kind + "/" + write.source +
            " alias:" + alias.name +
            " missing:" + missing +
            " hidden:" + hidden
        );
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "cmd-native", &ctx())).unwrap());
    assert_eq!(
        take_messages()[0],
        "n:3 write:typed/native alias:write missing:null hidden:false"
    );
}

#[test]
fn define_override_and_run_js_commands() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    load_script(
        r#"
    helix.command.define("demo", () => helix.echo("first"), "demo doc");
    const defined = helix.command.get("demo");
    helix.command.override("demo", () => helix.echo("second"));
    const overridden = helix.command.get("demo");
    helix.command.run("demo");

    let duplicate = false;
    try { helix.command.define("demo", () => {}); } catch { duplicate = true; }

    let nativeOverride = false;
    try { helix.command.override("write", () => {}); } catch { nativeOverride = true; }

    let nativeRun = false;
    try { helix.command.run("write"); } catch { nativeRun = true; }

    helix.register_command("cmd-check", () => {
        helix.echo(
            "defined:" + defined.source + "/" + defined.doc +
            " overridden:" + overridden.doc +
            " duplicate:" + duplicate +
            " nativeOverride:" + nativeOverride +
            " nativeRun:" + nativeRun
        );
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "cmd-check", &ctx())).unwrap());
    let messages = take_messages();
    assert!(messages.iter().any(|m| m == "second"));
    assert_eq!(
        messages.last().unwrap(),
        "defined:plugin/demo doc overridden:demo doc duplicate:true nativeOverride:true nativeRun:true"
    );
}
