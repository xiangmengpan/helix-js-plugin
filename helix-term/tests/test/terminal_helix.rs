use std::time::Duration;

use helix_term::application::Application;
use helix_term::compositor::PaneMode;
use helix_view::document::Mode;

use super::*;

fn term_type() -> &'static str {
    std::any::type_name::<helix_term::ui::plugin_terminal::PluginTerminal>()
}

async fn wait_for_terminal(app: &mut Application, present: bool) -> anyhow::Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if app.compositor.has_component(term_type()) == present {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    anyhow::bail!(
        "等待终端 {} 超时（present={}）",
        if present { "出现" } else { "销毁" },
        present
    )
}

async fn open_term(app: &mut Application) -> anyhow::Result<()> {
    pump(app, ":term cat<ret>").await?;
    wait_for_terminal(app, true).await?;
    // job 通道落地后焦点在终端，模式默认 Normal
    for _ in 0..100 {
        if app.compositor.layout_tree().active() != 0 {
            break;
        }
        pump(app, "").await?;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_ne!(app.compositor.layout_tree().active(), 0, "终端应获得焦点");
    assert_eq!(
        app.session.editor.mode(),
        Mode::Normal,
        "打开终端默认 Normal 模式"
    );
    Ok(())
}

/// `:term` 无需 terminal 插件即可打开核心终端叶子，默认 Normal 模式。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_opens_in_normal_without_plugin() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    open_term(&mut app).await?;
    assert_eq!(app.compositor.count_type(term_type()), 1);
    assert_eq!(app.compositor.pane_mode(), PaneMode::Normal);
    let _ = app.close().await;
    Ok(())
}

/// Insert 按键直通 pty，Esc 回 Normal 且不关闭；Normal 下 `i` 回 Insert。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_insert_normal_and_escape() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("b.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    open_term(&mut app).await?;

    pump(&mut app, "i").await?;
    assert_eq!(app.session.editor.mode(), Mode::Insert, "i 进入 Insert");
    pump(&mut app, "hello-term").await?;

    // 等 cat 回显进入终端网格（真实 pty 回环）
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut seen = false;
    while std::time::Instant::now() < deadline {
        pump(&mut app, "").await?;
        let rows = render_rows(&mut app, area);
        if rows.join("\n").contains("hello-term") {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(seen, "Insert 模式按键应直通 pty 并由 cat 回显");

    pump(&mut app, "<esc>").await?;
    assert_eq!(app.session.editor.mode(), Mode::Normal, "Esc 回 Normal");
    assert_eq!(app.compositor.count_type(term_type()), 1, "Esc 不关闭终端");

    // Normal 下 q 被消费但不关闭
    pump(&mut app, "q").await?;
    assert_eq!(app.compositor.count_type(term_type()), 1);

    // 核心只读命令 :term-yank 把当前可视文本写入寄存器
    pump(&mut app, ":term-yank<ret>").await?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut yanked = false;
    while std::time::Instant::now() < deadline {
        let reg = app
            .session
            .editor
            .registers
            .first('"', &app.session.editor)
            .map(|c| c.to_string());
        if reg.as_deref().is_some_and(|s| s.contains("hello-term")) {
            yanked = true;
            break;
        }
        pump(&mut app, "").await?;
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(yanked, ":term-yank 应复制终端可视区文本");

    pump(&mut app, "i").await?;
    assert_eq!(
        app.session.editor.mode(),
        Mode::Insert,
        "Normal 下 i 回 Insert"
    );
    let _ = app.close().await;
    Ok(())
}

/// Normal 下 Helix 全局语义：C-w 进入 Pane 模式，`:` 打开命令提示符。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_normal_keeps_helix_global_keys() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("c.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    open_term(&mut app).await?;

    // `:` 交回 Helix 打开命令提示符
    pump(&mut app, ":").await?;
    assert!(
        app.compositor
            .has_component(std::any::type_name::<helix_term::ui::prompt::Prompt>()),
        "Normal 下 : 应打开命令提示符"
    );
    pump(&mut app, "<esc>").await?;

    // Normal 下 C-w 进入 Pane 模式
    pump(&mut app, "<C-w>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Pane);
    pump(&mut app, "<esc>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Normal);

    // Insert 下 C-w 不再进入 Pane 模式，而是作为字节直通 pty
    pump(&mut app, "i").await?;
    pump(&mut app, "<C-w>").await?;
    assert_eq!(app.compositor.pane_mode(), PaneMode::Normal);
    assert_eq!(app.session.editor.mode(), Mode::Insert);
    let _ = app.close().await;
    Ok(())
}

/// 隐藏复用 pane 语义（保留组件/pty），销毁走 `:content-close`。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_hide_and_close_use_pane_semantics() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("d.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    open_term(&mut app).await?;

    pump(&mut app, ":content-hide<ret>").await?;
    for _ in 0..100 {
        if app.compositor.layout_tree().active() == 0 {
            break;
        }
        pump(&mut app, "").await?;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        app.compositor.layout_tree().active(),
        0,
        "隐藏后焦点回编辑器"
    );
    assert_eq!(
        app.compositor.count_type(term_type()),
        1,
        "content-hide 保留终端组件与 pty"
    );

    let _ = app.close().await;
    Ok(())
}

/// `:content-close` 销毁终端叶子并回收 pty。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_content_close_destroys() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("d2.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    open_term(&mut app).await?;
    pump(&mut app, ":content-close<ret>").await?;
    wait_for_terminal(&mut app, false).await?;
    assert_eq!(
        app.compositor.count_type(term_type()),
        0,
        "content-close 销毁终端并回收 pty"
    );
    let _ = app.close().await;
    Ok(())
}

/// 旧终端显示模式 API / 事件已消失（JS 面不再暴露）。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_removed_api_surface() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("e.txt");
    std::fs::write(&file, "x\n")?;
    let probe = dir.path().join("probe.js");
    std::fs::write(
        &probe,
        r#"
        helix.plugin("term-probe", { deps: [], permissions: { process: true } });
        helix.register_command("term-probe", () => {
          helix.echo(JSON.stringify({
            set_mode: typeof helix.set_terminal_mode,
            state: typeof helix.term_state,
          }));
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>:term-probe<ret>", probe.display()),
    )
    .await?;
    let status = status_text(&app);
    assert!(
        status.contains("\"set_mode\":\"undefined\"") && status.contains("\"state\":\"undefined\""),
        "旧终端 API 应不再暴露: {status:?}"
    );
    let _ = app.close().await;
    Ok(())
}

/// Normal 模式经 Helix normal keymap 解析：用户/插件映射到终端命令会生效。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_normal_keymap_override() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("f.txt");
    std::fs::write(&file, "x\n")?;
    let keymap_plugin = dir.path().join("term_keymap.js");
    std::fs::write(
        &keymap_plugin,
        r#"
        helix.plugin("term-keymap", { deps: [], permissions: { process: true } });
        helix.map("normal", "K", "term-yank");
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", keymap_plugin.display()),
    )
    .await?;
    open_term(&mut app).await?;

    pump(&mut app, "i").await?;
    pump(&mut app, "mapped-yank").await?;
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut seen = false;
    while std::time::Instant::now() < deadline {
        pump(&mut app, "").await?;
        if render_rows(&mut app, area)
            .join("\n")
            .contains("mapped-yank")
        {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(seen, "终端应回显 mapped-yank");
    pump(&mut app, "<esc>").await?;
    assert_eq!(app.session.editor.mode(), Mode::Normal);

    // 用户 keymap 覆盖：K → term-yank
    pump(&mut app, "K").await?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut yanked = false;
    while std::time::Instant::now() < deadline {
        let reg = app
            .session
            .editor
            .registers
            .first('"', &app.session.editor)
            .map(|c| c.to_string());
        if reg.as_deref().is_some_and(|s| s.contains("mapped-yank")) {
            yanked = true;
            break;
        }
        pump(&mut app, "").await?;
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(yanked, "Normal 模式下用户映射 K -> term-yank 应生效");
    let _ = app.close().await;
    Ok(())
}

/// Normal `v` 打开键盘选区，`gg`/`h` 扩展，`y` 复制选区文本。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_keyboard_selection_yanks_region() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("g.txt");
    std::fs::write(&file, "x\n")?;
    let plugin = dir.path().join("term_sel.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("term-sel", { deps: [], permissions: { process: true } });
        helix.register_command("sel-open", () => {
            globalThis.__sel_tid = helix.open_terminal({ cmd: "cat", side: "bottom", size: 10 });
        });
        helix.register_command("sel-feed", () => {
            helix.term_feed(globalThis.__sel_tid, "alpha\r\nbeta");
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>:sel-open<ret>", plugin.display()),
    )
    .await?;
    wait_for_terminal(&mut app, true).await?;
    pump(&mut app, ":sel-feed<ret>").await?;
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut fed = false;
    while std::time::Instant::now() < deadline {
        pump(&mut app, "").await?;
        let text = render_rows(&mut app, area).join("\n");
        if text.contains("alpha") && text.contains("beta") {
            fed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(fed, "term_feed 内容应渲染到终端");

    // 光标在 beta 末尾：v 起锚 → gg 到顶行 → h×4 到列 0 → y 复制 alpha\nbeta
    pump(&mut app, "v").await?;
    pump(&mut app, "gg").await?;
    pump(&mut app, "hhhh").await?;
    pump(&mut app, "y").await?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut copied = None;
    while std::time::Instant::now() < deadline {
        let reg = app
            .session
            .editor
            .registers
            .first('"', &app.session.editor)
            .map(|c| c.to_string());
        if reg.as_deref().is_some_and(|s| s.contains("alpha")) {
            copied = reg;
            break;
        }
        pump(&mut app, "").await?;
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let copied = copied.expect("键盘选区 y 应复制到寄存器");
    assert!(
        copied.contains("alpha") && copied.contains("beta"),
        "选区内容应覆盖 alpha/beta: {copied:?}"
    );
    let _ = app.close().await;
    Ok(())
}

async fn wait_until(
    app: &mut Application,
    what: &str,
    mut cond: impl FnMut(&mut Application) -> bool,
) -> anyhow::Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if cond(&mut *app) {
            return Ok(());
        }
        pump(app, "").await?;
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    anyhow::bail!("等待 {what} 超时")
}

/// `:terminals` 列出终端元数据；Delete / C-x 关闭并销毁终端叶子与 pty。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_picker_lists_and_delete_ctrl_x_close() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("tp-list.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);

    open_term(&mut app).await?;
    pump(&mut app, ":terminals<ret>").await?;
    let screen = render_rows(&mut app, area).join("\n");
    assert!(
        screen.contains("state") && screen.contains("owner") && screen.contains("where"),
        "选择器应显示元数据列: {screen}"
    );
    assert!(screen.contains("cat"), "选择器应显示终端命令: {screen}");
    assert!(screen.contains("running"), "选择器应显示运行状态: {screen}");
    assert!(screen.contains("pane"), "选择器应显示终端位置: {screen}");

    pump(&mut app, "<del>").await?;
    wait_until(&mut app, "Delete 关闭终端", |app| {
        app.compositor.count_type(term_type()) == 0
            && app
                .compositor
                .layout_tree()
                .find_leaf_id::<helix_term::ui::plugin_terminal::PluginTerminal>(|_| true)
                .is_none()
    })
    .await?;

    // 再开一个终端，用 C-x 关闭
    open_term(&mut app).await?;
    pump(&mut app, ":terminals<ret>").await?;
    pump(&mut app, "<C-x>").await?;
    wait_until(&mut app, "C-x 关闭终端", |app| {
        app.compositor.count_type(term_type()) == 0
    })
    .await?;

    // 没有终端时给出状态提示
    pump(&mut app, ":terminals<ret>").await?;
    wait_until(&mut app, "空列表提示", |app| {
        status_text(app).contains("没有打开的终端")
    })
    .await?;

    let _ = app.close().await;
    Ok(())
}

/// 两个终端时，选择器选中项（Down + Enter）聚焦对应终端叶子。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_picker_focuses_selected_terminal() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("tp-focus.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    open_term(&mut app).await?;
    let first_leaf = app.compositor.layout_tree().active();
    pump(&mut app, ":term cat<ret>").await?;
    wait_until(&mut app, "第二个终端创建", |app| {
        app.compositor.count_type(term_type()) == 2
            && app.compositor.layout_tree().active() != first_leaf
    })
    .await?;
    let second_leaf = app.compositor.layout_tree().active();
    assert_ne!(first_leaf, second_leaf);

    // 活动终端排第一，Down 选中 view_id 较小的第一个终端
    pump(&mut app, ":terminals<ret>").await?;
    pump(&mut app, "<down><ret>").await?;
    wait_until(&mut app, "聚焦第一个终端", |app| {
        app.compositor.layout_tree().active() == first_leaf
    })
    .await?;
    let _ = app.close().await;
    Ok(())
}

/// 退出码写入终端元数据后，选择器显示 `exited N`。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_picker_shows_exited_status() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("tp-exit.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    open_term(&mut app).await?;
    let pty_id = app
        .compositor
        .find::<helix_term::ui::plugin_terminal::PluginTerminal>()
        .expect("terminal component")
        .pty_id();
    app.compositor.layout_tree().mark_terminal_exited(pty_id, 7);

    pump(&mut app, ":terminals<ret>").await?;
    let screen = render_rows(&mut app, helix_view::graphics::Rect::new(0, 0, 120, 30)).join("\n");
    assert!(
        screen.contains("exited 7"),
        "选择器应显示退出状态: {screen}"
    );
    let _ = app.close().await;
    Ok(())
}

/// 面板内嵌终端出现在选择器，Enter 切回显示并聚焦面板叶子。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_picker_lists_and_focuses_embedded_panel_terminal() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("tp-embed.txt");
    std::fs::write(&file, "x\n")?;
    let plugin = dir.path().join("tp_embed.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("tp-embed", { deps: [], permissions: { process: true } });
        helix.register_command("tp-embed-open", () => {
            const panel = helix.open_panel({
                side: "bottom", size: 8, focusable: true,
                render: () => ["PANEL-JS"],
                onKey: () => "ignore",
            });
            const term = helix.open_terminal({
                cmd: "cat", side: "bottom", size: 8, embed: panel,
            });
            helix.term_feed(term, "term-embed-text\r\n");
            helix.term_show(term, false);
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>:tp-embed-open<ret>", plugin.display()),
    )
    .await?;
    let panel_type = std::any::type_name::<helix_term::ui::plugin_panel::PluginPanel>();
    wait_until(&mut app, "面板创建", |app| {
        app.compositor.has_component(panel_type)
    })
    .await?;
    let panel_leaf = app
        .compositor
        .layout_tree()
        .find_leaf_id::<helix_term::ui::plugin_panel::PluginPanel>(|_| true)
        .expect("panel leaf");
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);
    let before = render_rows(&mut app, area).join("\n");
    assert!(
        before.contains("PANEL-JS"),
        "隐藏嵌入终端后应显示面板 JS 内容: {before}"
    );
    assert!(
        !before.contains("term-embed-text"),
        "隐藏嵌入终端不应显示终端内容: {before}"
    );

    app.compositor.focus_leaf(0, None);
    pump(&mut app, ":terminals<ret>").await?;
    let picker_screen = render_rows(&mut app, area).join("\n");
    assert!(
        picker_screen.contains("cat")
            && picker_screen.contains("panel")
            && picker_screen.contains("running"),
        "选择器应列出面板内嵌终端: {picker_screen}"
    );

    pump(&mut app, "<ret>").await?;
    wait_until(&mut app, "聚焦面板叶子", |app| {
        app.compositor.layout_tree().active() == panel_leaf
    })
    .await?;
    let after = render_rows(&mut app, area).join("\n");
    assert!(
        after.contains("term-embed-text"),
        "Enter 后嵌入终端应切回显示: {after}"
    );
    let _ = app.close().await;
    Ok(())
}
