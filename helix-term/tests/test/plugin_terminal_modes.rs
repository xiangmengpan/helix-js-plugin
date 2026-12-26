use std::time::Duration;

use helix_term::application::Application;
use helix_view::input::parse_macro;
use tokio_stream::wrappers::UnboundedReceiverStream;

#[cfg(windows)]
use crossterm::event::{Event, KeyEvent};
#[cfg(not(windows))]
use termina::event::{Event, KeyEvent};

use super::*;

/// term-save 导出 + normal 模式 y 复制寄存器。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_terminal_save_and_yank() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("s.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("tsave.js");
    std::fs::write(
        &plugin_path,
        r#"
        // 测试夹具:fail-closed 之后,脚本必须声明它用的能力(否则被拒)
        helix.plugin("test-fixture", { deps: [], permissions: { process: true, fs_read: true, fs_write: true } });


        let tid = null;
        helix.register_command("ts-open", () => {
            tid = helix.open_terminal({ cmd: "cat", side: "bottom", size: 10 });
        });
        helix.register_command("ts-feed", () => { helix.term_feed(tid, "hello-save\r\nline2"); });
        helix.register_command("ts-save", () => { helix.term_save(tid); });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(
        ":plugin-load {}<ret>:ts-open<ret>:ts-feed<ret>:ts-save<ret>",
        plugin_path.display()
    ))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let term_type = std::any::type_name::<helix_term::ui::native_terminal::NativeTerminal>();
    for _ in 0..20 {
        if app.compositor.has_component(term_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(app.compositor.has_component(term_type), "终端应就位");

    let home = std::env::var("HOME").unwrap_or_default();
    let log_dir = format!("{home}/.cache/helix");
    let mut found = None;
    for _ in 0..20 {
        found = std::fs::read_dir(&log_dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| e.file_name().to_string_lossy().starts_with("term-"))
                    .find_map(|e| std::fs::read_to_string(e.path()).ok())
            })
            .ok()
            .flatten();
        if found.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        found
            .as_deref()
            .is_some_and(|s| s.contains("hello-save") && s.contains("line2")),
        "term_save 应导出内容，实际: {found:?}"
    );

    for key_event in parse_macro("y")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    let reg = app
        .session
        .editor
        .registers
        .first('"', &app.session.editor)
        .map(|c| c.to_string());
    assert!(
        reg.as_deref().is_some_and(|s| s.contains("hello-save")),
        "y 应把可视区写入 \" 寄存器，实际: {reg:?}"
    );
    Ok(())
}

/// 布局原语 API 全链路：layout_resize / layout_swap / layout_minimize。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_layout_ops_api() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("l.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("lops.js");
    std::fs::write(
        &plugin_path,
        r#"
        // 测试夹具:fail-closed 之后,脚本必须声明它用的能力(否则被拒)
        helix.plugin("test-fixture", { deps: [], permissions: { process: true, fs_read: true, fs_write: true } });


        let tid = null;
        helix.register_command("lw-open", () => {
            tid = helix.open_terminal({ cmd: "cat", side: "right", size: 40 });
        });
        helix.register_command("lw-resize", () => { helix.layout_resize(tid, "h", 0.1); });
        helix.register_command("lw-swap", () => { helix.layout_swap(0, tid); });
        helix.register_command("lw-min", () => { helix.pane.minimize(tid, true); });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(
        ":plugin-load {}<ret>:lw-open<ret>:lw-resize<ret>:lw-swap<ret>:lw-min<ret>",
        plugin_path.display()
    ))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let term_type = std::any::type_name::<helix_term::ui::native_terminal::NativeTerminal>();
    for _ in 0..20 {
        if app.compositor.has_component(term_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(app.compositor.has_component(term_type), "终端应就位");
    assert_status_not_error(&app.session.editor);

    for _ in 0..20 {
        if app.compositor.minimized_leaf().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        app.compositor.minimized_leaf().is_some(),
        "layout_minimize 应设置最小化叶子"
    );
    assert_status_not_error(&app.session.editor);
    Ok(())
}

/// filetree/term 焦点回编辑器验证：filetree 未映射键穿透（i → insert），
/// term 用 C-w h 回编辑器后同样可编辑。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_focus_return_to_editor() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("fr.txt");
    std::fs::write(&file, "abc\n")?;
    let filetree_plugin = repo_plugin("filetree/plugin.js").display().to_string();
    if !std::path::Path::new(&filetree_plugin).exists() {
        return Ok(());
    }
    let opener = dir.path().join("fr_open.js");
    std::fs::write(
        &opener,
        r#"
        // 测试夹具:fail-closed 之后,脚本必须声明它用的能力(否则被拒)
        helix.plugin("test-fixture", { deps: [], permissions: { process: true, fs_read: true, fs_write: true } });


        helix.register_command("fr-open", () => {
            helix.open_terminal({ cmd: "cat", side: "right", size: 40 });
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(
        ":plugin-load {}<ret>:plugin-load {}<ret>:filetree<ret>",
        filetree_plugin,
        opener.display()
    ))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let panel_type = std::any::type_name::<helix_term::ui::PluginPanel>();
    for _ in 0..20 {
        if app.compositor.has_component(panel_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        app.compositor.has_component(panel_type),
        "filetree 面板应就位"
    );
    assert_ne!(
        app.compositor.layout_tree().active(),
        0,
        "filetree 打开后焦点在面板"
    );

    // filetree 焦点：C-\ 回编辑器（保留面板；filetree.js 新加）
    let ctrl_bs = Event::Key(KeyEvent::from(helix_view::input::KeyEvent {
        code: helix_view::input::KeyCode::Char('\\'),
        modifiers: helix_view::input::KeyModifiers::CONTROL,
    }));
    tx.send(Ok(ctrl_bs.clone()))?;
    app.event_loop_until_idle(&mut rx_stream).await;
    assert_eq!(
        app.compositor.layout_tree().active(),
        0,
        "面板焦点 C-\\ 回编辑器（保留面板）"
    );

    // 开终端：焦点在终端
    for key_event in parse_macro(":fr-open<ret>")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    let term_type = std::any::type_name::<helix_term::ui::native_terminal::NativeTerminal>();
    for _ in 0..20 {
        if app.compositor.has_component(term_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(app.compositor.has_component(term_type), "终端应就位");
    assert_ne!(
        app.compositor.layout_tree().active(),
        0,
        "终端打开后焦点在终端"
    );

    // 终端 Normal 下 C-w h 回编辑器
    let cw_h = |c: char| {
        Event::Key(KeyEvent::from(helix_view::input::KeyEvent {
            code: helix_view::input::KeyCode::Char(c),
            modifiers: helix_view::input::KeyModifiers::CONTROL,
        }))
    };
    tx.send(Ok(cw_h('w')))?;
    tx.send(Ok(Event::Key(KeyEvent::from(
        helix_view::input::KeyEvent {
            code: helix_view::input::KeyCode::Char('h'),
            modifiers: helix_view::input::KeyModifiers::NONE,
        },
    ))))?;
    tx.send(Ok(Event::Key(KeyEvent::from(
        helix_view::input::KeyEvent {
            code: helix_view::input::KeyCode::Esc,
            modifiers: helix_view::input::KeyModifiers::NONE,
        },
    ))))?;
    app.event_loop_until_idle(&mut rx_stream).await;
    assert_eq!(
        app.compositor.layout_tree().active(),
        0,
        "C-w h 从终端回编辑器"
    );
    assert_eq!(
        app.compositor.pane_mode(),
        helix_term::compositor::PaneMode::Normal,
        "Esc 退出 Pane 模式"
    );

    // 回编辑器后 i → insert（可编辑），: 开命令
    for key_event in parse_macro("i")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    assert_eq!(
        app.session.editor.mode(),
        helix_view::document::Mode::Insert,
        "回编辑器后可进入 insert"
    );
    for key_event in parse_macro("<esc>")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    for key_event in parse_macro(":")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    assert!(
        app.compositor
            .has_component(std::any::type_name::<helix_term::ui::prompt::Prompt>()),
        "回编辑器后 : 应打开命令提示"
    );

    Ok(())
}

fn render_app_buf(app: &mut Application) -> tui::buffer::Buffer {
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);
    let mut buf = tui::buffer::Buffer::empty(area);
    let mut jobs = helix_term::job::Jobs::new();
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

fn terminal_leaf_id(app: &mut Application) -> Option<u64> {
    let tree = app.compositor.layout_tree();
    tree.find_leaf_id::<helix_term::ui::TerminalHost>(|_| true)
        .or_else(|| tree.find_leaf_id::<helix_term::ui::native_terminal::NativeTerminal>(|_| true))
}

fn terminal_grid_size(app: &mut Application) -> Option<(u16, u16)> {
    let tree = app.compositor.layout_tree();
    if let Some(leaf) = tree.find_leaf_id::<helix_term::ui::TerminalHost>(|_| true) {
        let host = tree
            .component(leaf)?
            .as_any()
            .downcast_ref::<helix_term::ui::TerminalHost>()?;
        return host
            .terminals()
            .first()
            .map(|terminal| terminal.grid_size());
    }
    let leaf = tree.find_leaf_id::<helix_term::ui::native_terminal::NativeTerminal>(|_| true)?;
    let terminal = tree
        .component(leaf)?
        .as_any()
        .downcast_ref::<helix_term::ui::native_terminal::NativeTerminal>()?;
    Some(terminal.grid_size())
}

fn symbol_at(buf: &tui::buffer::Buffer, x: u16, y: u16) -> &str {
    buf.get(x, y).map(|cell| cell.symbol.as_str()).unwrap_or("")
}

async fn open_focus_indicator_fixture(
    focus_indicator: helix_view::editor::FocusIndicator,
) -> anyhow::Result<(Application, tempfile::TempDir)> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("fb.txt");
    std::fs::write(&file, "x\n")?;
    let opener = dir.path().join("fb_open.js");
    std::fs::write(
        &opener,
        r#"
        // 测试夹具:fail-closed 之后,脚本必须声明它用的能力(否则被拒)
        helix.plugin("test-fixture", { deps: [], permissions: { process: true, fs_read: true, fs_write: true } });


        helix.register_command("fb-open", () => {
            helix.open_terminal({ cmd: "cat", side: "right", size: 40 });
        });
        "#,
    )?;

    let mut cfg = helpers::test_config();
    cfg.editor.focus_indicator = focus_indicator;
    let mut app = AppBuilder::new()
        .with_config(cfg)
        .with_file(file, None)
        .build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>:fb-open<ret>", opener.display()),
    )
    .await?;

    let term_type = std::any::type_name::<helix_term::ui::native_terminal::NativeTerminal>();
    for _ in 0..20 {
        if app.compositor.has_component(term_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(app.compositor.has_component(term_type), "终端应就位");
    for _ in 0..20 {
        if terminal_leaf_id(&mut app).is_some() && app.compositor.layout_tree().active() != 0 {
            break;
        }
        pump(&mut app, "").await?;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let _ = render_app_buf(&mut app);
    Ok((app, dir))
}

/// `focus-indicator = "frame"`：相邻叶子共享 1 格边框槽，只有聚焦叶子画边框；
/// 焦点切换不改变叶子几何与终端网格尺寸。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_focus_border() -> anyhow::Result<()> {
    let (mut app, _dir) =
        open_focus_indicator_fixture(helix_view::editor::FocusIndicator::Frame).await?;
    let term_leaf = terminal_leaf_id(&mut app).expect("终端叶子存在");
    assert_eq!(
        app.compositor.layout_tree().active(),
        term_leaf,
        "焦点在终端"
    );

    let editor_rect = app
        .compositor
        .layout_tree()
        .leaf_rect(0)
        .expect("编辑器有几何");
    let term_rect = app
        .compositor
        .layout_tree()
        .leaf_rect(term_leaf)
        .expect("终端有几何");
    let editor_content = app
        .compositor
        .layout_tree()
        .leaf_content_rects
        .get(&0)
        .copied()
        .expect("编辑器内容矩形");
    let term_content = app
        .compositor
        .layout_tree()
        .leaf_content_rects
        .get(&term_leaf)
        .copied()
        .expect("终端内容矩形");
    assert_eq!(
        editor_content,
        helix_view::graphics::Rect::new(
            editor_rect.x + 1,
            editor_rect.y + 1,
            editor_rect.width - 1,
            editor_rect.height - 2
        ),
        "frame 模式：左叶子右边不留槽（与右叶子共享）"
    );
    assert_eq!(
        term_content,
        helix_view::graphics::Rect::new(
            term_rect.x + 1,
            term_rect.y + 1,
            term_rect.width - 2,
            term_rect.height - 2
        ),
        "frame 模式：贴窗口右边的终端右侧留槽"
    );
    assert_eq!(
        term_content.x,
        editor_content.x + editor_content.width + 1,
        "相邻 pane 内容之间应只有 1 格共享边框槽"
    );

    let buf = render_app_buf(&mut app);
    assert_eq!(
        symbol_at(&buf, term_rect.x, term_rect.y),
        "┌",
        "聚焦终端应画边框"
    );
    assert_ne!(
        symbol_at(&buf, editor_rect.x, editor_rect.y),
        "┌",
        "失焦编辑器边框槽应留空"
    );
    let grid_before = terminal_grid_size(&mut app).expect("终端网格尺寸");

    pump(&mut app, "<C-w>h").await?;
    assert_eq!(app.compositor.layout_tree().active(), 0, "C-w h 回编辑器");

    let buf = render_app_buf(&mut app);
    let grid_after = terminal_grid_size(&mut app).expect("终端网格尺寸");
    assert_eq!(
        symbol_at(&buf, editor_rect.x, editor_rect.y),
        "┌",
        "焦点回编辑器：边框移到编辑器"
    );
    assert_eq!(
        symbol_at(&buf, term_rect.x, term_rect.y),
        "┐",
        "共享边框槽应显示编辑器右边框"
    );
    assert_eq!(grid_after, grid_before, "焦点切换不应改变终端网格尺寸");
    assert_eq!(
        app.compositor
            .layout_tree()
            .leaf_content_rects
            .get(&term_leaf)
            .copied(),
        Some(term_content),
        "焦点切换不应改变终端内容矩形"
    );
    assert_eq!(
        app.compositor
            .layout_tree()
            .leaf_content_rects
            .get(&0)
            .copied(),
        Some(editor_content),
        "焦点切换不应改变编辑器内容矩形"
    );
    Ok(())
}

/// `focus-indicator = "compact"`：外边缘无框，只在相邻 pane 分割处画共享分隔线；
/// 焦点切换不改变叶子几何与终端网格尺寸。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_focus_indicator_compact() -> anyhow::Result<()> {
    let (mut app, _dir) =
        open_focus_indicator_fixture(helix_view::editor::FocusIndicator::Compact).await?;
    let term_leaf = terminal_leaf_id(&mut app).expect("终端叶子存在");
    assert_eq!(
        app.compositor.layout_tree().active(),
        term_leaf,
        "焦点在终端"
    );

    let editor_rect = app
        .compositor
        .layout_tree()
        .leaf_rect(0)
        .expect("编辑器有几何");
    let term_rect = app
        .compositor
        .layout_tree()
        .leaf_rect(term_leaf)
        .expect("终端有几何");
    let editor_content = app
        .compositor
        .layout_tree()
        .leaf_content_rects
        .get(&0)
        .copied()
        .expect("编辑器内容矩形");
    let term_content = app
        .compositor
        .layout_tree()
        .leaf_content_rects
        .get(&term_leaf)
        .copied()
        .expect("终端内容矩形");
    assert_eq!(editor_content, editor_rect, "compact：贴边编辑器叶子占满");
    assert_eq!(
        term_content,
        helix_view::graphics::Rect::new(
            term_rect.x + 1,
            term_rect.y,
            term_rect.width - 1,
            term_rect.height
        ),
        "compact：右侧叶子仅左侧留 1 格共享分隔槽"
    );
    assert_eq!(
        term_content.x,
        editor_content.x + editor_content.width + 1,
        "相邻 pane 内容之间应只有 1 格共享分隔线"
    );

    let buf = render_app_buf(&mut app);
    assert!(
        !buf.content
            .iter()
            .any(|cell| matches!(cell.symbol.as_str(), "┌" | "┐" | "└" | "┘")),
        "compact 模式外边缘不画四角边框"
    );
    assert_eq!(
        symbol_at(&buf, term_rect.x, term_rect.y + 1),
        "│",
        "相邻 pane 之间应有共享竖向分隔线"
    );
    let grid_before = terminal_grid_size(&mut app).expect("终端网格尺寸");

    pump(&mut app, "<C-w>h").await?;
    assert_eq!(app.compositor.layout_tree().active(), 0, "C-w h 回编辑器");
    let buf = render_app_buf(&mut app);
    let grid_after = terminal_grid_size(&mut app).expect("终端网格尺寸");
    assert_eq!(grid_after, grid_before, "焦点切换不应改变终端网格尺寸");
    assert_eq!(
        symbol_at(&buf, term_rect.x, term_rect.y + 1),
        "│",
        "焦点切换后共享分隔线仍在原列"
    );
    assert_eq!(
        app.compositor
            .layout_tree()
            .leaf_content_rects
            .get(&term_leaf)
            .copied(),
        Some(term_content),
        "焦点切换后终端几何不变"
    );
    assert_eq!(
        app.compositor
            .layout_tree()
            .leaf_content_rects
            .get(&0)
            .copied(),
        Some(editor_content),
        "焦点切换后编辑器几何不变"
    );
    Ok(())
}

/// `focus-indicator = "none"`：不画叶子边框、叶子占满区域，靠光标定位焦点；
/// 状态栏不再显示聚焦标签，焦点切换不改变叶子几何与终端网格尺寸。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_focus_indicator_none() -> anyhow::Result<()> {
    let (mut app, _dir) =
        open_focus_indicator_fixture(helix_view::editor::FocusIndicator::None).await?;
    let term_leaf = terminal_leaf_id(&mut app).expect("终端叶子存在");
    assert_eq!(
        app.compositor.layout_tree().active(),
        term_leaf,
        "焦点在终端"
    );

    let editor_rect = app
        .compositor
        .layout_tree()
        .leaf_rect(0)
        .expect("编辑器有几何");
    let term_rect = app
        .compositor
        .layout_tree()
        .leaf_rect(term_leaf)
        .expect("终端有几何");
    let status_row = |buf: &tui::buffer::Buffer| -> String {
        (0..120).map(|x| symbol_at(buf, x, 29)).collect::<String>()
    };

    let buf = render_app_buf(&mut app);
    assert_eq!(
        app.compositor
            .layout_tree()
            .leaf_content_rects
            .get(&0)
            .copied(),
        Some(editor_rect),
        "none 模式：编辑器叶子不内缩"
    );
    assert_eq!(
        app.compositor
            .layout_tree()
            .leaf_content_rects
            .get(&term_leaf)
            .copied(),
        Some(term_rect),
        "none 模式：终端叶子不内缩"
    );
    assert_ne!(
        symbol_at(&buf, term_rect.x, term_rect.y),
        "┌",
        "none 模式不画边框"
    );
    assert!(
        !status_row(&buf).contains("[focus"),
        "none 模式状态栏不显示聚焦标签：{:?}",
        status_row(&buf)
    );
    let grid_before = terminal_grid_size(&mut app).expect("终端网格尺寸");

    pump(&mut app, "<C-w>h").await?;
    assert_eq!(app.compositor.layout_tree().active(), 0, "C-w h 回编辑器");
    let buf = render_app_buf(&mut app);
    let grid_after = terminal_grid_size(&mut app).expect("终端网格尺寸");
    assert_eq!(grid_after, grid_before, "焦点切换不应改变终端网格尺寸");
    assert_eq!(
        app.compositor
            .layout_tree()
            .leaf_content_rects
            .get(&term_leaf)
            .copied(),
        Some(term_rect),
        "焦点切换后终端几何不变"
    );
    assert_eq!(
        app.compositor
            .layout_tree()
            .leaf_content_rects
            .get(&0)
            .copied(),
        Some(editor_rect),
        "焦点切换后编辑器几何不变"
    );
    assert!(
        !status_row(&buf).contains("[focus"),
        "焦点切换后状态栏仍不显示聚焦标签：{:?}",
        status_row(&buf)
    );
    Ok(())
}

/// 回归：filetree 面板热重载后残留（render_popup not open → 显示 error、无法关闭）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_filetree_reload_no_zombie() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("z.txt");
    std::fs::write(&file, "x\n")?;
    let filetree_plugin = repo_plugin("filetree/plugin.js").display().to_string();
    let layout_plugin = repo_plugin("layout/plugin.js").display().to_string();
    if !std::path::Path::new(&filetree_plugin).exists()
        || !std::path::Path::new(&layout_plugin).exists()
    {
        return Ok(());
    }

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(
        ":plugin-load {}<ret>:filetree<ret>",
        filetree_plugin
    ))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let panel_type = std::any::type_name::<helix_term::ui::PluginPanel>();
    for _ in 0..20 {
        if app.compositor.has_component(panel_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        app.compositor.has_component(panel_type),
        "filetree 面板应就位"
    );

    // 渲染检查：无 error 文本
    {
        let area = helix_view::graphics::Rect::new(0, 0, 120, 30);
        let mut buf = tui::buffer::Buffer::empty(area);
        let mut jobs = helix_term::job::Jobs::new();
        let mut cx = helix_term::compositor::Context {
            editor: &mut app.session.editor,
            scroll: None,
            jobs: &mut jobs,
            js: None,
        };
        app.compositor.render(area, &mut buf, &mut cx);
        let all: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
        assert!(
            !all.contains("plugin panel error"),
            "reload 前面板渲染不应报错: {all:?}"
        );
    }

    // 热重载
    for key_event in parse_macro(":plugin-reload<ret>")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    for _ in 0..20 {
        if !app.compositor.has_component(panel_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !app.compositor.has_component(panel_type),
        "热重载后不应残留无法关闭的面板"
    );

    Ok(())
}

/// 僵尸面板自愈：JS 注册表丢失（模拟 reload 状态丢失）后，按键触发自动移除面板，
/// 不再"渲染报错 + 无法关闭"。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_panel_zombie_selfheal() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("zh.txt");
    std::fs::write(&file, "x\n")?;
    let filetree_plugin = repo_plugin("filetree/plugin.js").display().to_string();
    if !std::path::Path::new(&filetree_plugin).exists() {
        return Ok(());
    }

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(
        ":plugin-load {}<ret>:filetree<ret>",
        filetree_plugin
    ))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let panel_type = std::any::type_name::<helix_term::ui::PluginPanel>();
    for _ in 0..20 {
        if app.compositor.has_component(panel_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        app.compositor.has_component(panel_type),
        "filetree 面板应就位"
    );

    // 模拟 JS 注册表丢失（面板 id=1 的 render/onKey 被清）
    if let Some(host) = app.session.js_host.as_deref() {
        let _ = helix_term::helix_js::close_popup_in(host.state(), 1);
    }

    // 按任意键：onKey 报 not open → 面板自动移除（自愈）
    for key_event in parse_macro("j")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    for _ in 0..20 {
        if !app.compositor.has_component(panel_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !app.compositor.has_component(panel_type),
        "僵尸面板按键后应自动移除（自愈）"
    );

    Ok(())
}

/// 多面板热重载：全部关闭（不只 last_panel_id），不留僵尸。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_multi_panel_reload_all_closed() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("mp.txt");
    std::fs::write(&file, "x\n")?;
    let filetree_plugin = repo_plugin("filetree/plugin.js").display().to_string();
    if !std::path::Path::new(&filetree_plugin).exists() {
        return Ok(());
    }
    let two = dir.path().join("two.js");
    std::fs::write(
        &two,
        r#"
        helix.register_command("two-open", () => {
            __helix_open_surface("panel", { side: "right", size: 20, render: () => helix.el("text", "two"), onKey: () => "ignore" });
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(
        ":plugin-load {}<ret>:plugin-load {}<ret>:filetree<ret>:two-open<ret>",
        filetree_plugin,
        two.display()
    ))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let panel_type = std::any::type_name::<helix_term::ui::PluginPanel>();
    for _ in 0..20 {
        if app.compositor.count_type(panel_type) >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(app.compositor.count_type(panel_type) >= 2, "两个面板应就位");

    // 热重载：两个面板都应关闭
    for key_event in parse_macro(":plugin-reload<ret>")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    for _ in 0..20 {
        if app.compositor.count_type(panel_type) == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        app.compositor.count_type(panel_type),
        0,
        "热重载后所有面板应关闭"
    );

    Ok(())
}

/// 全局状态栏：有 split（editor|term）时，屏幕底部 1 行仍显示状态栏（不只在编辑器底部）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_global() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("sg.txt");
    std::fs::write(&file, "abc\n")?;
    let opener = dir.path().join("sg_open.js");
    std::fs::write(
        &opener,
        r#"
        // 测试夹具:fail-closed 之后,脚本必须声明它用的能力(否则被拒)
        helix.plugin("test-fixture", { deps: [], permissions: { process: true, fs_read: true, fs_write: true } });


        helix.register_command("sg-open", () => {
            helix.open_terminal({ cmd: "cat", side: "right", size: 40 });
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(
        ":plugin-load {}<ret>:sg-open<ret>",
        opener.display()
    ))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let term_type = std::any::type_name::<helix_term::ui::native_terminal::NativeTerminal>();
    for _ in 0..20 {
        if app.compositor.has_component(term_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(app.compositor.has_component(term_type), "终端应就位");

    // 渲染：底部 1 行（全局状态栏）应有内容，且是屏幕全宽（覆盖终端区域）
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);
    let mut buf = tui::buffer::Buffer::empty(area);
    let mut jobs = helix_term::job::Jobs::new();
    let mut cx = helix_term::compositor::Context {
        editor: &mut app.session.editor,
        scroll: None,
        jobs: &mut jobs,
        js: None,
    };
    app.compositor.render(area, &mut buf, &mut cx);
    // 底部行非空白
    let bottom: String = (0..120)
        .map(|x| buf[(x, 29)].symbol.as_str().to_string())
        .collect();
    assert!(
        bottom.chars().any(|c| !c.is_whitespace()),
        "全局状态栏应显示在屏幕底部，实际: {bottom:?}"
    );
    // 终端区域下方（x=90..120, y=29）也应有状态栏内容——证明全局覆盖（不只编辑器底部）
    let over_term: String = (90..120)
        .map(|x| buf[(x, 29)].symbol.as_str().to_string())
        .collect();
    assert!(
        over_term.chars().any(|c| !c.is_whitespace()),
        "状态栏应覆盖到终端区域下方（全局），实际: {over_term:?}"
    );

    Ok(())
}
