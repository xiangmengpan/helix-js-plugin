use anyhow::anyhow;
use helix_dap as dap;
use helix_view::editor::DapTerminalRequest;
use helix_view::Editor;
use serde_json::{json, Value};

pub(super) fn reply_run_in_terminal(
    handle: helix_dap::DapHandle,
    seq: u64,
    reply: std::result::Result<Value, dap::Error>,
) {
    tokio::spawn(async move {
        if let Err(err) = handle.reply(seq, "runInTerminal", reply).await {
            log::error!("dap: reply runInTerminal 失败: {err}");
        }
    });
}
/// 用内置终端启动 `runInTerminal`，不可用时回退 `[editor] terminal` 外部终端并回复 adapter。
///
/// 仍必须回复，否则 adapter 会等
/// `runInTerminal` 到 20s 超时后被 cancel。
pub fn fallback_run_in_terminal(
    editor: &mut Editor,
    host: Option<&helix_js::host::HostState>,
    request: DapTerminalRequest,
) {
    let Some(debugger) = editor.debug_adapters.get_client(request.adapter_id) else {
        return;
    };
    let handle = debugger.handle();
    let seq = request.request_seq;
    let args = request.arguments.args.clone();
    let cwd = request.arguments.cwd.clone();
    let env: Vec<(String, Option<String>)> = request
        .arguments
        .env
        .clone()
        .unwrap_or_default()
        .into_iter()
        .collect();
    let want_external = request.console.as_deref() == Some("externalTerminal");
    let configured_terminal = editor.config().terminal.clone();
    let terminal = if want_external {
        configured_terminal
            .clone()
            .or_else(helix_view::editor::get_terminal_provider)
    } else {
        configured_terminal
    };

    // 显式要求 externalTerminal 且配置了外部终端时直接走外部；其余优先内置终端。
    let prefer_external = want_external && terminal.is_some();
    let mut internal_err: Option<String> = None;
    if !prefer_external {
        let internal = (|| -> Result<(), String> {
            let st = host.ok_or_else(|| "没有 JS 宿主，无法打开内置终端".to_string())?;
            if args.is_empty() {
                return Err("runInTerminal 没有命令参数".to_string());
            }
            let cmd = args.join(" ");
            let cwd_opt = (!cwd.is_empty()).then_some(cwd.as_str());
            let handle_for_spawn = handle.clone();
            let on_spawn = Box::new(move |result: std::result::Result<u32, i32>| {
                let reply = match result {
                    Ok(pid) => Ok(json!(dap::requests::RunInTerminalResponse {
                        process_id: Some(pid),
                        shell_process_id: None,
                    })),
                    Err(code) => Err(dap::Error::Other(anyhow!(
                        "内置终端启动失败（exit {code}）"
                    ))),
                };
                reply_run_in_terminal(handle_for_spawn, seq, reply);
            });
            helix_js::open_terminal_with_in(
                st,
                helix_js::TerminalOpenOptions {
                    cmd: &cmd,
                    argv: Some(&args),
                    cwd: cwd_opt,
                    env: &env,
                    side: "bottom",
                    size: 12,
                    at: Some("root"),
                    reuse_key: Some("dap"),
                    on_spawn: Some(on_spawn),
                },
            )
            .map(|_| ())
            .map_err(|err| err.to_string())
        })();
        match internal {
            Ok(()) => return,
            Err(err) => internal_err = Some(err),
        }
    }

    if let Some(config) = terminal.or_else(helix_view::editor::get_terminal_provider) {
        let (reply, error) = match std::process::Command::new(&config.command)
            .args(&config.args)
            .args(&args)
            .spawn()
        {
            Ok(mut process) => {
                let pid = process.id();
                // Reap the external terminal when it exits instead of leaving a zombie.
                std::thread::spawn(move || {
                    let _ = process.wait();
                });
                (
                    Ok(json!(dap::requests::RunInTerminalResponse {
                        process_id: Some(pid),
                        shell_process_id: None,
                    })),
                    None,
                )
            }
            Err(err) => {
                let msg = format!("Error starting external terminal: {err}");
                (Err(dap::Error::Other(anyhow!(msg.clone()))), Some(msg))
            }
        };
        if let Some(msg) = error {
            editor.set_error(msg);
        }
        reply_run_in_terminal(handle, seq, reply);
        return;
    }

    let msg = match internal_err {
        Some(err) => format!(
            "无法打开内置终端（{err}），且没有配置外部终端：No external terminal defined; set [editor] terminal, TERMINAL, or HELIX_TERMINAL"
        ),
        None => {
            "No external terminal defined; set [editor] terminal, TERMINAL, or HELIX_TERMINAL"
                .to_string()
        }
    };
    editor.set_error(msg.clone());
    reply_run_in_terminal(handle, seq, Err(dap::Error::Other(anyhow!(msg))));
}
