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
    cache_all(buffers, "", panes);
}

fn cache_all(buffers: &str, windows: &str, panes: &str) {
    crate::host::with_state_or_init(|st| {
        crate::state::cache_buffers(st, buffers);
        crate::state::cache_windows(st, windows);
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
        "k:7 b:2 id:buffer/1 gen:true name:a.txt dirty:false pane:7 alive:true windows:0"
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
fn objects_content_table_is_queryable() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache(
        r#"{"current":1,"buffers":[
            {"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"language":"rust"}
        ]}"#,
        r#"{"panes":[
            {"id":3,"kind":"PluginTerminal","place":"tiled","focused":true,"fixed":false,"pinned":false,"content_id":10,"content_kind":"terminal"}
        ],"contents":[
            {"id":10,"kind":"terminal","title":"term","pane_id":3,"hidden":false,"alive":true,"generation":1},
            {"id":11,"kind":"panel","title":"files","pane_id":null,"hidden":true,"alive":true,"generation":1}
        ]}"#,
    );
    load_script(
        r#"
    helix.register_command("obj-content", () => {
        const list = helix.objects.list("content");
        const ref = helix.objects.get("content", 10);
        const desc = helix.objects.describe(ref);
        const rel = helix.objects.relations(ref);
        const kinds = helix.objects.kinds();
        helix.echo(
            "n:" + list.length +
            " k:" + kinds.length +
            " title:" + desc.title +
            " ck:" + desc.content_kind +
            " hidden:" + helix.objects.describe(helix.objects.get("content", 11)).hidden +
            " rel-p:" + rel.pane_ids.join(",") +
            " alive:" + helix.objects.alive(ref)
        );
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "obj-content", &ctx())).unwrap());
    assert_eq!(
        take_messages()[0],
        "n:2 k:7 title:term ck:terminal hidden:true rel-p:3 alive:true"
    );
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

#[test]
fn buffer_ref_describe_and_readonly_snapshot() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache(
        r#"{"current":2,"buffers":[
            {"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"readonly":true,"language":"rust"},
            {"id":2,"path":"/tmp/b.txt","name":"b.txt","dirty":true,"readonly":false,"language":"toml"}
        ]}"#,
        r#"{"panes":[]}"#,
    );
    load_script(
        r#"
    helix.register_command("buf-ref", () => {
        const current = helix.buffer.current_ref();
        const byId = helix.buffer.ref(2);
        const desc = helix.buffer.describe(current);
        const first = helix.buffer.list()[0];
        helix.echo(
            "cur:" + current.id + "/" + (current.gen > 0) +
            " by:" + byId.id +
            " name:" + desc.name +
            " dirty:" + desc.dirty +
            " ro:" + first.readonly
        );
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "buf-ref", &ctx())).unwrap());
    assert_eq!(
        take_messages()[0],
        "cur:2/true by:2 name:b.txt dirty:true ro:true"
    );
}

#[test]
fn buffer_object_ops_are_queued() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    let _ = take_ui_requests();
    cache(
        r#"{"current":1,"buffers":[{"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"readonly":false,"language":"rust"}]}"#,
        r#"{"panes":[]}"#,
    );
    load_script(
        r#"
    helix.register_command("buf-ops", () => {
        const b = helix.buffer.current_ref();
        helix.buffer.set_selection(b, [
            { anchor: { row: 0, col: 1 }, head: { row: 0, col: 3 } },
            { anchor: { row: 1, col: 2 }, head: { row: 1, col: 4 } },
        ]);
        helix.buffer.save(b);
        helix.buffer.set_readonly(b, true);
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "buf-ops", &ctx())).unwrap());
    let reqs = take_ui_requests();
    assert_eq!(reqs.len(), 3, "one request per object op");
    match &reqs[0] {
        UiRequest::ObjectOp(req) => match &req.op {
            ObjectOp::BufferSetSelection { id, selections } => {
                assert_eq!(*id, 1);
                assert_eq!(selections.len(), 2);
                assert_eq!(selections[0].anchor, (0, 1));
                assert_eq!(selections[0].head, (0, 3));
                assert_eq!(selections[1].anchor, (1, 2));
                assert_eq!(selections[1].head, (1, 4));
            }
            other => panic!("expected BufferSetSelection, got {other:?}"),
        },
        other => panic!("expected ObjectOp, got {other:?}"),
    }
    match &reqs[1] {
        UiRequest::ObjectOp(req) => match &req.op {
            ObjectOp::BufferSave { id } => assert_eq!(*id, 1),
            other => panic!("expected BufferSave, got {other:?}"),
        },
        other => panic!("expected ObjectOp, got {other:?}"),
    }
    match &reqs[2] {
        UiRequest::ObjectOp(req) => match &req.op {
            ObjectOp::BufferSetReadonly { id, on } => {
                assert_eq!(*id, 1);
                assert!(*on);
            }
            other => panic!("expected BufferSetReadonly, got {other:?}"),
        },
        other => panic!("expected ObjectOp, got {other:?}"),
    }
}

#[test]
fn window_refs_describe_selection_and_relations() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache_all(
        r#"{"current":1,"buffers":[
            {"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"readonly":false,"language":"rust"},
            {"id":2,"path":"/tmp/b.txt","name":"b.txt","dirty":false,"readonly":false,"language":"toml"}
        ]}"#,
        r#"{"current":100,"windows":[
            {"id":100,"buffer_id":1,"pane_id":5,"focused":true,
             "area":{"x":0,"y":0,"w":80,"h":24},
             "selection":{"anchor":{"row":0,"col":1},"head":{"row":0,"col":4},"ranges":[],"primary":0},
             "scroll":{"anchor":0,"horizontal":0,"vertical":0}},
            {"id":200,"buffer_id":2,"pane_id":null,"focused":false,
             "area":{"x":0,"y":0,"w":80,"h":24},"selection":null,"scroll":null}
        ]}"#,
        r#"{"panes":[
            {"id":5,"kind":"BufferLeaf","place":"tiled","focused":true,"fixed":false,"pinned":false,"view_id":100},
            {"id":9,"kind":"group","place":"group","focused":true,"fixed":false,"pinned":false,"leaves":[5]}
        ]}"#,
    );
    load_script(
        r#"
    helix.register_command("win-read", () => {
        const wins = helix.window.list();
        const cur = helix.window.current();
        const desc = helix.window.describe(cur);
        const sel = helix.window.selection(cur);
        const rel = helix.objects.relations(cur);
        const brel = helix.objects.relations(helix.buffer.ref(1));
        helix.echo(
            "n:" + wins.length +
            " cur:" + cur.id +
            " buf:" + desc.buffer_id +
            " pane:" + desc.pane_id +
            " row:" + sel.anchor.row +
            " relb:" + rel.buffer_ids.join(",") +
            " relp:" + rel.pane_ids.join(",") +
            " brelw:" + brel.window_ids.join(",")
        );
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "win-read", &ctx())).unwrap());
    assert_eq!(
        take_messages()[0],
        "n:2 cur:100 buf:1 pane:5 row:0 relb:1 relp:5 brelw:100"
    );
}

#[test]
fn window_writes_are_queued_and_stale_refs_rejected() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    let _ = take_ui_requests();
    cache_all(
        r#"{"current":1,"buffers":[
            {"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"readonly":false,"language":"rust"},
            {"id":2,"path":"/tmp/b.txt","name":"b.txt","dirty":false,"readonly":false,"language":"toml"}
        ]}"#,
        r#"{"current":100,"windows":[{"id":100,"buffer_id":1,"pane_id":5,"focused":true,"area":{"x":0,"y":0,"w":80,"h":24},"selection":null,"scroll":null}]}"#,
        r#"{"panes":[{"id":5,"kind":"BufferLeaf","place":"tiled","focused":true,"fixed":false,"pinned":false,"view_id":100}]}"#,
    );
    load_script(
        r#"
    helix.register_command("win-write", () => {
        const w = helix.window.current();
        helix.window.focus(w);
        helix.window.set_buffer(w, helix.buffer.ref(2));
        helix.window.set_selection(w, { anchor: { row: 0, col: 1 }, head: { row: 0, col: 4 } });
        globalThis.winSaved = w;
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "win-write", &ctx())).unwrap());
    let reqs = take_ui_requests();
    assert_eq!(reqs.len(), 3);
    match &reqs[0] {
        UiRequest::ObjectOp(req) => match &req.op {
            ObjectOp::WindowFocus { id } => assert_eq!(*id, 100),
            other => panic!("expected WindowFocus, got {other:?}"),
        },
        other => panic!("expected ObjectOp, got {other:?}"),
    }
    match &reqs[1] {
        UiRequest::ObjectOp(req) => match &req.op {
            ObjectOp::WindowSetBuffer { id, buffer_id } => {
                assert_eq!(*id, 100);
                assert_eq!(*buffer_id, 2);
            }
            other => panic!("expected WindowSetBuffer, got {other:?}"),
        },
        other => panic!("expected ObjectOp, got {other:?}"),
    }
    match &reqs[2] {
        UiRequest::ObjectOp(req) => match &req.op {
            ObjectOp::WindowSetSelection { id, selections } => {
                assert_eq!(*id, 100);
                assert_eq!(selections.len(), 1);
                assert_eq!(selections[0].anchor, (0, 1));
                assert_eq!(selections[0].head, (0, 4));
            }
            other => panic!("expected WindowSetSelection, got {other:?}"),
        },
        other => panic!("expected ObjectOp, got {other:?}"),
    }

    cache_all(
        r#"{"current":0,"buffers":[]}"#,
        r#"{"current":0,"windows":[]}"#,
        r#"{"panes":[]}"#,
    );
    load_script(
        r#"
    helix.register_command("win-stale-write", () => {
        let threw = false;
        try { helix.window.set_selection(globalThis.winSaved, { anchor: { row: 0, col: 0 }, head: { row: 0, col: 1 } }); } catch (_) { threw = true; }
        helix.echo("threw:" + threw);
    });
    "#,
    )
    .unwrap();
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "win-stale-write", &ctx())).unwrap()
    );
    assert_eq!(take_messages()[0], "threw:true");
    assert!(take_ui_requests().is_empty());
}

#[test]
#[ignore = "manual benchmark: 100 buffers / 50 panes; run with --ignored --nocapture"]
fn object_registry_large_snapshot_bench() {
    use crate::objects::{ObjectKey, ObjectKind, ObjectRef, ObjectRegistry};
    use std::time::{Duration, Instant};

    let buffers: Vec<_> = (1..=100)
        .map(|id| {
            serde_json::json!({
                "id": id,
                "path": format!("/tmp/{id}.txt"),
                "name": format!("{id}.txt"),
                "dirty": id % 3 == 0,
                "readonly": id % 11 == 0,
                "language": "rust",
            })
        })
        .collect();
    let panes: Vec<_> = (0..50)
        .map(|id| {
            serde_json::json!({
                "id": id,
                "kind": if id % 5 == 0 { "EditorView" } else { "BufferLeaf" },
                "place": "tiled",
                "focused": id == 0,
                "fixed": false,
                "pinned": false,
                "buffer_id": (id % 100) + 1,
            })
        })
        .collect();
    let buffers = serde_json::json!({"current": 1, "buffers": buffers}).to_string();
    let panes = serde_json::json!({"panes": panes}).to_string();

    let mut registry = ObjectRegistry::default();
    registry.reconcile(1, &buffers, "", &panes);
    let object = ObjectRef {
        kind: ObjectKind::Buffer,
        key: ObjectKey::Num(1),
        generation: 1,
    };

    let start = Instant::now();
    for _ in 0..1000 {
        std::hint::black_box(registry.list(ObjectKind::Buffer));
        std::hint::black_box(registry.describe(&object).unwrap());
        std::hint::black_box(registry.relations(&object).unwrap());
    }
    let elapsed = start.elapsed();
    println!(
        "object_registry_large_snapshot_bench: 100 buffers / 50 panes, \
         1000 x (list + describe + relations) = {elapsed:?} ({:?}/iteration)",
        elapsed / 1000
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "object reads regressed: {elapsed:?} for 1000 iterations"
    );
}

#[test]
fn stale_buffer_ref_rejects_writes() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    let _ = take_ui_requests();
    cache(
        r#"{"current":1,"buffers":[{"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"readonly":false,"language":"rust"}]}"#,
        r#"{"panes":[]}"#,
    );
    load_script(
        r#"
    helix.register_command("buf-grab", () => {
        globalThis.bufSaved = helix.buffer.current_ref();
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "buf-grab", &ctx())).unwrap());
    cache(r#"{"current":0,"buffers":[]}"#, r#"{"panes":[]}"#);
    load_script(
        r#"
    helix.register_command("buf-stale-write", () => {
        let threw = false;
        try { helix.buffer.set_readonly(globalThis.bufSaved, true); } catch (_) { threw = true; }
        helix.echo("threw:" + threw);
    });
    "#,
    )
    .unwrap();
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "buf-stale-write", &ctx())).unwrap()
    );
    assert_eq!(take_messages()[0], "threw:true");
    assert!(take_ui_requests().is_empty());
}
