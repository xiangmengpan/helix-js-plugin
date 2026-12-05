//! `helix.objects.*` 的 Phase 0 测试：身份、快照读取、过期引用。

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

fn cache(buffers: &str, panes: &str) {
    crate::host::with_state_or_init(|st| {
        crate::state::cache_buffers(st, buffers);
        crate::state::cache_panes(st, panes);
    });
}

#[test]
fn objects_list_get_describe_and_current() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache(
        r#"{"current":1,"buffers":[
            {"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"language":"rust"},
            {"id":2,"path":"/tmp/b.txt","name":"b.txt","dirty":true,"language":"toml"}
        ]}"#,
        r#"{"panes":[
            {"id":0,"kind":"EditorView","place":"tiled","focused":false,"fixed":false,"pinned":false},
            {"id":7,"kind":"PluginTerminal","place":"float","focused":true,"fixed":false,"pinned":true,"z":2}
        ]}"#,
    );
    load_script(
        r#"
    helix.register_command("obj-list", () => {
        const kinds = helix.objects.kinds();
        const buffers = helix.objects.list("buffer");
        const first = helix.objects.get("buffer", 1);
        const desc = helix.objects.describe(first);
        const focused = helix.objects.current("pane");
        helix.echo(
            "k:" + kinds.length +
            " b:" + buffers.length +
            " id:" + first.kind + "/" + first.id +
            " gen:" + (first.gen > 0) +
            " name:" + desc.name +
            " dirty:" + desc.dirty +
            " pane:" + focused.id +
            " alive:" + helix.objects.alive(first) +
            " windows:" + helix.objects.list("window").length
        );
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "obj-list", &ctx())).unwrap());
    assert_eq!(
        take_messages()[0],
        "k:6 b:2 id:buffer/1 gen:true name:a.txt dirty:false pane:7 alive:true windows:0"
    );
}

#[test]
fn objects_current_buffer_and_relations() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache(
        r#"{"current":2,"buffers":[
            {"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"language":"rust"},
            {"id":2,"path":"/tmp/b.txt","name":"b.txt","dirty":false,"language":"toml"}
        ]}"#,
        r#"{"panes":[
            {"id":5,"kind":"BufferLeaf","place":"tiled","focused":true,"fixed":false,"pinned":false,"buffer_id":2}
        ]}"#,
    );
    load_script(
        r#"
    helix.register_command("obj-current", () => {
        const b = helix.objects.current("buffer");
        const p = helix.objects.current("pane");
        const rel = helix.objects.relations(p);
        helix.echo(
            "b:" + b.id +
            " p:" + p.id +
            " rel-b:" + rel.buffer_ids.join(",") +
            " rel-p:" + rel.pane_ids.join(",")
        );
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "obj-current", &ctx())).unwrap());
    assert_eq!(take_messages()[0], "b:2 p:5 rel-b:2 rel-p:5");
}

#[test]
fn objects_stale_handle_is_detected_and_generation_bumps() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache(
        r#"{"current":1,"buffers":[{"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"language":"rust"}]}"#,
        r#"{"panes":[]}"#,
    );
    load_script(
        r#"
    helix.register_command("obj-grab", () => {
        globalThis.objSaved = helix.objects.get("buffer", 1);
        helix.echo("old:" + globalThis.objSaved.gen);
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "obj-grab", &ctx())).unwrap());
    let old = take_messages()[0].clone();

    // 1 消失：旧引用应失效。
    cache(
        r#"{"current":2,"buffers":[{"id":2,"path":"/tmp/b.txt","name":"b.txt","dirty":false,"language":"toml"}]}"#,
        r#"{"panes":[]}"#,
    );
    load_script(
        r#"
    helix.register_command("obj-check-dead", () => {
        let threw = false;
        try { helix.objects.describe(globalThis.objSaved); } catch (_) { threw = true; }
        helix.echo("alive:" + helix.objects.alive(globalThis.objSaved) + " threw:" + threw);
    });
    "#,
    )
    .unwrap();
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "obj-check-dead", &ctx())).unwrap()
    );
    assert_eq!(take_messages()[0], "alive:false threw:true");

    // 1 重新出现：新引用必须拿到新 generation。
    cache(
        r#"{"current":1,"buffers":[{"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"language":"rust"}]}"#,
        r#"{"panes":[]}"#,
    );
    load_script(
        r#"
    helix.register_command("obj-check-new", () => {
        const now = helix.objects.get("buffer", 1);
        let threw = false;
        try { helix.objects.describe(globalThis.objSaved); } catch (_) { threw = true; }
        helix.echo("bumped:" + (now.gen > globalThis.objSaved.gen) + " old-threw:" + threw);
    });
    "#,
    )
    .unwrap();
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "obj-check-new", &ctx())).unwrap()
    );
    let new = take_messages()[0].clone();
    assert_eq!(new, "bumped:true old-threw:true", "old message: {old}");
}
