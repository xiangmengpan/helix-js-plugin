use super::*;
use std::time::Duration;

#[tokio::test(flavor = "multi_thread")]
async fn buffer_text_reads_whole_and_range() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("text.txt");
    std::fs::write(&file, "one\ntwo\nthree\n")?;
    let plugin_path = dir.path().join("buffer-text.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("text-demo", () => {
            const b = helix.buffer.current_ref();
            helix.buffer.text(b).then((all) => {
                helix.buffer.text(b, {
                    start: { row: 1, col: 0 },
                    end: { row: 2, col: 3 },
                }).then((part) => {
                    helix.buffer.text(b, {
                        start: { row: 99, col: 0 },
                    }).catch((err) => {
                        helix.echo(
                            "all:" + all.replace(/\n/g, "|") +
                            " part:" + part.replace(/\n/g, "|") +
                            " err:" + (err instanceof Error)
                        );
                    });
                });
            });
        });
        "#,
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                None,
            ),
            (
                Some(":text-demo<ret>"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "all:one|two|three| part:two|thr err:true");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn buffer_text_works_in_protocol_runtimes() -> anyhow::Result<()> {
    for runtime in ["inprocess", "process"] {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("text.txt");
        std::fs::write(&file, "one\ntwo\nthree\n")?;
        let name = format!("buffer-text-{runtime}");
        let plugin_dir = dir.path().join(&name);
        std::fs::create_dir_all(&plugin_dir)?;
        let command = format!("text-demo-{runtime}");
        std::fs::write(
            plugin_dir.join("main.js"),
            format!(
                r#"
            helix.register_command("{command}", () => {{
                const b = helix.buffer.current_ref();
                helix.buffer.text(b).then((all) => {{
                    helix.buffer.text(b, {{
                        start: {{ row: 1, col: 0 }},
                        end: {{ row: 2, col: 3 }},
                    }}).then((part) => {{
                        helix.buffer.text(b, {{
                            start: {{ row: 99, col: 0 }},
                        }}).catch((err) => {{
                            helix.echo(
                                "all:" + all.replace(/\n/g, "|") +
                                " part:" + part.replace(/\n/g, "|") +
                                " err:" + (err instanceof Error)
                            );
                        }});
                    }});
                }}).catch((err) => helix.echo("err:" + err));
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
            })
            .to_string(),
        )?;

        let mut app = AppBuilder::new().with_file(file, None).build()?;
        pump(
            &mut app,
            &format!(":plugin-load {}<ret>", manifest.display()),
        )
        .await?;
        assert_eq!(
            app.protocol_plugin_count(),
            1,
            "{runtime}: protocol plugin did not load"
        );
        pump_until(
            &mut app,
            &format!(":{command}<ret>"),
            Duration::from_secs(10),
            "protocol buffer text resolves",
            |app| status_text(app) == "all:one|two|three| part:two|thr err:true",
        )
        .await?;
    }
    Ok(())
}
