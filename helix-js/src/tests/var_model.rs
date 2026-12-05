//! `helix.var.*` 的 Phase 5 测试：作用域、代际、对象关闭清理。

use super::*;

use crate::objects::var::{VarKey, VarScope, VarStore};
use serde_json::json;

fn ctx() -> CommandContext {
    CommandContext {
        docs: vec![],
        path: None,
        text: String::new(),
        cursor: (0, 0),
        selection: ((0, 0), (0, 0)),
    }
}

fn cache_buffers(json: &str) {
    crate::host::with_state_or_init(|st| crate::state::cache_buffers(st, json));
}

#[test]
fn global_var_set_get_list_unset_and_generation() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    load_script(
        r#"
    helix.register_command("var-global", () => {
        const first = helix.var.set("answer", 42);
        const got = helix.var.get("answer");
        const ref = helix.var.ref("answer");
        const list = helix.var.list();
        const desc = helix.objects.describe(ref);
        const overwritten = helix.var.set("answer", { nested: [1, 2] });
        const sameGen = overwritten.gen === first.gen;
        const unset = helix.var.unset("answer");
        const gone = helix.var.get("answer") === undefined;
        const refGone = helix.var.ref("answer") === null;
        const again = helix.var.set("answer", "new");
        helix.echo(
            "id:" + first.kind + "/" + first.id +
            " got:" + got +
            " list:" + list.length +
            " desc:" + desc.scope + "/" + desc.value +
            " sameGen:" + sameGen +
            " unset:" + unset +
            " gone:" + gone + "/" + refGone +
            " bumped:" + (again.gen > first.gen)
        );
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "var-global", &ctx())).unwrap());
    assert_eq!(
        take_messages()[0],
        "id:var/global/answer got:42 list:1 desc:global/42 sameGen:true unset:true gone:true/true bumped:true"
    );
}

#[test]
fn buffer_var_is_scoped_and_pruned_when_buffer_closes() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache_buffers(
        r#"{"current":1,"buffers":[{"id":1,"path":"/tmp/a.txt","name":"a.txt","dirty":false,"language":"rust"}]}"#,
    );
    load_script(
        r#"
    globalThis.savedBuffer = helix.buffer.ref(1);
    helix.register_command("var-buffer-set", () => {
        helix.var.set("greeting", "hi", globalThis.savedBuffer);
        const got = helix.var.get("greeting", globalThis.savedBuffer);
        const globalMissing = helix.var.get("greeting") === undefined;
        const scoped = helix.var.list(globalThis.savedBuffer);
        const global = helix.var.list();
        const allObjects = helix.objects.list("var");
        const ref = helix.var.ref("greeting", globalThis.savedBuffer);
        const desc = helix.objects.describe(ref);
        const byId = helix.objects.get("var", "buffer:1/greeting");
        helix.echo(
            "got:" + got +
            " globalMissing:" + globalMissing +
            " scoped:" + scoped.length +
            " global:" + global.length +
            " objects:" + allObjects.length +
            " desc:" + desc.scope + "/" + desc.name +
            " byId:" + (byId.id === ref.id)
        );
    });
    helix.register_command("var-buffer-gone", () => {
        let stale = false;
        try {
            helix.var.get("greeting", globalThis.savedBuffer);
        } catch {
            stale = true;
        }
        helix.echo(
            "stale:" + stale +
            " objects:" + helix.objects.list("var").length
        );
    });
    "#,
    )
    .unwrap();
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "var-buffer-set", &ctx())).unwrap()
    );
    assert_eq!(
        take_messages()[0],
        "got:hi globalMissing:true scoped:1 global:0 objects:1 desc:buffer:1/greeting byId:true"
    );
    cache_buffers(
        r#"{"current":2,"buffers":[{"id":2,"path":"/tmp/b.txt","name":"b.txt","dirty":false,"language":"rust"}]}"#,
    );
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "var-buffer-gone", &ctx())).unwrap()
    );
    assert_eq!(take_messages()[0], "stale:true objects:0");
}

fn cache_contents(contents: &str) {
    let panes = format!(r#"{{"panes":[],"contents":{contents}}}"#);
    crate::host::with_state_or_init(|st| crate::state::cache_panes(st, &panes));
}

#[test]
fn content_var_is_scoped_set_get_list_and_keeps_generation() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache_contents(
        r#"[
            {"id":10,"kind":"terminal","title":"term","caps":8,"owner":null,"provider":"terminal","generation":1,"alive":true,"hidden":false,"pane_id":1}
        ]"#,
    );
    load_script(
        r#"
    globalThis.contentRef = helix.objects.get("content", 10);
    helix.register_command("var-content-set", () => {
        const first = helix.var.set("label", "hello", globalThis.contentRef);
        const got = helix.var.get("label", globalThis.contentRef);
        const scoped = helix.var.list(globalThis.contentRef);
        const global = helix.var.list();
        const overwritten = helix.var.set("label", { n: 2 }, globalThis.contentRef);
        const sameGen = overwritten.gen === first.gen;
        const ref = helix.var.ref("label", globalThis.contentRef);
        const desc = helix.objects.describe(ref);
        const byId = helix.objects.get("var", "content:10/label");
        helix.echo(
            "got:" + got +
            " scoped:" + scoped.length +
            " global:" + global.length +
            " scope:" + scoped[0].scope +
            " sameGen:" + sameGen +
            " desc:" + desc.scope + "/" + desc.name +
            " byId:" + (byId.id === ref.id)
        );
    });
    "#,
    )
    .unwrap();
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "var-content-set", &ctx())).unwrap()
    );
    assert_eq!(
        take_messages()[0],
        "got:hello scoped:1 global:0 scope:content:10 sameGen:true desc:content:10/label byId:true"
    );
}

#[test]
fn content_var_is_pruned_when_content_leaves_snapshot() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache_contents(
        r#"[
            {"id":10,"kind":"terminal","title":"term","caps":8,"owner":null,"provider":"terminal","generation":1,"alive":true,"hidden":false,"pane_id":1}
        ]"#,
    );
    load_script(
        r#"
    globalThis.contentRef = helix.objects.get("content", 10);
    helix.register_command("var-content-mark", () => {
        helix.var.set("label", "hello", globalThis.contentRef);
        helix.echo("vars:" + helix.objects.list("var").length);
    });
    helix.register_command("var-content-gone", () => {
        let stale = false;
        try {
            helix.var.get("label", globalThis.contentRef);
        } catch {
            stale = true;
        }
        helix.echo(
            "stale:" + stale +
            " objects:" + helix.objects.list("var").length
        );
    });
    "#,
    )
    .unwrap();
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "var-content-mark", &ctx())).unwrap()
    );
    assert_eq!(take_messages()[0], "vars:1");

    cache_contents(
        r#"[
            {"id":11,"kind":"panel","title":"files","caps":8,"owner":null,"provider":"filetree","generation":2,"alive":true,"hidden":false,"pane_id":1}
        ]"#,
    );
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "var-content-gone", &ctx())).unwrap()
    );
    assert_eq!(take_messages()[0], "stale:true objects:0");
}

#[test]
fn content_var_rejects_stale_generation_before_write() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache_contents(
        r#"[
            {"id":10,"kind":"terminal","title":"term","caps":8,"owner":null,"provider":"terminal","generation":1,"alive":true,"hidden":false,"pane_id":1}
        ]"#,
    );
    load_script(
        r#"
    globalThis.savedContent = helix.objects.get("content", 10);
    helix.register_command("var-content-stale", () => {
        const fresh = helix.objects.get("content", 10);
        let stale = false;
        try {
            helix.var.set("label", 1, globalThis.savedContent);
        } catch {
            stale = true;
        }
        helix.var.set("label", 2, fresh);
        helix.echo(
            "stale:" + stale +
            " bumped:" + (fresh.gen > globalThis.savedContent.gen) +
            " got:" + helix.var.get("label", fresh)
        );
    });
    "#,
    )
    .unwrap();

    // 内容先消失再以同一 id 回来 ⇒ 注册表分配新 generation。
    // 先对空快照同步一次，让注册表真正把旧内容标记为 dead。
    cache_contents(r#"[]"#);
    crate::host::with_state_or_init(crate::objects_api::sync_registry);
    cache_contents(
        r#"[
            {"id":10,"kind":"terminal","title":"term","caps":8,"owner":null,"provider":"terminal","generation":3,"alive":true,"hidden":false,"pane_id":1}
        ]"#,
    );
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "var-content-stale", &ctx())).unwrap()
    );
    assert_eq!(take_messages()[0], "stale:true bumped:true got:2");
}

#[test]
fn content_var_owner_removal_still_works() {
    let mut store = VarStore::default();
    let owned = VarKey::new(VarScope::Content(10), "owned");
    let other = VarKey::new(VarScope::Global, "other");
    store.set(owned.clone(), json!("a"), Some("demo".into()));
    store.set(other.clone(), json!("b"), Some("elsewhere".into()));
    assert_eq!(store.remove_owner("demo"), 1);
    assert!(store.get(&owned).is_none());
    assert_eq!(
        store.get(&other).and_then(|value| value.as_str()),
        Some("b")
    );
}

#[test]
fn var_store_removes_only_the_unloaded_owner() {
    let mut store = VarStore::default();
    let owned = VarKey::new(VarScope::Global, "owned");
    let other = VarKey::new(VarScope::Global, "other");
    store.set(owned.clone(), json!("a"), Some("demo".into()));
    store.set(other.clone(), json!("b"), Some("elsewhere".into()));
    assert_eq!(store.remove_owner("demo"), 1);
    assert!(store.get(&owned).is_none());
    assert_eq!(
        store.get(&other).and_then(|value| value.as_str()),
        Some("b")
    );
}

#[test]
fn var_rejects_functions_cycles_and_bad_names() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    load_script(
        r#"
    helix.register_command("var-invalid", () => {
        let fnValue = false;
        try { helix.var.set("fn", () => 1); } catch { fnValue = true; }
        const cycle = {};
        cycle.self = cycle;
        let cyclic = false;
        try { helix.var.set("cycle", cycle); } catch { cyclic = true; }
        let empty = false;
        try { helix.var.set("", 1); } catch { empty = true; }
        helix.echo("fn:" + fnValue + " cycle:" + cyclic + " empty:" + empty);
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "var-invalid", &ctx())).unwrap());
    assert_eq!(take_messages()[0], "fn:true cycle:true empty:true");
}
