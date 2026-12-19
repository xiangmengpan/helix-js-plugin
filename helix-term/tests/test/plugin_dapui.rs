//! 内置插件 `dapui` 的 UI 行为（不需要真 debug adapter）。
//!
//! 用 `render_rows` 读**真实渲染结果**（不是进程内 pty、不是抓屏），断言：
//! 底部面板的 tab 条、REPL 输入路径、Output 空态。

use super::*;

fn dapui_plugin() -> String {
    repo_plugin("dapui/plugin.js").display().to_string()
}

fn screen(app: &mut helix_term::application::Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 120, 40)).join("\n")
}

/// 面板里的 `?` 走 `helix.run_command("keys")`；核心回退必须真的打开 `:keys`
/// picker，而不是在 `onKey` 里报 "is not registered"。
#[tokio::test(flavor = "multi_thread")]
async fn help_key_opens_core_keys_picker() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("help.txt");
    std::fs::write(&a, "AAA\n")?;
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", dapui_plugin())).await?;
    assert!(
        !app.session
            .editor
            .get_status()
            .is_some_and(|(_, s)| *s == helix_core::diagnostic::Severity::Error),
        "dapui 加载失败: {:?}",
        app.session.editor.get_status()
    );
    let _ = screen(&mut app);
    pump(&mut app, ":dapui-output<ret>").await?;
    pump(&mut app, ":dapui-focus bottom<ret>").await?;
    let text = screen(&mut app);
    assert!(
        app.session.editor.debug_panel_focus,
        "`:dapui-focus bottom` 后底栏应聚焦:\n{text}\nstatus={:?}",
        app.session.editor.get_status()
    );
    pump(&mut app, "?").await?;

    let text = screen(&mut app);
    assert!(
        text.contains("── direct ──") && text.contains("key"),
        "`?` 应打开核心 `:keys` picker: {text}"
    );
    assert!(
        !text.contains("is not registered"),
        "`?` 不应再报 run_command 未注册: {text}"
    );

    // 面板 F10：`helix.run_command("dap_next")` 同一条 native 回退。
    pump(&mut app, "<esc>").await?;
    pump(&mut app, "F10").await?;
    let text = screen(&mut app);
    assert!(
        !text.contains("is not registered") && !text.contains("onKey 出错"),
        "面板 F10 不应再报 run_command 未注册: {text}"
    );
    Ok(())
}

/// `:plugin-reload` 也要能重新加载 `./lib/*` 模块：相对路径基准不能被丢掉。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_reload_keeps_relative_lib_modules() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("reload.txt");
    std::fs::write(&a, "AAA\n")?;
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", dapui_plugin())).await?;
    let _ = screen(&mut app);
    pump(&mut app, ":plugin-reload dapui<ret>").await?;
    let text = screen(&mut app);
    assert!(
        text.contains("plugin 'dapui' reloaded") && !text.contains("relative path outside"),
        "`:plugin-reload dapui` 应重载相对模块: {text}"
    );
    pump(&mut app, ":dapui-output<ret>").await?;
    pump(&mut app, ":dapui-focus bottom<ret>").await?;
    let _ = screen(&mut app);
    pump(&mut app, "?").await?;
    let text = screen(&mut app);
    assert!(
        text.contains("── direct ──") && !text.contains("is not registered"),
        "reload 后 `?` 仍应打开 keys picker: {text}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn bottom_panel_has_repl_and_output_tabs() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", dapui_plugin())).await?;
    // 先渲染一次：面板的几何按 `compositor.area` 算（size/总行数），
    // 不先把 area 定下来，面板会按默认面积算出极小的比例（测试会看出 4 行）。
    let _ = screen(&mut app);
    pump(&mut app, ":dapui-repl<ret>").await?;

    let text = screen(&mut app);
    assert!(text.contains("REPL"), "底部面板应有 REPL tab: {text}");
    assert!(text.contains("Output"), "底部面板应有 Output tab: {text}");
    assert!(
        text.contains("no session"),
        "没有会话时徽标要说清（不许空白）: {text}"
    );
    Ok(())
}

/// `:dapui-output` 也能开同一个底部面板并切到 Output tab（tab 条是真渲染的）。
///
/// 注：REPL 输入 / Output 环形缓冲等**逻辑**在 `plugins/dapui/tests/dapui.test.js` 里用
/// node 断言（那里能精确控制状态）；这里只证明"在真引擎里插件能开面板并画出 tab 条"。
/// 不在这里断言面板内的行——面板高度由核心按 `size/视口行数` 算，测试环境视口与面板
/// 几何都不稳定，断行数只会带来假红。
#[tokio::test(flavor = "multi_thread")]
async fn output_command_opens_bottom_panel() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", dapui_plugin())).await?;
    pump(&mut app, ":dapui-output<ret>").await?;
    let text = screen(&mut app);
    assert!(text.contains("▸Output"), "Output tab 应处于激活态: {text}");
    assert!(text.contains("REPL"), "同一面板里另一个 tab 也在: {text}");
    Ok(())
}

/// 暂停时的调试单键只在 dapui 面板聚焦时生效（编辑器聚焦时 `n` 仍是搜索）。
///
/// 这里不需要真 adapter：只验证 Compositor 每帧同步的 `debug_panel_focus`，
/// 它正是 `Editor::debug_keys_active()` 的焦点条件。
#[tokio::test(flavor = "multi_thread")]
async fn dapui_focus_toggles_debug_key_scope() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", dapui_plugin())).await?;
    let _ = screen(&mut app);
    pump(&mut app, ":dapui-repl<ret>").await?;
    pump(&mut app, ":dapui-focus bottom<ret>").await?;
    let _ = screen(&mut app);
    assert!(
        app.session.editor.debug_panel_focus,
        "底部面板聚焦时 debug_panel_focus 应为 true"
    );

    // 面板关掉后焦点回编辑器：调试单键必须关闭（n 恢复为搜索）。
    pump(&mut app, ":dapui-close<ret>").await?;
    let _ = screen(&mut app);
    assert!(
        !app.session.editor.debug_panel_focus,
        "面板关闭后调试单键必须关闭（n 恢复为搜索）"
    );
    Ok(())
}

/// `space G h` = hydra：按需弹出单键调试菜单（没有会话也能开，给 launch）。
#[tokio::test(flavor = "multi_thread")]
async fn space_g_h_opens_debug_hydra() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", dapui_plugin())).await?;
    let _ = screen(&mut app);
    pump(&mut app, "<space>Gh").await?;
    let text = screen(&mut app);
    assert!(
        text.contains("Debug hydra") && text.contains("launch"),
        "space G h 应打开 hydra 菜单: {text}"
    );
    Ok(())
}

/// dapui scope：Esc 不退回编辑器；JS 未处理的键被吞掉（不再误改 buffer）；`:` 仍放行。
#[tokio::test(flavor = "multi_thread")]
async fn dapui_consumes_unmapped_and_esc_stays() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", dapui_plugin())).await?;
    let _ = screen(&mut app);

    pump(&mut app, ":dapui-focus tree<ret>").await?;
    let _ = screen(&mut app);
    assert_eq!(
        app.compositor.top_plugin_scope().as_deref(),
        Some("dapui"),
        "焦点应在 dapui 树"
    );

    // `d` 不在面板 scope 里：必须被吞掉，不能落到编辑器删字符。
    pump(&mut app, "d").await?;
    let text = screen(&mut app);
    assert!(text.contains("AAA"), "未定义键不应修改 buffer: {text}");

    // Esc 无动作：焦点仍留在 dapui。
    pump(&mut app, "<esc>").await?;
    let _ = screen(&mut app);
    assert_eq!(
        app.compositor.top_plugin_scope().as_deref(),
        Some("dapui"),
        "Esc 不应退回编辑器"
    );

    // `:` 是 passthrough：命令仍能在面板里执行。
    pump(&mut app, ":dapui-output<ret>").await?;
    let text = screen(&mut app);
    assert!(text.contains("▸Output"), "面板里 `:` 应能执行命令: {text}");
    Ok(())
}

/// `runInTerminal` 事件：dapui 按需打开 Terminal 页，用 argv 起 pty。
/// 不需要真 adapter：手工把一个 DapTerminalRequest 放进 Editor 队列。
#[cfg(not(windows))]
#[tokio::test(flavor = "multi_thread")]
async fn run_in_terminal_event_opens_terminal_page() -> anyhow::Result<()> {
    use helix_view::editor::DapTerminalRequest;
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", dapui_plugin())).await?;

    let adapter_id = app.session.editor.debug_adapters.reserve();
    let public = app
        .session
        .editor
        .debug_adapters
        .public_id(adapter_id)
        .unwrap();
    app.session
        .editor
        .dap_terminal_requests
        .push(DapTerminalRequest {
            id: public,
            adapter_id,
            request_seq: 7,
            command: "runInTerminal".to_string(),
            arguments: helix_dap::requests::RunInTerminalArguments {
                kind: Some("integrated".to_string()),
                title: Some("Debuggee".to_string()),
                cwd: dir.path().to_string_lossy().into_owned(),
                args: vec![
                    "/bin/sh".to_string(),
                    "-c".to_string(),
                    "echo run-in-terminal".to_string(),
                ],
                env: None,
                args_can_be_interpreted_by_shell: None,
            },
            console: None,
        });
    let _ = pump(&mut app, "<esc>").await?;
    let text = screen(&mut app);
    assert!(
        text.contains("Terminal"),
        "runInTerminal 应打开 dapui Terminal 页:\n{text}\nstatus={:?}",
        app.session.editor.get_status()
    );
    let _ = app.close().await;
    Ok(())
}
