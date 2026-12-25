//! `space B` ibuffer 集成测试：列表、隐藏内容销毁、标记批量关闭。

use helix_term::application::Application;
use helix_view::input::parse_macro;
use tokio_stream::wrappers::UnboundedReceiverStream;

#[cfg(windows)]
use crossterm::event::{Event, KeyEvent};
#[cfg(not(windows))]
use termina::event::{Event, KeyEvent};

use super::*;

fn screen(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 110, 30)).concat()
}

#[tokio::test(flavor = "multi_thread")]
async fn ibuffer_lists_current_buffer() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("ibuffer.txt");
    std::fs::write(&file, "hello\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    pump(&mut app, "<space>B").await?;
    let text = screen(&mut app);
    assert!(text.contains("ibuffer"), "应打开 ibuffer: {text}");
    assert!(text.contains("ibuffer.txt"), "应列出当前 buffer: {text}");

    pump(&mut app, "<esc>").await?;
    assert!(!app.compositor.has_component("Ibuffer"));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn ibuffer_kills_hidden_terminal() -> anyhow::Result<()> {
    let term_plugin = repo_plugin("terminal/plugin.js").display().to_string();
    if !std::path::Path::new(&term_plugin).exists() {
        return Ok(());
    }
    let mut app = AppBuilder::new().build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>", term_plugin))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    for key_event in parse_macro(":term<ret>")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    for _ in 0..20 {
        if app.compositor.floating().is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(app.compositor.floating().is_some(), ":term 应打开浮窗");

    let term_type = std::any::type_name::<helix_term::ui::plugin_terminal::PluginTerminal>();
    pump(&mut app, "<esc><C-p>x").await?;
    assert!(app.compositor.floating().is_none(), "x 应隐藏终端");
    assert!(
        app.compositor.has_component(term_type),
        "隐藏终端仍在内容表"
    );

    pump(&mut app, "<esc><space>B").await?;
    pump(&mut app, "/terminal<ret>").await?;
    let text = screen(&mut app);
    assert!(text.contains("terminal"), "ibuffer 应显示隐藏终端: {text}");
    pump(&mut app, "k").await?;
    assert!(!app.compositor.has_component(term_type), "k 应销毁隐藏终端");
    pump(&mut app, "<esc>").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn ibuffer_restores_hidden_panel() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("panel.txt");
    std::fs::write(&file, "hello\n")?;
    let plugin_path = dir.path().join("panel.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("ib-panel", () => {
            __helix_open_surface("panel", { side: "right", size: 20, focusable: true, render: () => ["panel"] });
        });
        "#,
    )?;
    let panel_type = std::any::type_name::<helix_term::ui::PluginPanel>();
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;
    pump(&mut app, ":ib-panel<ret>").await?;
    assert!(app.compositor.has_component(panel_type), "panel open");

    pump(&mut app, "<C-p>x").await?;
    assert!(
        app.compositor.has_component(panel_type),
        "x 应隐藏 panel，不销毁"
    );
    assert_eq!(
        app.compositor.layout_tree().hidden_content_ids().len(),
        1,
        "panel 应进入隐藏内容"
    );

    pump(&mut app, "<esc><space>B").await?;
    pump(&mut app, "/hidden<ret>").await?;
    pump(&mut app, "<ret>").await?;
    let active = app.compositor.layout_tree().active();
    assert_eq!(
        app.compositor.layout_tree().content_kind_of(active),
        Some(helix_term::ui::displayable::ContentKind::Panel),
        "ibuffer Enter 应恢复 panel"
    );
    pump(&mut app, "<esc>").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn ibuffer_uses_picker_template_and_falls_back() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("template.txt");
    std::fs::write(&file, "hello\n")?;
    let plugin = dir.path().join("ibuffer-template.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("ibuffer-template", { deps: [] });
        definePlugin({
            name: "ibuffer-template",
            templates: {
                picker: (ctx) => (ctx.kind === "ibuffer" ? ["TEMPLATE-IBUFFER " + ctx.title] : null),
            },
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;
    pump(&mut app, "<space>B").await?;
    let mut text = String::new();
    for _ in 0..10 {
        text = screen(&mut app);
        if text.contains("TEMPLATE-IBUFFER") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    assert!(
        text.contains("TEMPLATE-IBUFFER ibuffer"),
        "ibuffer 应经 picker 模板渲染并带上 kind: {text}"
    );
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload ibuffer-template<ret>").await?;

    pump(&mut app, "<space>B").await?;
    let text = screen(&mut app);
    assert!(
        text.contains("Name") && text.contains("Path / Title"),
        "卸载模板后应回退原生渲染: {text}"
    );
    pump(&mut app, "<esc>").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn ibuffer_marks_and_closes_buffer() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "a\n")?;
    std::fs::write(&b, "b\n")?;
    let mut app = AppBuilder::new().with_file(&a, None).build()?;
    pump(&mut app, &format!(":open {}<ret>", b.display())).await?;
    let before = app.session.editor.documents.len();

    pump(&mut app, "<space>B").await?;
    pump(&mut app, "d").await?;
    pump(&mut app, "x").await?;

    assert!(
        app.session.editor.documents.len() < before,
        "x 应关闭已标记的 buffer: {} -> {}",
        before,
        app.session.editor.documents.len()
    );
    pump(&mut app, "<esc>").await?;
    Ok(())
}
