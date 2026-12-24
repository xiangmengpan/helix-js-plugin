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
        definePlugin({ name: "test-keymap-hint", templates: { keymapHint: (ctx) => {
            if (ctx.title !== "Goto") return null;
            popupId = __helix_open_surface("popup", {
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
        } } });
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
        app.session.editor.cursor().0.unwrap().col > 0,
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
        definePlugin({ name: "test-keymap-hint", templates: { keymapHint: (ctx) => {
            if (ctx.title !== "Goto") return null;
            popupId = __helix_open_surface("popup", {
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
        } } });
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
        let (view, doc) = helix_view::current_ref!(&app.session.editor);
        doc.selection(view.id)
            .primary()
            .cursor(doc.text().slice(..))
    };
    pump(&mut app, "l").await?;
    let (view, doc) = helix_view::current_ref!(&app.session.editor);
    let after = doc
        .selection(view.id)
        .primary()
        .cursor(doc.text().slice(..));
    assert_eq!(after, before + 1, "Esc 后 `l` 不应再和 `g` 组合成 gl");
    Ok(())
}

/// which-key 的底部提示层是**非模态**的：打开时不能把 Pane 模式踢掉。
///
/// 回归现象：`C-w` 弹出 C-w 表 → popup 入栈触发 `Compositor::push` 自动退模式；
/// 再按 `C-w r` 仍然显示 C-w 表，且 Pane 快捷键全部失效。
#[tokio::test(flavor = "multi_thread")]
async fn which_key_popup_keeps_pane_mode() -> anyhow::Result<()> {
    let wk = repo_plugin("which-key/plugin.json").display().to_string();
    if !std::path::Path::new(&wk).exists() {
        return Ok(());
    }
    let mut app = AppBuilder::new().build()?;
    helix_js::set_plugin_roots(
        app.session.js_host.as_deref().expect("app host").state(),
        vec![repo_plugins_dir()],
    );
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);

    pump(&mut app, &format!(":plugin-load {wk}<ret>")).await?;
    pump(&mut app, "<C-w>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Pane);
    let screen = render_rows(&mut app, area).concat();
    assert!(screen.contains("C-w"), "应显示 Pane 提示: {screen:?}");

    // Pane 内进入 resize 子前缀：仍留在 Pane，标题换成 C-w r。
    pump(&mut app, "r").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Pane);
    let screen = render_rows(&mut app, area).concat();
    assert!(
        screen.contains("C-w r") || screen.contains("宽度"),
        "resize 子表应显示: {screen:?}"
    );

    // Esc 只退子前缀，不退出 Pane。
    pump(&mut app, "<esc>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Pane);
    assert!(
        render_rows(&mut app, area).concat().contains("C-w"),
        "Esc 应回到 Pane 主表"
    );

    // C-w 在 Pane 内是 rotate；退出用兼容别名 C-p（或 Esc）。
    pump(&mut app, "<C-p>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Normal);
    Ok(())
}

/// Pane 模式里 C-f/C-b 先给 keep_pane_mode 提示层翻页，再回退 pane 键位。
///
/// 回归：Pane 模式会先吞掉所有键，which-key 提示里的“翻页”永远收不到；
/// 现在仅对 C-f/C-b/PageUp/PageDown 放行到顶层提示层。
#[tokio::test(flavor = "multi_thread")]
async fn which_key_popup_pages_inside_pane_mode() -> anyhow::Result<()> {
    let wk = repo_plugin("which-key/plugin.json").display().to_string();
    if !std::path::Path::new(&wk).exists() {
        return Ok(());
    }
    // 把 popup 高度压小，保证 C-w 表多页。
    let mut plugins = toml::Table::new();
    let mut wk_cfg = toml::Table::new();
    wk_cfg.insert("popup_height".into(), toml::Value::Integer(6));
    plugins.insert("which-key".into(), toml::Value::Table(wk_cfg));
    let config = helix_term::config::Config {
        plugins: Some(plugins),
        ..Default::default()
    };
    let mut app = AppBuilder::new().with_config(config).build()?;
    helix_js::set_plugin_roots(
        app.session.js_host.as_deref().expect("app host").state(),
        vec![repo_plugins_dir()],
    );
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);

    pump(&mut app, &format!(":plugin-load {wk}<ret>")).await?;
    pump(&mut app, "<C-w>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Pane);
    let first = render_rows(&mut app, area).concat();
    assert!(first.contains("1/"), "应显示 Pane 提示第 1 页: {first:?}");

    pump(&mut app, "<C-f>").await?;
    assert_eq!(
        app.compositor.pane_mode(),
        PaneMode::Pane,
        "翻页不应退出 Pane"
    );
    let second = render_rows(&mut app, area).concat();
    assert!(
        second.contains("2/"),
        "C-f 应让 Pane 提示翻到第 2 页: {second:?}"
    );

    pump(&mut app, "<C-b>").await?;
    let back = render_rows(&mut app, area).concat();
    assert!(back.contains("1/"), "C-b 应翻回第 1 页: {back:?}");
    Ok(())
}

/// Built-in which-key runs through the contract runtime (manifest
/// `contract: true`): the keymap hint hook opens its popup from the worker and
/// exiting pane mode closes it.
#[tokio::test(flavor = "multi_thread")]
async fn which_key_contract_pane_hint_popup() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let plugin_dir = dir.path().join("which-key");
    std::fs::create_dir_all(&plugin_dir)?;
    std::fs::write(
        plugin_dir.join("plugin.js"),
        std::fs::read_to_string(repo_plugin("which-key/plugin.js"))?,
    )?;
    copy_repo_plugin_lib(&plugin_dir, "which-key")?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::copy(repo_plugin("which-key/plugin.json"), &manifest)?;
    let mut app = AppBuilder::new().build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    assert_eq!(app.protocol_plugin_count(), 1);
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);

    pump(&mut app, "<C-w>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Pane);
    let screen = render_rows(&mut app, area).concat();
    assert!(
        screen.contains("C-w"),
        "contract which-key popup missing: {screen:?}"
    );

    // Popup onKey crosses back into the worker and re-opens the resize subtable.
    pump(&mut app, "r").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Pane);
    let screen = render_rows(&mut app, area).concat();
    assert!(
        screen.contains("C-w r") || screen.contains("宽度"),
        "contract resize subtable missing: {screen:?}"
    );

    pump(&mut app, "<C-p>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Normal);
    Ok(())
}
