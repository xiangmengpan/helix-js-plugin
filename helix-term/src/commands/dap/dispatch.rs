use super::action::DapAction;
use super::breakpoints::{self, current_path_line};
use super::pickers::thread_picker;
use super::sessions::dap_client_handle;
use super::snapshots::refresh_dap_snapshots;
use super::start::{start_session_with, take_pending_launches};
use super::views::{fetch_variables_ui, render_variables_ui};
use crate::commands::Context;
use crate::compositor::Compositor;
use crate::debug_ui;
use crate::job::{Callback, Jobs};
use anyhow::anyhow;
use helix_dap as dap;
use helix_view::editor::DapIntent;
use helix_view::handlers::dap::jump_to_stack_frame;
use helix_view::Editor;
use serde_json::{json, Value};
use std::future::Future;

/// 冲刷 [`Editor::dap_intents`]：把每个意图变成"异步请求 + 主线程回填"的 job。
///
/// **事件循环专用**（`application.rs::pump_term_events`）—— 那是唯一同时握着 `&mut Editor`
/// 与 `&mut Jobs` 的地方。命令与 Picker 回调只负责 `push`，一次都不等 adapter。
pub fn dispatch_dap_intents(
    editor: &mut Editor,
    compositor: &mut Compositor,
    jobs: &mut Jobs,
    mut js: Option<&mut helix_js::host::JsHost>,
) {
    // 先回放"编辑导致的断点行号漂移"（钩子里没有 `&mut Editor`，只能排到这一拍）。
    // 有漂移的文件要重推一次 setBreakpoints；没有会话时 SyncBreakpoints 自己会跳过。
    for path in helix_view::breakpoint_remap::apply_pending(editor) {
        editor.dap_intents.push(DapIntent::SyncBreakpoints(path));
    }

    // 构建完成 → 起会话（`dap_build_run` 只负责排队，这里才有 jobs）
    for pending in take_pending_launches(editor) {
        let started = start_session_with(
            editor,
            jobs,
            pending.adapter,
            pending.request,
            pending.args,
            pending.socket,
            pending.build,
            pending.language,
        );
        if let Err(err) = started {
            editor.set_error(format!("启动失败: {err}"));
        }
    }

    for intent in std::mem::take(&mut editor.dap_intents) {
        dispatch_one(editor, compositor, jobs, js.as_deref_mut(), intent);
    }
}
pub(super) fn dispatch_one(
    editor: &mut Editor,
    compositor: &mut Compositor,
    jobs: &mut Jobs,
    mut js: Option<&mut helix_js::host::JsHost>,
    intent: DapIntent,
) {
    match intent {
        DapIntent::StartRequest {
            session,
            request,
            args,
        } => {
            let target = editor
                .debug_adapters
                .by_public_id(session)
                .or_else(|| editor.debug_adapters.active_id());
            let Some(debugger) = target.and_then(|id| editor.debug_adapters.get_client_mut(id))
            else {
                editor.set_error("调试会话还没插入注册表，launch 已跳过");
                return;
            };
            let handle = debugger.handle();
            let is_launch = request == "launch";
            tokio::spawn(async move {
                let res = if is_launch {
                    handle.call::<dap::requests::Launch>(args).await.map(|_| ())
                } else {
                    handle.call::<dap::requests::Attach>(args).await.map(|_| ())
                };
                match res {
                    Ok(()) => log::info!("dap: {request} 已确认"),
                    Err(err) => log::error!("dap: {request} 失败: {err}"),
                }
            });
        }
        DapIntent::SyncBreakpoints(path) => {
            breakpoints::sync_path_to_active(editor, jobs, path);
        }
        DapIntent::Request { kind, params } => {
            // 复用 `helix.dap.*` 的派发路径（同一个 kind → 同一份实现）。
            // `id: 0` 是"没有 Promise"的哨兵：`resolve(0, …)` 是 no-op。
            let request = helix_js::dap::DapRequest {
                id: 0,
                kind,
                params,
            };
            dispatch_dap_request(editor, jobs, request);
        }
        DapIntent::SwitchThread(thread_id) => {
            let Some(handle) = editor
                .debug_adapters
                .get_active_client()
                .map(|debugger| debugger.handle())
            else {
                editor.set_error("没有活动调试会话（先 :debug-start）");
                return;
            };
            let job = Box::pin(async move {
                let frames = handle.stack_trace(thread_id).await.map(|(f, _)| f);
                let call: Callback =
                    Callback::EditorCompositor(Box::new(move |editor, _compositor, mut _js| {
                        match frames {
                            Ok(frames) => {
                                if let Some(debugger) =
                                    editor.debug_adapters.get_active_client_mut()
                                {
                                    debugger.thread_id = Some(thread_id);
                                    debugger.stack_frames.insert(thread_id, frames.clone());
                                    debugger.active_frame = Some(0);
                                }
                                if let Some(frame) = frames.first() {
                                    jump_to_stack_frame(editor, frame);
                                }
                            }
                            Err(err) => {
                                editor.set_error(format!("Failed to get stack frames: {}", err))
                            }
                        }
                    }));
                Ok(call)
            });
            jobs.callback(job);
        }
        DapIntent::Variables { frame_id, focus } => {
            let Some(handle) = editor
                .debug_adapters
                .get_active_client()
                .map(|debugger| debugger.handle())
            else {
                editor.set_error("没有活动调试会话（先 :debug-start）");
                return;
            };
            // 显式 `:debug-variables`（focus=true）先同步把固定 inspect 槽位亮出来并聚焦，
            // 异步取完数据再回填文本；否则后台刷新可能先更新文本但焦点仍留在源码区。
            if focus {
                let mut ui = debug_ui::variables_ui(editor);
                let text = if ui.nodes.is_empty() {
                    "Debug Variables (read-only)\n\n(no variables)\n".to_string()
                } else {
                    let text = render_variables_ui(&mut ui);
                    debug_ui::set_variables_ui(editor, ui);
                    text
                };
                let _ = debug_ui::open_debug_view_in_inspect_slot(
                    editor,
                    compositor,
                    js.as_deref_mut(),
                    debug_ui::VARIABLES_KEY,
                    debug_ui::VARIABLES_TITLE,
                    &text,
                    true,
                );
            }
            let expanded = debug_ui::variables_ui(editor).expanded;
            let watches = editor.debug_watches.clone();
            let job = Box::pin(async move {
                let fetched = fetch_variables_ui(&handle, frame_id, expanded, watches).await;
                let call: Callback = Callback::EditorCompositor(Box::new(
                    move |editor: &mut Editor, compositor: &mut Compositor, js| match fetched {
                        Ok(mut ui) => {
                            let text = render_variables_ui(&mut ui);
                            debug_ui::set_variables_ui(editor, ui);
                            if focus {
                                if debug_ui::open_debug_view_in_inspect_slot(
                                    editor,
                                    compositor,
                                    js,
                                    debug_ui::VARIABLES_KEY,
                                    debug_ui::VARIABLES_TITLE,
                                    &text,
                                    true,
                                )
                                .is_none()
                                {
                                    editor.set_error("无法打开变量 buffer");
                                }
                            } else {
                                debug_ui::open_debug_view(
                                    editor,
                                    debug_ui::VARIABLES_KEY,
                                    debug_ui::VARIABLES_TITLE,
                                    &text,
                                    debug_ui::DebugViewOpenMode::RefreshOnly,
                                );
                            }
                        }
                        Err(err) => editor.set_error(format!("debug-variables: {err}")),
                    },
                ));
                Ok(call)
            });
            jobs.callback(job);
        }
        DapIntent::ApplyLayout { preset, session } => {
            super::layout::handle_apply_layout_intent(editor, compositor, js, preset, session);
        }
    }
}
// -- DAP

pub(super) fn dap_callback<T, F>(
    jobs: &mut Jobs,
    call: impl Future<Output = helix_dap::Result<serde_json::Value>> + 'static + Send,
    callback: F,
) where
    T: for<'de> serde::Deserialize<'de> + Send + 'static,
    F: FnOnce(&mut Editor, &mut Compositor, T) + Send + 'static,
{
    let callback = Box::pin(async move {
        let json = call.await?;
        let response = serde_json::from_value(json)?;
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, mut _js| {
                callback(editor, compositor, response)
            },
        ));
        Ok(call)
    });

    jobs.callback(callback);
}
/// `R`（调试态）/ `:debug-run-to-cursor`：跑到光标所在行。
///
/// 实现 = 打一个**临时断点** + continue；命中后由 `Event::Stopped` 把它摘掉
/// （`editor.debug_temp_breakpoint`）。这样不需要 DAP 的 "run to" 扩展，任何 adapter 都能用。
pub fn dap_run_to_cursor(cx: &mut Context) {
    let Some((path, line)) = current_path_line(cx.editor) else {
        cx.editor.set_error("跑到光标：当前 buffer 没有路径");
        return;
    };
    if cx.editor.debug_adapters.get_active_client().is_none() {
        cx.editor
            .set_error("跑到光标：没有活动调试会话（先 :debug-start）");
        return;
    }
    cx.editor.debug_temp_breakpoint = Some((path.clone(), line));
    cx.editor
        .set_status(format!("跑到光标：{}:{}", path.display(), line + 1));
    breakpoints::set_default_and_sync(cx.editor, path, line);
    dap_continue(cx);
}
pub(super) fn resume_session(
    editor: &mut Editor,
    session: Option<helix_dap::registry::DebugAdapterId>,
) {
    let target = session.or_else(|| editor.debug_adapters.active_id());
    if let Some(debugger) = target.and_then(|id| editor.debug_adapters.get_client_mut(id)) {
        debugger.resume_application();
    }
}

pub fn dap_continue(cx: &mut Context) {
    let session = cx.editor.debug_adapters.active_id();
    let Some(debugger) = session.and_then(|id| cx.editor.debug_adapters.get_client_mut(id)) else {
        return;
    };

    if let Some(thread_id) = debugger.thread_id {
        let request = debugger.continue_thread(thread_id);

        dap_callback(
            cx.jobs,
            request,
            move |editor, _compositor, _response: dap::requests::ContinueResponse| {
                resume_session(editor, session);
            },
        );
    } else {
        cx.editor
            .set_error("Currently active thread is not stopped. Switch the thread.");
    }
}
pub fn dap_pause(cx: &mut Context) {
    thread_picker(cx, |editor, thread| {
        // 排队给事件循环发；不用设 thread_id：DAP 的 `stopped` 事件会告诉我们结果
        editor.dap_intents.push(DapIntent::Request {
            kind: "pause".into(),
            params: json!({ "thread": thread.id.to_string().parse::<i64>().unwrap_or(0) }),
        });
    })
}
pub fn dap_step_in(cx: &mut Context) {
    let session = cx.editor.debug_adapters.active_id();
    let Some(debugger) = session.and_then(|id| cx.editor.debug_adapters.get_client_mut(id)) else {
        return;
    };

    if let Some(thread_id) = debugger.thread_id {
        let request = debugger.step_in(thread_id);

        dap_callback(
            cx.jobs,
            request,
            move |editor, _compositor, _response: ()| {
                resume_session(editor, session);
            },
        );
    } else {
        cx.editor
            .set_error("Currently active thread is not stopped. Switch the thread.");
    }
}
/// `space G u`：反向单步（`stepBack`，adapter 需支持）。
pub fn dap_step_back(cx: &mut Context) {
    let session = cx.editor.debug_adapters.active_id();
    let Some(debugger) = session.and_then(|id| cx.editor.debug_adapters.get_client_mut(id)) else {
        return;
    };
    if !debugger
        .caps
        .as_ref()
        .and_then(|c| c.supports_step_back)
        .unwrap_or(false)
    {
        cx.editor
            .set_error("这个 adapter 不支持反向单步（stepBack）");
        return;
    }
    let Some(thread_id) = debugger.thread_id else {
        cx.editor.set_error("Current thread is not stopped.");
        return;
    };
    let request = debugger.handle().call_raw(
        "stepBack",
        Some(serde_json::json!({ "threadId": thread_id })),
    );
    dap_callback(
        cx.jobs,
        request,
        move |editor, _compositor, _response: Value| {
            resume_session(editor, session);
        },
    );
}
/// `:debug-reverse-continue`：反向继续（`reverseContinue`，与 `stepBack`
/// 共用 `supportsStepBack`）。
pub fn dap_reverse_continue(cx: &mut Context) {
    let session = cx.editor.debug_adapters.active_id();
    let Some(debugger) = session.and_then(|id| cx.editor.debug_adapters.get_client_mut(id)) else {
        return;
    };
    if !debugger
        .caps
        .as_ref()
        .and_then(|c| c.supports_step_back)
        .unwrap_or(false)
    {
        cx.editor
            .set_error("这个 adapter 不支持反向继续（reverseContinue）");
        return;
    }
    let Some(thread_id) = debugger.thread_id else {
        cx.editor.set_error("Current thread is not stopped.");
        return;
    };
    let request = debugger.reverse_continue(thread_id);
    dap_callback(
        cx.jobs,
        request,
        move |editor, _compositor, _response: Value| {
            resume_session(editor, session);
            editor.set_status("Reverse continuing");
        },
    );
}
/// `A-T` / `:debug-terminate-thread`：结束单个线程（需要 adapter 支持
/// `supportsTerminateThreadsRequest`）。
pub fn dap_terminate_thread(cx: &mut Context) {
    let debugger = debugger!(cx.editor);
    if !debugger
        .caps
        .as_ref()
        .and_then(|c| c.supports_terminate_threads_request)
        .unwrap_or(false)
    {
        cx.editor
            .set_error("这个 adapter 不支持结束单个线程（terminateThreads）");
        return;
    }
    thread_picker(cx, |editor, thread| {
        let tid = thread.id.to_string().parse::<i64>().unwrap_or(0);
        editor.dap_intents.push(DapIntent::Request {
            kind: "terminate_threads".into(),
            params: json!({ "threads": [tid] }),
        });
    })
}
/// `A-r` / `:debug-restart-frame`：重启当前栈帧（adapter 需支持 `restartFrame`）。
pub fn dap_restart_frame(cx: &mut Context) {
    let debugger = debugger!(cx.editor);
    if !debugger
        .caps
        .as_ref()
        .and_then(|c| c.supports_restart_frame)
        .unwrap_or(false)
    {
        cx.editor
            .set_error("这个 adapter 不支持重启栈帧（restartFrame）");
        return;
    }
    let Some(thread_id) = debugger.thread_id else {
        cx.editor.set_error("Current thread is not stopped.");
        return;
    };
    let Some(frame_id) = debugger
        .active_frame
        .and_then(|idx| {
            debugger
                .stack_frames
                .get(&thread_id)
                .and_then(|f| f.get(idx))
        })
        .map(|f| f.id)
    else {
        cx.editor.set_error("没有活动栈帧");
        return;
    };
    let request = debugger.handle().call_raw(
        "restartFrame",
        Some(serde_json::json!({ "frameId": frame_id })),
    );
    dap_callback(cx.jobs, request, |editor, _compositor, _response: Value| {
        editor.set_status("Restarted current frame");
    });
}
pub fn dap_step_out(cx: &mut Context) {
    let session = cx.editor.debug_adapters.active_id();
    let Some(debugger) = session.and_then(|id| cx.editor.debug_adapters.get_client_mut(id)) else {
        return;
    };

    if let Some(thread_id) = debugger.thread_id {
        let request = debugger.step_out(thread_id);
        dap_callback(
            cx.jobs,
            request,
            move |editor, _compositor, _response: ()| {
                resume_session(editor, session);
            },
        );
    } else {
        cx.editor
            .set_error("Currently active thread is not stopped. Switch the thread.");
    }
}
pub fn dap_next(cx: &mut Context) {
    let session = cx.editor.debug_adapters.active_id();
    let Some(debugger) = session.and_then(|id| cx.editor.debug_adapters.get_client_mut(id)) else {
        return;
    };

    if let Some(thread_id) = debugger.thread_id {
        let request = debugger.next(thread_id);
        dap_callback(
            cx.jobs,
            request,
            move |editor, _compositor, _response: ()| {
                resume_session(editor, session);
            },
        );
    } else {
        cx.editor
            .set_error("Currently active thread is not stopped. Switch the thread.");
    }
}
/// 派发一条 `helix.dap.*` 请求：请求在后台任务里跑，回主线程后**先改状态、再兑现 Promise**。
pub fn dispatch_dap_request(
    editor: &mut Editor,
    jobs: &mut Jobs,
    request: helix_js::dap::DapRequest,
) {
    use helix_js::dap::DapOutcome;
    let helix_js::dap::DapRequest { id, kind, params } = request;
    let session_host = crate::session_host::get(editor);
    let resolve_here =
        |st: &Option<std::rc::Rc<helix_js::host::HostState>>, id: u64, outcome: DapOutcome| {
            if let Some(st) = st.as_deref() {
                let _ = helix_js::dap::resolve(st, id, outcome);
            }
        };

    // 回复 `runInTerminal`（外部扩展调用；只按 public id 找会话，不信任任意 slotmap id）。
    if kind == "reply_run_in_terminal" {
        let public = params.get("id").and_then(|v| v.as_u64());
        let seq = params.get("seq").and_then(|v| v.as_u64());
        let reply = match (public, seq) {
            (Some(public), Some(seq)) => match editor.debug_adapters.by_public_id(public) {
                Some(session) => match editor.debug_adapters.get_client(session) {
                    Some(debugger) => {
                        let handle = debugger.handle();
                        let result = match params.get("error").and_then(|v| v.as_str()) {
                            Some(err) => Err(dap::Error::Other(anyhow!(err.to_string()))),
                            None => {
                                let mut body = serde_json::Map::new();
                                if let Some(pid) = params.get("process_id").and_then(|v| v.as_u64())
                                {
                                    body.insert("processId".into(), Value::from(pid as u32));
                                }
                                if let Some(pid) =
                                    params.get("shell_process_id").and_then(|v| v.as_u64())
                                {
                                    body.insert("shellProcessId".into(), Value::from(pid as u32));
                                }
                                Ok(Value::Object(body))
                            }
                        };
                        tokio::spawn(async move {
                            if let Err(err) = handle.reply(seq, "runInTerminal", result).await {
                                log::error!("dap: reply runInTerminal 失败: {err}");
                            }
                        });
                        DapOutcome::unit()
                    }
                    None => DapOutcome::err("reply_run_in_terminal: 会话已结束".to_string()),
                },
                None => DapOutcome::err("reply_run_in_terminal: 没有这个会话".to_string()),
            },
            _ => DapOutcome::err("reply_run_in_terminal: id/seq 不合法".to_string()),
        };
        resolve_here(&session_host, id, reply);
        helix_event::request_redraw();
        return;
    }

    // 起会话没有"已有会话"可依赖：单独一条路
    if kind == "launch" || kind == "attach" {
        dispatch_dap_start(editor, jobs, id, kind, params);
        return;
    }

    let kind_label = kind.clone();
    let mut action = match DapAction::parse(&kind, &params) {
        Ok(action) => action,
        Err(err) => {
            resolve_here(&session_host, id, DapOutcome::err(err));
            return;
        }
    };

    // 切换 active 会话：纯本地状态变更（同步做、立刻刷新快照再兑现），不需要 adapter 往返
    if let DapAction::SwitchSession { id: public } = &action {
        let outcome = match public.and_then(|p| editor.debug_adapters.by_public_id(p)) {
            Some(sid) => {
                editor.debug_adapters.set_active_client(sid);
                DapOutcome::unit()
            }
            None => DapOutcome::err("switch_session: 没有这个会话".to_string()),
        };
        // 与异步路径同序：先改状态、刷新快照，再兑现 Promise（.then 里读快照必须已是新值）
        refresh_dap_snapshots(editor, None);
        resolve_here(&session_host, id, outcome);
        helix_event::request_redraw();
        return;
    }

    // 切换活动栈帧：同样是纯本地状态（栈帧 Picker 使用）。
    if let DapAction::SwitchFrame { frame } = &action {
        let outcome = match frame {
            None => DapOutcome::err("switch_frame: 需要 frame".to_string()),
            Some(fid) => match editor.debug_adapters.get_active_client_mut() {
                None => DapOutcome::err("switch_frame: 没有活动调试会话".to_string()),
                Some(client) => {
                    let idx = client.thread_id.and_then(|tid| {
                        client
                            .stack_frames
                            .get(&tid)
                            .and_then(|frames| frames.iter().position(|f| f.id as u64 == *fid))
                    });
                    match idx {
                        Some(i) => {
                            client.active_frame = Some(i);
                            DapOutcome::unit()
                        }
                        None => DapOutcome::err("switch_frame: 这个栈帧不在当前线程里".to_string()),
                    }
                }
            },
        };
        refresh_dap_snapshots(editor, None);
        resolve_here(&session_host, id, outcome);
        helix_event::request_redraw();
        return;
    }

    // 断点三件套只改**本地**断点表 ⇒ 没有会话也要能改：先打点、后启动是常态，
    // 而且断点管理与条件/日志编辑在启动前很常用。
    if matches!(
        &action,
        DapAction::SetBreakpoint { .. }
            | DapAction::RemoveBreakpoint { .. }
            | DapAction::ClearBreakpoints { .. }
    ) {
        breakpoints::dispatch_request(editor, jobs, &action, id);
        return;
    }

    let handle = match dap_client_handle(editor, &params) {
        Ok(handle) => handle,
        Err(err) => {
            resolve_here(&session_host, id, DapOutcome::err(err));
            return;
        }
    };

    // 会话上下文（同步取一次）：线程 id、重启参数、断点归属
    let session_id = match params.get("id").and_then(|v| v.as_u64()) {
        Some(public) => editor.debug_adapters.by_public_id(public),
        None => editor.debug_adapters.active_id(),
    };
    let (client_thread, restart_args) = session_id
        .and_then(|sid| editor.debug_adapters.get_client(sid))
        .map(|c| {
            (
                c.thread_id,
                c.starting_request_args().cloned().unwrap_or(Value::Null),
            )
        })
        .unwrap_or((None, Value::Null));

    // 线程缺省值：走"当前停止的线程"（显式 null/非法值不补默认，保留旧行为）
    if params.get("thread").is_none() {
        action.fill_default_thread(client_thread);
    }

    let action_for_job = action.clone();
    let action_for_callback = action;
    let job = Box::pin(async move {
        let outcome = match &action_for_job {
            DapAction::Restart => match handle.call::<dap::requests::Restart>(restart_args).await {
                Ok(_) => DapOutcome::unit(),
                Err(e) => DapOutcome::err(format!("restart 失败: {e}")),
            },
            action => run_dap_request(&handle, action).await,
        };
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, mut js| {
                // 副作用在**兑现之前**做：Promise 的 .then 里读快照必须已是新状态
                apply_dap_side_effects(editor, &action_for_callback, &outcome, session_id);
                if id == 0 {
                    if let DapOutcome::Err(message) = &outcome {
                        editor.set_error(format!("debug {kind_label}: {message}"));
                    }
                }
                refresh_dap_snapshots(editor, js.as_deref_mut());
                let st = js
                    .as_deref()
                    .map(|host| std::rc::Rc::clone(host.state_rc()))
                    .or_else(|| crate::session_host::get(editor));
                if let Some(st) = st.as_deref() {
                    let _ = helix_js::dap::resolve(st, id, outcome);
                }
                // 兑现后**立刻**把 `.then` 续体泵掉（否则插件里 `.then(...)` 的渲染要等
                // 下一次按键）。注意 `pump_jobs` 自带重入保护：已经在泵里时只记标志，
                // 由外层那次 `run_jobs` 排空 —— 重入会挂死事件循环。
                if let Some(st) = st.as_deref() {
                    if let Err(err) = helix_js::pump_jobs_in(st) {
                        log::error!("dap resolve pump: {err}");
                    }
                }
                helix_event::request_redraw();
            },
        ));
        Ok(call)
    });
    jobs.callback(job);
}
/// 请求成功后的本地状态更新（恢复运行 / 终止后清理）。
pub(super) fn apply_dap_side_effects(
    editor: &mut Editor,
    action: &DapAction,
    outcome: &helix_js::dap::DapOutcome,
    session: Option<helix_dap::registry::DebugAdapterId>,
) {
    if matches!(outcome, helix_js::dap::DapOutcome::Err(_)) {
        return;
    }
    match action {
        DapAction::Continue { .. }
        | DapAction::ReverseContinue { .. }
        | DapAction::StepIn { .. }
        | DapAction::StepOut { .. }
        | DapAction::Next { .. } => {
            resume_session(editor, session);
        }
        DapAction::Terminate => {
            let target = session.or_else(|| editor.debug_adapters.active_id());
            if let Some(id) = target {
                let public = editor.debug_adapters.public_id(id).unwrap_or(0);
                editor.debug_adapters.remove_client(id);
                editor.emit_dap_event("dap-session", json!({ "id": public, "kind": "removed" }));
                editor.breakpoints.invalidate_session(public);
            } else {
                editor.breakpoints.invalidate_all();
            }
            editor.set_status("调试会话已结束");
        }
        DapAction::Pause { .. }
        | DapAction::Restart
        | DapAction::TerminateThreads { .. }
        | DapAction::Threads
        | DapAction::StackFrames { .. }
        | DapAction::Scopes { .. }
        | DapAction::Variables { .. }
        | DapAction::Eval { .. }
        | DapAction::SetExpression { .. }
        | DapAction::Disassemble { .. }
        | DapAction::ReadMemory { .. }
        | DapAction::WriteMemory { .. }
        | DapAction::DataBreakpointInfo { .. }
        | DapAction::SetDataBreakpoints { .. }
        | DapAction::SetFunctionBreakpoints { .. }
        | DapAction::SetInstructionBreakpoints { .. }
        | DapAction::Modules { .. }
        | DapAction::LoadedSources
        | DapAction::SetVariable { .. }
        | DapAction::Completions { .. }
        | DapAction::ExceptionInfo { .. }
        | DapAction::BreakpointLocations { .. }
        | DapAction::SetExceptionBreakpoints { .. }
        | DapAction::Request { .. }
        | DapAction::SwitchSession { .. }
        | DapAction::SwitchFrame { .. }
        | DapAction::SetBreakpoint { .. }
        | DapAction::RemoveBreakpoint { .. }
        | DapAction::ClearBreakpoints { .. } => {}
    }
}
/// 把 `modules` / `loadedSources` 这类 raw 响应里的源码路径映射回本地。
///
/// 这两个请求走 `helix.dap.request` 逃生口，绕过了 `Client::stack_trace` /
/// `set_breakpoints` 的映射点；不补这一步，容器/远程路径在 Picker 里会打不开。
pub(super) fn map_source_paths_in_response(
    handle: &helix_dap::DapHandle,
    command: &str,
    value: &mut Value,
) {
    let (key, fields): (&str, &[&str]) = match command {
        "modules" => ("modules", &["path", "symbolFilePath"]),
        "loadedSources" => ("sources", &["path"]),
        _ => return,
    };
    map_field_paths(value, key, fields, &|path| handle.to_local_path(path));
}
pub(super) fn map_field_paths(
    value: &mut Value,
    key: &str,
    fields: &[&str],
    map: &dyn Fn(&std::path::Path) -> std::path::PathBuf,
) {
    let Some(items) = value.get_mut(key).and_then(Value::as_array_mut) else {
        return;
    };
    for item in items {
        let Some(obj) = item.as_object_mut() else {
            continue;
        };
        for field in fields {
            let Some(path) = obj.get(*field).and_then(Value::as_str) else {
                continue;
            };
            let mapped = map(std::path::Path::new(path));
            obj.insert(
                (*field).into(),
                Value::String(mapped.to_string_lossy().into_owned()),
            );
        }
    }
}
/// 真正发 DAP 请求（后台任务里跑）。
pub(super) async fn run_dap_request(
    handle: &helix_dap::DapHandle,
    action: &DapAction,
) -> helix_js::dap::DapOutcome {
    use helix_js::dap::DapOutcome;
    match action {
        DapAction::Terminate => unit_from(
            handle
                .call::<dap::requests::Terminate>(Some(dap::requests::TerminateArguments {
                    restart: None,
                }))
                .await,
            "terminate",
        ),
        DapAction::Continue { .. } => match thread_required(action) {
            Ok(tid) => unit_from(
                handle
                    .call::<dap::requests::Continue>(dap::requests::ContinueArguments {
                        thread_id: tid,
                    })
                    .await,
                "continue",
            ),
            Err(err) => err,
        },
        DapAction::Pause { .. } => match thread_required(action) {
            Ok(tid) => unit_from(
                handle
                    .call::<dap::requests::Pause>(dap::requests::PauseArguments { thread_id: tid })
                    .await,
                "pause",
            ),
            Err(err) => err,
        },
        DapAction::StepIn { .. } => match thread_required(action) {
            Ok(tid) => unit_from(
                handle
                    .call::<dap::requests::StepIn>(dap::requests::StepInArguments {
                        thread_id: tid,
                        target_id: None,
                        granularity: None,
                    })
                    .await,
                "step_in",
            ),
            Err(err) => err,
        },
        DapAction::StepOut { .. } => match thread_required(action) {
            Ok(tid) => unit_from(
                handle
                    .call::<dap::requests::StepOut>(dap::requests::StepOutArguments {
                        thread_id: tid,
                        granularity: None,
                    })
                    .await,
                "step_out",
            ),
            Err(err) => err,
        },
        DapAction::Next { .. } => match thread_required(action) {
            Ok(tid) => unit_from(
                handle
                    .call::<dap::requests::Next>(dap::requests::NextArguments {
                        thread_id: tid,
                        granularity: None,
                    })
                    .await,
                "next",
            ),
            Err(err) => err,
        },
        DapAction::ReverseContinue { .. } => match thread_required(action) {
            Ok(tid) => unit_from(handle.reverse_continue(tid).await, "reverse_continue"),
            Err(err) => err,
        },
        DapAction::TerminateThreads { ids } => unit_from(
            handle.terminate_threads(ids.clone()).await,
            "terminate_threads",
        ),
        DapAction::Threads => json_from(
            handle
                .request::<dap::requests::Threads>(Some(dap::requests::ThreadsArguments {}))
                .await,
            "threads",
            |resp| {
                resp.threads
                    .into_iter()
                    .map(|t| {
                        json!({"id": t.id.to_string().parse::<i64>().unwrap_or(0), "name": t.name})
                    })
                    .collect::<Vec<_>>()
            },
        ),
        DapAction::StackFrames { .. } => match thread_required(action) {
            Ok(tid) => json_from(
                handle.stack_trace(tid).await,
                "stack_frames",
                |(frames, _)| {
                    frames
                        .into_iter()
                        .map(|f| {
                            json!({
                                "id": f.id,
                                "name": f.name,
                                "source": f.source.as_ref().and_then(|s| s.path.as_ref()).map(|p| p.to_string_lossy().to_string()),
                                // 0 起始（与 row 口径统一）
                                "line": f.line.saturating_sub(1),
                                "column": f.column.saturating_sub(1),
                                "end_line": f.end_line.map(|l| l.saturating_sub(1)),
                                "end_column": f.end_column.map(|c| c.saturating_sub(1)),
                                "instructionPointerReference": f.instruction_pointer_reference,
                            })
                        })
                        .collect::<Vec<_>>()
                },
            ),
            Err(err) => err,
        },
        DapAction::Scopes { frame } => json_from(handle.scopes(*frame).await, "scopes", |scopes| {
            scopes
                .into_iter()
                .map(|s| {
                    json!({
                        "name": s.name,
                        "variablesReference": s.variables_reference,
                        "expensive": s.expensive,
                    })
                })
                .collect::<Vec<_>>()
        }),
        DapAction::Variables {
            reference,
            start,
            count,
        } => json_from(
            handle.variables_paged(*reference, *start, *count).await,
            "variables",
            |vars| {
                vars.into_iter()
                    .map(|v| {
                        json!({
                            "name": v.name,
                            "value": v.value,
                            "type": v.ty,
                            "variablesReference": v.variables_reference,
                            "namedVariables": v.named_variables,
                            "indexedVariables": v.indexed_variables,
                        })
                    })
                    .collect::<Vec<_>>()
            },
        ),
        DapAction::Eval { expr, frame } => {
            let args = dap::requests::EvaluateArguments {
                expression: expr.clone(),
                frame_id: *frame,
                context: None,
                format: None,
            };
            json_from(
                handle.request::<dap::requests::Evaluate>(args).await,
                "eval",
                |resp| {
                    json!({
                        "result": resp.result,
                        "type": resp.ty,
                        "variablesReference": resp.variables_reference,
                    })
                },
            )
        }
        DapAction::SetExpression { expr, value, frame } => json_from(
            handle
                .set_expression(expr.clone(), value.clone(), *frame)
                .await,
            "set_expression",
            |resp| {
                json!({
                    "value": resp.value,
                    "type": resp.ty,
                    "variablesReference": resp.variables_reference,
                })
            },
        ),
        DapAction::Disassemble {
            memory_reference,
            count,
            offset,
            instruction_offset,
        } => json_from(
            handle
                .disassemble(
                    memory_reference.clone(),
                    *count,
                    *offset,
                    *instruction_offset,
                )
                .await,
            "disassemble",
            |instructions| {
                instructions
                    .into_iter()
                    .map(|ins| {
                        json!({
                            "address": ins.address,
                            "instruction": ins.instruction,
                            "symbol": ins.symbol,
                            "location": ins.location.and_then(|s| s.path).map(|p| json!({"path": p.to_string_lossy()})),
                            "line": ins.line,
                            "column": ins.column,
                            "endLine": ins.end_line,
                            "endColumn": ins.end_column,
                        })
                    })
                    .collect::<Vec<_>>()
            },
        ),
        DapAction::ReadMemory {
            memory_reference,
            count,
            offset,
        } => json_from(
            handle
                .read_memory(memory_reference.clone(), *count, *offset)
                .await,
            "read_memory",
            |r| {
                json!({
                    "address": r.address,
                    "data": r.data,
                    "unreadableBytes": r.unreadable_bytes,
                })
            },
        ),
        DapAction::WriteMemory {
            memory_reference,
            data,
            offset,
            allow_partial,
        } => json_from(
            handle
                .write_memory(
                    memory_reference.clone(),
                    data.clone(),
                    *offset,
                    *allow_partial,
                )
                .await,
            "write_memory",
            |r| {
                json!({
                    "bytesWritten": r.bytes_written,
                    "offset": r.offset,
                })
            },
        ),
        DapAction::DataBreakpointInfo {
            reference,
            name,
            frame,
        } => json_from(
            handle
                .data_breakpoint_info(*reference, name.clone(), *frame)
                .await,
            "data_breakpoint_info",
            |r| {
                json!({
                    "dataId": r.data_id,
                    "description": r.description,
                    "accessTypes": r.access_types,
                    "canPersist": r.can_persist,
                })
            },
        ),
        DapAction::SetDataBreakpoints { breakpoints } => json_from(
            handle.set_data_breakpoints(breakpoints.clone()).await,
            "set_data_breakpoints",
            |bps| serde_json::to_value(bps).unwrap_or(Value::Null),
        ),
        DapAction::SetFunctionBreakpoints { breakpoints } => json_from(
            handle.set_function_breakpoints(breakpoints.clone()).await,
            "set_function_breakpoints",
            |bps| serde_json::to_value(bps).unwrap_or(Value::Null),
        ),
        DapAction::SetInstructionBreakpoints { breakpoints } => json_from(
            handle
                .set_instruction_breakpoints(breakpoints.clone())
                .await,
            "set_instruction_breakpoints",
            |bps| serde_json::to_value(bps).unwrap_or(Value::Null),
        ),
        DapAction::Modules { start, count } => {
            json_from(handle.modules(*start, *count).await, "modules", |modules| {
                modules
                    .into_iter()
                    .map(|m| {
                        json!({
                            "id": m.id,
                            "name": m.name,
                            "path": m.path.map(|p| p.to_string_lossy().to_string()),
                            "version": m.version,
                            "symbolStatus": m.symbol_status,
                            "symbolFilePath": m.symbol_file_path,
                            "isOptimized": m.is_optimized,
                            "isUserCode": m.is_user_code,
                        })
                    })
                    .collect::<Vec<_>>()
            })
        }
        DapAction::LoadedSources => {
            json_from(handle.loaded_sources().await, "loaded_sources", |sources| {
                sources
                    .into_iter()
                    .map(|s| {
                        json!({
                            "name": s.name,
                            "path": s.path.map(|p| p.to_string_lossy().to_string()),
                            "sourceReference": s.source_reference,
                        })
                    })
                    .collect::<Vec<_>>()
            })
        }
        DapAction::SetVariable {
            reference,
            name,
            value,
        } => json_from(
            handle
                .set_variable(*reference, name.clone(), value.clone())
                .await,
            "set_variable",
            |resp| {
                json!({
                    "value": resp.value,
                    "type": resp.ty,
                    "variablesReference": resp.variables_reference,
                })
            },
        ),
        DapAction::Completions {
            text,
            column,
            frame,
        } => json_from(
            handle.completions(text.clone(), *column, *frame).await,
            "completions",
            |items| {
                items
                    .into_iter()
                    .map(|it| {
                        json!({
                            "label": it.label,
                            "text": it.text,
                            "sortText": it.sort_text,
                            "detail": it.detail,
                        })
                    })
                    .collect::<Vec<_>>()
            },
        ),
        DapAction::ExceptionInfo { .. } => match thread_required(action) {
            Ok(tid) => json_from(handle.exception_info(tid).await, "exception_info", |info| {
                json!({
                    "exceptionId": info.exception_id,
                    "description": info.description,
                    "breakMode": info.break_mode,
                    "details": info.details,
                })
            }),
            Err(err) => err,
        },
        DapAction::BreakpointLocations {
            path,
            row,
            column,
            end_row,
            end_column,
        } => json_from(
            handle
                .breakpoint_locations(
                    path.clone(),
                    row.saturating_add(1),
                    *column,
                    end_row.map(|v| v + 1),
                    *end_column,
                )
                .await,
            "breakpoint_locations",
            |locations| {
                locations
                    .into_iter()
                    .map(|loc| {
                        json!({
                            "line": loc.line.saturating_sub(1),
                            "column": loc.column,
                            "end_line": loc.end_line.map(|l| l.saturating_sub(1)),
                            "end_column": loc.end_column,
                        })
                    })
                    .collect::<Vec<_>>()
            },
        ),
        DapAction::SetExceptionBreakpoints { filters } => unit_from(
            handle
                .call::<dap::requests::SetExceptionBreakpoints>(
                    dap::requests::SetExceptionBreakpointsArguments {
                        filters: filters.clone(),
                    },
                )
                .await,
            "set_exception_breakpoints",
        ),
        DapAction::Request { name, args } => match handle.call_raw(name, args.clone()).await {
            Ok(mut v) => {
                map_source_paths_in_response(handle, name, &mut v);
                DapOutcome::json(v)
            }
            Err(e) => DapOutcome::err(format!("request({name}) 失败: {e}")),
        },
        DapAction::Restart => DapOutcome::err("restart: 缺少会话上下文".to_string()),
        DapAction::SwitchSession { .. }
        | DapAction::SwitchFrame { .. }
        | DapAction::SetBreakpoint { .. }
        | DapAction::RemoveBreakpoint { .. }
        | DapAction::ClearBreakpoints { .. } => {
            DapOutcome::err("本地动作不应发往 adapter".to_string())
        }
    }
}
pub(super) fn unit_from<T, E: std::fmt::Display>(
    result: Result<T, E>,
    label: &str,
) -> helix_js::dap::DapOutcome {
    use helix_js::dap::DapOutcome;
    match result {
        Ok(_) => DapOutcome::unit(),
        Err(e) => DapOutcome::err(format!("{label} 失败: {e}")),
    }
}
pub(super) fn json_from<T, E: std::fmt::Display, U: serde::Serialize>(
    result: Result<T, E>,
    label: &str,
    map: impl FnOnce(T) -> U,
) -> helix_js::dap::DapOutcome {
    use helix_js::dap::DapOutcome;
    match result {
        Ok(value) => DapOutcome::json(map(value)),
        Err(e) => DapOutcome::err(format!("{label} 失败: {e}")),
    }
}
pub(super) fn thread_required(
    action: &DapAction,
) -> Result<helix_dap::ThreadId, helix_js::dap::DapOutcome> {
    use helix_js::dap::DapOutcome;
    let (thread, missing) = match action {
        DapAction::Continue { thread } => (
            *thread,
            "continue: 当前没有停止的线程（先 :debug-sessions 切换会话）",
        ),
        DapAction::ReverseContinue { thread } => (*thread, "reverse_continue: 当前没有停止的线程"),
        DapAction::Pause { thread } => (*thread, "pause: 需要 thread"),
        DapAction::StepIn { thread } => (*thread, "step_in: 当前没有停止的线程"),
        DapAction::StepOut { thread } => (*thread, "step_out: 当前没有停止的线程"),
        DapAction::Next { thread } => (*thread, "next: 当前没有停止的线程"),
        DapAction::StackFrames { thread } => (*thread, "stack_frames: 需要 thread"),
        DapAction::ExceptionInfo { thread } => (*thread, "exception_info: 需要 thread"),
        _ => {
            return Err(DapOutcome::err(
                "thread_required: 动作不需要线程".to_string(),
            ))
        }
    };
    thread.ok_or_else(|| DapOutcome::err(missing))
}
/// `helix.dap.launch` / `attach`：与 `:debug-start` 同一条路（reserve → 后台 spawn → 回调插入）。
pub(super) fn dispatch_dap_start(
    editor: &mut Editor,
    jobs: &mut Jobs,
    request_id: u64,
    kind: String,
    params: Value,
) {
    use helix_js::dap::DapOutcome;
    let session_host = crate::session_host::get(editor);
    // Refuse to spawn a debug adapter from JS in an untrusted workspace.
    let workspace = doc!(editor).workspace_root().to_path_buf();
    if !editor
        .workspace_trust
        .query(&workspace, helix_loader::workspace_trust::TrustQuery::Dap)
        .is_trusted()
    {
        if let Some(st) = session_host.as_deref() {
            let _ = helix_js::dap::resolve(
                st,
                request_id,
                DapOutcome::err(
                    "Workspace is not trusted. Run `:workspace-trust` to enable the debug adapter.",
                ),
            );
        }
        return;
    }
    let doc = doc!(editor);
    let Some(config) = doc.language_config().and_then(|c| c.debugger.as_ref()) else {
        if let Some(st) = session_host.as_deref() {
            let _ = helix_js::dap::resolve(
                st,
                request_id,
                DapOutcome::err("这个语言没有配置调试适配器（[language.debugger]）"),
            );
        }
        return;
    };
    let config = config.clone();
    let language = doc.language_name().unwrap_or_default().to_string();
    let template = match params.get("name").and_then(|v| v.as_str()) {
        Some(name) => config.templates.iter().find(|t| t.name == name).cloned(),
        None => config.templates.first().cloned(),
    };
    let Some(template) = template else {
        if let Some(st) = session_host.as_deref() {
            let _ = helix_js::dap::resolve(
                st,
                request_id,
                DapOutcome::err(format!("没有名为 {:?} 的调试模板", params.get("name"))),
            );
        }
        return;
    };
    // 模板参数 + 调用方覆盖
    let mut args: std::collections::HashMap<String, Value> = template
        .args
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    args.insert("cwd".into(), json!(helix_stdx::env::current_working_dir()));
    if let Some(extra) = params.get("args").and_then(|v| v.as_object()) {
        for (k, v) in extra {
            args.insert(k.clone(), v.clone());
        }
    }
    let args = Value::Object(args.into_iter().collect());
    let path_mappings = helix_dap::PathMapping::from_launch_args(&args);
    let args = helix_dap::PathMapping::strip_launch_args(&args);
    let start_id = editor.debug_adapters.reserve();
    let public_id = editor.debug_adapters.public_id(start_id);
    let config_for_job = config.clone();
    let kind_for_job = kind.clone();
    let adapter_name = config.name.clone();

    let fail_start = move |message: String| -> Callback {
        Callback::EditorCompositor(Box::new(move |editor, _compositor, js| {
            editor.debug_adapters.remove_client(start_id);
            let st = js
                .as_deref()
                .map(|host| std::rc::Rc::clone(host.state_rc()))
                .or_else(|| crate::session_host::get(editor));
            if let Some(st) = st.as_deref() {
                let _ = helix_js::dap::resolve(st, request_id, DapOutcome::err(message));
            }
            helix_event::request_redraw();
        }))
    };

    let job = Box::pin(async move {
        let spawned =
            helix_dap::registry::Registry::spawn_raw(start_id, None, &config_for_job).await;
        let (mut client, receiver) = match spawned {
            Ok(v) => v,
            Err(e) => {
                return Ok(fail_start(format!("启动 adapter 失败: {e}")));
            }
        };
        client.set_path_mappings(path_mappings);
        let handle = client.handle();
        let caps = match handle
            .request::<dap::requests::Initialize>(helix_dap::initialize_arguments(&adapter_name))
            .await
        {
            Ok(caps) => caps,
            Err(e) => {
                return Ok(fail_start(format!("initialize 失败: {e}")));
            }
        };
        let args_for_record = args.clone();
        // 先插入注册表再发 launch/attach：否则 launch 期间的 `runInTerminal`
        // 等反向请求滞留在 receiver 里，双方互等直到 20s 超时。
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, mut js| {
                let inserted = editor.debug_adapters.insert_client(
                    start_id,
                    client,
                    receiver,
                    &config_for_job,
                    true,
                );
                if let Err(e) = inserted {
                    editor.debug_adapters.remove_client(start_id);
                    refresh_dap_snapshots(editor, js.as_deref_mut());
                    let st = js
                        .as_deref()
                        .map(|host| std::rc::Rc::clone(host.state_rc()))
                        .or_else(|| crate::session_host::get(editor));
                    if let Some(st) = st.as_deref() {
                        let _ = helix_js::dap::resolve(
                            st,
                            request_id,
                            DapOutcome::err(format!("插入会话失败: {e}")),
                        );
                    }
                    return;
                }
                if let Some(c) = editor.debug_adapters.get_client_mut(start_id) {
                    c.caps = Some(caps);
                    c.remember_start(&kind_for_job, &args_for_record);
                    c.language = Some(language.clone());
                }
                editor.emit_dap_event(
                    "dap-session",
                    json!({
                        "id": public_id,
                        "kind": "created",
                        "name": adapter_name,
                        "language": language,
                        "state": "running",
                    }),
                );
                refresh_dap_snapshots(editor, js);
                let handle_for_launch = handle.clone();
                let kind_for_launch = kind_for_job.clone();
                tokio::spawn(async move {
                    let started = if kind_for_launch == "launch" {
                        handle_for_launch.call::<dap::requests::Launch>(args).await
                    } else {
                        handle_for_launch.call::<dap::requests::Attach>(args).await
                    };
                    let outcome = match started {
                        Ok(_) => DapOutcome::json(json!({
                            "id": public_id,
                            "name": adapter_name,
                            "language": language,
                            "state": "running",
                        })),
                        Err(e) => DapOutcome::err(format!("{} 请求失败: {e}", kind_for_launch)),
                    };
                    crate::job::dispatch_blocking(move |editor, _compositor, mut js| {
                        refresh_dap_snapshots(editor, js.as_deref_mut());
                        let st = js
                            .as_deref()
                            .map(|host| std::rc::Rc::clone(host.state_rc()))
                            .or_else(|| crate::session_host::get(editor));
                        if let Some(st) = st.as_deref() {
                            let _ = helix_js::dap::resolve(st, request_id, outcome);
                        }
                        helix_event::request_redraw();
                    });
                });
            },
        ));
        Ok(call)
    });
    jobs.callback(job);
}
/// `:debug-continue` / `:debug-next` / `:debug-step-in` / `:debug-step-out` / `:debug-terminate`
pub fn typed_request(cx: &mut crate::compositor::Context, kind: &str) {
    if cx.editor.debug_adapters.get_active_client().is_none() {
        cx.editor.set_error("没有活动调试会话（先 :debug-start）");
        return;
    }
    cx.editor.dap_intents.push(DapIntent::Request {
        kind: kind.to_string(),
        params: json!({}),
    });
}
#[cfg(test)]
mod raw_source_path_tests {
    use super::map_field_paths;
    use serde_json::json;
    use std::path::{Path, PathBuf};

    fn prefix(path: &Path) -> PathBuf {
        PathBuf::from(format!(
            "/local{}",
            path.to_string_lossy().trim_start_matches("/app")
        ))
    }

    #[test]
    fn maps_module_and_source_paths() {
        let mut response = json!({
            "modules": [{ "name": "main", "path": "/app/main", "symbolFilePath": "/app/main.dbg" }]
        });
        map_field_paths(
            &mut response,
            "modules",
            &["path", "symbolFilePath"],
            &prefix,
        );
        assert_eq!(response["modules"][0]["path"], "/local/main");
        assert_eq!(response["modules"][0]["symbolFilePath"], "/local/main.dbg");

        let mut sources = json!({ "sources": [{ "name": "a.rs", "path": "/app/a.rs" }] });
        map_field_paths(&mut sources, "sources", &["path"], &prefix);
        assert_eq!(sources["sources"][0]["path"], "/local/a.rs");
    }
}
