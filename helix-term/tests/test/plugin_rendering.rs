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
            __helix_open_surface("popup", {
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
        definePlugin({ name: "test-statusline", templates: { statusline: { view: (ctx) => {
            calls += 1;
            return "ST:" + calls;
        }, options: { replace: true } } } });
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

    for _ in 0..50 {
        let _ = render_once(&mut app);
        app.pump_protocol_plugins();
        app.drain_ready_callbacks();
        if !app.pump_templates() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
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
            __helix_open_surface("popup", {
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

/// A hung process worker evaluating a core-UI template must not block paint
/// or input handling; the core fallback renders while the request times out.
#[tokio::test(flavor = "multi_thread")]
async fn hung_template_worker_keeps_paint_and_input_responsive() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("hung.txt");
    std::fs::write(&file, "hung\n")?;
    let plugin_dir = dir.path().join("hung-status");
    std::fs::create_dir_all(&plugin_dir)?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"hung-status","schema_version":3,"main":"main.js","runtime":"process"}"#,
    )?;
    std::fs::write(
        plugin_dir.join("main.js"),
        r#"
        definePlugin({
            name: "hung-status",
            templates: {
                statusline: {
                    view: () => {
                        const start = Date.now();
                        while (Date.now() - start < 1500) {}
                        return "STUCK";
                    },
                    options: { replace: true },
                },
            },
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;

    let area = helix_view::graphics::Rect::new(0, 0, 80, 20);
    let paint = |app: &mut helix_term::application::Application| -> String {
        let mut buf = tui::buffer::Buffer::empty(area);
        app.compositor.reset_plugin_diffs();
        let mut jobs = helix_term::job::Jobs::new();
        let mut cx = helix_term::compositor::Context {
            editor: &mut app.session.editor,
            scroll: None,
            jobs: &mut jobs,
            js: app.session.js_host.as_deref_mut(),
        };
        app.compositor.render(area, &mut buf, &mut cx);
        (0..area.height)
            .map(|y| {
                buf.content
                    .iter()
                    .skip(y as usize * area.width as usize)
                    .take(area.width as usize)
                    .map(|c| c.symbol.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    // First paint queues the statusline template request for the current viewport.
    let _ = paint(&mut app);
    let pump_started = std::time::Instant::now();
    app.pump_templates();
    assert!(
        pump_started.elapsed() < std::time::Duration::from_millis(200),
        "template pump blocked on hung worker: {:?}",
        pump_started.elapsed()
    );
    let paint_started = std::time::Instant::now();
    let screen = paint(&mut app);
    assert!(
        paint_started.elapsed() < std::time::Duration::from_millis(200),
        "paint blocked on hung worker: {:?}",
        paint_started.elapsed()
    );
    assert!(
        screen.contains("NOR") && screen.contains("hung.txt"),
        "core statusline fallback should still paint: {screen:?}"
    );

    let input_started = std::time::Instant::now();
    pump(&mut app, "i").await?;
    assert!(
        input_started.elapsed() < std::time::Duration::from_millis(1200),
        "input blocked on hung worker: {:?}",
        input_started.elapsed()
    );
    assert_eq!(
        app.session.editor.mode(),
        helix_view::document::Mode::Insert,
        "insert mode switch should not wait for the hung template worker"
    );

    // Let the template timeout expire, then confirm the editor still renders.
    std::thread::sleep(std::time::Duration::from_millis(500));
    let _ = app.pump_templates();
    let _ = paint(&mut app);
    Ok(())
}

/// A hung surface input handler must not block the UI thread; the host returns
/// control immediately and keeps painting the last good tree while the worker
/// finishes the request asynchronously.
#[tokio::test(flavor = "multi_thread")]
async fn hung_surface_input_worker_does_not_block_ui() -> anyhow::Result<()> {
    use helix_view::current_ref;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("hang-input.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_dir = dir.path().join("hang-input");
    std::fs::create_dir_all(&plugin_dir)?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"hang-input","schema_version":3,"main":"main.js","runtime":"process"}"#,
    )?;
    std::fs::write(
        plugin_dir.join("main.js"),
        r#"
        helix.register_command("hang-input-popup", () => {
            __helix_open_surface("popup", {
                width: 24,
                height: 4,
                render: () => helix.el("text", "READY"),
                onKey: (key) => {
                    if (key.name === "b") {
                        const start = Date.now();
                        while (Date.now() - start < 800) {}
                    }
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
    pump(&mut app, ":hang-input-popup<ret>").await?;
    pump(&mut app, "").await?;
    let area = helix_view::graphics::Rect::new(0, 0, 80, 20);
    let screen = render_rows(&mut app, area).concat();
    assert!(
        screen.contains("READY"),
        "initial surface tree missing: {screen:?}"
    );

    let input_started = std::time::Instant::now();
    pump(&mut app, "b").await?;
    assert!(
        input_started.elapsed() < std::time::Duration::from_millis(900),
        "surface input blocked on hung worker: {:?}",
        input_started.elapsed()
    );

    let paint_started = std::time::Instant::now();
    let screen = render_rows(&mut app, area).concat();
    assert!(
        paint_started.elapsed() < std::time::Duration::from_millis(300),
        "paint blocked while surface worker is hung: {:?}",
        paint_started.elapsed()
    );
    assert!(
        screen.contains("READY"),
        "last good surface tree should remain visible: {screen:?}"
    );
    // Keep the test bound to a live editor state after async input dispatch.
    let (_, doc) = current_ref!(app.session.editor);
    assert_eq!(doc.text().to_string(), "x\n");
    Ok(())
}

/// A queued surface input response from a slow worker is applied on a later
/// pump and pushes the updated tree to the host.
#[tokio::test(flavor = "multi_thread")]
async fn slow_surface_input_response_applies_update() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("slow-input.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_dir = dir.path().join("slow-input");
    std::fs::create_dir_all(&plugin_dir)?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"slow-input","schema_version":3,"main":"main.js","runtime":"process"}"#,
    )?;
    std::fs::write(
        plugin_dir.join("main.js"),
        r#"
        let count = 0;
        helix.register_command("slow-input-popup", () => {
            __helix_open_surface("popup", {
                width: 24,
                height: 4,
                render: () => helix.el("text", "COUNT:" + count),
                onKey: (key) => {
                    if (key.name === "b") {
                        count += 1;
                        const start = Date.now();
                        while (Date.now() - start < 120) {}
                    }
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
    pump(&mut app, ":slow-input-popup<ret>").await?;
    pump(&mut app, "").await?;
    let area = helix_view::graphics::Rect::new(0, 0, 80, 20);
    let screen = render_rows(&mut app, area).concat();
    assert!(
        screen.contains("COUNT:0"),
        "initial tree missing: {screen:?}"
    );

    pump(&mut app, "b").await?;
    std::thread::sleep(std::time::Duration::from_millis(250));
    let screen = render_rows(&mut app, area).concat();
    assert!(
        screen.contains("COUNT:1"),
        "queued input response should push updated tree: {screen:?}"
    );
    Ok(())
}

/// Session-host surfaces evaluate at state boundaries; painting additional
/// frames without a state change must not re-enter the JS render callback.
#[tokio::test(flavor = "multi_thread")]
async fn session_surface_paint_does_not_call_js_render() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("paint.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("paint.js");
    std::fs::write(
        &plugin_path,
        r#"
        let renders = 0;
        helix.register_command("paint-popup", () => {
            __helix_open_surface("popup", {
                render: () => helix.el("text", "R:" + (++renders)),
            });
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;
    pump(&mut app, ":paint-popup<ret>").await?;
    pump(&mut app, "").await?;

    let area = helix_view::graphics::Rect::new(0, 0, 80, 20);
    let first = render_rows(&mut app, area).concat();
    let start = first
        .find("R:")
        .unwrap_or_else(|| panic!("popup frame missing: {first:?}"));
    let marker: String = first[start..]
        .chars()
        .take_while(|c| *c == 'R' || *c == ':' || c.is_ascii_digit())
        .collect();
    assert!(marker.len() > 2, "render marker missing digits: {marker:?}");
    for _ in 0..3 {
        let again = render_rows(&mut app, area).concat();
        assert!(
            again.contains(&marker),
            "paint re-executed JS render: first={first:?} again={again:?}"
        );
    }
    Ok(())
}
