use super::*;
use helix_term::application::Application;
use helix_term::ui::{overlay::Overlay, picker::Picker};
use helix_view::graphics::CursorKind;
use std::path::PathBuf;
use std::time::Duration;

fn screen(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 110, 30)).concat()
}

fn enable_picker_plugin_render(app: &Application) -> anyhow::Result<()> {
    let manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(repo_plugin("picker/plugin.json"))?)?;
    let schema = manifest["contributes"]["settings"].to_string();
    if let Some(host) = app.session.js_host.as_deref() {
        host.seed_config_schema("picker", &schema);
        host.cache_plugin_overrides(r#"{"picker":{"renderer":"plugin"}}"#);
    }
    Ok(())
}

async fn load_picker(app: &mut Application) -> anyhow::Result<()> {
    let plugin = repo_plugin("picker/plugin.js");
    assert!(plugin.is_file(), "仓库里应有 {}", plugin.display());
    enable_picker_plugin_render(app)?;
    pump(app, &format!(":plugin-load {}<ret>", plugin.display())).await
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_plugin_ibuffer_uses_picker_chrome() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "a\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    load_picker(&mut app).await?;
    pump(&mut app, "<space>B").await?;
    let mut text = String::new();
    for _ in 0..10 {
        text = screen(&mut app);
        if text.contains("Enter open") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert!(text.contains("ibuffer"), "ibuffer 标题: {text}");
    assert!(
        text.contains("Name") && text.contains("Kind"),
        "列头: {text}"
    );
    assert!(text.contains("Buffers"), "分组头: {text}");
    assert!(text.contains("a.txt"), "条目: {text}");
    assert!(text.contains("buffers ·"), "底栏统计: {text}");
    assert!(text.contains("Enter open"), "底栏提示: {text}");
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload picker<ret>").await?;
    Ok(())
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
async fn picker_plugin_buffer_picker_matches_scratch_name() -> anyhow::Result<()> {
    // AppBuilder::new() 默认就是 scratch buffer。
    let mut app = AppBuilder::new().build()?;
    load_picker(&mut app).await?;
    pump(&mut app, "<space>b").await?;

    let text = screen(&mut app);
    assert!(text.contains("[scratch]"), "初始列表应显示 scratch: {text}");
    pump(&mut app, "scratch").await?;
    let text = screen(&mut app);
    assert!(
        text.contains("[scratch]"),
        "scratch buffer 应按名字命中过滤: {text}"
    );

    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload picker<ret>").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_js_renderer_failure_keeps_rust_cursor_visible() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let plugin = dir.path().join("bad-picker.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("bad-picker", { deps: [] });
        definePlugin({ name: "bad-picker", templates: { picker: () => { throw new Error("boom"); } } });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;
    pump(&mut app, "<space>b").await?;

    let area = helix_view::graphics::Rect::new(0, 0, 110, 30);
    // 强制渲染一帧，让渲染器失败并触发 Rust fallback。
    let _ = render_rows(&mut app, area);
    let (pos, kind) = app.compositor.cursor(area, &app.session.editor);
    assert!(
        pos.is_some() && kind != CursorKind::Hidden,
        "JS 渲染器失败后 Rust fallback 应显示 prompt 光标, got pos={pos:?} kind={kind:?}"
    );

    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload bad-picker<ret>").await?;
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
    assert!(
        !text.contains("preview · C-e/C-y"),
        "默认应关闭预览: {text}"
    );
    pump(&mut app, "<C-t>").await?;
    let text = screen(&mut app);
    assert!(text.contains("preview · C-e/C-y"), "C-t 应打开预览: {text}");
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload picker<ret>").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn picker_plugin_preview_scrolls_with_ctrl_e_f() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    let body: String = (0..120).map(|i| format!("line-{i:03}\n")).collect();
    std::fs::write(&file, body)?;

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

    pump(&mut app, "<C-t>").await?;
    let text = screen(&mut app);
    assert!(text.contains("line-000"), "预览应从文件头开始: {text}");
    assert!(
        text.contains("preview · C-e/C-y"),
        "标题应提示可滚动: {text}"
    );

    // 翻一页：文件头应移出预览。
    pump(&mut app, "<C-f>").await?;
    let text = screen(&mut app);
    assert!(!text.contains("line-000"), "C-f 应向下滚动预览: {text}");

    // 往回翻：文件头重新出现。
    pump(&mut app, "<C-b>").await?;
    let text = screen(&mut app);
    assert!(text.contains("line-000"), "C-b 应滚回文件头: {text}");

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

/// Built-in picker renderer runs through the contract runtime
/// (manifest `contract: true`): the picker-render hook draws from the worker
/// and unloading restores the native picker.
#[tokio::test(flavor = "multi_thread")]
async fn picker_plugin_contract_file_picker_is_rounded() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir_all(dir.path().join("docs/api"))?;
    std::fs::write(dir.path().join("docs/api/config.md"), "# config\n")?;
    std::fs::write(dir.path().join("other.txt"), "x\n")?;
    let readme = dir.path().join("README.md");
    std::fs::write(&readme, "# readme\n")?;
    let packed = tempfile::tempdir()?;
    let plugin_dir = packed.path().join("picker");
    std::fs::create_dir_all(&plugin_dir)?;
    std::fs::write(
        plugin_dir.join("plugin.js"),
        std::fs::read_to_string(repo_plugin("picker/plugin.js"))?,
    )?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::copy(repo_plugin("picker/plugin.json"), &manifest)?;

    let mut app = AppBuilder::new().with_file(&readme, None).build()?;
    if let Some(host) = app.session.js_host.as_deref() {
        host.cache_plugin_overrides(r#"{"picker":{"renderer":"plugin"}}"#);
    }
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    assert_eq!(app.protocol_plugin_count(), 1);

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
    assert!(
        text.contains("picker · files"),
        "contract picker title: {text}"
    );
    assert!(text.contains("config.md"), "contract picker row: {text}");
    assert!(
        text.contains("docs/api/"),
        "contract picker dir cell: {text}"
    );
    assert!(
        !text.contains("path"),
        "contract picker column header: {text}"
    );

    pump(&mut app, "api/config").await?;
    let text = screen(&mut app);
    assert!(text.contains("config.md"), "contract picker filter: {text}");
    assert!(
        !text.contains("other.txt"),
        "contract picker filtered row: {text}"
    );
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload picker<ret>").await?;
    Ok(())
}
