use super::*;
use helix_view::current_ref;

// Phase 1: buffer 对象引用、选区写入、只读切换。
// 这些操作走 `UiRequest::ObjectOp` → `job::dispatch_blocking`，不是直接改 Document。
#[tokio::test(flavor = "multi_thread")]
async fn object_buffer_selection_and_readonly() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("object.txt");
    std::fs::write(&file, "hello world\n")?;
    let plugin_path = dir.path().join("object.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("bufsel", () => {
            const b = helix.buffer.current_ref();
            helix.buffer.set_selection(b, {
                anchor: { row: 0, col: 1 },
                head: { row: 0, col: 4 },
            });
        });
        helix.register_command("bufro", () => {
            helix.buffer.set_readonly(helix.buffer.current_ref(), true);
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
                Some(":bufsel<ret>"),
                Some(&|app| {
                    let (view, doc) = current_ref!(app.editor);
                    let sel = doc.selection(view.id).primary();
                    assert_eq!((sel.anchor, sel.head), (1, 4), "buffer selection applied");
                }),
            ),
            (
                Some(":bufro<ret>"),
                Some(&|app| {
                    let (_, doc) = current_ref!(app.editor);
                    assert!(doc.readonly_forced, "buffer read-only gate set");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}
