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
                    let (view, doc) = current_ref!(app.session.editor);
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
                    let (status, _) = app.session.editor.get_status().unwrap();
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
    app.session
        .editor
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
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "local-hit");
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// C2：`helix.lsp.register_server` 合并进 syntax Loader（按 filetype 反查语言）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_registers_runtime_lsp_server() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("g.txt");
    std::fs::write(&file, "abc\n")?;
    let plugin = dir.path().join("server.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("server-demo", { deps: [], permissions: { editor: true } });
        helix.register_command("reg-lsp", () => {
            helix.lsp.register_server({
                name: "fake-ls",
                command: "fake-ls-binary",
                args: ["--stdio"],
                filetypes: ["rs"],
                root_markers: [".fake-root"],
            });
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
            (Some(":reg-lsp<ret>"), None),
            (
                Some(":js helix.cwd()<ret>"),
                Some(&|app| {
                    let loader = app.session.editor.syn_loader.load();
                    let cfg = loader
                        .language_server_configs()
                        .get("fake-ls")
                        .expect("runtime server 应合并进 Loader");
                    assert_eq!(cfg.command, "fake-ls-binary");
                    assert_eq!(cfg.args, vec!["--stdio"]);
                    let rust = loader
                        .language_configs()
                        .find(|c| c.language_id == "rust")
                        .expect("rust language");
                    assert!(
                        rust.language_servers.iter().any(|s| s.name == "fake-ls"),
                        "rust 应挂上 fake-ls"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// C2：卸载插件时，它注册的运行时 server 也要一起回收。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_unload_removes_runtime_lsp_server() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("h.txt");
    std::fs::write(&file, "abc\n")?;
    let plugin = dir.path().join("server_unload.js");
    std::fs::write(
        &plugin,
        r#"
        helix.plugin("server-unload", { deps: [], permissions: { editor: true } });
        helix.register_command("reg-lsp-unload", () => {
            helix.lsp.register_server({
                name: "fake-unload-ls",
                command: "fake-ls-binary",
                language: "rust",
            });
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
            (Some(":reg-lsp-unload<ret>"), None),
            (
                Some(":plugin-unload server-unload<ret>"),
                Some(&|app| {
                    let loader = app.session.editor.syn_loader.load();
                    assert!(
                        !loader
                            .language_server_configs()
                            .contains_key("fake-unload-ls"),
                        "unload 后运行时 server 应从 Loader 消失"
                    );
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
                let (status, _) = app.session.editor.get_status().unwrap();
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
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "= relative");
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}
