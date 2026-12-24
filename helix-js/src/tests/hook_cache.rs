//! Render-hook result cache invalidation boundaries.

use super::*;

fn ctx() -> CommandContext {
    CommandContext {
        docs: vec![],
        path: Some("/tmp/e.rs".into()),
        text: "x".into(),
        cursor: (0, 0),
        selection: ((0, 0), (0, 0)),
    }
}

#[test]
fn statusline_cache_invalidates_when_plugin_state_changes() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    load_script(
        r#"
        let n = 0;
        definePlugin({ name: "test-statusline", templates: { statusline: { view: () => "N" + n, options: { replace: true } } } });
        helix.register_command("bump", () => { n += 1; });
        "#,
    )
    .unwrap();
    let sctx = statusline_ctx();
    let parts = || {
        crate::host::with_state_or_init(|st| crate::popup::statusline_parts(st, &sctx))
            .unwrap()
            .into_iter()
            .map(|part| part.text)
            .collect::<String>()
    };
    assert_eq!(parts(), "N0", "initial hook value");
    assert_eq!(parts(), "N0", "unchanged context reuses cache");
    assert!(crate::host::with_state_or_init(|st| run_command(st, "bump", &ctx())).unwrap());
    assert_eq!(
        parts(),
        "N1",
        "command boundary must invalidate cached hook output"
    );
}
