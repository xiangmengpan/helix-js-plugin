use super::*;
use helix_term::application::Application;
use std::time::Duration;

fn screen(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 100, 30)).concat()
}

#[tokio::test(flavor = "multi_thread")]
async fn markdown_preview_renders_scrolls_and_closes() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("README.md");
    let mut body = String::from(
        "# Title\n\nIntro paragraph.\n\n## Table\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n> quoted line\n\n- [x] done\n\n",
    );
    for i in 0..200 {
        body.push_str(&format!("later-{i:03}\n\n"));
    }
    body.push_str("TAIL-MARKER\n");
    std::fs::write(&file, body)?;

    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    let preview_type =
        std::any::type_name::<helix_term::ui::Popup<helix_term::ui::MarkdownPreview>>();
    pump_until(
        &mut app,
        ":markdown-preview<ret>",
        Duration::from_secs(5),
        "markdown preview popup",
        |app| app.compositor.has_component(preview_type),
    )
    .await?;

    let text = screen(&mut app);
    assert!(text.contains("README.md"), "标题: {text}");
    assert!(text.contains("Title"), "渲染后的标题: {text}");
    assert!(text.contains("later-000"), "正文: {text}");
    assert!(text.contains("│"), "表格分隔线: {text}");
    assert!(text.contains("[x] done"), "任务列表: {text}");
    assert!(text.contains("quoted line"), "引用块: {text}");

    // 连续 PageDown 滚到接近文件末尾。
    for _ in 0..4 {
        pump(&mut app, "<pagedown>").await?;
    }
    let text = screen(&mut app);
    assert!(!text.contains("later-000"), "PageDown 应滚动内容: {text}");
    assert!(text.contains("later-"), "应继续显示后续内容: {text}");

    pump(&mut app, "<esc>").await?;
    let text = screen(&mut app);
    assert!(!text.contains("PgUp/PgDn 滚动"), "Esc 应关闭预览: {text}");
    assert!(text.contains("# Title"), "回到原始 buffer: {text}");
    Ok(())
}
