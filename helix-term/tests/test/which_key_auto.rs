use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn plugin_map_doc_and_fallback_reach_keymap_hint() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("which-key.txt");
    std::fs::write(&file, "which key\n")?;
    let plugin_path = dir.path().join("which-key-auto.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("wh-demo", () => {}, "自动说明");
        helix.map("normal", "gD", "wh-demo");
        helix.register_command("wh-nodoc", () => {});
        helix.map("normal", "gN", "wh-nodoc");
        helix.map("normal", "gF", () => {}, { doc: "回调说明" });

        definePlugin({ name: "test-keymap-hint", templates: { keymapHint: (ctx) => {
            const docs = ctx.entries
                .filter((e) => e.keys === "D" || e.keys === "N" || e.keys === "F")
                .map((e) => e.doc + "@" + (e.owner || "-"));
            if (docs.length) helix.echo(ctx.mode + ":" + ctx.prefix + ":" + docs.join("|"));
            return { hide: true };
        } } });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;
    pump(&mut app, "g").await?;
    let status = app
        .session
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("normal:g:")
            && status.contains("自动说明@which-key-auto")
            && status.contains("wh-nodoc@which-key-auto")
            && status.contains("回调说明@which-key-auto"),
        "which-key hint 应同时包含命令 doc 与无 doc 命令名，实际: {status:?}"
    );
    pump(&mut app, "<esc>").await?;
    Ok(())
}
