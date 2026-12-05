use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn bottom_popup_hint_passes_non_page_keys() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("popup-hint.txt");
    std::fs::write(&file, "one\ntwo\nthree\nfour\nfive\n")?;
    let plugin = dir.path().join("popup-hint.js");
    std::fs::write(
        &plugin,
        r#"
        let popupId = null;
        helix.set_keymap_hint((ctx) => {
            if (ctx.title !== "Goto") return null;
            popupId = helix.open_popup({
                layer: "popup-hint",
                width: 80,
                height: 10,
                position: "bottom",
                render: () => ["HINT-POPUP"],
                onKey: (key) => {
                    if (key.name === "Tab") return "handled";
                    if (popupId != null) helix.close_popup(popupId);
                    popupId = null;
                    return "ignore";
                },
            });
            return { hide: true };
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;
    pump(&mut app, "G").await?;

    pump(&mut app, "g").await?;
    let screen = render_rows(&mut app, area).concat();
    assert!(
        screen.contains("HINT-POPUP"),
        "底部 popup 应渲染，实际屏幕: {screen:?}"
    );

    // Tab 被弹层消费，仍停留在 popup
    pump(&mut app, "<tab>").await?;
    let screen = render_rows(&mut app, area).concat();
    assert!(screen.contains("HINT-POPUP"));

    // 非翻页键先 close_popup 再 ignore ⇒ g l 应继续被编辑器执行
    pump(&mut app, "l").await?;
    assert!(
        app.editor.cursor().0.unwrap().col > 0,
        "g l 应把光标移到行尾"
    );
    Ok(())
}
