//! 核心调试视图（只读 buffer / Picker / 无隐藏调试键）的集成验证。

use helix_term::application::Application;
use helix_view::{current, current_ref};
use std::path::Path;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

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

/// 带最小 DAP 应答器的假会话：能回复 stopped 流程需要的 stackTrace/scopes/variables/evaluate。
fn insert_mock_session(
    app: &mut Application,
    source_path: &Path,
) -> anyhow::Result<helix_dap::registry::DebugAdapterId> {
    let registry = &mut app.session.editor.debug_adapters;
    let id = registry.reserve();
    let (client_io, adapter_io) = tokio::io::duplex(65536);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (adapter_read, mut adapter_write) = tokio::io::split(adapter_io);
    let (client, receiver) = helix_dap::Client::streams(
        Box::new(tokio::io::BufReader::new(client_read)),
        Box::new(client_write),
        None,
        id,
        None,
    )?;
    let source = source_path.to_string_lossy().into_owned();
    tokio::spawn(async move {
        let mut reader = tokio::io::BufReader::new(adapter_read);
        let mut out_seq = 1u64;
        loop {
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    break;
                }
                if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
                    len = rest.trim().parse().unwrap_or(0);
                }
            }
            if len == 0 {
                return;
            }
            let mut buf = vec![0u8; len];
            if reader.read_exact(&mut buf).await.is_err() {
                return;
            }
            let Ok(req) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                continue;
            };
            let seq = req["seq"].as_u64().unwrap_or(0);
            let command = req["command"].as_str().unwrap_or("");
            let body = match command {
                "threads" => Some(serde_json::json!({
                    "threads": [{"id": 1, "name": "main"}]
                })),
                "stackTrace" => Some(serde_json::json!({
                    "stackFrames": [{
                        "id": 100,
                        "name": "stopped_fn",
                        "source": {"name": "main.c", "path": source},
                        "line": 2,
                        "column": 1,
                        "endLine": 2,
                        "endColumn": 1
                    }],
                    "totalFrames": 1
                })),
                "scopes" => Some(serde_json::json!({
                    "scopes": [{
                        "name": "Locals",
                        "variablesReference": 10,
                        "expensive": false
                    }]
                })),
                "variables" => {
                    let reference = req["arguments"]["variablesReference"].as_u64().unwrap_or(0);
                    if reference == 10 {
                        Some(serde_json::json!({
                            "variables": [
                                {"name": "a", "value": "42", "type": "int", "variablesReference": 0},
                                {"name": "obj", "value": "{..}", "type": "struct", "variablesReference": 11}
                            ]
                        }))
                    } else {
                        Some(serde_json::json!({
                            "variables": [
                                {"name": "field", "value": "7", "type": "int", "variablesReference": 0}
                            ]
                        }))
                    }
                }
                "evaluate" => Some(serde_json::json!({
                    "result": "84",
                    "type": "int",
                    "variablesReference": 0
                })),
                "setVariable" | "setExpression" => Some(serde_json::json!({
                    "value": "99",
                    "type": "int",
                    "variablesReference": 0
                })),
                _ => Some(serde_json::json!({})),
            };
            let Some(body) = body else { continue };
            let response = serde_json::json!({
                "seq": out_seq,
                "type": "response",
                "request_seq": seq,
                "success": true,
                "command": command,
                "body": body
            });
            out_seq += 1;
            let text = response.to_string();
            let frame = format!("Content-Length: {}\r\n\r\n{}", text.len(), text);
            if adapter_write.write_all(frame.as_bytes()).await.is_err() {
                return;
            }
            let _ = adapter_write.flush().await;
        }
    });

    let config = helix_core::syntax::config::DebugAdapterConfig {
        name: "mock".to_string(),
        transport: "stdio".to_string(),
        command: "mock".to_string(),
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
    let file = dir.path().join("main.c");
    std::fs::write(&file, "foo foo\nint main(){}\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, "<esc>").await?;

    pump(&mut app, ":vsplit<ret>").await?;
    let leaves_before = app.compositor.layout_tree().leaf_ids();
    assert_eq!(leaves_before.len(), 2);
    let active_before = app.compositor.layout_tree().active();
    let focus_before = app.session.editor.views.focus;
    let id = insert_mock_session(&mut app, &file)?;

    let payload: helix_dap::Payload = serde_json::from_value(serde_json::json!({
        "type": "event",
        "event": "stopped",
        "body": { "reason": "breakpoint", "threadId": 1 }
    }))?;
    assert!(
        app.session
            .editor
            .handle_debugger_message(id, payload.clone())
            .await,
        "stopped 事件应被处理"
    );
    pump_until(
        &mut app,
        "<esc>",
        std::time::Duration::from_secs(5),
        "first stop auto-applies full layout once",
        |a| {
            let slots = helix_term::commands::debug_panel_slots(&a.session.editor);
            slots.auto_applied
                && a.compositor.layout_tree().leaf_ids().len() == leaves_before.len() + 2
        },
    )
    .await?;

    let slots = helix_term::commands::debug_panel_slots(&app.session.editor);
    let inspect_view = slots.inspect.expect("full 预设应创建 inspect 槽位");
    let inspect_leaf = app
        .compositor
        .layout_tree()
        .find_buffer_leaf_by_view_id(inspect_view)
        .expect("inspect view 应在布局叶子中");
    assert!(
        app.compositor
            .layout_tree()
            .find_terminal_leaf_by_reuse_key("dap")
            .is_some(),
        "full 预设应确保 DAP terminal 槽位"
    );
    assert_eq!(
        app.compositor.layout_tree().active(),
        active_before,
        "自动应用布局不抢焦点"
    );
    assert_eq!(
        app.session.editor.views.focus, focus_before,
        "自动应用布局不切换当前 view"
    );
    assert!(app.session.editor.is_debug_paused());

    // 后续 stop 只刷新固定槽位，不新增分屏。
    assert!(
        app.session
            .editor
            .handle_debugger_message(id, payload)
            .await
    );
    pump(&mut app, "<esc>").await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids().len(),
        leaves_before.len() + 2,
        "第二次 stop 不应增加分屏"
    );
    assert_eq!(
        app.compositor
            .layout_tree()
            .find_buffer_leaf_by_view_id(inspect_view),
        Some(inspect_leaf),
        "复用同一 inspect 叶子"
    );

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
async fn debug_layout_presets_reuse_single_inspect_leaf_and_stable_leaf_count() -> anyhow::Result<()>
{
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, "<esc>").await?;

    pump(&mut app, ":debug-layout full<ret>").await?;
    let full_leaves = app.compositor.layout_tree().leaf_ids();
    let slots = helix_term::commands::debug_panel_slots(&app.session.editor);
    let inspect_view = slots.inspect.expect("full 应创建 inspect 槽位");
    let inspect_leaf = app
        .compositor
        .layout_tree()
        .find_buffer_leaf_by_view_id(inspect_view)
        .expect("inspect 叶子");
    assert_eq!(full_leaves.len(), 3, "主编辑器 + inspect + terminal 占位");
    assert!(
        app.compositor
            .layout_tree()
            .find_terminal_leaf_by_reuse_key("dap")
            .is_some(),
        "full 应确保 terminal 槽位"
    );

    for (preset, title) in [
        ("variables", "*debug-variables*"),
        ("output", "*debug-output*"),
        ("assembly", "*debug-disassembly*"),
        ("memory", "*debug-memory*"),
        ("exceptions", "*debug-exceptions*"),
        ("full", "*debug-variables*"),
        ("output", "*debug-output*"),
    ] {
        let cmd = format!(":debug-layout {preset}<ret>");
        pump(&mut app, &cmd).await?;
        let slots = helix_term::commands::debug_panel_slots(&app.session.editor);
        let view = slots.inspect.expect("inspect 槽位应保持存在");
        assert_eq!(
            app.compositor
                .layout_tree()
                .find_buffer_leaf_by_view_id(view),
            Some(inspect_leaf),
            "切换 {preset} 应复用同一 inspect 叶子"
        );
        assert_eq!(
            app.compositor.layout_tree().leaf_ids().len(),
            full_leaves.len(),
            "切换 {preset} 不应增加/减少分屏"
        );
        let doc_id = app
            .session
            .editor
            .views
            .try_get(view)
            .expect("inspect view 存活")
            .doc;
        let name = app
            .session
            .editor
            .documents
            .get(&doc_id)
            .expect("debug doc 存活")
            .display_name()
            .to_string();
        assert_eq!(name, title, "切换 {preset} 应显示 {title}");
    }
    assert!(
        !dir.path().join(".helix").exists(),
        "布局预设不得写入项目配置"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_layout_none_closes_debug_slots_without_deleting_user_splits() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":vsplit<ret>").await?;
    let user_leaves = app.compositor.layout_tree().leaf_ids();
    assert_eq!(user_leaves.len(), 2);

    pump(&mut app, ":debug-layout full<ret>").await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids().len(), 4);
    for leaf in &user_leaves {
        assert!(
            app.compositor.layout_tree().leaf_ids().contains(leaf),
            "用户分屏 {leaf} 应保留"
        );
    }

    pump(&mut app, ":debug-layout default<ret>").await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        user_leaves,
        "none/default 只关闭调试槽位，不删用户分屏"
    );
    let slots = helix_term::commands::debug_panel_slots(&app.session.editor);
    assert!(slots.inspect.is_none());
    assert!(slots.terminal.is_none());
    assert!(
        app.compositor
            .layout_tree()
            .find_terminal_leaf_by_reuse_key("dap")
            .is_none(),
        "DAP terminal 槽位应关闭"
    );

    pump(&mut app, ":debug-layout full<ret>").await?;
    let slots = helix_term::commands::debug_panel_slots(&app.session.editor);
    let inspect_view = slots
        .inspect
        .expect("none 后再选 full 仍创建固定 inspect 槽位");
    let inspect_leaf = app
        .compositor
        .layout_tree()
        .find_buffer_leaf_by_view_id(inspect_view)
        .expect("inspect 叶子");
    let leaves_after_full = app.compositor.layout_tree().leaf_ids();
    assert_eq!(leaves_after_full.len(), 4);
    pump(&mut app, ":debug-layout output<ret>").await?;
    let slots = helix_term::commands::debug_panel_slots(&app.session.editor);
    assert_eq!(
        app.compositor
            .layout_tree()
            .find_buffer_leaf_by_view_id(slots.inspect.unwrap()),
        Some(inspect_leaf),
        "none 后重建的 inspect 槽位仍需被复用"
    );
    assert_eq!(app.compositor.layout_tree().leaf_ids(), leaves_after_full);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_layout_auto_applies_once_per_session_and_none_suppresses() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, "<esc>").await?;
    let first = insert_fake_session(&mut app)?;
    let first_public = app
        .session
        .editor
        .debug_adapters
        .public_id(first)
        .expect("public id");
    assert_eq!(app.compositor.layout_tree().leaf_ids().len(), 1);

    app.session
        .editor
        .dap_intents
        .push(helix_view::editor::DapIntent::ApplyLayout {
            preset: None,
            session: first_public,
        });
    pump(&mut app, "<esc>").await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids().len(),
        3,
        "首次 start/stop 自动应用 full（inspect + terminal）"
    );
    let slots = helix_term::commands::debug_panel_slots(&app.session.editor);
    assert!(slots.auto_applied);
    assert_eq!(slots.session, Some(first_public));
    assert_eq!(
        slots.last_preset,
        helix_view::editor::DebugLayoutPreset::Full
    );

    // 同一会话再次触发：不再应用、不新增叶子。
    app.session
        .editor
        .dap_intents
        .push(helix_view::editor::DapIntent::ApplyLayout {
            preset: None,
            session: first_public,
        });
    pump(&mut app, "<esc>").await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids().len(), 3);

    // `:debug-layout none` 关闭并抑制本会话后续自动弹出。
    pump(&mut app, ":debug-layout none<ret>").await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids().len(), 1);
    let slots = helix_term::commands::debug_panel_slots(&app.session.editor);
    assert!(slots.suppressed);
    app.session
        .editor
        .dap_intents
        .push(helix_view::editor::DapIntent::ApplyLayout {
            preset: None,
            session: first_public,
        });
    pump(&mut app, "<esc>").await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids().len(),
        1,
        "none 后同一会话不宜再自动弹出"
    );

    // 手动选择 variables 更新最近预设；新会话重置 auto_applied/suppressed 后自动应用它。
    pump(&mut app, ":debug-layout variables<ret>").await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids().len(), 2);
    app.session.editor.debug_adapters.remove_client(first);
    let second = insert_fake_session(&mut app)?;
    let second_public = app
        .session
        .editor
        .debug_adapters
        .public_id(second)
        .expect("second public id");
    app.session
        .editor
        .dap_intents
        .push(helix_view::editor::DapIntent::ApplyLayout {
            preset: None,
            session: second_public,
        });
    pump(&mut app, "<esc>").await?;
    let slots = helix_term::commands::debug_panel_slots(&app.session.editor);
    assert_eq!(slots.session, Some(second_public));
    assert!(slots.auto_applied);
    assert!(!slots.suppressed);
    assert_eq!(
        slots.last_preset,
        helix_view::editor::DebugLayoutPreset::Variables
    );
    assert_eq!(
        app.compositor.layout_tree().leaf_ids().len(),
        2,
        "新会话自动应用最近预设 variables（inspect，不额外建 terminal）"
    );
    app.session.editor.debug_adapters.remove_client(second);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_layout_command_picker_and_invalid_preset() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, "<esc>").await?;

    pump(&mut app, ":debug-layout bogus<ret>").await?;
    let status = status_text(&app);
    assert!(
        status.contains("debug-layout") && status.contains("unknown preset"),
        "{status}"
    );
    assert_eq!(app.compositor.layout_tree().leaf_ids().len(), 1);

    // 无参数打开 preset Picker，输入过滤后 Enter 直接应用。
    pump(&mut app, ":debug-layout<ret>").await?;
    let text = screen(&mut app);
    assert!(text.contains("preset"), "{text}");
    assert!(text.contains("full"), "{text}");
    assert!(text.contains("variables"), "{text}");
    assert!(text.contains("none"), "{text}");
    pump(&mut app, "output<ret>").await?;
    let slots = helix_term::commands::debug_panel_slots(&app.session.editor);
    let view = slots
        .inspect
        .expect("picker 选择 output 应创建 inspect 槽位");
    let doc_id = app.session.editor.views.get(view).doc;
    let name = app
        .session
        .editor
        .documents
        .get(&doc_id)
        .expect("output doc")
        .display_name()
        .to_string();
    assert_eq!(name, "*debug-output*");
    assert!(!dir.path().join(".helix").exists());
    Ok(())
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn debug_layout_full_opens_and_reuses_terminal_slot() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, "<esc>").await?;

    pump(&mut app, ":debug-layout full<ret>").await?;
    let slot_leaf = app
        .compositor
        .layout_tree()
        .find_terminal_leaf_by_reuse_key("dap")
        .expect("full 应确保 terminal 占位槽位");
    let leaves = app.compositor.layout_tree().leaf_ids();
    assert_eq!(leaves.len(), 3);
    assert_eq!(terminal_component_count(&mut app), 0);

    let (id, mut msg_rx) = insert_stream_session(&mut app)?;
    let st = host_state(&app);
    dispatch_run_in_terminal(&mut app, id, 1, dir.path())?;
    pump_until_run_in_terminal_reply(
        &mut app,
        &mut msg_rx,
        1,
        "runInTerminal uses full terminal slot",
        |a| dap_terminal_info(a).is_some_and(|(leaf, _, _)| leaf == slot_leaf),
    )
    .await?;
    let (leaf1, view1, pty1) = dap_terminal_info(&mut app).expect("terminal after full");
    assert_eq!(
        leaf1, slot_leaf,
        "runInTerminal 复用 full 打开的 terminal 槽位"
    );
    assert_eq!(terminal_component_count(&mut app), 1);
    assert_eq!(app.compositor.layout_tree().leaf_ids(), leaves);

    pump(&mut app, ":debug-layout variables<ret>").await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids(), leaves);
    assert_eq!(
        dap_terminal_info(&mut app),
        Some((leaf1, view1, pty1)),
        "非 full 预设保持已有 terminal 叶子不变"
    );

    pump(&mut app, ":debug-layout full<ret>").await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids(), leaves);
    assert_eq!(
        dap_terminal_info(&mut app),
        Some((leaf1, view1, pty1)),
        "再次 full 复用同一 terminal 叶子与进程"
    );

    pump(&mut app, ":debug-layout none<ret>").await?;
    assert!(
        dap_terminal_info(&mut app).is_none(),
        "none 关闭 DAP terminal 叶子"
    );
    assert_eq!(terminal_component_count(&mut app), 0);
    assert_eq!(app.compositor.layout_tree().leaf_ids(), vec![0]);
    assert!(
        helix_js::term_write_with(st.as_ref(), pty1, "").is_err(),
        "关闭 terminal 叶子应 Drop pty"
    );

    let _ = app.close().await;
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

#[tokio::test(flavor = "multi_thread")]
async fn stop_jumps_to_source_and_variables_eval_reach_native_views() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "line1\nline2\nline3\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, "<esc>").await?;
    pump(&mut app, ":vsplit<ret>").await?;
    let leaves_before = app.compositor.layout_tree().leaf_ids();
    let id = insert_mock_session(&mut app, &file)?;

    let payload: helix_dap::Payload = serde_json::from_value(serde_json::json!({
        "type": "event",
        "event": "stopped",
        "body": { "reason": "breakpoint", "threadId": 1 }
    }))?;
    assert!(
        app.session
            .editor
            .handle_debugger_message(id, payload)
            .await,
        "stopped 事件应被处理"
    );

    let (line, path) = {
        let (view, doc) = current_ref!(app.session.editor);
        (
            doc.selection(view.id)
                .primary()
                .cursor_line(doc.text().slice(..)),
            doc.path().map(|p| p.to_path_buf()),
        )
    };
    assert_eq!(
        line, 1,
        "stopped 应跳到栈帧的源码行（DAP line 2 -> 0 基 1）"
    );
    assert_eq!(path.as_deref(), Some(file.as_path()));
    let dap_status = helix_term::ui::statusline::debug_status_text(&app.session.editor)
        .expect("活跃会话应有调试状态文本");
    assert!(dap_status.contains("stopped_fn"), "{dap_status}");
    assert!(dap_status.contains("main.c:2"), "{dap_status}");
    assert!(
        status_text(&app).contains("Thread 1 stopped"),
        "{}",
        status_text(&app)
    );
    // 首次 stop 的自动布局意图在下一个事件循环泵里应用：固定 inspect + terminal 槽位，
    // 不新增超过固定槽位的叶子，也不抢焦点。
    pump(&mut app, "<esc>").await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids().len(),
        leaves_before.len() + 2,
        "首次命中停止应自动应用一次 full 布局"
    );

    // `:debug-variables` -> 原生只读 buffer（含 Locals 值）；显式命令聚焦固定 inspect 槽位。
    pump(&mut app, ":debug-variables<ret>").await?;
    pump_until(
        &mut app,
        "<esc>",
        std::time::Duration::from_secs(5),
        "variables buffer focused and shows a = 42",
        |a| {
            let text = screen(a);
            text.contains("*debug-variables*") && text.contains("a = 42 :int")
        },
    )
    .await?;
    let text = screen(&mut app);
    assert!(text.contains("*debug-variables*"), "{text}");
    assert!(text.contains("obj = {..} :struct"), "{text}");

    // `:debug-eval` -> 结果进核心 Output 日志与只读 output buffer
    pump_until(
        &mut app,
        ":debug-eval 6*7<ret>",
        std::time::Duration::from_secs(5),
        "eval result logged",
        |a| {
            a.session
                .editor
                .debug_output
                .iter()
                .any(|e| e.text.contains("6*7 = 84"))
        },
    )
    .await?;
    pump(&mut app, ":debug-output<ret>").await?;
    let text = screen(&mut app);
    assert!(text.contains("6*7 = 84"), "{text}");

    app.session.editor.debug_adapters.remove_client(id);
    Ok(())
}

/// 快照字段回归：`sessions()` / `list_breakpoints()` 的外部 JSON 字段名、类型、
/// null 行为、值与顺序必须与迁移前手拼 JSON 完全一致。
#[tokio::test(flavor = "multi_thread")]
async fn sessions_and_breakpoints_snapshot_field_shape_matches_plugin_contract(
) -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, "<esc>").await?;

    assert_eq!(
        helix_term::commands::dap_sessions_json(&app.session.editor),
        "[]"
    );
    assert_eq!(
        helix_term::commands::dap_breakpoints_json(&app.session.editor),
        "[]"
    );

    let first = insert_fake_session(&mut app)?;
    {
        let client = app
            .session
            .editor
            .debug_adapters
            .get_client_mut(first)
            .expect("first session");
        client.config.as_mut().expect("config").name = "first".to_string();
        client.language = Some("rust".to_string());
        client.remember_start(
            "launch",
            &serde_json::json!({ "program": "/opt/bin/hello" }),
        );
        let caps: helix_dap::DebuggerCapabilities = serde_json::from_value(serde_json::json!({
            "supportsConditionalBreakpoints": true,
            "supportsHitConditionalBreakpoints": true,
            "supportsLogPoints": true,
            "supportsRestartRequest": true,
            "supportsRestartFrame": true,
            "supportsStepBack": true,
            "supportsSetVariable": true,
            "supportsDataBreakpoints": true,
            "supportsTerminateRequest": true,
            "supportsModulesRequest": true,
            "supportsReadMemoryRequest": true,
            "supportsWriteMemoryRequest": true,
            "supportsDisassembleRequest": true,
            "supportsInstructionBreakpoints": true,
            "supportsLoadedSourcesRequest": true,
            "supportsBreakpointLocationsRequest": true,
            "supportsSetExpression": true,
            "supportsTerminateThreadsRequest": true,
            "supportsCompletionsRequest": true,
            "supportsExceptionInfoRequest": true,
            "exceptionBreakpointFilters": [
                {
                    "filter": "all",
                    "label": "All Exceptions",
                    "default": true,
                    "supportsCondition": true,
                    "conditionDescription": "hit count"
                },
                { "filter": "uncaught", "label": "Uncaught" }
            ]
        }))?;
        client.caps = Some(caps);
    }

    let second = insert_fake_session(&mut app)?;
    {
        let client = app
            .session
            .editor
            .debug_adapters
            .get_client_mut(second)
            .expect("second session");
        client.config.as_mut().expect("config").name = "second".to_string();
        let caps: helix_dap::DebuggerCapabilities = serde_json::from_value(serde_json::json!({
            "supportsConditionalBreakpoints": true
        }))?;
        client.caps = Some(caps);
        let thread: helix_dap::ThreadId = serde_json::from_value(serde_json::json!(1))?;
        client.thread_id = Some(thread);
        let frame: helix_dap::StackFrame = serde_json::from_value(serde_json::json!({
            "id": 100,
            "name": "main",
            "line": 3,
            "column": 5
        }))?;
        client.stack_frames.insert(thread, vec![frame]);
        client.active_frame = Some(0);
    }

    let sessions_raw = helix_term::commands::dap_sessions_json(&app.session.editor);
    let sessions_expected = serde_json::json!([
        {
            "active": false,
            "caps": {
                "breakpointLocations": true,
                "completions": true,
                "conditional": true,
                "dataBreakpoints": true,
                "disassemble": true,
                "exceptionFilters": 2,
                "exceptionInfo": true,
                "hitConditional": true,
                "instructionBreakpoints": true,
                "loadedSources": true,
                "logPoints": true,
                "memory": true,
                "modules": true,
                "restart": true,
                "restartFrame": true,
                "setExpression": true,
                "setVariable": true,
                "stepBack": true,
                "terminate": true,
                "terminateThreads": true,
                "writeMemory": true
            },
            "filters": [
                {
                    "conditionDescription": "hit count",
                    "default": true,
                    "filter": "all",
                    "label": "All Exceptions",
                    "supportsCondition": true
                },
                {
                    "conditionDescription": null,
                    "default": false,
                    "filter": "uncaught",
                    "label": "Uncaught",
                    "supportsCondition": false
                }
            ],
            "frame": null,
            "id": 1,
            "language": "rust",
            "name": "first",
            "program": "hello",
            "state": "running",
            "thread": null
        },
        {
            "active": true,
            "caps": {
                "breakpointLocations": false,
                "completions": false,
                "conditional": true,
                "dataBreakpoints": false,
                "disassemble": false,
                "exceptionFilters": 0,
                "exceptionInfo": false,
                "hitConditional": false,
                "instructionBreakpoints": false,
                "loadedSources": false,
                "logPoints": false,
                "memory": false,
                "modules": false,
                "restart": false,
                "restartFrame": false,
                "setExpression": false,
                "setVariable": false,
                "stepBack": false,
                "terminate": false,
                "terminateThreads": false,
                "writeMemory": false
            },
            "filters": [],
            "frame": { "column": 4, "id": 100, "line": 2, "name": "main" },
            "id": 2,
            "language": null,
            "name": "second",
            "program": null,
            "state": "stopped",
            "thread": 1
        }
    ]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&sessions_raw)?,
        sessions_expected
    );
    assert_eq!(
        sessions_raw,
        sessions_expected.to_string(),
        "sessions 快照的 key 顺序与值必须与旧实现一致"
    );

    let path_a = dir.path().join("a.rs");
    let path_b = dir.path().join("b.rs");
    let path_a_text = path_a.to_string_lossy().into_owned();
    let path_b_text = path_b.to_string_lossy().into_owned();
    let mut disabled = helix_view::editor::Breakpoint::new(1);
    disabled.enabled = false;
    app.session.editor.breakpoints.set(&path_a, disabled);
    let mut full = helix_view::editor::Breakpoint::new(5);
    full.column = Some(4);
    full.condition = Some("x > 0".to_string());
    full.hit_condition = Some("3".to_string());
    full.log_message = Some("x={x}".to_string());
    full.verified = true;
    full.message = Some("verified".to_string());
    full.id = Some(12);
    app.session.editor.breakpoints.set(&path_a, full);
    app.session
        .editor
        .breakpoints
        .set(&path_b, helix_view::editor::Breakpoint::new(0));

    let breakpoints_raw = helix_term::commands::dap_breakpoints_json(&app.session.editor);
    let breakpoints_expected = serde_json::json!([
        {
            "column": null,
            "condition": null,
            "enabled": false,
            "hit": null,
            "id": null,
            "line": 1,
            "log": null,
            "message": null,
            "path": path_a_text,
            "verified": false
        },
        {
            "column": 4,
            "condition": "x > 0",
            "enabled": true,
            "hit": "3",
            "id": 12,
            "line": 5,
            "log": "x={x}",
            "message": "verified",
            "path": path_a_text,
            "verified": true
        },
        {
            "column": null,
            "condition": null,
            "enabled": true,
            "hit": null,
            "id": null,
            "line": 0,
            "log": null,
            "message": null,
            "path": path_b_text,
            "verified": false
        }
    ]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&breakpoints_raw)?,
        breakpoints_expected
    );
    assert_eq!(
        breakpoints_raw,
        breakpoints_expected.to_string(),
        "breakpoints 快照的顺序、key 顺序与值必须与旧实现一致"
    );

    app.session.editor.debug_adapters.remove_client(first);
    app.session.editor.debug_adapters.remove_client(second);
    Ok(())
}

/// `runInTerminal` 优先在核心内嵌终端里启动，并把 pty pid 回给 adapter，
/// 不再要求配置外部 `[editor] terminal`。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn run_in_terminal_uses_builtin_terminal_and_replies_pid() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, "<esc>").await?;

    let registry = &mut app.session.editor.debug_adapters;
    let id = registry.reserve();
    let (client_io, adapter_io) = tokio::io::duplex(65536);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (adapter_read, adapter_write) = tokio::io::split(adapter_io);
    let (client, receiver) = helix_dap::Client::streams(
        Box::new(tokio::io::BufReader::new(client_read)),
        Box::new(client_write),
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

    let (msg_tx, mut msg_rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let _keep_write = adapter_write;
        let mut reader = tokio::io::BufReader::new(adapter_read);
        loop {
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    break;
                }
                if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
                    len = rest.trim().parse().unwrap_or(0);
                }
            }
            if len == 0 {
                return;
            }
            let mut buf = vec![0u8; len];
            if reader.read_exact(&mut buf).await.is_err() {
                return;
            }
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&buf) {
                let _ = msg_tx.send(value);
            }
        }
    });

    let host = app
        .session
        .js_host
        .as_ref()
        .expect("Application 始终持有 JS 宿主")
        .state_rc()
        .clone();
    let request = helix_view::editor::DapTerminalRequest {
        id: 1,
        adapter_id: id,
        request_seq: 77,
        command: "runInTerminal".to_string(),
        arguments: serde_json::from_value(serde_json::json!({
            "cwd": dir.path().to_string_lossy(),
            "args": ["sh", "-c", "exit 0"],
            "env": { "HELIX_DAP_TEST": "1" }
        }))?,
        console: None,
    };
    helix_term::commands::fallback_run_in_terminal(
        &mut app.session.editor,
        Some(host.as_ref()),
        request,
    );

    let terminal_type = std::any::type_name::<helix_term::ui::PluginTerminal>();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut reply = None;
    loop {
        if reply.is_none() {
            if let Ok(msg) = msg_rx.try_recv() {
                reply = Some(msg);
            }
        }
        if reply.is_some() && app.compositor.has_component(terminal_type) {
            break;
        }
        if std::time::Instant::now() >= deadline {
            anyhow::bail!(
                "等待 runInTerminal 回复/内置终端超时（reply={:?}, status={:?}）",
                reply,
                status_text(&app)
            );
        }
        run_event_loop_until_idle(&mut app).await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let reply = reply.expect("loop ensured reply exists");

    assert_eq!(reply["type"], "response", "{reply}");
    assert_eq!(reply["request_seq"], 77, "{reply}");
    assert_eq!(reply["command"], "runInTerminal", "{reply}");
    assert_eq!(reply["success"], true, "{reply}");
    assert!(
        reply["body"]["processId"].as_u64().unwrap_or(0) > 0,
        "必须回 pty 子进程 pid: {reply}"
    );
    assert!(
        app.compositor.has_component(terminal_type),
        "runInTerminal 应打开内置终端面板"
    );
    let status = status_text(&app);
    assert!(
        !status.contains("No external terminal defined"),
        "不应再要求外部终端: {status}"
    );

    app.session.editor.debug_adapters.remove_client(id);
    Ok(())
}

/// 假会话：自动回复 editor 发来的请求（如 disconnect），并把收到的所有消息转发给测试。
#[cfg(unix)]
fn insert_stream_session(
    app: &mut Application,
) -> anyhow::Result<(
    helix_dap::registry::DebugAdapterId,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
)> {
    let registry = &mut app.session.editor.debug_adapters;
    let id = registry.reserve();
    let (client_io, adapter_io) = tokio::io::duplex(65536);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (adapter_read, mut adapter_write) = tokio::io::split(adapter_io);
    let (client, receiver) = helix_dap::Client::streams(
        Box::new(tokio::io::BufReader::new(client_read)),
        Box::new(client_write),
        None,
        id,
        None,
    )?;

    let (msg_tx, msg_rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut reader = tokio::io::BufReader::new(adapter_read);
        let mut out_seq = 1u64;
        loop {
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line).await {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {}
                }
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    break;
                }
                if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
                    len = rest.trim().parse().unwrap_or(0);
                }
            }
            if len == 0 {
                return;
            }
            let mut buf = vec![0u8; len];
            if reader.read_exact(&mut buf).await.is_err() {
                return;
            }
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                continue;
            };
            if value["type"] == "request" {
                let response = serde_json::json!({
                    "seq": out_seq,
                    "type": "response",
                    "request_seq": value["seq"].as_u64().unwrap_or(0),
                    "success": true,
                    "command": value["command"].as_str().unwrap_or(""),
                    "body": serde_json::Value::Null,
                });
                out_seq += 1;
                let text = response.to_string();
                let frame = format!("Content-Length: {}\r\n\r\n{}", text.len(), text);
                if adapter_write.write_all(frame.as_bytes()).await.is_err() {
                    return;
                }
                let _ = adapter_write.flush().await;
            }
            let _ = msg_tx.send(value);
        }
    });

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
    Ok((id, msg_rx))
}

#[cfg(unix)]
fn host_state(app: &Application) -> std::rc::Rc<helix_js::host::HostState> {
    app.session
        .js_host
        .as_ref()
        .expect("Application 始终持有 JS 宿主")
        .state_rc()
        .clone()
}

/// 当前 DAP 复用键终端：（leaf id, view_id, pty_id）。
#[cfg(unix)]
fn dap_terminal_info(app: &mut Application) -> Option<(u64, u64, u64)> {
    use helix_term::ui::PluginTerminal;
    let tree = app.compositor.layout_tree();
    let leaf = tree.find_terminal_leaf_by_reuse_key("dap")?;
    let terminal = tree
        .component(leaf)?
        .as_any()
        .downcast_ref::<PluginTerminal>()?;
    Some((leaf, terminal.view_id(), terminal.pty_id()))
}

#[cfg(unix)]
fn terminal_component_count(app: &mut Application) -> usize {
    let terminal_type = std::any::type_name::<helix_term::ui::PluginTerminal>();
    app.compositor.layout_tree().count_type(terminal_type)
}

#[cfg(unix)]
fn dispatch_run_in_terminal(
    app: &mut Application,
    adapter_id: helix_dap::registry::DebugAdapterId,
    seq: u64,
    dir: &Path,
) -> anyhow::Result<()> {
    let host = host_state(app);
    let request = helix_view::editor::DapTerminalRequest {
        id: seq,
        adapter_id,
        request_seq: seq,
        command: "runInTerminal".to_string(),
        arguments: serde_json::from_value(serde_json::json!({
            "cwd": dir.to_string_lossy(),
            "args": ["sh", "-c", "sleep 30"]
        }))?,
        console: None,
    };
    helix_term::commands::fallback_run_in_terminal(
        &mut app.session.editor,
        Some(host.as_ref()),
        request,
    );
    Ok(())
}

#[cfg(unix)]
async fn pump_until_run_in_terminal_reply(
    app: &mut Application,
    msg_rx: &mut tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
    seq: u64,
    what: &str,
    mut cond: impl FnMut(&mut Application) -> bool,
) -> anyhow::Result<serde_json::Value> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut reply = None;
    loop {
        while let Ok(msg) = msg_rx.try_recv() {
            if msg["type"] == "response" && msg["request_seq"].as_u64() == Some(seq) {
                reply = Some(msg);
            }
        }
        if reply.is_some() && cond(app) {
            return Ok(reply.expect("checked above"));
        }
        if std::time::Instant::now() >= deadline {
            anyhow::bail!(
                "等待 {what} 超时（reply={:?}, status={:?}）",
                reply,
                status_text(app)
            );
        }
        run_event_loop_until_idle(app).await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

#[cfg(unix)]
async fn wait_until(
    app: &mut Application,
    what: &str,
    mut cond: impl FnMut(&mut Application) -> bool,
) -> anyhow::Result<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if cond(app) {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            anyhow::bail!("等待 {what} 超时（status={:?}）", status_text(app));
        }
        run_event_loop_until_idle(app).await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// 连续两次 `runInTerminal`：复用同一个 terminal 叶子（id/比例/焦点稳定），
/// 旧组件 Drop 清理旧 pty，不新增分屏。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn run_in_terminal_reuses_same_leaf_and_kills_old_pty() -> anyhow::Result<()> {
    use helix_term::ui::PluginTerminal;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, "<esc>").await?;
    let (id, mut msg_rx) = insert_stream_session(&mut app)?;
    let st = host_state(&app);

    dispatch_run_in_terminal(&mut app, id, 1, dir.path())?;
    let reply1 =
        pump_until_run_in_terminal_reply(&mut app, &mut msg_rx, 1, "first runInTerminal", |a| {
            dap_terminal_info(a).is_some()
        })
        .await?;
    assert_eq!(reply1["success"], true, "{reply1}");
    assert!(
        reply1["body"]["processId"].as_u64().unwrap_or(0) > 0,
        "{reply1}"
    );
    let (leaf1, view1, pty1) = dap_terminal_info(&mut app).expect("first terminal");

    let area = app.compositor.area();
    render_rows(&mut app, area);
    let rect1 = app
        .compositor
        .layout_tree()
        .leaf_rect(leaf1)
        .expect("first terminal geometry");
    let leaves1 = app.compositor.layout_tree().leaf_ids();
    assert_eq!(terminal_component_count(&mut app), 1);

    // 把焦点放回编辑器：复用替换不应该抢焦点。
    app.compositor.layout_tree().focus(0);
    assert_eq!(app.compositor.layout_tree().active(), 0);

    dispatch_run_in_terminal(&mut app, id, 2, dir.path())?;
    let reply2 =
        pump_until_run_in_terminal_reply(&mut app, &mut msg_rx, 2, "second runInTerminal", |a| {
            dap_terminal_info(a).is_some_and(|(_, view, _)| view != view1)
        })
        .await?;
    assert_eq!(reply2["success"], true, "{reply2}");
    let (leaf2, view2, pty2) = dap_terminal_info(&mut app).expect("reused terminal");

    assert_eq!(leaf2, leaf1, "复用同一个 leaf id");
    assert_ne!(view2, view1, "新终端使用新的 view_id");
    assert_ne!(pty2, pty1, "新终端使用新的 pty_id");
    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        leaves1,
        "复用不新增叶子"
    );
    assert_eq!(terminal_component_count(&mut app), 1, "旧终端组件已清理");
    render_rows(&mut app, area);
    let rect2 = app
        .compositor
        .layout_tree()
        .leaf_rect(leaf2)
        .expect("reused terminal geometry");
    assert_eq!(rect2, rect1, "位置与 split 比例保持稳定");
    assert_eq!(app.compositor.layout_tree().active(), 0, "替换不抢焦点");
    assert!(
        app.compositor.with_terminal_mut(view1, |_| ()).is_none(),
        "旧 view_id 不再可达"
    );
    assert!(
        app.compositor.with_terminal_mut(view2, |_| ()).is_some(),
        "新 view_id 可定位"
    );
    assert_eq!(
        app.compositor
            .layout_tree()
            .component(leaf2)
            .and_then(|c| c.as_any().downcast_ref::<PluginTerminal>())
            .and_then(|t| t.reuse_key().map(str::to_string))
            .as_deref(),
        Some("dap")
    );
    assert!(
        helix_js::term_write_with(st.as_ref(), pty1, "").is_err(),
        "旧 pty 应被旧组件 Drop 清理"
    );
    assert!(
        helix_js::term_write_with(st.as_ref(), pty2, "").is_ok(),
        "新 pty 应可用"
    );

    let _ = app.close().await;
    Ok(())
}

/// terminate 后再次 launch：现有 terminal 叶子上的 reuse_key 保留，下一次仍原地复用。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn terminate_then_relaunch_reuses_terminal_leaf() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, "<esc>").await?;
    let (id, mut msg_rx) = insert_stream_session(&mut app)?;
    let st = host_state(&app);

    dispatch_run_in_terminal(&mut app, id, 1, dir.path())?;
    pump_until_run_in_terminal_reply(&mut app, &mut msg_rx, 1, "first runInTerminal", |a| {
        dap_terminal_info(a).is_some()
    })
    .await?;
    let (leaf1, view1, pty1) = dap_terminal_info(&mut app).expect("first terminal");

    app.compositor.layout_tree().focus(0);
    pump(&mut app, ":debug-terminate<ret>").await?;
    wait_until(&mut app, "terminate removes session", |a| {
        a.session.editor.debug_adapters.active_id().is_none()
    })
    .await?;
    assert_eq!(
        dap_terminal_info(&mut app).map(|info| info.0),
        Some(leaf1),
        "terminate 保留 terminal 叶子及其 reuse_key"
    );
    assert_eq!(terminal_component_count(&mut app), 1);

    let (id2, mut msg_rx2) = insert_stream_session(&mut app)?;
    dispatch_run_in_terminal(&mut app, id2, 2, dir.path())?;
    pump_until_run_in_terminal_reply(&mut app, &mut msg_rx2, 2, "relaunch runInTerminal", |a| {
        dap_terminal_info(a).is_some_and(|(_, view, _)| view != view1)
    })
    .await?;
    let (leaf2, _view2, pty2) = dap_terminal_info(&mut app).expect("relaunched terminal");
    assert_eq!(leaf2, leaf1, "relaunch 复用同一 terminal 叶子");
    assert_eq!(terminal_component_count(&mut app), 1);
    assert!(
        helix_js::term_write_with(st.as_ref(), pty1, "").is_err(),
        "旧 pty 已清理"
    );
    assert!(helix_js::term_write_with(st.as_ref(), pty2, "").is_ok());

    let _ = app.close().await;
    Ok(())
}

/// 用户手动关闭 terminal 叶子后，下一次 `runInTerminal` 重新创建一个终端叶子。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn closed_terminal_leaf_is_recreated_on_next_run_in_terminal() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, "<esc>").await?;
    let (id, mut msg_rx) = insert_stream_session(&mut app)?;
    let st = host_state(&app);

    dispatch_run_in_terminal(&mut app, id, 1, dir.path())?;
    pump_until_run_in_terminal_reply(&mut app, &mut msg_rx, 1, "first runInTerminal", |a| {
        dap_terminal_info(a).is_some()
    })
    .await?;
    let (leaf1, view1, pty1) = dap_terminal_info(&mut app).expect("first terminal");

    let closed = {
        let js = app.session.js_host.as_deref_mut();
        app.compositor.close_terminal_by_view_id(view1, js)
    };
    assert!(closed, "手动关闭 terminal 叶子应成功");
    assert!(dap_terminal_info(&mut app).is_none());
    assert_eq!(terminal_component_count(&mut app), 0);
    assert!(
        helix_js::term_write_with(st.as_ref(), pty1, "").is_err(),
        "关闭叶子后旧 pty 已清理"
    );

    dispatch_run_in_terminal(&mut app, id, 2, dir.path())?;
    let reply2 = pump_until_run_in_terminal_reply(
        &mut app,
        &mut msg_rx,
        2,
        "runInTerminal after close",
        |a| dap_terminal_info(a).is_some_and(|(_, view, _)| view != view1),
    )
    .await?;
    assert_eq!(reply2["success"], true, "{reply2}");
    let (leaf2, _view2, pty2) = dap_terminal_info(&mut app).expect("recreated terminal");
    assert_ne!(leaf2, leaf1, "关闭后新建 terminal 叶子");
    assert_eq!(terminal_component_count(&mut app), 1);
    assert!(helix_js::term_write_with(st.as_ref(), pty2, "").is_ok());
    assert!(
        !status_text(&app).contains("open_terminal:"),
        "重开不应报错: {}",
        status_text(&app)
    );

    let _ = app.close().await;
    Ok(())
}

/// detach 保留终端继续运行并清除 DAP reuse_key；后续调试 launch 新建独立终端而不是替换它。
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn detach_clears_reuse_key_and_keeps_terminal_running() -> anyhow::Result<()> {
    use helix_term::ui::PluginTerminal;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.c");
    std::fs::write(&file, "int main(){}\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, "<esc>").await?;
    let (id, mut msg_rx) = insert_stream_session(&mut app)?;
    let st = host_state(&app);

    dispatch_run_in_terminal(&mut app, id, 1, dir.path())?;
    pump_until_run_in_terminal_reply(&mut app, &mut msg_rx, 1, "first runInTerminal", |a| {
        dap_terminal_info(a).is_some()
    })
    .await?;
    let (leaf1, view1, pty1) = dap_terminal_info(&mut app).expect("first terminal");

    app.compositor.layout_tree().focus(0);
    pump(&mut app, ":debug-detach<ret>").await?;
    wait_until(&mut app, "detach clears dap reuse key", |a| {
        a.compositor
            .layout_tree()
            .find_terminal_leaf_by_reuse_key("dap")
            .is_none()
    })
    .await?;
    wait_until(&mut app, "detach removes session", |a| {
        a.session.editor.debug_adapters.active_id().is_none()
    })
    .await?;

    let reuse_key = app
        .compositor
        .layout_tree()
        .component(leaf1)
        .and_then(|c| c.as_any().downcast_ref::<PluginTerminal>())
        .and_then(|t| t.reuse_key().map(str::to_string));
    assert_eq!(reuse_key, None, "detach 应清除 DAP reuse_key");
    assert!(
        app.compositor.with_terminal_mut(view1, |_| ()).is_some(),
        "detached 终端仍存在"
    );
    assert!(
        status_text(&app).contains("Detached (process keeps running)"),
        "detach 状态保持: {}",
        status_text(&app)
    );
    assert!(
        helix_js::term_write_with(st.as_ref(), pty1, "").is_ok(),
        "detached 终端进程继续运行"
    );

    // detach 后执行 none：detached 终端叶子保留运行（reuse_key 已清，不被当作 DAP 槽位关闭）。
    pump(&mut app, ":debug-layout none<ret>").await?;
    assert!(
        app.compositor.with_terminal_mut(view1, |_| ()).is_some(),
        "detached 终端叶子不应被 none 关闭"
    );
    assert_eq!(terminal_component_count(&mut app), 1);
    assert_eq!(
        app.compositor
            .layout_tree()
            .find_terminal_leaf_by_reuse_key("dap"),
        None
    );

    let (id2, mut msg_rx2) = insert_stream_session(&mut app)?;
    dispatch_run_in_terminal(&mut app, id2, 2, dir.path())?;
    let reply2 = pump_until_run_in_terminal_reply(
        &mut app,
        &mut msg_rx2,
        2,
        "runInTerminal after detach",
        |a| dap_terminal_info(a).is_some(),
    )
    .await?;
    assert_eq!(reply2["success"], true, "{reply2}");
    let (leaf2, view2, pty2) = dap_terminal_info(&mut app).expect("new dap terminal");

    assert_ne!(leaf2, leaf1, "detach 后新会话不应替换旧终端叶子");
    assert_eq!(terminal_component_count(&mut app), 2);
    assert!(
        app.compositor.with_terminal_mut(view1, |_| ()).is_some(),
        "旧 detached 终端仍保留"
    );
    assert!(
        app.compositor.with_terminal_mut(view2, |_| ()).is_some(),
        "新 DAP 终端独立存在"
    );
    assert!(
        helix_js::term_write_with(st.as_ref(), pty1, "").is_ok(),
        "旧 detached 进程未被误杀"
    );
    assert!(helix_js::term_write_with(st.as_ref(), pty2, "").is_ok());
    assert_ne!(pty2, pty1);

    let _ = app.close().await;
    Ok(())
}
