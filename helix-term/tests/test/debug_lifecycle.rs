//! `mock_dap` 的完整 DAP 生命周期回归：
//! initialize -> initialized -> launch/configurationDone -> stopped ->
//! threads/stackTrace/scopes/variables/evaluate -> next -> stopped ->
//! continue -> stopped -> terminate。
//!
//! 场景与响应由 `mock_dap lifecycle` 提供；请求流水写到临时文件，用来钉住顺序稳定。

use helix_term::application::Application;
use serde_json::Value;
use std::time::Duration;

use super::*;

const BUDGET: Duration = Duration::from_secs(15);

fn eval_js(app: &mut Application, expr: &str) -> String {
    app.session
        .js_host
        .as_mut()
        .expect("Application 始终持有 JS 宿主")
        .eval(expr)
        .unwrap_or_else(|e| panic!("eval `{expr}` failed: {e}"))
}

fn js_json(app: &mut Application, expr: &str) -> anyhow::Result<Value> {
    let text = eval_js(app, &format!("JSON.stringify({expr})"));
    Ok(serde_json::from_str(&text)?)
}

fn lifecycle_loader(extra_args: &[String]) -> helix_core::syntax::Loader {
    let mut args = vec!["lifecycle".to_string()];
    args.extend(extra_args.iter().cloned());
    let toml = format!(
        r#"
[[language]]
name = "mockdap"
scope = "source.mockdap"
file-types = ["mockdap"]

[language.debugger]
name = "mock-dap"
transport = "stdio"
command = "{bin}"
args = {args}

[[language.debugger.templates]]
name = "lifecycle"
request = "launch"
args = {{}}
"#,
        bin = mock_dap_bin(),
        args = serde_json::to_string(&args).unwrap(),
    );
    test_syntax_loader(Some(toml))
}

fn load_plugin(app: &mut Application, src: &str) -> anyhow::Result<()> {
    let st = app
        .session
        .js_host
        .as_ref()
        .expect("Application 始终持有 JS 宿主")
        .state_rc()
        .clone();
    helix_js::load_script_named(&st, "<dap-lifecycle-test>", src)
        .map_err(|e| anyhow::anyhow!("script load: {e}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn mock_dap_lifecycle_covers_launch_stop_inspect_step_continue_terminate(
) -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.mockdap");
    std::fs::write(&file, "line1\nline2\nline3\nline4\n")?;
    let trace = dir.path().join("requests.trace");
    let loader = lifecycle_loader(&[trace.to_string_lossy().into_owned()]);
    let mut app = AppBuilder::new()
        .with_file(file.clone(), None)
        .with_lang_loader(loader)
        .build()?;
    pump(&mut app, "<esc>").await?;

    let path = file.to_string_lossy().into_owned();
    let path_js = serde_json::to_string(&path)?;
    let script = r#"
helix.plugin("<dap-lifecycle-test>", { deps: [], permissions: { process: true } });
globalThis.__dap_events = [];
globalThis.__bp_state = "pending";
globalThis.__launch_state = "pending";
globalThis.__probe = null;
globalThis.__after_next = "pending";
globalThis.__after_step = null;
globalThis.__after_continue = "pending";
globalThis.__after_continue_probe = null;

helix.on("dap-session", (e) => { globalThis.__dap_events.push("session:" + e.kind); });
helix.on("dap-stopped", (e) => {
  globalThis.__dap_events.push("stopped:" + e.reason + "@" + e.thread_id);
});
helix.on("dap-continued", (e) => {
  globalThis.__dap_events.push("continued:" + e.thread_id);
});
helix.on("dap-terminated", (e) => { globalThis.__dap_events.push("terminated"); });

helix.register_command("dap-set-bp", () => {
  helix.dap.set_breakpoint(__PATH__, 1).then(
    () => { globalThis.__bp_state = "ok"; },
    (e) => { globalThis.__bp_state = "err:" + String(e); }
  );
});

helix.register_command("dap-launch-lifecycle", () => {
  helix.dap.launch("lifecycle", { program: __PATH__ }).then(
    (r) => { globalThis.__launch = r; globalThis.__launch_state = "ok"; },
    (e) => { globalThis.__launch_state = "err:" + String(e); }
  );
});

helix.register_command("dap-probe", async () => {
  try {
    const threads = await helix.dap.threads();
    const frames = await helix.dap.stack_frames(1);
    const scopes = await helix.dap.scopes(100);
    const vars = await helix.dap.variables(10);
    const child = await helix.dap.variables(11);
    const ev = await helix.dap.eval("a + 1", 100);
    globalThis.__probe = { ok: true, threads, frames, scopes, vars, child, ev };
  } catch (e) {
    globalThis.__probe = { ok: false, error: String(e) };
  }
});

helix.register_command("dap-next", () => {
  helix.dap.next().then(
    () => { globalThis.__after_next = "ok"; },
    (e) => { globalThis.__after_next = "err:" + String(e); }
  );
});

helix.register_command("dap-frame-probe", async () => {
  try {
    const frames = await helix.dap.stack_frames(1);
    globalThis.__after_step = { ok: true, frames };
  } catch (e) {
    globalThis.__after_step = { ok: false, error: String(e) };
  }
});

helix.register_command("dap-continue", () => {
  helix.dap.continue().then(
    () => { globalThis.__after_continue = "ok"; },
    (e) => { globalThis.__after_continue = "err:" + String(e); }
  );
});

helix.register_command("dap-continue-probe", async () => {
  try {
    const frames = await helix.dap.stack_frames(1);
    globalThis.__after_continue_probe = { ok: true, frames };
  } catch (e) {
    globalThis.__after_continue_probe = { ok: false, error: String(e) };
  }
});
"#;
    let script = script.replace("__PATH__", &path_js);
    load_plugin(&mut app, &script)?;

    // 先设断点（无会话时只写本地表），launch 后 `initialized` 会把它重放给 adapter。
    pump_until(
        &mut app,
        ":dap-set-bp<ret>",
        BUDGET,
        "local breakpoint is set",
        |a| eval_js(a, "globalThis.__bp_state") == "ok",
    )
    .await?;
    assert!(
        app.session.editor.breakpoints.get(&file, 1).is_some(),
        "断点应写入本地表 row 1"
    );

    pump_until(
        &mut app,
        ":dap-launch-lifecycle<ret>",
        BUDGET,
        "launch settles and initial stopped event arrives",
        |a| {
            eval_js(
                a,
                "globalThis.__launch_state !== 'pending' && (globalThis.__launch_state !== 'ok' || globalThis.__dap_events.indexOf('stopped:breakpoint@1') >= 0)",
            ) == "true"
        },
    )
    .await?;
    assert_eq!(
        eval_js(&mut app, "globalThis.__launch_state"),
        "ok",
        "launch 应成功: {}",
        eval_js(&mut app, "globalThis.__launch_state")
    );
    let launch = js_json(&mut app, "globalThis.__launch")?;
    assert_eq!(launch["name"], "mock-dap", "{launch}");
    assert_eq!(launch["language"], "mockdap", "{launch}");
    assert!(launch["id"].as_u64().unwrap_or(0) >= 1, "{launch}");

    assert!(
        app.session.editor.is_debug_paused(),
        "initial stopped 应让编辑器处于暂停态"
    );
    let status = status_text(&app);
    assert!(
        status.contains("Thread 1 stopped because of breakpoint"),
        "initial stop status: {status}"
    );
    let dap_status = helix_term::ui::statusline::debug_status_text(&app.session.editor)
        .expect("活跃会话应有调试状态文本");
    assert!(dap_status.contains("stopped_fn"), "{dap_status}");
    assert!(dap_status.contains("main.mockdap:2"), "{dap_status}");

    {
        let (view, doc) = helix_view::current_ref!(app.session.editor);
        assert_eq!(doc.path(), Some(file.as_path()));
        let line = doc
            .selection(view.id)
            .primary()
            .cursor_line(doc.text().slice(..));
        assert_eq!(
            line, 1,
            "stopped 应跳到 stack frame 的源码行（1 起始行 2 -> 0 起始行 1）"
        );
    }

    // initialized 重放 setBreakpoints 后，回填 id/verified 应落到断点表。
    let bp = app
        .session
        .editor
        .breakpoints
        .get(&file, 1)
        .expect("断点仍在本地表");
    assert!(bp.verified, "mock 回包 verified 应回填断点表");
    assert_eq!(bp.id, Some(1), "mock 回包 id 应回填断点表");

    // 查询线程/栈帧/作用域/变量/求值。
    pump_until(
        &mut app,
        ":dap-probe<ret>",
        BUDGET,
        "threads/stack/scopes/variables/evaluate probe settles",
        |a| eval_js(a, "globalThis.__probe !== null") == "true",
    )
    .await?;
    let probe = js_json(&mut app, "globalThis.__probe")?;
    assert_eq!(probe["ok"], true, "{probe}");
    assert_eq!(probe["threads"][0]["id"], 1);
    assert_eq!(probe["threads"][0]["name"], "main");
    assert_eq!(probe["frames"][0]["id"], 100);
    assert_eq!(probe["frames"][0]["name"], "stopped_fn");
    assert_eq!(probe["frames"][0]["source"], path.as_str());
    assert_eq!(probe["frames"][0]["line"], 1);
    assert_eq!(probe["frames"][0]["column"], 0);
    assert_eq!(probe["scopes"][0]["name"], "Locals");
    assert_eq!(probe["scopes"][0]["variablesReference"], 10);
    assert_eq!(probe["vars"][0]["name"], "a");
    assert_eq!(probe["vars"][0]["value"], "42");
    assert_eq!(probe["vars"][0]["type"], "int");
    assert_eq!(probe["vars"][1]["name"], "obj");
    assert_eq!(probe["vars"][1]["value"], "{..}");
    assert_eq!(probe["vars"][1]["variablesReference"], 11);
    assert_eq!(probe["child"][0]["name"], "field");
    assert_eq!(probe["child"][0]["value"], "7");
    assert_eq!(probe["ev"]["result"], "43");
    assert_eq!(probe["ev"]["type"], "int");

    // next -> 第二个 stopped 事件（reason=step），栈帧切到 stepped_fn:3。
    pump_until(
        &mut app,
        ":dap-next<ret>",
        BUDGET,
        "next settles and step stopped event arrives",
        |a| {
            eval_js(
                a,
                "globalThis.__after_next !== 'pending' && (globalThis.__after_next !== 'ok' || globalThis.__dap_events.indexOf('stopped:step@1') >= 0)",
            ) == "true"
        },
    )
    .await?;
    assert_eq!(
        eval_js(&mut app, "globalThis.__after_next"),
        "ok",
        "next 后续体状态"
    );
    pump_until(
        &mut app,
        ":dap-frame-probe<ret>",
        BUDGET,
        "frame probe after next settles",
        |a| eval_js(a, "globalThis.__after_step !== null") == "true",
    )
    .await?;
    let after_step = js_json(&mut app, "globalThis.__after_step")?;
    assert_eq!(after_step["ok"], true, "{after_step}");
    assert_eq!(after_step["frames"][0]["name"], "stepped_fn");
    assert_eq!(after_step["frames"][0]["line"], 2);

    // continue -> 第三个 stopped 事件，栈帧切到 resumed_fn:4。
    pump_until(
        &mut app,
        ":dap-continue<ret>",
        BUDGET,
        "continue settles and next breakpoint stop arrives",
        |a| {
            eval_js(
                a,
                "globalThis.__after_continue !== 'pending' && (globalThis.__after_continue !== 'ok' || globalThis.__dap_events.filter((e) => e === 'stopped:breakpoint@1').length >= 2)",
            ) == "true"
        },
    )
    .await?;
    assert_eq!(
        eval_js(&mut app, "globalThis.__after_continue"),
        "ok",
        "continue 后续体状态"
    );
    pump_until(
        &mut app,
        ":dap-continue-probe<ret>",
        BUDGET,
        "frame probe after continue settles",
        |a| eval_js(a, "globalThis.__after_continue_probe !== null") == "true",
    )
    .await?;
    let after_continue = js_json(&mut app, "globalThis.__after_continue_probe")?;
    assert_eq!(after_continue["ok"], true, "{after_continue}");
    assert_eq!(after_continue["frames"][0]["name"], "resumed_fn");
    assert_eq!(after_continue["frames"][0]["line"], 3);

    // :debug-terminate -> adapter 收到 terminate，会话被移除。
    pump_until(
        &mut app,
        ":debug-terminate<ret>",
        BUDGET,
        "terminate removes the session and emits session:removed",
        |a| {
            a.session.editor.debug_adapters.active_id().is_none()
                && eval_js(a, "globalThis.__dap_events.length >= 7") == "true"
        },
    )
    .await?;
    assert!(
        app.session.editor.debug_adapters.session_ids().is_empty(),
        "terminate 后 registry 不应残留会话"
    );
    let status = status_text(&app);
    assert!(status.contains("调试会话已结束"), "{status}");

    // 事件顺序稳定：session created -> 初始 stop -> continued/step stop ->
    // continued/breakpoint stop -> session removed（typed terminate 走 apply_dap_side_effects）。
    let events = js_json(&mut app, "globalThis.__dap_events")?;
    assert_eq!(
        events,
        serde_json::json!([
            "session:created",
            "stopped:breakpoint@1",
            "continued:1",
            "stopped:step@1",
            "continued:1",
            "stopped:breakpoint@1",
            "session:removed"
        ]),
        "DAP 事件顺序应稳定"
    );

    // 请求顺序稳定：initialize 先行；setBreakpoints 在 configurationDone 之前，
    // 初始化请求都在首个自动 stackTrace 之前；显式探测链连续；next/continue/terminate
    // 相对顺序固定；terminate 是最后一个请求。
    let trace_text = std::fs::read_to_string(&trace)?;
    let commands: Vec<&str> = trace_text.lines().filter(|l| !l.is_empty()).collect();
    assert!(!commands.is_empty(), "trace 不应为空");
    assert_eq!(commands[0], "initialize", "{commands:?}");

    let pos = |name: &str| -> usize {
        commands
            .iter()
            .position(|c| *c == name)
            .unwrap_or_else(|| panic!("trace 缺少 {name}: {commands:?}"))
    };
    let first_stack = pos("stackTrace");
    for name in ["launch", "setBreakpoints", "configurationDone"] {
        let at = pos(name);
        assert!(
            at < first_stack,
            "初始化请求 {name} 应在首个 stackTrace 之前: {commands:?}"
        );
        assert_eq!(
            commands.iter().filter(|c| **c == name).count(),
            1,
            "{name} 应只出现一次: {commands:?}"
        );
    }
    assert!(
        pos("setBreakpoints") < pos("configurationDone"),
        "setBreakpoints 应在 configurationDone 之前: {commands:?}"
    );

    let threads_at = pos("threads");
    assert_eq!(
        &commands[threads_at..threads_at + 6],
        &[
            "threads",
            "stackTrace",
            "scopes",
            "variables",
            "variables",
            "evaluate"
        ],
        "显式查询链顺序应稳定: {commands:?}"
    );
    let next_at = pos("next");
    let continue_at = pos("continue");
    let terminate_at = pos("terminate");
    assert!(
        threads_at < next_at && next_at < continue_at && continue_at < terminate_at,
        "next/continue/terminate 顺序应稳定: {commands:?}"
    );
    assert_eq!(
        commands.iter().filter(|c| **c == "next").count(),
        1,
        "{commands:?}"
    );
    assert_eq!(
        commands.iter().filter(|c| **c == "continue").count(),
        1,
        "{commands:?}"
    );
    // 自动应用 full 布局后，stop 会刷新已打开的变量视图：初始 stop、next、continue
    // 各带来一次 scopes/variables 刷新；显式探测链自身含 2 个 variables 请求。
    assert_eq!(
        commands.iter().filter(|c| **c == "variables").count(),
        5,
        "{commands:?}"
    );
    assert!(
        commands[next_at + 1..continue_at]
            .iter()
            .any(|c| *c == "stackTrace"),
        "next 后应自动拉栈: {commands:?}"
    );
    assert!(
        commands[continue_at + 1..terminate_at]
            .iter()
            .any(|c| *c == "stackTrace"),
        "continue 后应自动拉栈: {commands:?}"
    );
    assert_eq!(
        commands.last().copied(),
        Some("terminate"),
        "terminate 应是最后一个请求: {commands:?}"
    );

    Ok(())
}

/// JS `set_breakpoint` 与 `DapIntent::SyncBreakpoints` 必须走同一条 adapter 同步/回填路径：
/// 两者发出的 `setBreakpoints` 参数一致，回包里的 `verified/id/message` 都落到本地断点表。
#[tokio::test(flavor = "multi_thread")]
async fn set_breakpoint_js_and_intent_sync_share_adapter_behavior() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.mockdap");
    std::fs::write(&file, "line1\nline2\nline3\nline4\n")?;
    let trace = dir.path().join("requests.trace");
    let loader = lifecycle_loader(&[trace.to_string_lossy().into_owned(), "json".to_string()]);
    let mut app = AppBuilder::new()
        .with_file(file.clone(), None)
        .with_lang_loader(loader)
        .build()?;
    pump(&mut app, "<esc>").await?;

    let path = file.to_string_lossy().into_owned();
    let path_js = serde_json::to_string(&path)?;
    let script = r#"
helix.plugin("<dap-breakpoint-parity-test>", { deps: [], permissions: { process: true } });
globalThis.__launch_state = "pending";
globalThis.__bp_state = "pending";

helix.register_command("dap-launch-parity", () => {
  helix.dap.launch("lifecycle", { program: __PATH__ }).then(
    () => { globalThis.__launch_state = "ok"; },
    (e) => { globalThis.__launch_state = "err:" + String(e); }
  );
});

helix.register_command("dap-set-bp-parity", () => {
  helix.dap.set_breakpoint(__PATH__, 1, {
    condition: "x > 1",
    hit: "2",
    log: "log {x}",
    column: 7
  }).then(
    () => { globalThis.__bp_state = "ok"; },
    (e) => { globalThis.__bp_state = "err:" + String(e); }
  );
});
"#;
    let script = script.replace("__PATH__", &path_js);
    load_plugin(&mut app, &script)?;

    // 先起会话并等它停住（此时断点表为空，initialized 不会重放 setBreakpoints）。
    pump_until(
        &mut app,
        ":dap-launch-parity<ret>",
        BUDGET,
        "launch settles and session pauses",
        |a| {
            eval_js(a, "globalThis.__launch_state") != "pending"
                && a.session.editor.is_debug_paused()
        },
    )
    .await?;
    assert_eq!(
        eval_js(&mut app, "globalThis.__launch_state"),
        "ok",
        "launch 应成功"
    );

    // 入口 1：JS API set_breakpoint。
    pump_until(
        &mut app,
        ":dap-set-bp-parity<ret>",
        BUDGET,
        "JS set_breakpoint settles",
        |a| eval_js(a, "globalThis.__bp_state") != "pending",
    )
    .await?;
    assert_eq!(
        eval_js(&mut app, "globalThis.__bp_state"),
        "ok",
        "JS set_breakpoint 应成功"
    );
    {
        let bp = app
            .session
            .editor
            .breakpoints
            .get(&file, 1)
            .expect("JS set_breakpoint 应写入本地表");
        assert!(bp.verified, "JS 入口应回填 verified");
        assert_eq!(bp.id, Some(1), "JS 入口应回填 adapter id");
        assert_eq!(bp.message.as_deref(), Some("mock verified"));
        assert_eq!(bp.condition.as_deref(), Some("x > 1"));
        assert_eq!(bp.hit_condition.as_deref(), Some("2"));
        assert_eq!(bp.log_message.as_deref(), Some("log {x}"));
        assert_eq!(bp.column, Some(7));
    }

    // 入口 2：DapIntent::SyncBreakpoints（行号漂移/launch 重放共用这条）。
    app.session
        .editor
        .dap_intents
        .push(helix_view::editor::DapIntent::SyncBreakpoints(file.clone()));
    pump_until(
        &mut app,
        "",
        BUDGET,
        "intent SyncBreakpoints sends and backfills",
        |a| {
            a.session
                .editor
                .breakpoints
                .get(&file, 1)
                .and_then(|bp| bp.id)
                == Some(2)
        },
    )
    .await?;
    {
        let bp = app
            .session
            .editor
            .breakpoints
            .get(&file, 1)
            .expect("intent 同步后断点仍在本地表");
        assert!(bp.verified, "intent 入口应回填 verified");
        assert_eq!(bp.message.as_deref(), Some("mock verified"));
        assert_eq!(bp.condition.as_deref(), Some("x > 1"));
        assert_eq!(bp.hit_condition.as_deref(), Some("2"));
        assert_eq!(bp.log_message.as_deref(), Some("log {x}"));
        assert_eq!(bp.column, Some(7));
    }

    // 两个入口发给 adapter 的 setBreakpoints 参数必须完全一致。
    let trace_text = std::fs::read_to_string(&trace)?;
    let requests: Vec<Value> = trace_text
        .lines()
        .filter(|l| !l.is_empty())
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let set_args: Vec<&Value> = requests
        .iter()
        .filter(|r| r["command"] == "setBreakpoints")
        .map(|r| &r["arguments"])
        .collect();
    assert_eq!(
        set_args.len(),
        2,
        "JS 与 intent 各应触发一次 setBreakpoints: {requests:?}"
    );
    assert_eq!(
        set_args[0], set_args[1],
        "两条入口的 setBreakpoints 载荷应一致"
    );
    assert_eq!(
        set_args[0]["breakpoints"][0],
        serde_json::json!({
            "line": 2,
            "column": 7,
            "condition": "x > 1",
            "hitCondition": "2",
            "logMessage": "log {x}"
        }),
        "0 起始 row 1 应换算为 DAP 1 起始 line 2，并带上全部选项"
    );

    pump_until(
        &mut app,
        ":debug-terminate<ret>",
        BUDGET,
        "terminate cleans up parity session",
        |a| a.session.editor.debug_adapters.active_id().is_none(),
    )
    .await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn dap_request_errors_are_clear_without_panic() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("main.mockdap");
    std::fs::write(&file, "line1\nline2\nline3\n")?;
    let loader = lifecycle_loader(&[]);
    let mut app = AppBuilder::new()
        .with_file(file.clone(), None)
        .with_lang_loader(loader)
        .build()?;
    pump(&mut app, "<esc>").await?;

    let path_js = serde_json::to_string(&file.to_string_lossy().into_owned())?;
    let script = r#"
helix.plugin("<dap-error-test>", { deps: [], permissions: { process: true } });
globalThis.__missing = null;
globalThis.__launch_state = "pending";
globalThis.__bad = null;

helix.register_command("dap-missing-errors", async () => {
  const out = {};
  try { await helix.dap.threads(); out.threads = "ok"; } catch (e) { out.threads = String(e); }
  try { await helix.dap.stack_frames(1); out.frames = "ok"; } catch (e) { out.frames = String(e); }
  try { await helix.dap.terminate(); out.terminate = "ok"; } catch (e) { out.terminate = String(e); }
  globalThis.__missing = out;
});

helix.register_command("dap-launch-error-test", () => {
  helix.dap.launch("lifecycle", { program: __PATH__ }).then(
    () => { globalThis.__launch_state = "ok"; },
    (e) => { globalThis.__launch_state = "err:" + String(e); }
  );
});

helix.register_command("dap-bad-requests", async () => {
  const out = {};
  try { await helix.dap.stack_frames(999); out.frames = "ok"; } catch (e) { out.frames = String(e); }
  try { await helix.dap.scopes(999); out.scopes = "ok"; } catch (e) { out.scopes = String(e); }
  try { await helix.dap.variables(999); out.variables = "ok"; } catch (e) { out.variables = String(e); }
  try { await helix.dap.eval("x", 999); out.eval = "ok"; } catch (e) { out.eval = String(e); }
  try { await helix.dap.switch_frame(999); out.switch_frame = "ok"; } catch (e) { out.switch_frame = String(e); }
  globalThis.__bad = out;
});
"#;
    let script = script.replace("__PATH__", &path_js);
    load_plugin(&mut app, &script)?;

    // 没有会话：线程/栈帧/终止等 Promise 必须 reject 成明确错误。
    pump_until(
        &mut app,
        ":dap-missing-errors<ret>",
        BUDGET,
        "missing-session requests reject cleanly",
        |a| eval_js(a, "globalThis.__missing !== null") == "true",
    )
    .await?;
    let missing = js_json(&mut app, "globalThis.__missing")?;
    for (field, value) in [
        ("threads", &missing["threads"]),
        ("frames", &missing["frames"]),
        ("terminate", &missing["terminate"]),
    ] {
        let text = value.as_str().unwrap_or_default();
        assert!(
            text.contains("没有活动调试会话"),
            "{field} 应报缺失会话错误: {missing}"
        );
    }
    // 命令路径同样明确报错、不 panic。
    pump(&mut app, ":debug-next<ret>").await?;
    let status = status_text(&app);
    assert!(
        status.contains("没有活动调试会话"),
        "无会话 :debug-next 应报明确错误: {status}"
    );

    // 起一个会话并等它停住。
    pump_until(
        &mut app,
        ":dap-launch-error-test<ret>",
        BUDGET,
        "launch settles for error-path session",
        |a| eval_js(a, "globalThis.__launch_state !== 'pending'") == "true",
    )
    .await?;
    assert_eq!(
        eval_js(&mut app, "globalThis.__launch_state"),
        "ok",
        "error-path 会话应能正常启动"
    );
    pump_until(
        &mut app,
        "",
        BUDGET,
        "error-path session reaches initial stop",
        |a| a.session.editor.is_debug_paused(),
    )
    .await?;

    // 坏 thread / frame / variablesReference / switch_frame 都返回清晰错误，不 panic。
    pump_until(
        &mut app,
        ":dap-bad-requests<ret>",
        BUDGET,
        "bad-thread/frame requests reject cleanly",
        |a| eval_js(a, "globalThis.__bad !== null") == "true",
    )
    .await?;
    let bad = js_json(&mut app, "globalThis.__bad")?;
    let assert_error_contains = |field: &str, needle: &str| {
        let text = bad[field].as_str().unwrap_or_default();
        assert!(
            text.contains(needle),
            "{field} 错误应包含 {needle:?}: {bad}"
        );
    };
    assert_error_contains("frames", "stack_frames 失败");
    assert_error_contains("frames", "unknown thread 999");
    assert_error_contains("scopes", "scopes 失败");
    assert_error_contains("scopes", "unknown frame 999");
    assert_error_contains("variables", "variables 失败");
    assert_error_contains("variables", "unknown variablesReference 999");
    assert_error_contains("eval", "eval 失败");
    assert_error_contains("eval", "unknown frame 999");
    assert_error_contains("switch_frame", "不在当前线程里");

    // 清理：仍能正常 terminate。
    pump_until(
        &mut app,
        ":debug-terminate<ret>",
        BUDGET,
        "terminate cleans up error-path session",
        |a| a.session.editor.debug_adapters.active_id().is_none(),
    )
    .await?;
    assert!(app.session.editor.debug_adapters.session_ids().is_empty());
    Ok(())
}
