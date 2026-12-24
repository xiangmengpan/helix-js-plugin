use super::*;
use helix_view::current_ref;

/// A state change handled inside the worker must push an updated keyed tree
/// back to the host; the open popup re-renders from the pushed patch without
/// asking the plugin for a render frame.
#[tokio::test(flavor = "multi_thread")]
async fn surface_updates_push_after_input() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("push.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_dir = dir.path().join("push-demo");
    std::fs::create_dir_all(&plugin_dir)?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"push-demo","schema_version":3,"main":"main.js"}"#,
    )?;
    std::fs::write(
        plugin_dir.join("main.js"),
        r#"
        helix.register_command("push-demo", () => {
            let count = 0;
            helix.open_popup({
                width: 24,
                height: 4,
                render: () => helix.el("text", "COUNT:" + count),
                onKey: (key) => {
                    if (key.name === "b") count += 1;
                    return "handled";
                },
            });
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    pump(&mut app, ":push-demo<ret>").await?;
    pump(&mut app, "").await?;

    let rendered = |app: &helix_term::application::Application| -> String {
        app.compositor
            .with_layer::<helix_term::ui::Popup<helix_term::ui::PluginPopup>, _>(|popup| {
                popup
                    .contents()
                    .lines()
                    .iter()
                    .flat_map(|line| line.spans.iter().map(|span| span.text.as_str()))
                    .collect()
            })
            .unwrap_or_default()
    };
    assert!(
        rendered(&app).contains("COUNT:0"),
        "initial pushed tree missing: {:?}",
        rendered(&app)
    );

    pump(&mut app, "b").await?;
    pump(&mut app, "").await?;
    assert!(
        rendered(&app).contains("COUNT:1"),
        "pushed update after input missing: {:?}",
        rendered(&app)
    );
    Ok(())
}

/// Repeated statusline renders with an unchanged context must reuse the
/// cached hook result instead of re-entering the plugin worker.
#[tokio::test(flavor = "multi_thread")]
async fn statusline_hook_is_cached_for_unchanged_context() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("status.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_dir = dir.path().join("status-demo");
    std::fs::create_dir_all(&plugin_dir)?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"status-demo","schema_version":3,"main":"main.js"}"#,
    )?;
    std::fs::write(
        plugin_dir.join("main.js"),
        r#"
        let calls = 0;
        helix.set_statusline((ctx) => {
            calls += 1;
            return "ST:" + calls;
        }, { replace: true });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    pump(&mut app, "").await?;

    let render_once = |app: &mut helix_term::application::Application| -> String {
        let (view, doc) = current_ref!(app.session.editor);
        let area = helix_view::graphics::Rect::new(0, 0, 120, 1);
        let mut buf = tui::buffer::Buffer::empty(area);
        let spinners = helix_term::ui::ProgressSpinners::default();
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(),
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
        buf.content.iter().map(|c| c.symbol.as_str()).collect()
    };

    let first = render_once(&mut app);
    let second = render_once(&mut app);
    assert!(first.contains("ST:"), "first statusline render: {first:?}");
    assert_eq!(
        first, second,
        "unchanged statusline context must reuse cached hook output"
    );
    Ok(())
}

/// Oversized surface trees are rejected by the host before diffing; the editor
/// stays responsive and the rejected tree never reaches the screen.
#[tokio::test(flavor = "multi_thread")]
async fn oversized_surface_tree_is_rejected() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("huge.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_dir = dir.path().join("huge-demo");
    std::fs::create_dir_all(&plugin_dir)?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"huge-demo","schema_version":3,"main":"main.js"}"#,
    )?;
    std::fs::write(
        plugin_dir.join("main.js"),
        r#"
        helix.register_command("huge-popup", () => {
            helix.open_popup({
                width: 20,
                height: 4,
                render: () => helix.el("col", Array.from({ length: 4105 }, (_, i) =>
                    helix.el("text", "node-" + i))),
            });
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    pump(&mut app, ":huge-popup<ret>").await?;
    pump(&mut app, "").await?;
    let screen = render_rows(&mut app, helix_view::graphics::Rect::new(0, 0, 80, 20)).concat();
    assert!(
        !screen.contains("node-4104"),
        "oversized tree must not reach the screen: {screen:?}"
    );
    // Still responsive after rejection.
    pump(&mut app, ":huge-popup<ret>").await?;
    pump(&mut app, "").await?;
    Ok(())
}
