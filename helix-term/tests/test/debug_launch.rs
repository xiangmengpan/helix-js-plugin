//! DAP launch 期间反向请求（`runInTerminal`）必须在 launch 回包前被处理。
//! 旧路径把会话插入推迟到 launch 结束，adapter 等 `runInTerminal` 回复、编辑器等
//! launch 回复，互等 20s 超时；这里用 mock_dap 钉住修复。

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn launch_handles_run_in_terminal_before_launch_reply() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.mockdap");
    std::fs::write(&file, "hello\n")?;

    let toml = format!(
        r#"
[[language]]
name = "mockdap"
scope = "source.mockdap"
file-types = ["mockdap"]

[language.debugger]
name = "mock-dap"
transport = "stdio"
command = "{bin}"

[[language.debugger.templates]]
name = "run"
request = "launch"
args = {{}}
"#,
        bin = mock_dap_bin(),
    );
    let loader = test_syntax_loader(Some(toml));
    let mut app = AppBuilder::new()
        .with_file(file, None)
        .with_lang_loader(loader)
        .build()?;
    pump(&mut app, "<esc>").await?;

    let st = app
        .session
        .js_host
        .as_ref()
        .expect("Application 始终持有 JS 宿主")
        .state_rc()
        .clone();
    helix_js::load_script_named(
        &st,
        "<dap-launch-reverse-test>",
        r#"
        helix.plugin("<dap-launch-reverse-test>", { deps: [], permissions: { process: true } });
        helix.register_command("launch-mock-dap", () => {
          helix.dap.launch("run").then(
            (r) => helix.echo("DAP_OK:" + r.name),
            (e) => helix.echo("DAP_ERR:" + e)
          );
        });
        "#,
    )
    .map_err(|e| anyhow::anyhow!("script load: {e}"))?;

    pump_until(
        &mut app,
        ":launch-mock-dap<ret>",
        std::time::Duration::from_secs(12),
        "helix.dap.launch settles after runInTerminal reply",
        |a| {
            let s = status_text(a);
            s.contains("DAP_OK:") || s.contains("DAP_ERR:")
        },
    )
    .await?;
    let status = status_text(&app);
    assert!(
        status.contains("DAP_OK:"),
        "launch 应在 runInTerminal 回复后成功: {status}"
    );
    Ok(())
}
