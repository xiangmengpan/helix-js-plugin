//! Emacs-parity 第一批（A1/A2/A3/B1/B3）的端到端证明：
//! native 命令执行、命令 advice、buffer/filetype 局部键位、`:js` 求值、运行时选项。

use super::*;
use helix_view::current_ref;

/// A1：插件里用 `helix.command.run` 执行一个 **static** 原生命令。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_runs_native_static_command() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "abc\n")?;
    let plugin = dir.path().join("native.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("native-demo", { deps: [], permissions: { editor: true } });
        helix.register_command("native-right", () => {
            helix.command.run("move_char_right");
        });
        "#,
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin.display())),
                None,
            ),
            (
                Some(":native-right<ret>"),
                Some(&|app| {
                    let (view, doc) = current_ref!(app.editor);
                    let pos = doc
                        .selection(view.id)
                        .primary()
                        .cursor(doc.text().slice(..));
                    let line = doc.text().char_to_line(pos);
                    let col = pos - doc.text().line_to_char(line);
                    assert_eq!((line, col), (0, 1), "native move_char_right 应移动光标");
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// A2：before/after advice 在原生命令前后各跑一次。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_native_advice_before_after() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("b.txt");
    std::fs::write(&file, "abc\n")?;
    let plugin = dir.path().join("advice.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("advice-demo", { deps: [], permissions: { editor: true } });
        helix.command.advise("move_char_right", {
            before: () => { helix.var.set("advice.phase", "before"); },
            after: () => {
                helix.var.set("advice.phase", helix.var.get("advice.phase") + ",after");
            },
        });
        helix.register_command("advice-state", () => {
            helix.echo("state=" + helix.var.get("advice.phase"));
        });
        "#,
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin.display())),
                None,
            ),
            (Some("l"), None), // 全局 l = move_char_right
            (
                Some(":advice-state<ret>"),
                Some(&|app| {
                    let (status, _) = app.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "state=before,after");
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// A3：`buffer:` 局部键位只在目标 buffer 生效。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_buffer_local_keymap() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("c.txt");
    std::fs::write(&file, "abc\n")?;
    let other = dir.path().join("d.txt");
    std::fs::write(&other, "xyz\n")?;
    let plugin = dir.path().join("local.js");
    std::fs::write(
        &plugin,
        format!(
            r#"
            helix.plugin("local-demo", {{ deps: [], permissions: {{}} }});
            helix.register_command("local-hit", () => {{
                helix.echo("local-hit");
            }});
            helix.map("normal", "Y", "local-hit", {{ buffer: "{}" }});
            "#,
            file.display()
        ),
    )?;

    let mut app = AppBuilder::new().with_file(file.clone(), None).build()?;
    app.editor
        .open(&other, helix_view::editor::Action::Replace)?;
    test_key_sequences(
        &mut app,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin.display())),
                None,
            ),
            // 当前是 d.txt：Y 不该命中局部命令（未绑定 ⇒ 无事发生）
            (Some("Y"), None),
            // 切回 c.txt：Y 命中
            (Some(&format!(":open {}<ret>", file.display())), None),
            (
                Some("Y"),
                Some(&|app| {
                    let (status, _) = app.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "local-hit");
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// B1：`:js` 实时求值把结果写进状态栏。
#[tokio::test(flavor = "multi_thread")]
async fn js_eval_echoes_result() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("e.txt");
    std::fs::write(&file, "abc\n")?;
    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![(
            Some(":js 1+2<ret>"),
            Some(&|app| {
                let (status, _) = app.editor.get_status().unwrap();
                assert_eq!(status.as_ref(), "= 3");
            }),
        )],
        false,
    )
    .await?;
    Ok(())
}

/// B3：`helix.set_option` 在下一拍改到 editor 配置。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_set_option_applies() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("f.txt");
    std::fs::write(&file, "abc\n")?;
    let plugin = dir.path().join("opt.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("opt-demo", { deps: [], permissions: { editor: true } });
        helix.register_command("opt-relative", () => {
            helix.set_option("line-number", "relative");
        });
        "#,
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin.display())),
                None,
            ),
            (Some(":opt-relative<ret>"), None),
            (
                Some(":js helix.get_option(\"line-number\")<ret>"),
                Some(&|app| {
                    let (status, _) = app.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "= relative");
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}
