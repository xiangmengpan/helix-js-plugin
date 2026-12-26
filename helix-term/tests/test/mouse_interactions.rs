use super::*;
use helix_term::application::Application;

#[derive(Clone, Copy, Debug)]
enum MouseAction {
    Down,
    Drag,
    Up,
    ScrollDown,
    ScrollUp,
}

#[cfg(not(windows))]
async fn pump_mouse(
    app: &mut Application,
    action: MouseAction,
    column: u16,
    row: u16,
) -> anyhow::Result<()> {
    use termina::event::{Event, Modifiers, MouseButton, MouseEvent, MouseEventKind};
    let kind = match action {
        MouseAction::Down => MouseEventKind::Down(MouseButton::Left),
        MouseAction::Drag => MouseEventKind::Drag(MouseButton::Left),
        MouseAction::Up => MouseEventKind::Up(MouseButton::Left),
        MouseAction::ScrollDown => MouseEventKind::ScrollDown,
        MouseAction::ScrollUp => MouseEventKind::ScrollUp,
    };
    let mouse = MouseEvent {
        kind,
        column,
        row,
        modifiers: Modifiers::NONE,
    };
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tx.send(Ok(Event::Mouse(mouse)))?;
    app.event_loop_until_idle(&mut tokio_stream::wrappers::UnboundedReceiverStream::new(
        rx,
    ))
    .await;
    Ok(())
}

#[cfg(windows)]
async fn pump_mouse(
    app: &mut Application,
    action: MouseAction,
    column: u16,
    row: u16,
) -> anyhow::Result<()> {
    use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let kind = match action {
        MouseAction::Down => MouseEventKind::Down(MouseButton::Left),
        MouseAction::Drag => MouseEventKind::Drag(MouseButton::Left),
        MouseAction::Up => MouseEventKind::Up(MouseButton::Left),
        MouseAction::ScrollDown => MouseEventKind::ScrollDown,
        MouseAction::ScrollUp => MouseEventKind::ScrollUp,
    };
    let mouse = MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tx.send(Ok(Event::Mouse(mouse)))?;
    app.event_loop_until_idle(&mut tokio_stream::wrappers::UnboundedReceiverStream::new(
        rx,
    ))
    .await;
    Ok(())
}

fn order(app: &Application) -> Vec<String> {
    let view = app.session.editor.views.get(app.session.editor.views.focus);
    view.pane_buffers
        .iter()
        .map(|doc_id| {
            app.session
                .editor
                .document(*doc_id)
                .and_then(|doc| doc.path().and_then(|p| p.file_name()))
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "<scratch>".to_string())
        })
        .collect()
}

fn current(app: &Application) -> String {
    let doc_id = app
        .session
        .editor
        .views
        .get(app.session.editor.views.focus)
        .doc;
    app.session
        .editor
        .document(doc_id)
        .and_then(|d| d.path().and_then(|p| p.file_name()))
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "<scratch>".to_string())
}

async fn buffer_app(
    dir: &tempfile::TempDir,
) -> anyhow::Result<(Application, Vec<std::path::PathBuf>)> {
    let mut paths = Vec::new();
    for name in ["a.txt", "b.txt", "c.txt"] {
        let path = dir.path().join(name);
        std::fs::write(&path, format!("{name}\n"))?;
        paths.push(path);
    }
    let mut cfg = helpers::test_config();
    cfg.editor.bufferline = helix_view::editor::BufferLine::Always;
    let mut app = AppBuilder::new()
        .with_config(cfg)
        .with_file(&paths[0], None)
        .build()?;
    for path in &paths[1..] {
        pump(&mut app, &format!(":open {}<ret>", path.display())).await?;
    }
    Ok((app, paths))
}

fn screen_area() -> helix_view::graphics::Rect {
    helix_view::graphics::Rect::new(0, 0, 110, 30)
}

fn bufferline_row(rows: &[String]) -> (usize, String) {
    rows.iter()
        .enumerate()
        .find(|(_, line)| {
            line.contains("a.txt") && line.contains("b.txt") && line.contains("c.txt")
        })
        .map(|(y, line)| (y, line.clone()))
        .unwrap_or_else(|| panic!("bufferline 未渲染: {rows:?}"))
}

fn tab_column(line: &str, name: &str) -> u16 {
    line.find(name)
        .unwrap_or_else(|| panic!("{name} 不在 bufferline 里: {line:?}")) as u16
}

async fn close_app(mut app: Application) -> anyhow::Result<()> {
    let errs = app.close().await;
    assert!(errs.is_empty(), "close errors: {errs:?}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn overlapping_views_mouse_hit_prefers_focused_view() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("overlap.txt");
    std::fs::write(&file, "hello\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, "<esc>").await?;

    let area = helix_view::graphics::Rect::new(0, 0, 60, 20);
    let doc_id = app
        .session
        .editor
        .views
        .get(app.session.editor.views.focus)
        .doc;
    let gutters = app.session.editor.config().gutters.clone();
    let mut second = helix_view::view::View::new(doc_id, gutters);
    second.area = area;
    let second_id = app.session.editor.views.register_flat(second);
    if let Some(doc) = app.session.editor.document_mut(doc_id) {
        doc.ensure_view_init(second_id);
    }
    let first_id = app.session.editor.views.focus;
    app.session.editor.views.get_mut(first_id).area = area;
    let focused = second_id;
    app.session.editor.views.focus = focused;

    pump_mouse(&mut app, MouseAction::Down, 1, 1).await?;
    assert_eq!(
        app.session.editor.views.focus, focused,
        "重叠视图命中应优先聚焦视图，而不是 HashMap 遍历首个 view"
    );
    close_app(app).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn bufferline_click_switches_buffer() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut app, _paths) = buffer_app(&dir).await?;
    assert_eq!(order(&app), vec!["a.txt", "b.txt", "c.txt"]);
    assert_eq!(current(&app), "c.txt");

    let area = screen_area();
    let rows = render_rows(&mut app, area);
    let (y, line) = bufferline_row(&rows);
    let col = tab_column(&line, "a.txt");
    pump_mouse(&mut app, MouseAction::Down, col, y as u16).await?;
    pump_mouse(&mut app, MouseAction::Up, col, y as u16).await?;
    assert_eq!(
        current(&app),
        "a.txt",
        "点击 bufferline 标签应切换当前 buffer"
    );
    assert_eq!(order(&app), vec!["a.txt", "b.txt", "c.txt"]);
    close_app(app).await
}

#[tokio::test(flavor = "multi_thread")]
async fn bufferline_click_in_insert_mode_switches_like_buffer_switch() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut app, _paths) = buffer_app(&dir).await?;
    pump(&mut app, "i").await?;
    assert_eq!(
        app.session.editor.mode(),
        helix_view::document::Mode::Insert
    );

    let area = screen_area();
    let rows = render_rows(&mut app, area);
    let (y, line) = bufferline_row(&rows);
    let col = tab_column(&line, "a.txt");
    pump_mouse(&mut app, MouseAction::Down, col, y as u16).await?;
    pump_mouse(&mut app, MouseAction::Up, col, y as u16).await?;

    assert_eq!(current(&app), "a.txt");
    assert_eq!(
        app.session.editor.mode(),
        helix_view::document::Mode::Normal,
        "点击 bufferline 切换 buffer 应退出 Insert 模式"
    );
    close_app(app).await
}

#[tokio::test(flavor = "multi_thread")]
async fn bufferline_drag_reorders_buffers() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut app, _paths) = buffer_app(&dir).await?;
    let area = screen_area();
    let rows = render_rows(&mut app, area);
    let (y, line) = bufferline_row(&rows);
    let from = tab_column(&line, "a.txt");
    let to = tab_column(&line, "c.txt");

    pump_mouse(&mut app, MouseAction::Down, from, y as u16).await?;
    pump_mouse(&mut app, MouseAction::Drag, to, y as u16).await?;
    pump_mouse(&mut app, MouseAction::Up, to, y as u16).await?;

    assert_eq!(
        order(&app),
        vec!["b.txt", "c.txt", "a.txt"],
        "拖动 a.txt 到 c.txt 应重排 bufferline"
    );
    assert_eq!(current(&app), "a.txt");
    close_app(app).await
}

fn dir_with_files(dir: &tempfile::TempDir, names: &[String]) -> anyhow::Result<()> {
    for name in names {
        std::fs::write(dir.path().join(name), "x\n")?;
    }
    Ok(())
}

async fn open_picker(app: &mut Application, dir: &tempfile::TempDir) -> anyhow::Result<()> {
    pump_until(
        app,
        &format!(":open {}<ret>", dir.path().display()),
        std::time::Duration::from_secs(10),
        "file picker open",
        |app| {
            app.compositor.has_component(std::any::type_name::<
                helix_term::ui::overlay::Overlay<
                    helix_term::ui::picker::Picker<
                        std::path::PathBuf,
                        helix_term::ui::FilePickerData,
                    >,
                >,
            >())
        },
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_row_click_selects_and_enter_opens() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    dir_with_files(
        &dir,
        &[
            "a.txt".to_string(),
            "b.txt".to_string(),
            "c.txt".to_string(),
        ],
    )?;
    let anchor = dir.path().join("seed.txt");
    std::fs::write(&anchor, "seed\n")?;
    let mut app = AppBuilder::new().with_file(&anchor, None).build()?;
    open_picker(&mut app, &dir).await?;

    let area = screen_area();
    let rows = render_rows(&mut app, area);
    let (row, col) = rows
        .iter()
        .enumerate()
        .find_map(|(y, line)| line.find("b.txt").map(|x| (y, x)))
        .expect("picker 应显示 b.txt");
    pump_mouse(&mut app, MouseAction::Down, col as u16, row as u16).await?;
    let still_open = render_rows(&mut app, area)
        .iter()
        .any(|line| line.contains("b.txt"));
    assert!(still_open, "点击行只选中，不应关闭 picker");
    pump(&mut app, "<ret>").await?;
    assert_eq!(current(&app), "b.txt", "点击 b.txt 行后 Enter 应打开它");
    close_app(app).await
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_click_maps_rows_after_list_scroll() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let names: Vec<String> = (0..30).map(|i| format!("f{i:02}.txt")).collect();
    dir_with_files(&dir, &names)?;
    let anchor = dir.path().join("seed.txt");
    std::fs::write(&anchor, "seed\n")?;
    let mut app = AppBuilder::new().with_file(&anchor, None).build()?;
    open_picker(&mut app, &dir).await?;
    for _ in 0..18 {
        pump(&mut app, "<down>").await?;
    }

    let area = screen_area();
    let rows = render_rows(&mut app, area);
    let target = names
        .iter()
        .find_map(|name| {
            rows.iter()
                .enumerate()
                .find_map(|(y, line)| line.find(name).map(|x| (name.clone(), y, x)))
        })
        .expect("滚动后应能看到某个文件行");
    pump_mouse(
        &mut app,
        MouseAction::Down,
        target.2 as u16,
        target.1 as u16,
    )
    .await?;
    pump(&mut app, "<ret>").await?;
    assert_eq!(
        current(&app),
        target.0,
        "列表滚动后点击可见行应选中对应条目"
    );
    close_app(app).await
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_mouse_wheel_scrolls_preview() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let body: String = (0..120).map(|i| format!("line-{i:03}\n")).collect();
    std::fs::write(dir.path().join("big.txt"), body)?;
    let anchor = dir.path().join("seed.txt");
    std::fs::write(&anchor, "seed\n")?;
    let mut app = AppBuilder::new().with_file(&anchor, None).build()?;
    open_picker(&mut app, &dir).await?;
    pump(&mut app, "<C-t>").await?;

    let area = screen_area();
    let text = render_rows(&mut app, area).concat();
    assert!(text.contains("line-000"), "预览初始应从文件头显示: {text}");
    let col = area.x + area.width * 3 / 4;
    let row = area.y + area.height / 2;
    pump_mouse(&mut app, MouseAction::ScrollDown, col, row).await?;
    let text = render_rows(&mut app, area).concat();
    assert!(
        !text.contains("line-000"),
        "滚轮向下应滚动 picker 预览: {text}"
    );
    pump_mouse(&mut app, MouseAction::ScrollUp, col, row).await?;
    let text = render_rows(&mut app, area).concat();
    assert!(
        text.contains("line-000"),
        "滚轮向上应滚回 picker 预览开头: {text}"
    );
    close_app(app).await
}
