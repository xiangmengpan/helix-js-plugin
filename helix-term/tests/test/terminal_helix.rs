use std::time::Duration;

use helix_term::application::Application;
use helix_term::compositor::PaneMode;
use helix_view::document::Mode;

use super::*;

fn term_type() -> &'static str {
    std::any::type_name::<helix_term::ui::plugin_terminal::PluginTerminal>()
}

#[cfg(unix)]
async fn pump_mouse_at(
    app: &mut Application,
    kind: termina::event::MouseEventKind,
    column: u16,
    row: u16,
) -> anyhow::Result<()> {
    let mouse = termina::event::MouseEvent {
        kind,
        column,
        row,
        modifiers: termina::event::Modifiers::NONE,
    };
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tx.send(Ok(termina::event::Event::Mouse(mouse)))?;
    app.event_loop_until_idle(&mut tokio_stream::wrappers::UnboundedReceiverStream::new(
        rx,
    ))
    .await;
    Ok(())
}

fn host_info(app: &mut Application) -> Option<(u64, Vec<u64>, Option<u64>)> {
    let tree = app.compositor.layout_tree();
    let leaf = tree.find_leaf_id::<helix_term::ui::TerminalHost>(|_| true)?;
    let host = tree
        .component(leaf)?
        .as_any()
        .downcast_ref::<helix_term::ui::TerminalHost>()?;
    Some((
        leaf,
        host.terminals()
            .iter()
            .map(|terminal| terminal.view_id())
            .collect(),
        host.active_view_id(),
    ))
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

async fn open_term_with(app: &mut Application, keys: &str) -> anyhow::Result<()> {
    pump(app, keys).await?;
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

async fn open_term(app: &mut Application) -> anyhow::Result<()> {
    open_term_with(app, ":term cat<ret>").await
}

#[cfg(unix)]
fn terminal_leaf_rect(app: &mut Application) -> helix_view::graphics::Rect {
    let area = app.compositor.area();
    render_rows(app, area);
    let tid = app
        .compositor
        .layout_tree()
        .find_leaf_id::<helix_term::ui::plugin_terminal::PluginTerminal>(|_| true)
        .expect("终端叶子存在");
    app.compositor
        .layout_tree()
        .leaf_rect(tid)
        .expect("终端有几何")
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

/// `:term --side right --size 30` 在右侧打开，宽度接近指定字符格数。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_term_side_right_size() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("term-right.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    open_term_with(&mut app, ":term --side right --size 30 cat<ret>").await?;
    let area = app.compositor.area();
    let rect = terminal_leaf_rect(&mut app);
    assert_eq!(
        rect.x + rect.width,
        area.x + area.width,
        "right 终端应贴在右边缘（area={area:?}, rect={rect:?}）"
    );
    assert!(
        (rect.width as i32 - 30).abs() <= 2,
        "right 终端宽度应接近 --size 30（area={area:?}, rect={rect:?}）"
    );
    let _ = app.close().await;
    Ok(())
}

/// `:term --side left --size 25` 在左侧打开，贴左边缘且宽度接近指定字符格数。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_term_side_left_size() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("term-left.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    open_term_with(&mut app, ":term --side left --size 25 cat<ret>").await?;
    let area = app.compositor.area();
    let rect = terminal_leaf_rect(&mut app);
    assert_eq!(
        rect.x, area.x,
        "left 终端应贴在左边缘（area={area:?}, rect={rect:?}）"
    );
    assert!(
        (rect.width as i32 - 25).abs() <= 2,
        "left 终端宽度应接近 --size 25（area={area:?}, rect={rect:?}）"
    );
    let _ = app.close().await;
    Ok(())
}

/// `:term --side bottom --size 8 --at root` 在整窗底边打开，横跨左右两个编辑叶子。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_term_at_root_spans_full_width() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("term-root.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, ":vsplit<ret>").await?;
    wait_until(&mut app, "vsplit 产生两个编辑叶子", |app| {
        app.compositor.layout_tree().leaf_ids().len() == 2
    })
    .await?;
    open_term_with(&mut app, ":term --side bottom --size 8 --at root cat<ret>").await?;

    let area = app.compositor.area();
    render_rows(&mut app, area);
    let (trect, min_x, max_x, max_bottom) = {
        let tree = app.compositor.layout_tree();
        let tid = tree
            .find_leaf_id::<helix_term::ui::plugin_terminal::PluginTerminal>(|_| true)
            .expect("终端叶子存在");
        let trect = tree.leaf_rect(tid).expect("终端有几何");
        let mut min_x = u16::MAX;
        let mut max_x = 0;
        let mut max_bottom = 0;
        for id in tree.leaf_ids() {
            let rect = tree.leaf_rect(id).expect("叶子有几何");
            min_x = min_x.min(rect.x);
            max_x = max_x.max(rect.x + rect.width);
            max_bottom = max_bottom.max(rect.y + rect.height);
        }
        (trect, min_x, max_x, max_bottom)
    };
    assert_eq!(
        (trect.x, trect.width),
        (min_x, max_x - min_x),
        "at:root 的终端必须横跨整个区域（area={area:?}, rect={trect:?}）"
    );
    assert_eq!(
        trect.y + trect.height,
        max_bottom,
        "at:root bottom 终端应贴整窗底边（area={area:?}, rect={trect:?}）"
    );
    let _ = app.close().await;
    Ok(())
}

/// 非法 `--side`/`--size`/`--at` 给出清晰错误状态，不创建终端叶子也不 panic。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_term_invalid_flags_error() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("term-invalid.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    let cases = [
        (":term --side middle cat<ret>", "--side"),
        (":term --size abc cat<ret>", "--size"),
        (":term --size 0 cat<ret>", "--size"),
        (":term --size 70000 cat<ret>", "--size"),
        (":term --at nope cat<ret>", "--at"),
    ];
    for (keys, needle) in cases {
        pump(&mut app, keys).await?;
        let (status, severity) = app
            .session
            .editor
            .get_status()
            .expect("非法参数应设置错误状态");
        assert_eq!(
            *severity,
            helix_core::diagnostic::Severity::Error,
            "{keys} 应产生 Error 状态: {status:?}"
        );
        assert!(
            status.contains(needle),
            "{keys} 的错误应提及 {needle}: {status:?}"
        );
        assert_eq!(
            app.compositor.count_type(term_type()),
            0,
            "{keys} 不应创建终端叶子"
        );
        assert_eq!(
            app.compositor.layout_tree().leaf_ids(),
            vec![0],
            "{keys} 不应改变布局"
        );
    }
    let _ = app.close().await;
    Ok(())
}

/// 第一个命令词之后的 `--side` 等按 shell 参数原样保留，不当作 `:term` 选项。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_helix_term_raw_args_after_command_not_parsed_as_flags() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("term-raw.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    open_term_with(&mut app, ":term sh -c 'echo --side right'<ret>").await?;

    let cmd = app
        .compositor
        .find::<helix_term::ui::plugin_terminal::PluginTerminal>()
        .expect("terminal component")
        .cmd()
        .to_string();
    assert_eq!(
        cmd, "sh -c 'echo --side right'",
        "命令首词之后的参数（含引号与 --side）应原样保留"
    );
    let area = app.compositor.area();
    let rect = terminal_leaf_rect(&mut app);
    assert_eq!(
        (rect.x, rect.width),
        (area.x, area.width),
        "命令后的 --side right 不应影响 :term 的 side，默认 bottom 应横跨整宽"
    );
    assert!(rect.y > area.y, "默认 bottom 终端应在编辑器下方");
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

/// 两个普通终端共享同一个 host pane；选择器选中项（Down + Enter）切换 host 活动终端，
/// 布局 leaf 数不变。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_picker_focuses_selected_terminal() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("tp-focus.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    open_term(&mut app).await?;
    let host_leaf = app.compositor.layout_tree().active();
    let leaves_before = app.compositor.layout_tree().leaf_ids().len();
    pump(&mut app, ":term cat<ret>").await?;
    wait_until(&mut app, "第二个终端挂进 host", |app| {
        host_info(app).is_some_and(|(leaf, ids, active)| {
            leaf == host_leaf && ids.len() == 2 && active == Some(ids[1])
        })
    })
    .await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids().len(),
        leaves_before,
        "同 pane 第二个终端不再新增分屏"
    );
    let (_, ids, _) = host_info(&mut app).expect("host pane");
    let first_id = ids[0];

    // 活动终端排第一，Down 选中 view_id 较小的第一个终端
    pump(&mut app, ":terminals<ret>").await?;
    pump(&mut app, "<down><ret>").await?;
    wait_until(&mut app, "切换 host 活动终端", |app| {
        host_info(app).is_some_and(|(leaf, ids, active)| {
            leaf == host_leaf && ids.len() == 2 && active == Some(first_id)
        })
    })
    .await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids().len(),
        leaves_before,
        "切换活动终端不改布局 leaf 数"
    );
    let _ = app.close().await;
    Ok(())
}

/// 同 pane host：两个终端共享一个叶子；渲染/输入路由到活动子终端，非活动终端继续
/// 接收 feed；选择器 Enter 切换、Delete/C-x 依次关闭子终端，关闭最后一个才移除 pane。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_host_shares_pane_switches_and_closes_children() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("host-shared.txt");
    std::fs::write(&file, "x\n")?;
    let plugin = dir.path().join("term_host.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("term-host", { deps: [], permissions: { process: true } });
        helix.register_command("host-open", () => {
            const a = helix.open_terminal({ cmd: "cat", side: "bottom", size: 8 });
            const b = helix.open_terminal({ cmd: "cat", side: "bottom", size: 8 });
            globalThis.__host_a = a;
            globalThis.__host_b = b;
            helix.term_feed(a, "FIRST-HOST-ONE\r\n");
            helix.term_feed(b, "SECOND-HOST-TWO\r\n");
        });
        helix.register_command("host-feed-a", () => {
            helix.term_feed(globalThis.__host_a, "\x1b]0;LATE-TITLE\x1b\\FIRST-HOST-LATE\r\n");
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let area = helix_view::graphics::Rect::new(0, 0, 120, 30);

    pump(
        &mut app,
        &format!(":plugin-load {}<ret>:host-open<ret>", plugin.display()),
    )
    .await?;
    wait_until(&mut app, "两个终端挂进同一 host", |app| {
        host_info(app).is_some_and(|(_, ids, active)| ids.len() == 2 && active == Some(ids[1]))
    })
    .await?;
    let (host_leaf, ids, active) = host_info(&mut app).expect("host pane");
    let (first_id, second_id) = (ids[0], ids[1]);
    assert_eq!(active, Some(second_id), "新开的第二个终端应为 active");
    assert_eq!(
        app.compositor.layout_tree().leaf_ids().len(),
        2,
        "编辑器 + 一个共享终端 pane，不新增分屏"
    );
    assert!(
        app.compositor
            .layout_tree()
            .find_leaf_id::<helix_term::ui::PluginTerminal>(|_| true)
            .is_none(),
        "普通终端叶子已原地升级为 host"
    );

    wait_until(&mut app, "active 终端渲染第二段输出", |app| {
        render_rows(app, area)
            .join("\n")
            .contains("SECOND-HOST-TWO")
    })
    .await?;
    let screen = render_rows(&mut app, area).join("\n");
    assert!(
        !screen.contains("FIRST-HOST-ONE"),
        "非活动终端不应渲染: {screen}"
    );

    // 非活动终端继续接收 feed，当前画面仍是 active 终端；切回后看到更新后的屏幕。
    pump(&mut app, ":host-feed-a<ret>").await?;
    wait_until(&mut app, "非活动终端 feed 落地", |app| {
        app.compositor
            .with_terminal_mut(first_id, |terminal| terminal.title_text())
            == Some("LATE-TITLE".to_string())
    })
    .await?;
    let screen = render_rows(&mut app, area).join("\n");
    assert!(screen.contains("SECOND-HOST-TWO"));
    assert!(!screen.contains("FIRST-HOST-LATE"));

    pump(&mut app, ":terminals<ret>").await?;
    let picker_screen = render_rows(&mut app, area).join("\n");
    assert!(
        picker_screen.contains(&format!("#{first_id}"))
            && picker_screen.contains(&format!("#{second_id}")),
        "选择器应列出 host 内两个终端: {picker_screen}"
    );
    assert!(picker_screen.contains("pane"), "host 子终端位置标为 pane");
    // 活动终端排第一，Down 选中第一个终端。
    pump(&mut app, "<down><ret>").await?;
    wait_until(&mut app, "切换到第一个终端", |app| {
        host_info(app).is_some_and(|(leaf, ids, active)| {
            leaf == host_leaf && ids.len() == 2 && active == Some(first_id)
        })
    })
    .await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids().len(), 2);
    wait_until(
        &mut app,
        "切换后渲染第一个终端最新屏幕",
        |app| {
            let screen = render_rows(app, area).join("\n");
            screen.contains("FIRST-HOST-ONE") && screen.contains("FIRST-HOST-LATE")
        },
    )
    .await?;
    assert!(
        !render_rows(&mut app, area)
            .join("\n")
            .contains("SECOND-HOST-TWO"),
        "切换后不再渲染第二个终端"
    );

    // Delete 关闭当前选中的第一个子终端：host 保留，active 切到邻居。
    pump(&mut app, ":terminals<ret>").await?;
    pump(&mut app, "<del>").await?;
    wait_until(&mut app, "删除第一个子终端", |app| {
        host_info(app).is_some_and(|(leaf, ids, active)| {
            leaf == host_leaf && ids == vec![second_id] && active == Some(second_id)
        })
    })
    .await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids().len(), 2);
    wait_until(&mut app, "删除后显示邻居终端", |app| {
        render_rows(app, area)
            .join("\n")
            .contains("SECOND-HOST-TWO")
    })
    .await?;

    // C-x 关闭最后一个子终端：整个 host pane 移除，只剩主编辑器。
    pump(&mut app, ":terminals<ret>").await?;
    pump(&mut app, "<C-x>").await?;
    wait_until(
        &mut app,
        "关闭最后一个子终端移除 host pane",
        |app| host_info(app).is_none() && app.compositor.layout_tree().leaf_ids() == vec![0],
    )
    .await?;
    assert!(app
        .compositor
        .with_terminal_mut(second_id, |_| ())
        .is_none());
    let _ = app.close().await;
    Ok(())
}

/// host 的键盘输入、鼠标拖选、滚动与 `term_show(view_id, true)` 都路由到 active 子终端，
/// 非活动终端继续接收 feed，切回后可见。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminal_host_routes_input_mouse_and_scroll_to_active_child() -> anyhow::Result<()> {
    use termina::event::{MouseButton, MouseEventKind};

    let dir = tempfile::tempdir()?;
    let file = dir.path().join("host-route.txt");
    std::fs::write(&file, "x\n")?;
    let plugin = dir.path().join("term_host_route.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("term-host-route", { deps: [], permissions: { process: true } });
        helix.register_command("h-open", () => {
            const a = helix.open_terminal({ cmd: "cat", side: "bottom", size: 8 });
            const b = helix.open_terminal({ cmd: "cat", side: "bottom", size: 8 });
            globalThis.__ra = a;
            globalThis.__rb = b;
            helix.term_feed(a, "HOST-A-TEXT\r\n");
            helix.term_feed(b, "HOST-B-TEXT\r\n");
        });
        helix.register_command("h-feed-scroll-a", () => {
            let s = "\x1b]0;SCROLL-A\x1b\\";
            for (let i = 0; i < 40; i++) {
                s += "LINE-" + String(i).padStart(2, "0") + "\r\n";
            }
            helix.term_feed(globalThis.__ra, s);
        });
        helix.register_command("h-show-a", () => helix.term_show(globalThis.__ra, true));
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let area = app.compositor.area();

    pump(
        &mut app,
        &format!(":plugin-load {}<ret>:h-open<ret>", plugin.display()),
    )
    .await?;
    wait_until(&mut app, "host 两个终端就绪", |app| {
        host_info(app).is_some_and(|(_, ids, active)| ids.len() == 2 && active == Some(ids[1]))
    })
    .await?;
    let (host_leaf, ids, _) = host_info(&mut app).expect("host pane");
    let first_id = ids[0];
    wait_until(&mut app, "active 终端渲染 HOST-B", |app| {
        let screen = render_rows(app, area).join("\n");
        screen.contains("HOST-B-TEXT") && !screen.contains("HOST-A-TEXT")
    })
    .await?;

    // 键盘输入直通 active 终端（cat 回显）。
    pump(&mut app, "i").await?;
    assert_eq!(app.session.editor.mode(), Mode::Insert);
    pump(&mut app, "typed-b").await?;
    wait_until(&mut app, "active 终端回显输入", |app| {
        render_rows(app, area).join("\n").contains("typed-b")
    })
    .await?;
    pump(&mut app, "<esc>").await?;
    assert_eq!(app.session.editor.mode(), Mode::Normal);

    // 鼠标拖选选择 active 终端里的文本。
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
    let cells: Vec<&str> = buf.content.iter().map(|c| c.symbol.as_str()).collect();
    let idx = cells
        .windows(6)
        .position(|w| w == ["H", "O", "S", "T", "-", "B"])
        .expect("渲染里找不到 active 终端文本 HOST-B");
    let width = area.width as usize;
    let (x0, y0) = (area.x + (idx % width) as u16, area.y + (idx / width) as u16);
    pump_mouse_at(&mut app, MouseEventKind::Down(MouseButton::Left), x0, y0).await?;
    pump_mouse_at(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        x0 + 5,
        y0,
    )
    .await?;
    pump_mouse_at(&mut app, MouseEventKind::Up(MouseButton::Left), x0 + 5, y0).await?;
    let copied: Vec<String> = {
        let reg = app
            .session
            .editor
            .registers
            .read('"', &app.session.editor)
            .expect("鼠标选区写入寄存器");
        reg.map(|r| r.to_string()).collect()
    };
    assert_eq!(copied, vec!["HOST-B".to_string()]);

    // 非活动终端接收 40 行输出后仍不抢显示；term_show(true) 切为 active 并聚焦 host 叶子。
    pump(&mut app, ":h-feed-scroll-a<ret>").await?;
    wait_until(&mut app, "非活动终端 feed 落地", |app| {
        app.compositor
            .with_terminal_mut(first_id, |terminal| terminal.title_text())
            == Some("SCROLL-A".to_string())
    })
    .await?;
    assert!(render_rows(&mut app, area)
        .join("\n")
        .contains("HOST-B-TEXT"));
    assert!(!render_rows(&mut app, area).join("\n").contains("LINE-00"));
    pump(&mut app, ":h-show-a<ret>").await?;
    wait_until(&mut app, "term_show(true) 激活并聚焦 host", |app| {
        host_info(app).is_some_and(|(leaf, _, active)| {
            leaf == host_leaf
                && active == Some(first_id)
                && app.compositor.layout_tree().active() == leaf
        })
    })
    .await?;
    wait_until(
        &mut app,
        "切回后渲染非活动终端的更新内容",
        |app| render_rows(app, area).join("\n").contains("LINE-39"),
    )
    .await?;

    // 滚动命令路由到 active 子终端：滚到顶后显示最早一行。
    pump(&mut app, ":term-scroll-top<ret>").await?;
    wait_until(&mut app, "滚动 active 终端到顶部", |app| {
        render_rows(app, area).join("\n").contains("LINE-00")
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
            const panel = __helix_open_surface("panel", {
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
