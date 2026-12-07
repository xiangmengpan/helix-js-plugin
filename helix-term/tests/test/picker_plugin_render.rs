use super::*;
use helix_term::application::Application;
use helix_term::ui::{overlay::Overlay, picker::Picker};
use std::path::PathBuf;
use std::time::Duration;

fn screen(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 110, 30)).concat()
}

async fn load_picker(app: &mut Application) -> anyhow::Result<()> {
    let plugin = repo_plugin("picker/plugin.js");
    assert!(plugin.is_file(), "仓库里应有 {}", plugin.display());
    pump(app, &format!(":plugin-load {}<ret>", plugin.display())).await
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_plugin_file_picker_is_rounded_and_filename_first() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir_all(dir.path().join("docs/api"))?;
    std::fs::write(dir.path().join("docs/api/config.md"), "# config\n")?;
    std::fs::write(dir.path().join("other.txt"), "x\n")?;
    let readme = dir.path().join("README.md");
    std::fs::write(&readme, "# readme\n")?;

    let mut app = AppBuilder::new().with_file(&readme, None).build()?;
    load_picker(&mut app).await?;

    let picker_type =
        std::any::type_name::<Overlay<Picker<PathBuf, helix_term::ui::FilePickerData>>>();
    pump_until(
        &mut app,
        &format!(":open {}<ret>", dir.path().display()),
        Duration::from_secs(10),
        "file picker open",
        |app| app.compositor.has_component(picker_type),
    )
    .await?;

    let text = screen(&mut app);
    assert!(text.contains("picker · files"), "圆角标题: {text}");
    assert!(text.contains("config.md"), "文件名应可见: {text}");
    assert!(text.contains("docs/api/"), "目录应弱化显示: {text}");
    assert!(!text.contains("path"), "不应出现列头: {text}");

    // 显示是文件名优先，但过滤仍按完整路径：api/config 必须命中。
    pump(&mut app, "api/config").await?;
    let text = screen(&mut app);
    assert!(text.contains("config.md"), "完整路径过滤应命: {text}");
    assert!(!text.contains("other.txt"), "不匹配项应被过滤: {text}");
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload picker<ret>").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_plugin_buffer_picker_has_no_id_flags() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "a\n")?;
    std::fs::write(&b, "b\n")?;

    let mut app = AppBuilder::new().with_file(&a, None).build()?;
    pump(&mut app, &format!(":open {}<ret>", b.display())).await?;
    load_picker(&mut app).await?;
    pump(&mut app, "<space>b").await?;

    let text = screen(&mut app);
    assert!(text.contains("picker · buffers"), "标题: {text}");
    assert!(!text.contains("id flags path"), "不应出现旧列头: {text}");
    assert!(
        text.contains("a.txt") && text.contains("b.txt"),
        "buffer 行: {text}"
    );
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload picker<ret>").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_plugin_preview_defaults_off_and_ctrl_t_opens() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\nworld\n")?;

    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    load_picker(&mut app).await?;

    let picker_type =
        std::any::type_name::<Overlay<Picker<PathBuf, helix_term::ui::FilePickerData>>>();
    pump_until(
        &mut app,
        &format!(":open {}<ret>", dir.path().display()),
        Duration::from_secs(10),
        "file picker open",
        |app| app.compositor.has_component(picker_type),
    )
    .await?;

    let text = screen(&mut app);
    assert!(!text.contains("preview"), "默认应关闭预览: {text}");
    pump(&mut app, "<C-t>").await?;
    let text = screen(&mut app);
    assert!(text.contains("preview"), "C-t 应打开预览: {text}");
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload picker<ret>").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_plugin_unload_falls_back_to_rust() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;

    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    load_picker(&mut app).await?;
    pump(&mut app, ":plugin-unload picker<ret>").await?;

    let picker_type =
        std::any::type_name::<Overlay<Picker<PathBuf, helix_term::ui::FilePickerData>>>();
    pump_until(
        &mut app,
        &format!(":open {}<ret>", dir.path().display()),
        Duration::from_secs(10),
        "file picker open after unload",
        |app| app.compositor.has_component(picker_type),
    )
    .await?;

    let text = screen(&mut app);
    assert!(
        !text.contains("picker · files"),
        "卸载后应回退 Rust 渲染: {text}"
    );
    Ok(())
}
