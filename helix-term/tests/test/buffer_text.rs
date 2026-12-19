use super::*;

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
