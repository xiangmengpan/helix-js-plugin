use super::*;

fn copy_filetree_manifest(
    dir: &std::path::Path,
    runtime: &str,
) -> anyhow::Result<std::path::PathBuf> {
    let script = std::fs::read_to_string(repo_plugin("filetree/plugin.js"))?;
    std::fs::write(dir.join("plugin.js"), script)?;
    let manifest = format!(
        r#"{{"name":"filetree","schema_version":2,"runtime":"{runtime}","contract":true,"deps":[],"permissions":{{"process":true,"fs_read":true,"fs_write":true}}}}"#
    );
    let manifest_path = dir.join("plugin.json");
    std::fs::write(&manifest_path, manifest)?;
    Ok(manifest_path)
}

async fn run_slice(runtime: &str) -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::create_dir(dir.path().join("src"))?;
    std::fs::write(dir.path().join("README.md"), "hello\n")?;
    std::fs::write(dir.path().join("src/main.rs"), "fn main() {}\n")?;
    let manifest = copy_filetree_manifest(dir.path(), runtime)?;
    let mut app = AppBuilder::new().build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    pump(
        &mut app,
        &format!(":open {}<ret>", dir.path().join("README.md").display()),
    )
    .await?;
    pump(
        &mut app,
        &format!(":filetree-open {}<ret>", dir.path().display()),
    )
    .await?;
    let text = render_rows(&mut app, helix_view::graphics::Rect::new(0, 0, 120, 30))
        .iter()
        .map(|r| r.chars().take(36).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("README.md") && text.contains("src"),
        "{runtime}: panel should render filetree entries:\n{text}"
    );
    // Unload through the contract runtime cleanup path.
    pump(&mut app, ":plugin-unload filetree<ret>").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_contract_slice_inprocess() -> anyhow::Result<()> {
    let _cfg = plugin_config_lock().await;
    run_slice("inprocess").await
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_contract_slice_process() -> anyhow::Result<()> {
    let _cfg = plugin_config_lock().await;
    run_slice("process").await
}
