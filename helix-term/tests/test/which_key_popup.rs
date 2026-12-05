use super::*;
use helix_term::compositor::PaneMode;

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

/// which-key 的底部提示层是**非模态**的：打开时不能把 Pane 模式踢掉。
///
/// 回归现象：`C-p` 弹出 C-p 表 → popup 入栈触发 `Compositor::push` 自动退模式；
/// 再按 `C-p r` 仍然显示 C-p 表，且 Pane 快捷键全部失效。
#[tokio::test(flavor = "multi_thread")]
async fn which_key_popup_keeps_pane_mode() -> anyhow::Result<()> {
    let wk = repo_plugin("which-key/plugin.js").display().to_string();
    if !std::path::Path::new(&wk).exists() {
        return Ok(());
    }
    let mut app = AppBuilder::new().build()?;
    helix_js::set_plugins_dir(repo_plugins_dir());
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);

    pump(&mut app, &format!(":plugin-load {wk}<ret>")).await?;
    pump(&mut app, "<C-p>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Pane);
    let screen = render_rows(&mut app, area).concat();
    assert!(screen.contains("C-p"), "应显示 Pane 提示: {screen:?}");

    // Pane 内进入 resize 子前缀：仍留在 Pane，标题换成 C-p r。
    pump(&mut app, "r").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Pane);
    let screen = render_rows(&mut app, area).concat();
    assert!(
        screen.contains("C-p r") || screen.contains("宽度"),
        "resize 子表应显示: {screen:?}"
    );

    // Esc 只退子前缀，不退出 Pane。
    pump(&mut app, "<esc>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Pane);
    assert!(
        render_rows(&mut app, area).concat().contains("C-p"),
        "Esc 应回到 Pane 主表"
    );

    // 再按 C-p 才退出 Pane。
    pump(&mut app, "<C-p>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Normal);
    Ok(())
}
