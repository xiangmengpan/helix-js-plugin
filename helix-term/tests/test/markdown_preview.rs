use super::*;
use helix_term::application::Application;
use std::time::Duration;
use tokio_stream::wrappers::UnboundedReceiverStream;

fn screen(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 100, 30)).concat()
}

async fn pump_mouse_scroll_down(app: &mut Application, col: u16, row: u16) -> anyhow::Result<()> {
    #[cfg(not(windows))]
    let mouse = termina::event::MouseEvent {
        kind: termina::event::MouseEventKind::ScrollDown,
        column: col,
        row,
        modifiers: termina::event::Modifiers::NONE,
    };
    #[cfg(windows)]
    let mouse = crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::ScrollDown,
        column: col,
        row,
        modifiers: crossterm::event::KeyModifiers::NONE,
    };
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    #[cfg(not(windows))]
    tx.send(Ok(termina::event::Event::Mouse(mouse)))?;
    #[cfg(windows)]
    tx.send(Ok(crossterm::event::Event::Mouse(mouse)))?;
    app.event_loop_until_idle(&mut UnboundedReceiverStream::new(rx))
        .await;
    Ok(())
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
        ":markdown-preview-float<ret>",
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

    // j 单行滚动也应生效。
    let before = screen(&mut app);
    pump(&mut app, "jjj").await?;
    let after = screen(&mut app);
    assert_ne!(before, after, "j 应滚动预览");

    // 滚轮也应生效（float 显式关掉了滚动条）。
    let before = screen(&mut app);
    pump_mouse_scroll_down(&mut app, 50, 10).await?;
    let after = screen(&mut app);
    assert_ne!(before, after, "滚轮应滚动预览");

    // 连续 PageDown 滚到接近文件末尾。
    for _ in 0..4 {
        pump(&mut app, "<pagedown>").await?;
    }
    let text = screen(&mut app);
    assert!(!text.contains("later-000"), "PageDown 应滚动内容: {text}");
    assert!(text.contains("later-"), "应继续显示后续内容: {text}");

    pump(&mut app, "<esc>").await?;
    let text = screen(&mut app);
    assert!(!text.contains("PgUp/PgDn"), "Esc 应关闭预览: {text}");
    assert!(text.contains("# Title"), "回到原始 buffer: {text}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn markdown_preview_float_starts_at_cursor_block() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("README.md");
    let mut body = String::from("# Top\n\n");
    for i in 0..80 {
        body.push_str(&format!("filler-{i:02}\n\n"));
    }
    body.push_str("## Target Section\n\nTARGET-PARAGRAPH\n");
    std::fs::write(&file, body)?;

    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    // 光标到 Target Section 的段落（行 165）。
    pump(&mut app, ":goto 165<ret>").await?;
    let preview_type =
        std::any::type_name::<helix_term::ui::Popup<helix_term::ui::MarkdownPreview>>();
    pump_until(
        &mut app,
        ":markdown-preview-float<ret>",
        Duration::from_secs(5),
        "markdown float preview",
        |app| app.compositor.has_component(preview_type),
    )
    .await?;

    let area = helix_view::graphics::Rect::new(0, 0, 100, 30);
    let rows = render_rows(&mut app, area);
    let top = rows
        .iter()
        .position(|row| row.contains("╭ README.md"))
        .expect("preview top border");
    // 顶边框 + 1 行 margin 后是第一条内容。
    let first = rows.get(top + 2).map(String::as_str).unwrap_or("");
    assert!(
        first.contains("TARGET-PARAGRAPH"),
        "应从光标块开始: {first:?}"
    );
    assert!(!first.contains("filler-"), "不应从文件头开始: {first:?}");

    // 整篇渲染：光标前的内容仍可向上滚回。
    pump(&mut app, "g").await?;
    let text = screen(&mut app);
    assert!(text.contains("Top"), "g 应滚回文首: {text}");
    assert!(text.contains("filler-00"), "光标前内容应可见: {text}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn markdown_preview_pane_follows_cursor_and_toggles() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("README.md");
    let body = "# Top\n\nfirst paragraph\n\n## Tail\n\nTAIL-PARAGRAPH\n";
    std::fs::write(&file, body)?;

    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    let pane_type = std::any::type_name::<helix_term::ui::MarkdownPreviewPanel>();
    pump_until(
        &mut app,
        ":markdown-preview-pane<ret>",
        Duration::from_secs(5),
        "markdown preview pane",
        |app| app.compositor.has_component(pane_type),
    )
    .await?;

    let area = helix_view::graphics::Rect::new(0, 0, 100, 30);
    let text = render_rows(&mut app, area).concat();
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("跟随光标"), "pane footer: {text}");

    // 光标到 Tail 段落（行 7），右侧 pane 应显示它。
    pump(&mut app, ":goto 7<ret>").await?;
    let rows = render_rows(&mut app, area);
    let right: String = rows
        .iter()
        .map(|row| row.chars().skip(60).collect::<String>())
        .collect();
    assert!(
        right.contains("TAIL-PARAGRAPH"),
        "pane 应跟随光标: {right:?}"
    );

    // 光标移回上方时，pane 也应显示光标之前的内容。
    pump(&mut app, ":goto 3<ret>").await?;
    let rows = render_rows(&mut app, area);
    let right: String = rows
        .iter()
        .map(|row| row.chars().skip(60).collect::<String>())
        .collect();
    assert!(
        right.contains("first paragraph"),
        "pane 应能回到光标前的内容: {right:?}"
    );

    // 编辑器仍可输入：pane 是非模态的。
    pump(&mut app, "iZ<esc>").await?;
    let text = render_rows(&mut app, area).concat();
    assert!(text.contains('Z'), "编辑器应仍可输入: {text}");

    // 再次执行关闭 pane。
    pump(&mut app, ":markdown-preview-pane<ret>").await?;
    assert!(
        !app.compositor.has_component(pane_type),
        "第二次 :markdown-preview-pane 应关闭 pane"
    );
    Ok(())
}
