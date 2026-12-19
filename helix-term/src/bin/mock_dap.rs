//! 集成测试用 mock DAP adapter（stdio）。
//!
//! 场景：收到 `launch` 时先发反向 `runInTerminal` 请求，等编辑器回复成功后才
//! 回复 `launch`；用来钉住“launch 期间反向请求必须被及时处理”。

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

#[tokio::main(flavor = "current_thread")]
async fn main() {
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
