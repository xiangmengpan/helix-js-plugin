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

/// Esc：关闭浮层 **并透传**给编辑器，取消 keymap pending 前缀。
/// 若外层 Popup 吞掉 Esc，`g` `Esc` `l` 会执行 `gl`（行尾）而不是普通 `l`。
#[tokio::test(flavor = "multi_thread")]
async fn bottom_popup_escape_closes_and_cancels_prefix() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("popup-esc.txt");
    std::fs::write(&file, "one\ntwo\nthree\nfour\nfive\n")?;
    let plugin = dir.path().join("popup-esc.js");
    std::fs::write(
        &plugin,
        r#"
        let popupId = null;
        helix.set_keymap_hint((ctx) => {
            if (ctx.title !== "Goto") return null;
            popupId = helix.open_popup({
                layer: "popup-esc",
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

    pump(&mut app, "<esc>").await?;
    let screen = render_rows(&mut app, area).concat();
    assert!(!screen.contains("HINT-POPUP"), "Esc 应关闭浮层: {screen:?}");

    // pending `g` 已被 Esc 取消 ⇒ 这里是普通 `l`（右移一格），不是 `gl`（行尾）。
    let before = {
        let (view, doc) = helix_view::current_ref!(&app.editor);
        doc.selection(view.id)
            .primary()
            .cursor(doc.text().slice(..))
    };
    pump(&mut app, "l").await?;
    let (view, doc) = helix_view::current_ref!(&app.editor);
    let after = doc
        .selection(view.id)
        .primary()
        .cursor(doc.text().slice(..));
    assert_eq!(after, before + 1, "Esc 后 `l` 不应再和 `g` 组合成 gl");
    Ok(())
}
