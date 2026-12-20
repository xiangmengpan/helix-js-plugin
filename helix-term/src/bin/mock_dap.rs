//! 集成测试用 mock DAP adapter（stdio）。
//!
//! 场景由 argv[1] 选择：
//! - 默认（`launch-reverse`）：收到 `launch` 时先发反向 `runInTerminal` 请求，等编辑器
//!   回复成功后才回复 `launch`；用来钉住“launch 期间反向请求必须被及时处理”。
//! - `lifecycle`：完整的 DAP 生命周期（initialize/initialized/launch/configurationDone/
//!   stopped/threads/stackTrace/scopes/variables/evaluate/next/continue/setBreakpoints/
//!   terminate），响应确定且反映请求参数；可选 argv[2] 为请求流水文件，供集成测试断言
//!   请求顺序。

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

async fn read_message<R: AsyncBufReadExt + AsyncReadExt + Unpin>(reader: &mut R) -> Option<Value> {
    let mut len = 0usize;
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => return None,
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
        return None;
    }
    let mut buf = vec![0u8; len];
    if reader.read_exact(&mut buf).await.is_err() {
        return None;
    }
    serde_json::from_slice(&buf).ok()
}

async fn write_message<W: AsyncWriteExt + Unpin>(writer: &mut W, value: &Value) -> bool {
    let text = value.to_string();
    let frame = format!("Content-Length: {}\r\n\r\n{}", text.len(), text);
    if writer.write_all(frame.as_bytes()).await.is_err() {
        return false;
    }
    writer.flush().await.is_ok()
}

async fn send_response<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    seq: &mut u64,
    request: &Value,
    success: bool,
    body: Option<Value>,
    message: Option<&str>,
) -> bool {
    let out_seq = *seq;
    *seq += 1;
    let response = json!({
        "seq": out_seq,
        "type": "response",
        "request_seq": request["seq"].as_u64().unwrap_or(0),
        "success": success,
        "command": request["command"].as_str().unwrap_or(""),
        "message": message,
        "body": body,
    });
    write_message(writer, &response).await
}

async fn send_ok<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    seq: &mut u64,
    request: &Value,
    body: Value,
) -> bool {
    send_response(writer, seq, request, true, Some(body), None).await
}

async fn send_err<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    seq: &mut u64,
    request: &Value,
    message: &str,
) -> bool {
    // 传输层把失败响应的 `body` 格式化成错误串；把可读消息同时放进 message/body。
    send_response(
        writer,
        seq,
        request,
        false,
        Some(json!({ "error": message })),
        Some(message),
    )
    .await
}

async fn send_event<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    seq: &mut u64,
    event: &str,
    body: Value,
) -> bool {
    let out_seq = *seq;
    *seq += 1;
    let payload = json!({
        "seq": out_seq,
        "type": "event",
        "event": event,
        "body": body,
    });
    write_message(writer, &payload).await
}

fn record_trace(trace: &Option<std::path::PathBuf>, command: &str, request: &Value, json: bool) {
    use std::io::Write as _;
    let Some(path) = trace else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        if json {
            let _ = writeln!(file, "{request}");
        } else {
            let _ = writeln!(file, "{command}");
        }
    }
}

async fn run_launch_reverse() {
    let stdin = tokio::io::stdin();
    let mut reader = BufReader::new(stdin);
    let mut stdout = tokio::io::stdout();
    let mut seq = 1u64;

    while let Some(request) = read_message(&mut reader).await {
        let command = request["command"].as_str().unwrap_or("").to_string();
        let req_seq = request["seq"].as_u64().unwrap_or(0);
        match command.as_str() {
            "initialize" => {
                let response = json!({
                    "seq": seq,
                    "type": "response",
                    "request_seq": req_seq,
                    "success": true,
                    "command": command,
                    "body": { "capabilities": {} }
                });
                seq += 1;
                if !write_message(&mut stdout, &response).await {
                    return;
                }
            }
            "launch" => {
                let cwd = std::env::current_dir()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let args = if cfg!(windows) {
                    json!(["cmd", "/C", "exit 0"])
                } else {
                    json!(["sh", "-c", "exit 0"])
                };
                let reverse_seq = seq;
                seq += 1;
                let reverse = json!({
                    "seq": reverse_seq,
                    "type": "request",
                    "command": "runInTerminal",
                    "arguments": {
                        "cwd": cwd,
                        "args": args,
                        "env": { "HELIX_MOCK_DAP": "1" }
                    }
                });
                if !write_message(&mut stdout, &reverse).await {
                    return;
                }
                // 新路径应在毫秒级回包；旧路径 launch 期间不消费 receiver，
                // 这里的短超时让死锁快速暴露为 launch 失败而不是挂满 20s。
                let reply = tokio::time::timeout(std::time::Duration::from_secs(3), async {
                    loop {
                        let msg = read_message(&mut reader).await?;
                        if msg["type"] == "response"
                            && msg["request_seq"].as_u64() == Some(reverse_seq)
                        {
                            return Some(msg);
                        }
                    }
                })
                .await
                .ok()
                .flatten();
                let ok = reply.as_ref().is_some_and(|r| {
                    r["success"].as_bool() == Some(true)
                        && r["body"]["processId"].as_u64().unwrap_or(0) > 0
                });
                let response = json!({
                    "seq": seq,
                    "type": "response",
                    "request_seq": req_seq,
                    "success": ok,
                    "command": command,
                    "message": if ok { Value::Null } else { json!("runInTerminal not replied") },
                    "body": if ok { json!({}) } else { Value::Null }
                });
                seq += 1;
                if !write_message(&mut stdout, &response).await {
                    return;
                }
            }
            "disconnect" | "terminate" => {
                let response = json!({
                    "seq": seq,
                    "type": "response",
                    "request_seq": req_seq,
                    "success": true,
                    "command": command
                });
                let _ = write_message(&mut stdout, &response).await;
                return;
            }
            _ => {
                let response = json!({
                    "seq": seq,
                    "type": "response",
                    "request_seq": req_seq,
                    "success": true,
                    "command": command,
                    "body": {}
                });
                seq += 1;
                if !write_message(&mut stdout, &response).await {
                    return;
                }
            }
        }
    }
}

async fn run_lifecycle() {
    let trace = std::env::args().nth(2).map(std::path::PathBuf::from);
    let trace_json = std::env::args().nth(3).as_deref() == Some("json");
    let stdin = tokio::io::stdin();
    let mut reader = BufReader::new(stdin);
    let mut stdout = tokio::io::stdout();
    let mut seq = 1u64;

    let mut source_path = std::env::current_dir()
        .unwrap_or_default()
        .join("mockdap.source")
        .to_string_lossy()
        .into_owned();
    let mut frame_name = "stopped_fn".to_string();
    let mut line = 2usize;
    let mut launched = false;
    let mut configured = false;
    let mut initial_stop_sent = false;
    let mut stopped = false;
    let mut next_breakpoint_id = 1u64;

    while let Some(request) = read_message(&mut reader).await {
        let command = request["command"].as_str().unwrap_or("").to_string();
        record_trace(&trace, &command, &request, trace_json);
        let mut emit_initial_stop = false;

        match command.as_str() {
            "initialize" => {
                let capabilities = json!({
                    "supportsConfigurationDoneRequest": true,
                    "supportsTerminateRequest": true,
                    "supportsEvaluateForHovers": true,
                    "supportsConditionalBreakpoints": true,
                    "supportsHitConditionalBreakpoints": true,
                    "supportsLogPoints": true,
                });
                if !send_ok(&mut stdout, &mut seq, &request, capabilities).await {
                    return;
                }
                if !send_event(&mut stdout, &mut seq, "initialized", json!({})).await {
                    return;
                }
            }
            "launch" => {
                if let Some(program) = request["arguments"]["program"].as_str() {
                    if !program.is_empty() {
                        source_path = program.to_string();
                    }
                }
                launched = true;
                if !send_ok(&mut stdout, &mut seq, &request, json!({})).await {
                    return;
                }
                if configured && !initial_stop_sent {
                    initial_stop_sent = true;
                    stopped = true;
                    line = 2;
                    frame_name = "stopped_fn".to_string();
                    emit_initial_stop = true;
                }
            }
            "configurationDone" => {
                configured = true;
                if !send_ok(&mut stdout, &mut seq, &request, json!({})).await {
                    return;
                }
                if launched && !initial_stop_sent {
                    initial_stop_sent = true;
                    stopped = true;
                    line = 2;
                    frame_name = "stopped_fn".to_string();
                    emit_initial_stop = true;
                }
            }
            "setBreakpoints" => {
                let empty = Vec::new();
                let requested = request["arguments"]["breakpoints"]
                    .as_array()
                    .unwrap_or(&empty);
                let source_path_value = request["arguments"]["source"]["path"].clone();
                let breakpoints: Vec<Value> = requested
                    .iter()
                    .map(|bp| {
                        let requested_line = bp["line"].as_u64().unwrap_or(1);
                        let id = next_breakpoint_id;
                        next_breakpoint_id += 1;
                        json!({
                            "id": id,
                            "verified": true,
                            "message": "mock verified",
                            "line": requested_line,
                            "source": { "path": source_path_value }
                        })
                    })
                    .collect();
                if !send_ok(
                    &mut stdout,
                    &mut seq,
                    &request,
                    json!({ "breakpoints": breakpoints }),
                )
                .await
                {
                    return;
                }
            }
            "threads" => {
                if !send_ok(
                    &mut stdout,
                    &mut seq,
                    &request,
                    json!({ "threads": [{ "id": 1, "name": "main" }] }),
                )
                .await
                {
                    return;
                }
            }
            "stackTrace" => {
                let thread_id = request["arguments"]["threadId"].as_i64();
                if thread_id != Some(1) {
                    let msg = format!("unknown thread {}", thread_id.unwrap_or(0));
                    if !send_err(&mut stdout, &mut seq, &request, &msg).await {
                        return;
                    }
                    continue;
                }
                let source_name = std::path::Path::new(&source_path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("mockdap.source")
                    .to_string();
                let body = json!({
                    "stackFrames": [{
                        "id": 100,
                        "name": frame_name,
                        "source": { "name": source_name, "path": source_path },
                        "line": line,
                        "column": 1,
                        "endLine": line,
                        "endColumn": 1
                    }],
                    "totalFrames": 1
                });
                if !send_ok(&mut stdout, &mut seq, &request, body).await {
                    return;
                }
            }
            "scopes" => {
                let frame_id = request["arguments"]["frameId"].as_u64();
                if frame_id != Some(100) {
                    let msg = format!("unknown frame {}", frame_id.unwrap_or(0));
                    if !send_err(&mut stdout, &mut seq, &request, &msg).await {
                        return;
                    }
                    continue;
                }
                if !send_ok(
                    &mut stdout,
                    &mut seq,
                    &request,
                    json!({
                        "scopes": [{
                            "name": "Locals",
                            "variablesReference": 10,
                            "expensive": false
                        }]
                    }),
                )
                .await
                {
                    return;
                }
            }
            "variables" => {
                let reference = request["arguments"]["variablesReference"]
                    .as_u64()
                    .unwrap_or(0);
                let variables = match reference {
                    10 => json!([
                        {
                            "name": "a",
                            "value": "42",
                            "type": "int",
                            "variablesReference": 0
                        },
                        {
                            "name": "obj",
                            "value": "{..}",
                            "type": "struct",
                            "variablesReference": 11
                        }
                    ]),
                    11 => json!([
                        {
                            "name": "field",
                            "value": "7",
                            "type": "int",
                            "variablesReference": 0
                        }
                    ]),
                    other => {
                        let msg = format!("unknown variablesReference {other}");
                        if !send_err(&mut stdout, &mut seq, &request, &msg).await {
                            return;
                        }
                        continue;
                    }
                };
                if !send_ok(
                    &mut stdout,
                    &mut seq,
                    &request,
                    json!({ "variables": variables }),
                )
                .await
                {
                    return;
                }
            }
            "evaluate" => {
                if let Some(frame_id) = request["arguments"]["frameId"].as_u64() {
                    if frame_id != 100 {
                        let msg = format!("unknown frame {frame_id}");
                        if !send_err(&mut stdout, &mut seq, &request, &msg).await {
                            return;
                        }
                        continue;
                    }
                }
                let expression = request["arguments"]["expression"].as_str().unwrap_or("");
                let (result, ty) = match expression.trim() {
                    "a + 1" => ("43".to_string(), "int"),
                    "a" => ("42".to_string(), "int"),
                    "6*7" => ("42".to_string(), "int"),
                    "obj.field" => ("7".to_string(), "int"),
                    other => (format!("?{other}"), "mock"),
                };
                if !send_ok(
                    &mut stdout,
                    &mut seq,
                    &request,
                    json!({
                        "result": result,
                        "type": ty,
                        "variablesReference": 0
                    }),
                )
                .await
                {
                    return;
                }
            }
            "next" => {
                let thread_id = request["arguments"]["threadId"].as_i64();
                if thread_id != Some(1) {
                    let msg = format!("unknown thread {}", thread_id.unwrap_or(0));
                    if !send_err(&mut stdout, &mut seq, &request, &msg).await {
                        return;
                    }
                    continue;
                }
                if !stopped {
                    if !send_err(&mut stdout, &mut seq, &request, "target is not stopped").await {
                        return;
                    }
                    continue;
                }
                if !send_ok(&mut stdout, &mut seq, &request, json!({})).await {
                    return;
                }
                line = 3;
                frame_name = "stepped_fn".to_string();
                if !send_event(&mut stdout, &mut seq, "continued", json!({ "threadId": 1 })).await {
                    return;
                }
                if !send_event(
                    &mut stdout,
                    &mut seq,
                    "stopped",
                    json!({
                        "reason": "step",
                        "threadId": 1,
                        "allThreadsStopped": false
                    }),
                )
                .await
                {
                    return;
                }
            }
            "continue" => {
                let thread_id = request["arguments"]["threadId"].as_i64();
                if thread_id != Some(1) {
                    let msg = format!("unknown thread {}", thread_id.unwrap_or(0));
                    if !send_err(&mut stdout, &mut seq, &request, &msg).await {
                        return;
                    }
                    continue;
                }
                if !stopped {
                    if !send_err(&mut stdout, &mut seq, &request, "target is not stopped").await {
                        return;
                    }
                    continue;
                }
                if !send_ok(
                    &mut stdout,
                    &mut seq,
                    &request,
                    json!({ "allThreadsContinued": true }),
                )
                .await
                {
                    return;
                }
                line = 4;
                frame_name = "resumed_fn".to_string();
                if !send_event(&mut stdout, &mut seq, "continued", json!({ "threadId": 1 })).await {
                    return;
                }
                if !send_event(
                    &mut stdout,
                    &mut seq,
                    "stopped",
                    json!({
                        "reason": "breakpoint",
                        "threadId": 1,
                        "allThreadsStopped": false
                    }),
                )
                .await
                {
                    return;
                }
            }
            "terminate" | "disconnect" => {
                let _ = send_ok(&mut stdout, &mut seq, &request, json!({})).await;
                return;
            }
            _ => {
                if !send_ok(&mut stdout, &mut seq, &request, json!({})).await {
                    return;
                }
            }
        }

        if emit_initial_stop
            && !send_event(
                &mut stdout,
                &mut seq,
                "stopped",
                json!({
                    "reason": "breakpoint",
                    "threadId": 1,
                    "allThreadsStopped": false
                }),
            )
            .await
        {
            return;
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let scenario = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "launch-reverse".to_string());
    match scenario.as_str() {
        "lifecycle" => run_lifecycle().await,
        _ => run_launch_reverse().await,
    }
}
