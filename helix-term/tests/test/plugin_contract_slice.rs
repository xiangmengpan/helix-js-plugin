use super::*;
use helix_term::application::Application;
use helix_term::ui::{js_picker::PickerRow, overlay::Overlay, picker::Picker};
use helix_view::current_ref;
use std::time::Duration;

fn frame_text(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 120, 30))
        .iter()
        .map(|r| r.trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn wait_frame(
    app: &mut Application,
    budget: Duration,
    what: &str,
    ok: impl Fn(&str) -> bool,
) -> anyhow::Result<String> {
    let started = std::time::Instant::now();
    loop {
        let frame = frame_text(app);
        if ok(&frame) {
            return Ok(frame);
        }
        anyhow::ensure!(
            started.elapsed() < budget,
            "等待超时（{what}，预算 {budget:?}）:\n{frame}"
        );
        pump(app, "<pageup>").await?;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn copy_filetree_manifest(
    dir: &std::path::Path,
    runtime: &str,
) -> anyhow::Result<std::path::PathBuf> {
    let script = std::fs::read_to_string(repo_plugin("filetree/plugin.js"))?;
    std::fs::write(dir.join("plugin.js"), script)?;
    copy_repo_plugin_lib(dir, "filetree")?;
    let manifest = format!(
        r#"{{"name":"filetree","schema_version":3,"runtime":"{runtime}","deps":[],"permissions":{{"process":true,"fs_read":true,"fs_write":true}}}}"#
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

    // Native file-find picker: async rg items, preview and selection callbacks
    // must all cross the contract runtime to the worker.
    let picker_type = std::any::type_name::<Overlay<Picker<PickerRow, ()>>>();
    pump_until(
        &mut app,
        ":filetree-find<ret>",
        Duration::from_secs(10),
        "picker opens",
        |app| app.compositor.has_component(picker_type),
    )
    .await?;
    pump(&mut app, "<C-t>").await?;
    pump(&mut app, "main").await?;
    wait_frame(
        &mut app,
        Duration::from_secs(20),
        "picker preview shows src/main.rs",
        |frame| frame.contains("fn main() {}"),
    )
    .await?;
    pump(&mut app, "<ret>").await?;
    let (_, doc) = current_ref!(app.session.editor);
    assert_eq!(
        doc.path()
            .map(|path| path.to_string_lossy().into_owned())
            .as_deref(),
        dir.path().join("src").join("main.rs").to_str(),
        "{runtime}: picker selection should open src/main.rs"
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

#[tokio::test(flavor = "multi_thread")]
async fn protocol_runtime_watch_events_forward_to_worker() -> anyhow::Result<()> {
    let _cfg = plugin_config_lock().await;
    for runtime in ["inprocess", "process"] {
        let dir = tempfile::tempdir()?;
        let watch_dir = dir.path().join("wd");
        std::fs::create_dir_all(&watch_dir)?;
        let name = format!("watch-proto-{runtime}");
        let plugin_dir = dir.path().join(&name);
        std::fs::create_dir_all(&plugin_dir)?;
        let path_json = serde_json::to_string(&watch_dir.to_string_lossy().into_owned())?;
        let command = format!("watch-start-{runtime}");
        std::fs::write(
            plugin_dir.join("main.js"),
            format!(
                r#"
            helix.register_command("{command}", () => {{
                helix.watch({path_json}, (events) => {{
                    helix.echo("watch-event:" + events[0].kind + ":" + events[0].path);
                }});
            }});
            "#
            ),
        )?;
        let manifest = plugin_dir.join("plugin.json");
        std::fs::write(
            &manifest,
            serde_json::json!({
                "name": name,
                "schema_version": 3,
                "main": "main.js",
                "runtime": runtime,
                "permissions": { "fs_read": true },
            })
            .to_string(),
        )?;

        let mut app = AppBuilder::new().build()?;
        pump(
            &mut app,
            &format!(":plugin-load {}<ret>", manifest.display()),
        )
        .await?;
        pump(&mut app, &format!(":{command}<ret>")).await?;
        pump(&mut app, "j").await?;
        std::fs::write(watch_dir.join("new.txt"), "x\n")?;
        let mut fired = false;
        for _ in 0..60 {
            pump(&mut app, "j").await?;
            let status = status_text(&app);
            if status.starts_with("watch-event:") && status.contains("new.txt") {
                fired = true;
                break;
            }
        }
        assert!(fired, "{runtime}: watch event did not reach worker");
    }
    Ok(())
}
