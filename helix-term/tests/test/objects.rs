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

// Phase 2: window 引用来自每帧窗口快照；selection 写入按 ViewId 精确落到那个窗口。
#[tokio::test(flavor = "multi_thread")]
async fn object_window_selection_and_identity() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("window.txt");
    std::fs::write(&file, "hello window\nsecond line\n")?;
    let plugin_path = dir.path().join("window.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("winsel", () => {
            const w = helix.window.current();
            if (!w) throw new Error("no current window");
            const b = helix.buffer.current_ref();
            const d = helix.window.describe(w);
            if (d.buffer_id !== b.id) throw new Error("window buffer mismatch");
            helix.window.set_selection(w, {
                anchor: { row: 0, col: 2 },
                head: { row: 0, col: 5 },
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
                Some(":winsel<ret>"),
                Some(&|app| {
                    let (view, doc) = current_ref!(app.editor);
                    let sel = doc.selection(view.id).primary();
                    assert_eq!((sel.anchor, sel.head), (2, 5), "window selection applied");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

// Phase 2: window.set_buffer 走 UiRequest，能把同一个 View 切回保存的 buffer。
#[tokio::test(flavor = "multi_thread")]
async fn object_window_set_buffer_switches_view() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let first = dir.path().join("first.txt");
    let second = dir.path().join("second.txt");
    std::fs::write(&first, "first\n")?;
    std::fs::write(&second, "second\n")?;
    let plugin_path = dir.path().join("switch.js");
    std::fs::write(
        &plugin_path,
        format!(
            r#"
        helix.register_command("winopen", () => {{
            globalThis.savedWindow = helix.window.current();
            globalThis.savedBuffer = helix.buffer.current_ref();
            helix.open_file("{}");
        }});
        helix.register_command("winswitch", () => {{
            helix.window.set_buffer(globalThis.savedWindow, globalThis.savedBuffer);
        }});
        "#,
            second.display()
        ),
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(first.clone(), None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                None,
            ),
            (
                Some(":winopen<ret>"),
                Some(&|app| {
                    let (_, doc) = current_ref!(app.editor);
                    assert_eq!(doc.path(), Some(second.as_path()), "open_file switched");
                }),
            ),
            (
                Some(":winswitch<ret>"),
                Some(&|app| {
                    let (_, doc) = current_ref!(app.editor);
                    assert_eq!(
                        doc.path(),
                        Some(first.as_path()),
                        "window.set_buffer switched back"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

// Phase 3: native 命令由 Application 启动时注入；JS 命令可 define/run，
// native 命令走 helix.command.run 必须明确拒绝。
#[tokio::test(flavor = "multi_thread")]
async fn object_command_registry_has_native_and_js_commands() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("command.txt");
    std::fs::write(&file, "hello command\n")?;
    let plugin_path = dir.path().join("command.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("cmdcheck", () => {
            const write = helix.command.get("write");
            if (!write || write.source !== "native") throw new Error("native write missing");
            const alias = helix.command.get("w");
            if (!alias || alias.name !== "write") throw new Error("native alias missing");
            if (helix.command.list().some((c) => c.name.startsWith("__mapped_"))) {
                throw new Error("hidden command leaked");
            }

            let rejected = false;
            try { helix.command.run("write"); } catch { rejected = true; }
            if (!rejected) throw new Error("native command run should be rejected");

            helix.command.define("my-command", () => {
                helix.buffer.set_selection(helix.buffer.current_ref(), {
                    anchor: { row: 0, col: 1 },
                    head: { row: 0, col: 4 },
                });
            }, "my command");
            const info = helix.command.get("my-command");
            if (!info || info.source !== "plugin" || info.doc !== "my command") {
                throw new Error("js command metadata mismatch");
            }
            helix.command.run("my-command");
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
                Some(":cmdcheck<ret>"),
                Some(&|app| {
                    let (view, doc) = current_ref!(app.editor);
                    let sel = doc.selection(view.id).primary();
                    assert_eq!((sel.anchor, sel.head), (1, 4), "js command defined and run");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}
