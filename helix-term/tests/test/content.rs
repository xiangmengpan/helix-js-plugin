//! Phase B 内容协议集成测试：pane 关闭 / buffer 保留 / provider 动态键与菜单。

use helix_view::input::parse_macro;
use tokio_stream::wrappers::UnboundedReceiverStream;

#[cfg(windows)]
use crossterm::event::{Event, KeyEvent};
#[cfg(not(windows))]
use termina::event::{Event, KeyEvent};

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn pane_close_keeps_buffer_document_and_x_refuses_buffer() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("content.txt");
    std::fs::write(&file, "hello\nworld\n")?;
    let path = file.clone();
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    pump(&mut app, ":vsplit<ret>").await?;
    assert_ne!(
        app.compositor.layout_tree().active(),
        0,
        "新 BufferLeaf 应聚焦"
    );
    assert_eq!(
        app.compositor.layout_tree().content_kind_of(1),
        Some(helix_term::ui::displayable::ContentKind::Buffer)
    );

    // C-p X：buffer 内容拒绝单独销毁，并提示 :bc。
    pump(&mut app, "<C-p>X").await?;
    let status = app
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains(":bc"),
        "buffer X 应指向 :bc，实际状态: {status:?}"
    );
    assert!(app
        .editor
        .documents
        .values()
        .any(|d| d.path() == Some(path.as_path())));

    // C-p x：只关 View，Document 仍在 bufferline。
    pump(&mut app, "<esc>").await?;
    pump(&mut app, "<C-p>x").await?;
    assert_eq!(
        app.compositor.layout_tree().active(),
        0,
        "活动叶回到主编辑器"
    );
    assert!(
        app.editor
            .documents
            .values()
            .any(|d| d.path() == Some(path.as_path())),
        "关闭 pane 后 Document 必须仍在 bufferline"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn buffer_close_prunes_all_views_and_keeps_layout_valid() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("close.txt");
    std::fs::write(&file, "close me\n")?;
    let path = file.clone();
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    pump(&mut app, ":vsplit<ret>").await?;
    assert_ne!(app.compositor.layout_tree().active(), 0);

    // `:bc` 关 Document，不是只关 pane；所有 BufferLeaf 都要回收。
    pump(&mut app, ":bc<ret>").await?;
    assert!(
        !app.editor
            .documents
            .values()
            .any(|d| d.path() == Some(path.as_path())),
        ":bc 后 Document 必须从 bufferline 移除"
    );
    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        vec![0],
        ":bc 后不能留下指向已删除 view 的 BufferLeaf"
    );
    assert_eq!(app.compositor.layout_tree().active(), 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn terminal_pane_x_hides_and_menu_restores() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("term.txt");
    std::fs::write(&file, "term\n")?;
    let term_plugin = repo_plugin("terminal/plugin.js").display().to_string();
    if !std::path::Path::new(&term_plugin).exists() {
        return Ok(());
    }

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>:term<ret>", term_plugin))? {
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
    // 离开终端输入态，进入 Pane 模式，小写 x 隐藏持久内容（不是销毁）。
    for key_event in parse_macro("<esc><C-p>x")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    assert!(app.compositor.floating().is_none(), "x 应从布局隐藏浮窗");
    assert!(
        app.compositor.has_component(term_type),
        "持久终端应留在隐藏内容表里"
    );

    // 先确保回到 Normal，再进 Pane 开内容菜单；第一项是隐藏终端，Enter 恢复。
    pump(&mut app, "<esc>").await?;
    pump(&mut app, "<C-p>").await?;
    pump(&mut app, "c").await?;
    pump(&mut app, "<ret>").await?;
    let active = app.compositor.layout_tree().active();
    assert_ne!(active, 0, "从主编辑器恢复内容时应新开 pane");
    assert_eq!(
        app.compositor.layout_tree().content_kind_of(active),
        Some(helix_term::ui::displayable::ContentKind::Terminal),
        "内容菜单应把隐藏终端挂回活动 pane"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_key_and_menu_are_dynamic() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("provider.txt");
    std::fs::write(&file, "provider\n")?;
    let plugin_path = dir.path().join("provider.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("demo-provider", () => helix.echo("provider-ran"));
        helix.register_command("providers", () => helix.echo("p:" + helix.content.providers().length));
        helix.content.register_provider({
            id: "demo",
            title: "演示内容",
            kind: "panel",
            default_key: "g",
            command: "demo-provider",
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    // provider 未加载：C-p g 不应产生任何命令/状态。
    pump(&mut app, "<C-p>g").await?;
    pump(&mut app, "<esc>").await?;
    let area = app.compositor.area();
    let before = render_rows(&mut app, area).pop().unwrap_or_default();
    assert!(!before.contains("provider-ran"));

    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;
    pump(&mut app, ":providers<ret>").await?;
    let status = app
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("p:1"),
        "provider 应已注册，实际: {status:?}"
    );
    pump(&mut app, ":demo-provider<ret>").await?;
    let status = app
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("provider-ran"),
        "命令应可运行，实际: {status:?}"
    );

    pump(&mut app, "<C-p>g").await?;
    let status = app
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("provider-ran"),
        "provider 的 default_key 应运行命令，实际状态: {status:?}"
    );
    pump(&mut app, "<esc>").await?;

    // 菜单也能列出并运行 provider。
    pump(&mut app, "<C-p>c").await?;
    pump(&mut app, "<ret>").await?;
    let status = app
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("provider-ran"),
        "内容菜单选择 provider 应运行命令，实际状态: {status:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn no_filetree_plugin_means_no_core_g_key() -> anyhow::Result<()> {
    let mut app = AppBuilder::new().build()?;
    // 未加载 filetree 时核心不得硬编码 C-p g；不应打开面板。
    pump(&mut app, "<C-p>g").await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids(), vec![0]);
    assert_eq!(
        app.compositor.pane_mode(),
        helix_term::compositor::PaneMode::Pane
    );
    Ok(())
}
