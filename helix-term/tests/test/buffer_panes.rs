use super::*;
use helix_term::application::Application;
use helix_term::job::Jobs;
use helix_view::graphics::Rect;
use helix_view::ViewId;

fn doc_name(app: &Application, doc_id: helix_view::DocumentId) -> String {
    app.session
        .editor
        .document(doc_id)
        .and_then(|doc| doc.path().and_then(|p| p.file_name()))
        .map(|name| name.to_string_lossy().into_owned())
        .or_else(|| {
            app.session
                .editor
                .document(doc_id)
                .map(|_| helix_view::document::SCRATCH_BUFFER_NAME.to_string())
        })
        .unwrap_or_else(|| "<missing>".to_string())
}

fn view_names(app: &Application, view_id: ViewId) -> Vec<String> {
    app.session
        .editor
        .views
        .try_get(view_id)
        .map(|view| {
            view.pane_buffers
                .iter()
                .map(|doc_id| doc_name(app, *doc_id))
                .collect()
        })
        .unwrap_or_default()
}

fn leaf_ids(app: &mut Application) -> Vec<u64> {
    app.compositor.layout_tree().leaf_ids()
}

fn leaf_view(app: &mut Application, leaf: u64) -> ViewId {
    if leaf == 0 {
        let claimed = app.compositor.layout_tree().claimed_view_ids();
        app.session
            .editor
            .views
            .views()
            .find(|(view, _)| !claimed.contains(&view.id))
            .map(|(view, _)| view.id)
            .expect("leaf 0 should have an unclaimed representative view")
    } else {
        app.compositor
            .layout_tree()
            .view_id_of(leaf)
            .expect("BufferLeaf should own a view")
    }
}

fn active_view(app: &Application) -> ViewId {
    app.session.editor.views.focus
}

fn active_doc_name(app: &Application) -> String {
    let doc_id = app.session.editor.views.get(active_view(app)).doc;
    doc_name(app, doc_id)
}

fn write_files(dir: &tempfile::TempDir, names: &[&str]) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let mut paths = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let path = dir.path().join(name);
        // Content must not contain the filename, or bufferline label probes would match body text.
        std::fs::write(&path, format!("body {index}\n"))?;
        paths.push(path);
    }
    Ok(paths)
}

fn render_buf(app: &mut Application, area: Rect) -> tui::buffer::Buffer {
    let mut buf = tui::buffer::Buffer::empty(area);
    let mut jobs = Jobs::new();
    let mut cx = helix_term::compositor::Context {
        editor: &mut app.session.editor,
        scroll: None,
        jobs: &mut jobs,
        js: app.session.js_host.as_deref_mut(),
    };
    app.compositor.reset_plugin_diffs();
    app.compositor.render(area, &mut buf, &mut cx);
    buf
}

fn find_text_in_half(
    buf: &tui::buffer::Buffer,
    area: Rect,
    text: &str,
    x_start: u16,
    x_end: u16,
) -> Option<(u16, u16)> {
    let chars: Vec<char> = text.chars().collect();
    for y in area.top()..area.bottom() {
        for x in x_start..x_end.saturating_sub(chars.len() as u16) {
            let mut matched = true;
            for (i, ch) in chars.iter().enumerate() {
                let Some(cell) = buf.get(x + i as u16, y) else {
                    matched = false;
                    break;
                };
                if cell.symbol.chars().next() != Some(*ch) {
                    matched = false;
                    break;
                }
            }
            if matched {
                return Some((x, y));
            }
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CellStyle {
    fg: helix_view::graphics::Color,
    bg: helix_view::graphics::Color,
    modifier: helix_view::graphics::Modifier,
}

fn style_at(buf: &tui::buffer::Buffer, x: u16, y: u16) -> CellStyle {
    let cell = buf.get(x, y).expect("cell in bounds");
    CellStyle {
        fg: cell.fg,
        bg: cell.bg,
        modifier: cell.modifier,
    }
}

#[derive(Clone, Copy, Debug)]
enum MouseAction {
    Down,
    Drag,
    Up,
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

#[tokio::test(flavor = "multi_thread")]
async fn split_defaults_to_current_doc_only() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt", "c.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":open {}<ret>", paths[1].display())).await?;
    pump(&mut app, &format!(":open {}<ret>", paths[2].display())).await?;
    let left = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);

    pump(&mut app, ":vsplit<ret>").await?;
    let leaves = leaf_ids(&mut app);
    assert_eq!(leaves.len(), 2, "vsplit should create one BufferLeaf");
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(
        view_names(&app, right),
        ["c.txt"],
        "default split must copy only the current doc"
    );
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(active_doc_name(&app), "c.txt");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn split_list_and_copy_list_merge_and_replace() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt", "c.txt", "d.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    for path in &paths[1..3] {
        pump(&mut app, &format!(":open {}<ret>", path.display())).await?;
    }
    let left = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);

    pump(&mut app, ":vsplit-list<ret>").await?;
    let leaves = leaf_ids(&mut app);
    assert_eq!(leaves.len(), 2);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(
        view_names(&app, right),
        ["a.txt", "b.txt", "c.txt"],
        "vsplit-list copies full ordered list"
    );
    assert_eq!(active_doc_name(&app), "c.txt");

    // Add d only to the right pane.
    pump(&mut app, &format!(":open {}<ret>", paths[3].display())).await?;
    assert_eq!(
        view_names(&app, right),
        ["a.txt", "b.txt", "c.txt", "d.txt"]
    );
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);

    // Merge copy into left: appends missing entries, keeps left active doc c.txt.
    pump(&mut app, ":buffer-copy-list 0<ret>").await?;
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt", "d.txt"]);
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(left).doc),
        "c.txt"
    );

    // Build a fresh single-item target pane and test default merge preserves target order.
    pump(&mut app, ":vsplit<ret>").await?;
    let leaves3 = leaf_ids(&mut app);
    let fresh_leaf = leaves3
        .iter()
        .copied()
        .find(|id| *id != 0 && *id != right_leaf)
        .unwrap();
    let fresh = leaf_view(&mut app, fresh_leaf);
    assert_eq!(view_names(&app, fresh), ["d.txt"]);

    // Focus the middle pane (source with full list).
    pump(&mut app, "<C-p>h<esc>").await?;
    assert_eq!(active_view(&app), right);
    assert_eq!(active_doc_name(&app), "d.txt");

    pump(&mut app, &format!(":buffer-copy-list {fresh_leaf}<ret>")).await?;
    assert_eq!(
        view_names(&app, fresh),
        ["d.txt", "a.txt", "b.txt", "c.txt"],
        "merge appends missing entries after existing target list"
    );
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(fresh).doc),
        "d.txt"
    );

    // `!` replaces target list and aligns active to source active.
    pump(&mut app, &format!(":buffer-copy-list! {fresh_leaf}<ret>")).await?;
    assert_eq!(
        view_names(&app, fresh),
        ["a.txt", "b.txt", "c.txt", "d.txt"]
    );
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(fresh).doc),
        "d.txt"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn hsplit_list_copies_full_list() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":open {}<ret>", paths[1].display())).await?;
    let top = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, top), ["a.txt", "b.txt"]);

    pump(&mut app, ":hsplit-list<ret>").await?;
    let leaves = leaf_ids(&mut app);
    assert_eq!(leaves.len(), 2);
    let bottom_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let bottom = leaf_view(&mut app, bottom_leaf);
    assert_eq!(view_names(&app, bottom), ["a.txt", "b.txt"]);
    assert_eq!(active_doc_name(&app), "b.txt");

    // Lists are independent once copied: switching in the new pane leaves the source active doc alone.
    pump(&mut app, ":buffer-previous<ret>").await?;
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(bottom).doc),
        "a.txt"
    );
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(top).doc),
        "b.txt"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn local_close_keeps_shared_doc_and_empty_pane_destroyed() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":open {}<ret>", paths[1].display())).await?;
    pump(&mut app, ":vsplit-list<ret>").await?;

    let leaves = leaf_ids(&mut app);
    assert_eq!(leaves.len(), 2);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let left = leaf_view(&mut app, 0);
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt"]);
    assert_eq!(view_names(&app, right), ["a.txt", "b.txt"]);
    assert_eq!(active_doc_name(&app), "b.txt");

    // Local close-left in right removes a.txt only from right; left still references it.
    pump(&mut app, ":buffer-close-left<ret>").await?;
    assert_eq!(view_names(&app, right), ["b.txt"]);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt"]);
    assert_eq!(
        app.session.editor.documents.len(),
        2,
        "shared doc must stay open in the other pane"
    );

    // Global close b removes it from both panes; right list empties and its pane is destroyed,
    // left falls back to a.
    pump(&mut app, ":buffer-close-global<ret>").await?;
    assert_eq!(leaf_ids(&mut app), vec![0]);
    assert_eq!(view_names(&app, left), ["a.txt"]);
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(left).doc),
        "a.txt"
    );
    assert_eq!(app.session.editor.documents.len(), 1);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn local_close_last_item_destroys_pane() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":vsplit {}<ret>", paths[1].display())).await?;
    let leaves = leaf_ids(&mut app);
    assert_eq!(leaves.len(), 2);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(view_names(&app, right), ["b.txt"]);

    pump(&mut app, ":buffer-close<ret>").await?;
    assert_eq!(
        leaf_ids(&mut app),
        vec![0],
        "empty BufferLeaf pane is destroyed"
    );
    assert_eq!(app.session.editor.documents.len(), 1);
    let left = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left), ["a.txt"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn move_and_copy_buffers_between_panes() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt", "c.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":vsplit {}<ret>", paths[1].display())).await?;
    let leaves = leaf_ids(&mut app);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let left = leaf_view(&mut app, 0);
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(view_names(&app, left), ["a.txt"]);
    assert_eq!(view_names(&app, right), ["b.txt"]);
    assert_eq!(active_doc_name(&app), "b.txt");

    // Copy current b into left: left gains b, right unchanged, left active stays a.
    pump(&mut app, ":buffer-copy-to-pane 0<ret>").await?;
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt"]);
    assert_eq!(view_names(&app, right), ["b.txt"]);
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(left).doc),
        "a.txt"
    );

    // Open c only in right, then move it to left by direction.
    pump(&mut app, &format!(":open {}<ret>", paths[2].display())).await?;
    assert_eq!(view_names(&app, right), ["b.txt", "c.txt"]);
    assert_eq!(active_doc_name(&app), "c.txt");

    pump(&mut app, ":buffer-move-to-pane left<ret>").await?;
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(view_names(&app, right), ["b.txt"]);
    assert_eq!(
        active_doc_name(&app),
        "b.txt",
        "source active falls back to neighbor after move"
    );
    assert_eq!(
        app.session.editor.documents.len(),
        3,
        "moving keeps doc open"
    );

    // Move the only remaining buffer out of right: doc stays open in left, right pane destroyed.
    pump(&mut app, ":buffer-move-to-pane 0<ret>").await?;
    assert_eq!(leaf_ids(&mut app), vec![0]);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(app.session.editor.documents.len(), 3);

    // Error contracts: same pane / unknown target.
    pump(&mut app, ":buffer-move-to-pane 0<ret>").await?;
    assert!(
        status_text(&app).contains("current pane"),
        "same-pane move should error: {}",
        status_text(&app)
    );
    pump(&mut app, ":buffer-copy-to-pane 999<ret>").await?;
    assert!(
        status_text(&app).contains("does not exist"),
        "unknown pane should error: {}",
        status_text(&app)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn move_copy_direction_targets_explicit_doc_and_noops() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt", "c.txt", "d.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":open {}<ret>", paths[1].display())).await?;
    pump(&mut app, ":vsplit-list<ret>").await?;
    let leaves = leaf_ids(&mut app);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let left = leaf_view(&mut app, 0);
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt"]);
    assert_eq!(view_names(&app, right), ["a.txt", "b.txt"]);
    assert_eq!(active_doc_name(&app), "b.txt");

    // Focus left and open c only there: left=[a,b,c] active c, right=[a,b] active b.
    pump(&mut app, "<C-p>h<esc>").await?;
    assert_eq!(active_view(&app), left);
    pump(&mut app, &format!(":open {}<ret>", paths[2].display())).await?;
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(active_doc_name(&app), "c.txt");

    // Direction target `right`: default doc c is copied into the right pane, whose active stays b.
    pump(&mut app, ":buffer-copy-to-pane right<ret>").await?;
    assert_eq!(view_names(&app, right), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(right).doc),
        "b.txt"
    );

    // Target already contains c: copy is a no-op; move still removes it from the source.
    let c_id = app.session.editor.document_id_by_path(&paths[2]).unwrap();
    pump(
        &mut app,
        &format!(":buffer-copy-to-pane right {}<ret>", c_id.as_u64()),
    )
    .await?;
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(view_names(&app, right), ["a.txt", "b.txt", "c.txt"]);
    pump(
        &mut app,
        &format!(":buffer-move-to-pane right {}<ret>", c_id.as_u64()),
    )
    .await?;
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt"]);
    assert_eq!(view_names(&app, right), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(
        active_doc_name(&app),
        "b.txt",
        "source active falls back to neighbor"
    );

    // Direction `next` resolves to the other editable pane; explicit doc d moves there by default copy.
    pump(&mut app, &format!(":open {}<ret>", paths[3].display())).await?;
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "d.txt"]);
    pump(&mut app, ":buffer-copy-to-pane next<ret>").await?;
    assert_eq!(
        view_names(&app, right),
        ["a.txt", "b.txt", "c.txt", "d.txt"]
    );
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(right).doc),
        "b.txt"
    );

    // Error branches: doc absent from source pane; unknown target id.
    pump(
        &mut app,
        &format!(":buffer-move-to-pane right {}<ret>", c_id.as_u64()),
    )
    .await?;
    assert!(
        status_text(&app).contains("not in the current pane"),
        "moving doc absent from source should error: {}",
        status_text(&app)
    );
    pump(&mut app, ":buffer-copy-to-pane 999<ret>").await?;
    assert!(
        status_text(&app).contains("does not exist"),
        "unknown pane should error: {}",
        status_text(&app)
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn vertical_split_up_down_directions_target_neighbor() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":hsplit {}<ret>", paths[1].display())).await?;
    let leaves = leaf_ids(&mut app);
    assert_eq!(leaves.len(), 2);
    let bottom_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let top = leaf_view(&mut app, 0);
    let bottom = leaf_view(&mut app, bottom_leaf);
    assert_eq!(view_names(&app, top), ["a.txt"]);
    assert_eq!(view_names(&app, bottom), ["b.txt"]);

    // Focus top and copy its default doc down into the bottom pane.
    pump(&mut app, "<C-p>k<esc>").await?;
    assert_eq!(active_view(&app), top);
    pump(&mut app, ":buffer-copy-to-pane down<ret>").await?;
    assert_eq!(view_names(&app, top), ["a.txt"]);
    assert_eq!(view_names(&app, bottom), ["b.txt", "a.txt"]);
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(bottom).doc),
        "b.txt"
    );

    // Focus bottom and copy its active b up; top gains b, bottom active stays b.
    pump(&mut app, "<C-p>j<esc>").await?;
    assert_eq!(active_view(&app), bottom);
    pump(&mut app, ":buffer-copy-to-pane up<ret>").await?;
    assert_eq!(view_names(&app, top), ["a.txt", "b.txt"]);
    assert_eq!(view_names(&app, bottom), ["b.txt", "a.txt"]);
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(top).doc),
        "a.txt"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn leaf0_empty_list_gets_scratch_while_other_pane_survives() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":vsplit {}<ret>", paths[1].display())).await?;
    let leaves = leaf_ids(&mut app);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(view_names(&app, right), ["b.txt"]);

    // Focus leaf 0 (only a.txt) and close its only buffer locally.
    pump(&mut app, "<C-p>h<esc>").await?;
    assert_eq!(leaf_ids(&mut app).len(), 2);
    let left_before = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left_before), ["a.txt"]);
    pump(&mut app, ":buffer-close<ret>").await?;

    // leaf 0 stays present and gets a fresh scratch view/list; right pane unchanged.
    assert_eq!(leaf_ids(&mut app), {
        let mut v = vec![0, right_leaf];
        v.sort_unstable();
        v
    });
    let left = leaf_view(&mut app, 0);
    assert_eq!(
        view_names(&app, left),
        [helix_view::document::SCRATCH_BUFFER_NAME.to_string()]
    );
    assert_eq!(view_names(&app, right), ["b.txt"]);
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(right).doc),
        "b.txt"
    );
    assert_eq!(app.session.editor.documents.len(), 2, "b.txt + scratch");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn leaf0_global_close_and_move_last_doc_get_scratch() -> anyhow::Result<()> {
    let scratch = helix_view::document::SCRATCH_BUFFER_NAME;
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":vsplit {}<ret>", paths[1].display())).await?;
    let leaves = leaf_ids(&mut app);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(view_names(&app, right), ["b.txt"]);

    // Focus leaf 0 (only a.txt) and close a.txt globally: leaf 0 gets scratch, right pane unchanged.
    pump(&mut app, "<C-p>h<esc>").await?;
    pump(&mut app, ":buffer-close-global<ret>").await?;
    assert_eq!(leaf_ids(&mut app), {
        let mut v = vec![0, right_leaf];
        v.sort_unstable();
        v
    });
    let left = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left), [scratch]);
    assert_eq!(view_names(&app, right), ["b.txt"]);
    assert_eq!(app.session.editor.documents.len(), 2, "scratch + b.txt");

    // Move leaf 0's last doc out: the moved doc stays open, leaf 0 gets a fresh scratch doc.
    let moved_doc = app.session.editor.views.get(left).doc;
    pump(&mut app, ":buffer-move-to-pane right<ret>").await?;
    let left_after = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left_after), [scratch]);
    assert_ne!(
        app.session.editor.views.get(left_after).doc,
        moved_doc,
        "leaf 0 receives a new scratch document"
    );
    assert_eq!(view_names(&app, right), ["b.txt", scratch]);
    assert_eq!(
        app.session.editor.documents.len(),
        3,
        "moved scratch + b.txt + replacement scratch"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn pane_close_refuses_dirty_orphan_and_force_closes() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":vsplit {}<ret>", paths[1].display())).await?;
    assert_eq!(leaf_ids(&mut app).len(), 2);
    assert_eq!(active_doc_name(&app), "b.txt");

    pump(&mut app, "iXXX<esc>").await?;
    pump(&mut app, ":pane-close<ret>").await?;
    assert_eq!(
        leaf_ids(&mut app).len(),
        2,
        "dirty orphan must block pane close"
    );
    assert!(
        status_text(&app).contains("unsaved"),
        "should report unsaved buffers: {}",
        status_text(&app)
    );
    assert_eq!(app.session.editor.documents.len(), 2);
    assert_eq!(active_doc_name(&app), "b.txt");

    pump(&mut app, ":pane-close!<ret>").await?;
    assert_eq!(leaf_ids(&mut app), vec![0]);
    assert_eq!(
        app.session.editor.documents.len(),
        1,
        "forced close drops b.txt"
    );
    let left = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left), ["a.txt"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn pane_close_reclaims_unmodified_orphan() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":vsplit {}<ret>", paths[1].display())).await?;
    assert_eq!(leaf_ids(&mut app).len(), 2);
    assert_eq!(app.session.editor.documents.len(), 2);

    pump(&mut app, ":pane-close<ret>").await?;
    assert_eq!(leaf_ids(&mut app), vec![0]);
    assert_eq!(
        app.session.editor.documents.len(),
        1,
        "unmodified orphan closed"
    );
    let left = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left), ["a.txt"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn pane_close_keeps_shared_docs_while_closing_pane() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":open {}<ret>", paths[1].display())).await?;
    pump(&mut app, ":vsplit-list<ret>").await?;
    assert_eq!(leaf_ids(&mut app).len(), 2);
    let left = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt"]);
    assert_eq!(app.session.editor.documents.len(), 2);

    // Both docs are shared: closing the right pane only drops its references.
    pump(&mut app, ":pane-close<ret>").await?;
    assert_eq!(leaf_ids(&mut app), vec![0]);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt"]);
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(left).doc),
        "b.txt"
    );
    assert_eq!(app.session.editor.documents.len(), 2);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn js_pane_close_refuses_dirty_orphan_and_reclaims_unmodified() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    pump(&mut app, &format!(":vsplit {}<ret>", paths[1].display())).await?;
    let leaves = leaf_ids(&mut app);
    assert_eq!(leaves.len(), 2);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let left_view = leaf_view(&mut app, 0);
    let right_view = leaf_view(&mut app, right_leaf);

    let plugin = dir.path().join("pane_close.js");
    std::fs::write(
        &plugin,
        r#"
        helix.register_command("pane-close-js", () => {
            const leaf = helix.pane.list().find((p) => p.kind === "BufferLeaf");
            if (leaf) helix.pane.close(leaf.id);
        });
        helix.register_command("bm-first", () => {
            helix.buffer.move(helix.buffer.current(), 0);
        });
        "#,
    )?;
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;

    // JS `helix.buffer.move` reorders only the active pane's buffer list.
    pump(&mut app, &format!(":open {}<ret>", paths[0].display())).await?;
    assert_eq!(view_names(&app, right_view), ["b.txt", "a.txt"]);
    assert_eq!(view_names(&app, left_view), ["a.txt"]);
    pump(&mut app, ":bm-first<ret>").await?;
    assert_eq!(view_names(&app, right_view), ["a.txt", "b.txt"]);
    assert_eq!(
        view_names(&app, left_view),
        ["a.txt"],
        "JS move must not reorder other panes"
    );
    pump(&mut app, ":buffer-next<ret>").await?;
    assert_eq!(active_doc_name(&app), "b.txt");

    // JS `pane.close` is non-force: dirty orphan refuses and keeps the pane open.
    pump(&mut app, "iXXX<esc>").await?;
    pump(&mut app, ":pane-close-js<ret>").await?;
    assert_eq!(
        leaf_ids(&mut app).len(),
        2,
        "JS pane.close must refuse dirty orphan"
    );
    assert!(
        status_text(&app).contains("unsaved"),
        "JS close should report unsaved buffers: {}",
        status_text(&app)
    );
    assert_eq!(app.session.editor.documents.len(), 2);
    assert_eq!(active_doc_name(&app), "b.txt");

    // :pane-close! is the explicit force exit; then a fresh unmodified pane closes via JS.
    pump(&mut app, ":pane-close!<ret>").await?;
    assert_eq!(leaf_ids(&mut app), vec![0]);
    pump(&mut app, &format!(":vsplit {}<ret>", paths[1].display())).await?;
    assert_eq!(leaf_ids(&mut app).len(), 2);
    assert_eq!(app.session.editor.documents.len(), 2);
    pump(&mut app, ":pane-close-js<ret>").await?;
    assert_eq!(leaf_ids(&mut app), vec![0]);
    assert_eq!(
        app.session.editor.documents.len(),
        1,
        "unmodified orphan closed through JS path"
    );
    let left = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left), ["a.txt"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn bufferline_keeps_own_active_doc_when_terminal_pane_focused() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut cfg = helpers::test_config();
    cfg.editor.bufferline = helix_view::editor::BufferLine::Always;
    let mut app = AppBuilder::new()
        .with_config(cfg)
        .with_file(&paths[0], None)
        .build()?;
    pump(&mut app, &format!(":open {}<ret>", paths[1].display())).await?;
    pump(&mut app, ":debug-layout full<ret>").await?;
    let terminal_leaf = app
        .compositor
        .layout_tree()
        .find_terminal_leaf_by_reuse_key("dap")
        .expect("terminal slot");
    let area = app.compositor.area();
    let tree_area = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));

    let buf = render_buf(&mut app, area);
    let (ax, ay) =
        find_text_in_half(&buf, tree_area, "a.txt", 0, tree_area.width).expect("a label");
    let (bx, by) =
        find_text_in_half(&buf, tree_area, "b.txt", 0, tree_area.width).expect("b label");
    let active_style = style_at(&buf, bx, by);
    let inactive_style = style_at(&buf, ax, ay);
    assert_ne!(active_style, inactive_style, "active b vs inactive a");

    // Focusing a terminal pane must not change which doc the editing pane highlights.
    app.compositor.layout_tree().focus(terminal_leaf);
    app.compositor.sync_editor_focus(&mut app.session.editor);
    assert_eq!(app.compositor.layout_tree().active(), terminal_leaf);
    let buf = render_buf(&mut app, area);
    let (ax, ay) =
        find_text_in_half(&buf, tree_area, "a.txt", 0, tree_area.width).expect("a label");
    let (bx, by) =
        find_text_in_half(&buf, tree_area, "b.txt", 0, tree_area.width).expect("b label");
    assert_eq!(
        style_at(&buf, bx, by),
        active_style,
        "b stays active in the editing pane bufferline"
    );
    assert_eq!(
        style_at(&buf, ax, ay),
        inactive_style,
        "a stays inactive in the editing pane bufferline"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn bufferline_sits_below_stack_header() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt", "c.txt", "d.txt"])?;
    let mut cfg = helpers::test_config();
    cfg.editor.bufferline = helix_view::editor::BufferLine::Always;
    let mut app = AppBuilder::new()
        .with_config(cfg)
        .with_file(&paths[0], None)
        .build()?;
    pump(&mut app, &format!(":vsplit {}<ret>", paths[1].display())).await?;
    let b1_leaf = leaf_ids(&mut app).into_iter().find(|id| *id != 0).unwrap();
    pump(&mut app, &format!(":vsplit {}<ret>", paths[2].display())).await?;
    let b2_leaf = leaf_ids(&mut app)
        .into_iter()
        .find(|id| *id != 0 && *id != b1_leaf)
        .unwrap();
    // Add d to B2 so its bufferline has a label unique to the stacked leaf.
    pump(&mut app, &format!(":open {}<ret>", paths[3].display())).await?;
    assert_eq!(active_view(&app), leaf_view(&mut app, b2_leaf));

    pump(&mut app, "<C-p>S").await?;
    assert!(
        app.compositor.layout_tree().is_stacked(b2_leaf),
        "pane mode S should stack the two sibling BufferLeafs"
    );

    let area = app.compositor.area();
    let tree_area = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
    let buf = render_buf(&mut app, area);
    let rect = app
        .compositor
        .layout_tree()
        .leaf_rect(b2_leaf)
        .expect("stacked leaf rect after render");
    let (x, y) = find_text_in_half(&buf, tree_area, "d.txt", rect.x, rect.x + rect.width)
        .expect("stacked pane bufferline label");
    assert!(
        x >= rect.x && x < rect.x + rect.width,
        "label x within stack rect"
    );
    assert_eq!(
        y,
        rect.y + 2,
        "bufferline sits below the stack header and focus border inset"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn bufferline_sits_inside_float_chrome() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt", "c.txt"])?;
    let mut cfg = helpers::test_config();
    cfg.editor.bufferline = helix_view::editor::BufferLine::Always;
    let mut app = AppBuilder::new()
        .with_config(cfg)
        .with_file(&paths[0], None)
        .build()?;
    pump(&mut app, &format!(":open {}<ret>", paths[1].display())).await?;
    pump(&mut app, &format!(":vsplit {}<ret>", paths[2].display())).await?;
    pump(&mut app, "<C-p>e").await?;
    let float_id = app
        .compositor
        .layout_tree()
        .floating()
        .expect("active BufferLeaf is floating");
    let area = app.compositor.area();
    let tree_area = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
    let outer = app
        .compositor
        .layout_tree()
        .floats()
        .into_iter()
        .find(|slot| slot.id == float_id)
        .expect("float slot")
        .rect_of(tree_area);
    let buf = render_buf(&mut app, area);

    let (x, y) = find_text_in_half(&buf, area, "c.txt", outer.x, outer.x + outer.width)
        .expect("float pane bufferline label");
    assert!(
        x > outer.x && x < outer.x + outer.width - 1,
        "label x {x} must be inside float border {outer:?}"
    );
    assert_eq!(
        y,
        outer.y + 1,
        "bufferline must sit on the float content row, below its border top"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_inspect_view_close_reclaims_orphan_docs() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let main_file = dir.path().join("main.c");
    std::fs::write(&main_file, "int main(){}\n")?;
    let other_file = dir.path().join("other.txt");
    std::fs::write(&other_file, "other body\n")?;
    let mut app = AppBuilder::new().with_file(&main_file, None).build()?;
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":debug-layout variables<ret>").await?;
    let inspect_view = helix_term::commands::debug_panel_slots(&app.session.editor)
        .inspect
        .expect("variables preset creates inspect slot");
    let inspect_leaf = app
        .compositor
        .layout_tree()
        .find_buffer_leaf_by_view_id(inspect_view)
        .expect("inspect leaf exists");
    assert_eq!(app.session.editor.views.views().count(), 2);
    assert_eq!(
        app.session.editor.documents.len(),
        2,
        "main + debug variables"
    );

    // Focus the fixed inspect leaf and open another file only there, creating a pane-list orphan.
    app.compositor.layout_tree().focus(inspect_leaf);
    app.compositor.sync_editor_focus(&mut app.session.editor);
    pump(&mut app, &format!(":open {}<ret>", other_file.display())).await?;
    assert_eq!(
        app.session.editor.documents.len(),
        2,
        "main + other opened in inspect view"
    );
    assert_eq!(app.session.editor.views.views().count(), 2);

    // Closing the fixed inspect view destroys unmodified docs referenced only by its list.
    pump(&mut app, ":debug-layout none<ret>").await?;
    assert!(
        helix_term::commands::debug_panel_slots(&app.session.editor)
            .inspect
            .is_none(),
        "inspect slot cleared"
    );
    assert_eq!(app.session.editor.views.views().count(), 1);
    assert_eq!(app.session.editor.documents.len(), 1, "only main.c remains");
    assert!(
        app.session.editor.document_by_path(&main_file).is_some(),
        "main document retained"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn bufferline_renders_each_pane_list_and_active() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut cfg = helpers::test_config();
    cfg.editor.bufferline = helix_view::editor::BufferLine::Always;
    let mut app = AppBuilder::new()
        .with_config(cfg)
        .with_file(&paths[0], None)
        .build()?;
    pump(&mut app, &format!(":open {}<ret>", paths[1].display())).await?;
    pump(&mut app, ":vsplit-list<ret>").await?;
    // Both panes have [a,b] active b; focus left and switch it to a.
    pump(&mut app, "<C-p>h<esc>").await?;
    pump(&mut app, ":buffer-previous<ret>").await?;

    let leaves = leaf_ids(&mut app);
    assert_eq!(leaves.len(), 2);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let left = leaf_view(&mut app, 0);
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(left).doc),
        "a.txt"
    );
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(right).doc),
        "b.txt"
    );

    let area = app.compositor.area();
    let buf = render_buf(&mut app, area);
    let half = area.width / 2;
    let left_a = find_text_in_half(&buf, area, "a.txt", 0, half).expect("left a label");
    let left_b = find_text_in_half(&buf, area, "b.txt", 0, half).expect("left b label");
    let right_a = find_text_in_half(&buf, area, "a.txt", half, area.width).expect("right a label");
    let right_b = find_text_in_half(&buf, area, "b.txt", half, area.width).expect("right b label");

    let la = style_at(&buf, left_a.0, left_a.1);
    let lb = style_at(&buf, left_b.0, left_b.1);
    let ra = style_at(&buf, right_a.0, right_a.1);
    let rb = style_at(&buf, right_b.0, right_b.1);
    assert_ne!(la, lb, "left pane must highlight its own active a");
    assert_eq!(la, rb, "each pane's active style matches");
    assert_eq!(lb, ra, "each pane's inactive style matches");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn bufferline_multiple_is_per_pane_length() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt"])?;
    let mut cfg = helpers::test_config();
    cfg.editor.bufferline = helix_view::editor::BufferLine::Multiple;
    let mut app = AppBuilder::new()
        .with_config(cfg)
        .with_file(&paths[0], None)
        .build()?;
    pump(&mut app, &format!(":open {}<ret>", paths[1].display())).await?;
    pump(&mut app, ":vsplit<ret>").await?;
    let leaves = leaf_ids(&mut app);
    assert_eq!(leaves.len(), 2);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(view_names(&app, right), ["b.txt"]);

    let area = app.compositor.area();
    let buf = render_buf(&mut app, area);
    let half = area.width / 2;
    assert!(
        find_text_in_half(&buf, area, "a.txt", 0, half).is_some(),
        "left pane list has 2 entries so it renders a bufferline"
    );
    assert!(
        find_text_in_half(&buf, area, "a.txt", half, area.width).is_none(),
        "right pane list has only b.txt: no a label"
    );
    assert!(
        find_text_in_half(&buf, area, "b.txt", half, area.width).is_none(),
        "right pane list length 1: Multiple hides its bufferline"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn bufferline_clips_each_narrow_pane_to_its_rect() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(
        &dir,
        &[
            "left-first-buffer-name.txt",
            "left-second-buffer-name.txt",
            "right-first-buffer-name.txt",
            "right-second-buffer-name.txt",
        ],
    )?;
    let mut cfg = helpers::test_config();
    cfg.editor.bufferline = helix_view::editor::BufferLine::Always;
    let mut app = AppBuilder::new()
        .with_config(cfg)
        .with_file(&paths[0], None)
        .build()?;
    pump(&mut app, &format!(":open {}<ret>", paths[1].display())).await?;
    pump(&mut app, &format!(":vsplit {}<ret>", paths[2].display())).await?;
    pump(&mut app, &format!(":open {}<ret>", paths[3].display())).await?;
    let leaves = leaf_ids(&mut app);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let left = leaf_view(&mut app, 0);
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(
        view_names(&app, left),
        ["left-first-buffer-name.txt", "left-second-buffer-name.txt"]
    );
    assert_eq!(
        view_names(&app, right),
        [
            "right-first-buffer-name.txt",
            "right-second-buffer-name.txt"
        ]
    );

    // Two 20-column panes: each pane's bufferline must stay inside its own half.
    let area = Rect::new(0, 0, 40, 10);
    let half = area.width / 2;
    let buf = render_buf(&mut app, area);
    assert!(
        find_text_in_half(&buf, area, "left-first", 0, half).is_some(),
        "left pane bufferline should render in its own half"
    );
    assert!(
        find_text_in_half(&buf, area, "right-first", half, area.width).is_some(),
        "right pane bufferline should render in its own half"
    );
    assert!(
        find_text_in_half(&buf, area, "right", 0, half).is_none(),
        "right pane labels must not bleed into the left half"
    );
    assert!(
        find_text_in_half(&buf, area, "left", half, area.width).is_none(),
        "left pane labels must not bleed into the right half"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn bufferline_click_and_drag_are_scoped_to_the_clicked_pane() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt", "c.txt"])?;
    let mut cfg = helpers::test_config();
    cfg.editor.bufferline = helix_view::editor::BufferLine::Always;
    let mut app = AppBuilder::new()
        .with_config(cfg)
        .with_file(&paths[0], None)
        .build()?;
    for path in &paths[1..] {
        pump(&mut app, &format!(":open {}<ret>", path.display())).await?;
    }
    pump(&mut app, ":vsplit-list<ret>").await?;
    let leaves = leaf_ids(&mut app);
    assert_eq!(leaves.len(), 2);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let left = leaf_view(&mut app, 0);
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(view_names(&app, right), ["a.txt", "b.txt", "c.txt"]);

    let area = app.compositor.area();
    let half = area.width / 2;
    let buf = render_buf(&mut app, area);
    let (a_x, a_y) = find_text_in_half(&buf, area, "a.txt", half, area.width).unwrap();

    // Click a.txt in the right pane bufferline: only right switches.
    pump_mouse(&mut app, MouseAction::Down, a_x, a_y).await?;
    pump_mouse(&mut app, MouseAction::Up, a_x, a_y).await?;
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(right).doc),
        "a.txt"
    );
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(left).doc),
        "c.txt"
    );
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);

    // Drag a.txt to c.txt inside the right pane: only right list reorders.
    let buf = render_buf(&mut app, area);
    let (a_x, a_y) = find_text_in_half(&buf, area, "a.txt", half, area.width).unwrap();
    let (c_x, c_y) = find_text_in_half(&buf, area, "c.txt", half, area.width).unwrap();
    pump_mouse(&mut app, MouseAction::Down, a_x, a_y).await?;
    pump_mouse(&mut app, MouseAction::Drag, c_x, c_y).await?;
    pump_mouse(&mut app, MouseAction::Up, c_x, c_y).await?;
    assert_eq!(view_names(&app, right), ["b.txt", "c.txt", "a.txt"]);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn buffer_picker_and_ibuffer_use_pane_scope() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = write_files(&dir, &["a.txt", "b.txt", "c.txt"])?;
    let mut app = AppBuilder::new().with_file(&paths[0], None).build()?;
    for path in &paths[1..] {
        pump(&mut app, &format!(":open {}<ret>", path.display())).await?;
    }
    let left = leaf_view(&mut app, 0);
    assert_eq!(view_names(&app, left), ["a.txt", "b.txt", "c.txt"]);
    pump(&mut app, ":vsplit<ret>").await?;
    let leaves = leaf_ids(&mut app);
    let right_leaf = leaves.iter().copied().find(|id| *id != 0).unwrap();
    let right = leaf_view(&mut app, right_leaf);
    assert_eq!(view_names(&app, right), ["c.txt"]);

    // `space b` in right pane only lists its own single entry.
    let area = app.compositor.area();
    pump(&mut app, "<space>b").await?;
    let rows = render_rows(&mut app, area);
    let joined = rows.join("\n");
    assert!(
        joined.contains("c.txt"),
        "pane picker should include c.txt: {joined}"
    );
    assert!(
        !joined.contains("a.txt") && !joined.contains("b.txt"),
        "pane picker must not list buffers absent from the current pane: {joined}"
    );
    pump(&mut app, "<esc>").await?;

    // `space B` ibuffer remains global; selecting a.txt adds it to right pane and switches.
    pump(&mut app, "<space>B").await?;
    let rows = render_rows(&mut app, area);
    assert!(
        rows.join("\n").contains("a.txt"),
        "ibuffer remains global: {rows:?}"
    );
    // Filter to a.txt and open it (Replace) via ibuffer search/enter.
    pump(&mut app, "/a.txt<ret><ret>").await?;
    assert_eq!(view_names(&app, right), ["c.txt", "a.txt"]);
    assert_eq!(
        doc_name(&app, app.session.editor.views.get(right).doc),
        "a.txt"
    );
    Ok(())
}
