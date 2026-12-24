use super::*;
use helix_term::application::Application;

fn screen(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 110, 30)).concat()
}

/// 核心原生 Prompt 是唯一命令行外观：补全与输入在未加载任何插件时就工作。
#[tokio::test(flavor = "multi_thread")]
async fn native_prompt_completions_work_without_plugin() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello from the buffer\n")?;

    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, ":spli").await?;
    let text = screen(&mut app);
    assert!(
        text.contains("hello from the buffer"),
        "编辑器背景应保留: {text}"
    );
    assert!(text.contains("split"), "应显示补全候选: {text}");
    pump(&mut app, "<esc>").await?;
    Ok(())
}
