use super::*;
use helix_view::graphics::Rect;

#[tokio::test(flavor = "multi_thread")]
async fn startup_file_position_is_centered_before_first_render() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("center.txt");
    let mut body = String::new();
    for i in 0..220 {
        body.push_str(&format!("LINE-{i:03}\n"));
    }
    std::fs::write(&file, body)?;

    // `file:line` 启动位置：首帧拿到真实 view.area 后应把光标行居中，而不是顶到视口第一行。
    let mut app = AppBuilder::new()
        .with_file(&file, Some(helix_core::Position::new(100, 0)))
        .build()?;
    let area = Rect::new(0, 0, 120, 150);
    let rows = render_rows(&mut app, area);
    let row = rows
        .iter()
        .position(|row| row.contains("LINE-100"))
        .expect("cursor line 100 should be rendered");
    assert!(
        (40..110).contains(&row),
        "startup position should be centered, got row {row}"
    );
    assert!(
        rows.iter().any(|row| row.contains("LINE-060")),
        "lines above cursor should remain visible when centered"
    );
    Ok(())
}
