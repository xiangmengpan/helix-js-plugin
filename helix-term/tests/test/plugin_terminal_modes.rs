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

    let term_type = std::any::type_name::<helix_term::ui::plugin_terminal::PluginTerminal>();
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

    let term_type = std::any::type_name::<helix_term::ui::plugin_terminal::PluginTerminal>();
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
    let term_type = std::any::type_name::<helix_term::ui::plugin_terminal::PluginTerminal>();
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

/// 活动叶子高亮边框：焦点在终端时边框在右半区，C-p h 回编辑器后边框移到左半区。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_focus_border() -> anyhow::Result<()> {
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

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(
        ":plugin-load {}<ret>:fb-open<ret>",
        opener.display()
    ))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let term_type = std::any::type_name::<helix_term::ui::plugin_terminal::PluginTerminal>();
    for _ in 0..20 {
        if app.compositor.has_component(term_type) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(app.compositor.has_component(term_type), "终端应就位");

    // 渲染并断言边框：扫描 ┌ 的列位置（焦点在终端 → 右半区；编辑器 → 左半区）
    let border_col = |app: &mut Application| -> Option<usize> {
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
        buf.content
            .iter()
            .position(|c| c.symbol.as_str() == "┌")
            .map(|i| i % 120)
    };
    let col = border_col(&mut app).expect("应有 ┌ 边框");
    assert!(col > 60, "焦点在终端：边框在右半区（col {col}）");

    // Normal 下 C-w h → 边框移到编辑器
    let cw = |c: char| {
        Event::Key(KeyEvent::from(helix_view::input::KeyEvent {
            code: helix_view::input::KeyCode::Char(c),
            modifiers: helix_view::input::KeyModifiers::CONTROL,
        }))
    };
    tx.send(Ok(cw('w')))?;
    tx.send(Ok(Event::Key(KeyEvent::from(
        helix_view::input::KeyEvent {
            code: helix_view::input::KeyCode::Char('h'),
            modifiers: helix_view::input::KeyModifiers::NONE,
        },
    ))))?;
    app.event_loop_until_idle(&mut rx_stream).await;
    let col = border_col(&mut app).expect("应有 ┌ 边框");
    assert!(col < 60, "焦点回编辑器：边框在左半区（col {col}）");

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

    let term_type = std::any::type_name::<helix_term::ui::plugin_terminal::PluginTerminal>();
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
