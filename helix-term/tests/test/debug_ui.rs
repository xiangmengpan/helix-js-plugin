//! 核心调试视图（只读 buffer / Picker / 无隐藏调试键）的集成验证。

use helix_term::application::Application;
use helix_view::{current, current_ref};

use super::*;

fn screen(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 120, 40)).join("\n")
}

fn insert_fake_session(
    app: &mut Application,
) -> anyhow::Result<helix_dap::registry::DebugAdapterId> {
    let registry = &mut app.session.editor.debug_adapters;
    let id = registry.reserve();
    let (client_io, _adapter_io) = tokio::io::duplex(4096);
    let (read, write) = tokio::io::split(client_io);
    let (client, receiver) = helix_dap::Client::streams(
        Box::new(tokio::io::BufReader::new(read)),
        Box::new(write),
        None,
        id,
        None,
    )?;
    let config = helix_core::syntax::config::DebugAdapterConfig {
        name: "fake".to_string(),
        transport: "stdio".to_string(),
        command: String::new(),
        args: Vec::new(),
        port_arg: None,
        default_console: None,
        templates: Vec::new(),
        quirks: Default::default(),
    };
    registry.insert_client(id, client, receiver, &config, true)?;
    Ok(id)
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_output_buffer_renders_core_log_and_clears() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, "<esc>").await?;

    app.session
        .editor
        .push_debug_output(1, "console", "hello debug\nsecond line\n");
    pump(&mut app, ":debug-output<ret>").await?;

    let text = screen(&mut app);
    assert!(text.contains("[#1 console] hello debug"), "{text}");
    assert!(text.contains("[#1 console] second line"), "{text}");
    let (_, doc) = current_ref!(app.session.editor);
    assert_eq!(doc.display_name(), "*debug-output*");
    assert!(doc.readonly_forced, "调试视图必须是强制只读");

    pump(&mut app, ":debug-output-clear<ret>").await?;
    let text = screen(&mut app);
    assert!(text.contains("(no debug output)"), "{text}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_variables_buffer_is_readonly_and_commands_use_cursor_node() -> anyhow::Result<()> {
    use helix_term::debug_ui::{
        self, DebugVariablesUi, VarKind, VarNode, VARIABLES_KEY, VARIABLES_TITLE,
    };
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, "<esc>").await?;

    let text = "Debug Variables (read-only)\n\n▸ obj = 42 :int\n";
    debug_ui::open_debug_view(
        &mut app.session.editor,
        VARIABLES_KEY,
        VARIABLES_TITLE,
        text,
        true,
    )
    .expect("打开变量 buffer");
    debug_ui::set_variables_ui(
        &app.session.editor,
        DebugVariablesUi {
            nodes: vec![VarNode {
                name: "obj".into(),
                value: "42".into(),
                ty: "int".into(),
                variables_reference: 1,
                parent_ref: None,
                parent_name: Some("obj".into()),
                path: "scope:Locals/obj".into(),
                depth: 1,
                kind: VarKind::Variable,
                has_children: true,
                expanded: false,
            }],
            line_nodes: vec![None, None, Some(0), None],
            expanded: Default::default(),
            frame_id: Some(1),
        },
    );
    {
        let (view, doc) = current!(app.session.editor);
        assert_eq!(doc.display_name(), "*debug-variables*");
        assert!(doc.readonly_forced);
        let pos = doc.text().line_to_char(2);
        doc.set_selection(view.id, helix_core::Selection::point(pos));
    }
    assert_eq!(
        debug_ui::node_at_cursor(&app.session.editor).map(|n| n.name),
        Some("obj".to_string())
    );
    pump(&mut app, ":debug-copy-value<ret>").await?;
    assert!(
        status_text(&app).contains("已复制: 42"),
        "{}",
        status_text(&app)
    );
    let copied: String = app
        .session
        .editor
        .registers
        .read('"', &app.session.editor)
        .map(|v| v.map(|s| s.into_owned()).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default();
    assert_eq!(copied, "42");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_session_does_not_change_layout_or_steal_normal_keys() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "foo foo\n")?;
    let mut app = AppBuilder::new().with_file(a.as_path(), None).build()?;
    helpers::run_event_loop_until_idle(&mut app).await;

    pump(&mut app, ":vsplit<ret>").await?;
    let leaves_before = app.compositor.layout_tree().leaf_ids();
    assert_eq!(leaves_before.len(), 2);
    let id = insert_fake_session(&mut app)?;
    // 伪造"暂停"状态：普通模式按键仍必须是 Helix 语义。
    if let Some(client) = app.session.editor.debug_adapters.get_client_mut(id) {
        let tid: helix_dap::ThreadId = serde_json::from_value(serde_json::json!(1))?;
        client.thread_id = Some(tid);
        client.active_frame = Some(0);
    }
    pump(&mut app, "<esc>").await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        leaves_before,
        "有调试会话不能自动改分屏布局"
    );
    assert!(app.session.editor.is_debug_paused());

    // `n` 是搜索下一个，不是 dap_next：先搜 foo，把光标移到别处再按 n。
    pump(&mut app, "/foo<ret>").await?;
    let (first, first_text) = {
        let (view, doc) = current_ref!(app.session.editor);
        let sel = doc.selection(view.id).primary();
        (
            sel.from(),
            doc.text().slice(sel.from()..sel.to()).to_string(),
        )
    };
    assert_eq!(first_text, "foo", "搜索应选中匹配文本");
    pump(&mut app, "l").await?;
    pump(&mut app, "n").await?;
    let (after, after_text) = {
        let (view, doc) = current_ref!(app.session.editor);
        let sel = doc.selection(view.id).primary();
        (
            sel.from(),
            doc.text().slice(sel.from()..sel.to()).to_string(),
        )
    };
    assert_eq!(after_text, "foo", "n 应选中下一次匹配");
    assert_ne!(after, first, "n 应在匹配间移动，而不是 dap_next");
    assert!(
        !app.session.editor.dap_intents.iter().any(
            |i| matches!(i, helix_view::editor::DapIntent::Request { kind, .. } if kind == "next")
        ),
        "n 不能触发 dap_next"
    );
    app.session.editor.debug_adapters.remove_client(id);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn breakpoints_picker_lists_and_jumps() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("bp.txt");
    std::fs::write(&file, "one\ntwo\nthree\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, "<esc>").await?;
    pump(&mut app, "j").await?;
    pump(&mut app, ":debug-toggle-breakpoint<ret>").await?;
    pump(&mut app, ":debug-breakpoints<ret>").await?;
    let text = screen(&mut app);
    assert!(text.contains("bp.txt:2"), "{text}");
    assert!(text.contains("●"), "picker 应显示断点标记: {text}");
    pump(&mut app, "<ret>").await?;
    let line = {
        let (view, doc) = current_ref!(app.session.editor);
        doc.selection(view.id)
            .primary()
            .cursor_line(doc.text().slice(..))
    };
    assert_eq!(line, 1, "Enter 应跳到断点所在行（0 起始 1）");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_debug_workspace_command_is_unknown() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("x.txt");
    std::fs::write(&file, "x\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, ":debug-workspace<ret>").await?;
    let status = status_text(&app);
    assert!(
        status.to_lowercase().contains("no such")
            || status.contains("not found")
            || status.contains("未知"),
        "旧命令应明确报不存在: {status}"
    );
    Ok(())
}
