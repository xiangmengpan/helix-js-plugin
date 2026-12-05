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
