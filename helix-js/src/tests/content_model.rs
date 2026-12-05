//! `helix.content.*` provider 注册表测试（Phase B）。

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

#[test]
fn providers_register_lookup_and_unregister() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    load_script(
        r#"
    helix.content.register_provider({
        id: "filetree",
        title: "文件树",
        kind: "panel",
        default_key: "g",
        command: "filetree",
    });
    helix.content.register_provider({
        id: "terminal",
        title: "终端",
        kind: "terminal",
        default_key: "t",
        command: "hterm",
    });

    let dupId = false;
    try {
        helix.content.register_provider({ id: "filetree", title: "x", command: "x" });
    } catch { dupId = true; }
    let dupKey = false;
    try {
        helix.content.register_provider({ id: "other", title: "x", default_key: "g", command: "x" });
    } catch { dupKey = true; }
    let coreKey = false;
    try {
        helix.content.register_provider({ id: "bad", title: "x", default_key: "x", command: "x" });
    } catch { coreKey = true; }

    helix.register_command("content-check", () => {
        const list = helix.content.providers();
        helix.echo(
            "n:" + list.length +
            " g:" + list.find((p) => p.default_key === "g").command +
            " dupId:" + dupId + " dupKey:" + dupKey + " coreKey:" + coreKey
        );
    });
    "#,
    )
    .unwrap();
    crate::host::with_state_or_init(|st| {
        assert_eq!(
            crate::content_api::provider_for_key(st, 'g')
                .map(|p| p.id)
                .as_deref(),
            Some("filetree")
        );
        assert!(crate::content_api::provider_for_key(st, 'z').is_none());
        assert!(run_command(st, "content-check", &ctx()).unwrap());
    });
    assert_eq!(
        take_messages()[0],
        "n:2 g:filetree dupId:true dupKey:true coreKey:true"
    );

    crate::host::with_state_or_init(|st| {
        assert_eq!(crate::content_api::remove_owner(st, "nobody"), 0);
    });
}

#[test]
fn content_snapshot_queries_and_write_requests() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    crate::host::with_state_or_init(|st| {
        crate::state::cache_buffers(
            st,
            r#"{"current":7,"buffers":[{"id":7,"path":"/tmp/b.txt","name":"b.txt","dirty":false,"language":"text","readonly":false}]}"#,
        );
        crate::state::cache_windows(
            st,
            r#"{"current":20,"windows":[{"id":20,"buffer_id":7,"pane_id":1,"focused":true,"area":{"x":0,"y":0,"w":10,"h":10},"selection":null,"scroll":{"anchor":0,"horizontal":0,"vertical":0}}]}"#,
        );
        crate::state::cache_panes(
            st,
            r#"{
              "panes": [
                {"id":0,"focused":true,"content_id":1,"content_kind":"editor","title":"editor","caps":1,"provider":null}
              ],
              "contents": [
                {"id":1,"kind":"editor","title":"editor","caps":1,"owner":null,"provider":null,"generation":1,"alive":true,"hidden":false,"pane_id":0},
                {"id":2,"kind":"terminal","title":"zsh","caps":8,"owner":"terminal","provider":"terminal","generation":2,"alive":true,"hidden":true,"pane_id":null},
                {"id":3,"kind":"buffer","title":"buffer 20","caps":3,"owner":null,"provider":null,"generation":3,"alive":true,"hidden":true,"pane_id":null,"view_id":20}
              ]
            }"#,
        );
    });
    let _ = take_ui_requests();
    load_script(
        r#"
    helix.register_command("content-read", () => {
        const p = helix.pane.content(0);
        const list = helix.content.list();
        const all = helix.content.list({ includeBuffers: true });
        const got = helix.content.get(2);
        const buf = helix.content.buffer(3);
        const noBuf = helix.content.buffer(2);
        let missing = false;
        try { helix.content.describe(99); } catch { missing = true; }
        helix.echo(
            "p:" + p.content_kind + " l:" + list.length + " a:" + all.length +
            " h:" + got.hidden + " m:" + missing + " bid:" + (buf && buf.id) + " nb:" + noBuf
        );
        helix.pane.set_content(3, { id: 2 });
        helix.content.close(2);
    });
    "#,
    )
    .unwrap();
    crate::host::with_state_or_init(|st| {
        assert!(run_command(st, "content-read", &ctx()).unwrap());
    });
    assert_eq!(
        take_messages()[0],
        "p:editor l:1 a:3 h:true m:true bid:7 nb:null"
    );
    let reqs = take_ui_requests();
    assert_eq!(reqs.len(), 2, "set_content + close 各入队一次");
    let UiRequest::ContentOp(ContentOpReq {
        op: ContentOp::SetPaneContent { pane, content },
    }) = &reqs[0]
    else {
        panic!("first request should be SetPaneContent: {reqs:?}");
    };
    assert_eq!((*pane, *content), (3, 2));
    let UiRequest::ContentOp(ContentOpReq {
        op: ContentOp::CloseContent { content },
    }) = &reqs[1]
    else {
        panic!("second request should be CloseContent: {reqs:?}");
    };
    assert_eq!(*content, 2);
}

/// `helix.pane.set_buffer(pane, bufferRef)` 只入队一个 `SetPaneBuffer`：
/// 不在 JS 栈里建 View；pane 0 与死引用在参数层就被拒绝。
#[test]
fn pane_set_buffer_queues_alive_buffer_request() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    crate::host::with_state_or_init(|st| {
        crate::state::cache_buffers(
            st,
            r#"{"current":7,"buffers":[{"id":7,"path":"/tmp/shared.txt","name":"shared.txt","dirty":false,"language":"text","readonly":false}]}"#,
        );
    });
    let _ = take_ui_requests();
    load_script(
        r#"
    helix.register_command("shared-buffer", () => {
        const b = helix.buffer.current_ref();
        const ok = helix.pane.set_buffer(3, b);
        let pane0 = false;
        try { helix.pane.set_buffer(0, b); } catch { pane0 = true; }
        let dead = false;
        try { helix.pane.set_buffer(3, { kind: "buffer", id: 99, gen: 1 }); } catch { dead = true; }
        helix.echo("ok:" + ok + " pane0:" + pane0 + " dead:" + dead);
    });
    "#,
    )
    .unwrap();
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "shared-buffer", &ctx())).unwrap()
    );
    assert_eq!(take_messages()[0], "ok:true pane0:true dead:true");

    let reqs = take_ui_requests();
    assert_eq!(reqs.len(), 1, "只有合法调用入队: {reqs:?}");
    let UiRequest::SetPaneBuffer(SetPaneBufferReq { pane, buffer }) = &reqs[0] else {
        panic!("request should be SetPaneBuffer: {reqs:?}");
    };
    assert_eq!((*pane, *buffer), (3, 7));
}
