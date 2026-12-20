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
    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        leaves_before,
        "命中停止不改变分屏布局"
    );

    // `:debug-variables` -> 原生只读 buffer（含 Locals 值）
    pump_until(
        &mut app,
        ":debug-variables<ret>",
        std::time::Duration::from_secs(5),
        "variables buffer shows a = 42",
        |a| screen(a).contains("a = 42 :int"),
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
