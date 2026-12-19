use super::*;
use helix_term::application::Application;

fn screen(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 110, 30)).concat()
}

async fn load_commandline(app: &mut Application) -> anyhow::Result<()> {
    let plugin = repo_plugin("commandline/plugin.js");
    assert!(plugin.is_file(), "仓库里应有 {}", plugin.display());
    pump(app, &format!(":plugin-load {}<ret>", plugin.display())).await
}

#[tokio::test(flavor = "multi_thread")]
async fn commandline_plugin_renders_rounded_prompt_and_restores_native() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello from the buffer\n")?;

    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    load_commandline(&mut app).await?;

    // `:spli` 打开命令模式并输入 spli。
    pump(&mut app, ":spli").await?;
    let text = screen(&mut app);
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        text.contains("hello from the buffer"),
        "编辑器背景应保留: {text}"
    );
    assert!(compact.contains(":command"), "圆角标题: {text}");
    assert!(text.contains("╭"), "应出现圆角浮层: {text}");
    assert!(text.contains("split"), "应显示补全候选: {text}");
    assert!(
        compact.contains("Tabcomplete·Enterrun·Esccancel"),
        "底部提示: {text}"
    );
    assert!(text.contains("▏"), "插件应自己画光标: {text}");
    assert!(text.contains("> spli"), "输入行: {text}");

    // 卸载插件后回退原生：不再有圆角框和提示，但补全仍可用。
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload commandline<ret>").await?;
    pump(&mut app, ":spli").await?;
    let text = screen(&mut app);
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        !compact.contains(":command"),
        "卸载后不应再有插件标题: {text}"
    );
    assert!(
        !compact.contains("Tabcomplete·Enterrun·Esccancel"),
        "卸载后不应再有插件提示: {text}"
    );
    assert!(text.contains("split"), "原生补全仍应显示: {text}");
    Ok(())
}

/// Built-in commandline runs through the contract runtime (manifest
/// `contract: true`): prompt render hook is queried from the worker each frame
/// and unloading restores the native prompt.
#[tokio::test(flavor = "multi_thread")]
async fn commandline_plugin_render_contract() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello from the buffer\n")?;
    let plugin_dir = dir.path().join("commandline");
    std::fs::create_dir_all(&plugin_dir)?;
    std::fs::write(
        plugin_dir.join("plugin.js"),
        std::fs::read_to_string(repo_plugin("commandline/plugin.js"))?,
    )?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"commandline","schema_version":2,"runtime":"inprocess","contract":true,"deps":[],"permissions":{}}"#,
    )?;

    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    assert_eq!(app.protocol_plugin_count(), 1);

    pump(&mut app, ":spli").await?;
    let text = screen(&mut app);
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains(":command"),
        "contract prompt title missing: {text}"
    );
    assert!(text.contains("╭"), "contract prompt border missing: {text}");
    assert!(
        text.contains("split"),
        "contract completion missing: {text}"
    );
    assert!(
        text.contains("> spli"),
        "contract input line missing: {text}"
    );

    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":plugin-unload commandline<ret>").await?;
    pump(&mut app, ":spli").await?;
    let text = screen(&mut app);
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        !compact.contains(":command"),
        "contract prompt should be unloaded: {text}"
    );
    assert!(text.contains("split"), "native completion missing: {text}");
    Ok(())
}
