use super::dispatch::{dap_callback, resume_session};
use super::views::{active_debug_handle, open_path_at_line};
use crate::commands::Context;
use crate::compositor::Compositor;
use crate::job::Callback;
use crate::ui::{self, overlay::overlaid, Picker};
use dap::{StackFrame, Thread, ThreadStates};
use helix_dap as dap;
use helix_dap::registry::DebugAdapterId;
use helix_view::editor::DapIntent;
use helix_view::handlers::dap::jump_to_stack_frame;
use helix_view::Editor;
use serde_json::{json, Value};
use std::path::PathBuf;

pub(super) fn thread_picker(
    cx: &mut Context,
    callback_fn: impl Fn(&mut Editor, &dap::Thread) + Send + 'static,
) {
    let debugger = debugger!(cx.editor);

    let future = debugger.threads();
    dap_callback(
        cx.jobs,
        future,
        move |editor, compositor, response: dap::requests::ThreadsResponse| {
            let threads = response.threads;
            if threads.len() == 1 {
                callback_fn(editor, &threads[0]);
                return;
            }
            let debugger = debugger!(editor);

            let thread_states = debugger.thread_states.clone();
            let columns = [
                ui::PickerColumn::new("name", |item: &Thread, _| item.name.as_str().into()),
                ui::PickerColumn::new("state", |item: &Thread, thread_states: &ThreadStates| {
                    thread_states
                        .get(&item.id)
                        .map(|state| state.as_str())
                        .unwrap_or("unknown")
                        .into()
                }),
            ];
            let picker = Picker::new(
                columns,
                0,
                threads,
                thread_states,
                move |cx, thread, _action| callback_fn(cx.editor, thread),
            )
            .with_title("dap threads")
            .with_preview(move |editor, _js, thread| {
                let frames = editor
                    .debug_adapters
                    .get_active_client()
                    .as_ref()?
                    .stack_frames
                    .get(&thread.id)?;
                let frame = frames.first()?;
                let path = frame.source.as_ref()?.path.as_ref()?.as_path();
                let pos = Some((
                    frame.line.saturating_sub(1),
                    frame.end_line.unwrap_or(frame.line).saturating_sub(1),
                ));
                Some((path.into(), pos))
            });
            compositor.push(Box::new(picker));
        },
    );
}
/// `:debug-step-in-targets`：adapter 支持 `stepInTargets` 时，选择要进入的目标。
pub fn dap_step_in_targets(cx: &mut Context) {
    let debugger = debugger!(cx.editor);
    if !debugger
        .caps
        .as_ref()
        .and_then(|c| c.supports_step_in_targets_request)
        .unwrap_or(false)
    {
        cx.editor.set_error("这个 adapter 不支持 stepInTargets");
        return;
    }
    let Some(thread_id) = debugger.thread_id else {
        cx.editor.set_error("Current thread is not stopped.");
        return;
    };
    let Some(frame_id) = debugger.current_stack_frame().map(|f| f.id) else {
        cx.editor.set_error("No current stack frame.");
        return;
    };
    let request = debugger.step_in_targets(frame_id);
    dap_callback(
        cx.jobs,
        request,
        move |editor, compositor, response: Value| {
            let targets: dap::requests::StepInTargetsResponse =
                match serde_json::from_value(response) {
                    Ok(targets) => targets,
                    Err(err) => {
                        editor.set_error(format!("解析 stepInTargets 失败: {err}"));
                        return;
                    }
                };
            if targets.targets.is_empty() {
                editor.set_error("没有可选的 step-in target");
                return;
            }
            let columns = [ui::PickerColumn::new(
                "target",
                |target: &dap::requests::StepInTarget, _| target.label.as_str().into(),
            )];
            let picker = Picker::new(columns, 0, targets.targets, (), move |cx, target, _| {
                let session = cx.editor.debug_adapters.active_id();
                let Some(debugger) =
                    session.and_then(|id| cx.editor.debug_adapters.get_client_mut(id))
                else {
                    return;
                };
                let request = debugger.step_in_with_target(thread_id, Some(target.id));
                dap_callback(cx.jobs, request, move |editor, _, _response: Value| {
                    resume_session(editor, session);
                });
            })
            .with_title("step in targets");
            compositor.push(Box::new(overlaid(picker)));
        },
    );
}
/// `:debug-goto-targets`：对当前栈帧位置查询 `gotoTargets`，选中后 `goto`。
pub fn dap_goto_targets(cx: &mut Context) {
    let debugger = debugger!(cx.editor);
    if !debugger
        .caps
        .as_ref()
        .and_then(|c| c.supports_goto_targets_request)
        .unwrap_or(false)
    {
        cx.editor.set_error("这个 adapter 不支持 gotoTargets");
        return;
    }
    let Some(thread_id) = debugger.thread_id else {
        cx.editor.set_error("Current thread is not stopped.");
        return;
    };
    let Some(frame) = debugger.current_stack_frame() else {
        cx.editor.set_error("No current stack frame.");
        return;
    };
    let Some(path) = frame.source.as_ref().and_then(|s| s.path.clone()) else {
        cx.editor.set_error("当前栈帧没有源码路径");
        return;
    };
    let line = frame.line;
    let request = debugger.goto_targets(&path, line);
    dap_callback(
        cx.jobs,
        request,
        move |editor, compositor, response: Value| {
            let targets: dap::requests::GotoTargetsResponse = match serde_json::from_value(response)
            {
                Ok(targets) => targets,
                Err(err) => {
                    editor.set_error(format!("解析 gotoTargets 失败: {err}"));
                    return;
                }
            };
            if targets.targets.is_empty() {
                editor.set_error("没有可选的 goto target");
                return;
            }
            let columns = [ui::PickerColumn::new(
                "target",
                |target: &dap::requests::GotoTarget, _| {
                    format!("{}  L{}", target.label, target.line).into()
                },
            )];
            let picker = Picker::new(columns, 0, targets.targets, (), move |cx, target, _| {
                let session = cx.editor.debug_adapters.active_id();
                let Some(debugger) =
                    session.and_then(|id| cx.editor.debug_adapters.get_client_mut(id))
                else {
                    return;
                };
                let request = debugger.goto(thread_id, target.id);
                dap_callback(cx.jobs, request, move |editor, _, _response: Value| {
                    resume_session(editor, session);
                });
            })
            .with_title("goto targets");
            compositor.push(Box::new(overlaid(picker)));
        },
    );
}
/// 切换活动调试会话（多会话时才有意义）。
///
/// 每个会话显示 `adapter 名 + 状态`；`▸` 标当前。选中后只改 `active`，不发任何请求
/// —— `stopped`/`continued` 事件仍会照常打到各自的会话上（事件本身带 id）。
pub fn dap_sessions(cx: &mut Context) {
    let ids = cx.editor.debug_adapters.session_ids();
    if ids.is_empty() {
        cx.editor.set_error("没有调试会话（先 :debug-start）");
        return;
    }
    let active = cx.editor.debug_adapters.active_id();
    let items: Vec<(DebugAdapterId, String)> = ids
        .iter()
        .map(|id| {
            let client = cx.editor.debug_adapters.get_client(*id);
            let name = client
                .and_then(|c| c.config.as_ref().map(|cfg| cfg.name.clone()))
                .unwrap_or_else(|| "adapter".to_string());
            let state = match client.map(|c| c.thread_id.is_some()) {
                Some(true) => "stopped",
                Some(false) => "running",
                None => "unknown",
            };
            (
                *id,
                format!(
                    "{} {name} ({state})",
                    if Some(*id) == active { "▸" } else { " " }
                ),
            )
        })
        .collect();

    let columns = [ui::PickerColumn::new(
        "session",
        |item: &(DebugAdapterId, String), _| item.1.as_str().into(),
    )];
    let picker = Picker::new(columns, 0, items, (), move |cx, (id, label), _action| {
        cx.editor.debug_adapters.set_active_client(*id);
        cx.editor
            .set_status(format!("Active debug session: {}", label.trim()));
    })
    .with_title("dap sessions");
    cx.push_layer(Box::new(picker))
}
pub fn dap_switch_thread(cx: &mut Context) {
    thread_picker(cx, |editor, thread| {
        // 拉栈帧要等 adapter 回包 ⇒ 排队，不做 `block_on`
        editor.dap_intents.push(DapIntent::SwitchThread(thread.id));
    })
}
pub fn dap_switch_stack_frame(cx: &mut Context) {
    let debugger = debugger!(cx.editor);

    let thread_id = match debugger.thread_id {
        Some(thread_id) => thread_id,
        None => {
            cx.editor.set_error("No thread is currently active");
            return;
        }
    };

    let Some(frames_vec) = debugger.stack_frames.get(&thread_id) else {
        cx.editor
            .set_error("No stack frames available for the active thread");
        return;
    };
    let frames = frames_vec.iter().cloned().enumerate().collect::<Vec<_>>();
    let thread_state = debugger
        .thread_states
        .get(&thread_id)
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());

    let columns = [ui::PickerColumn::new(
        "frame",
        |item: &(usize, StackFrame), thread_state: &String| {
            format!("{} ({})", item.1.name, thread_state).into()
        },
    )];
    let picker = Picker::new(
        columns,
        0,
        frames,
        thread_state,
        move |cx, (index, frame), _action| {
            let debugger = debugger!(cx.editor);
            debugger.active_frame = Some(*index);
            jump_to_stack_frame(cx.editor, frame);
        },
    )
    .with_title("stack frames")
    .with_preview(move |_editor, _js, (_index, frame)| {
        frame.source.as_ref().and_then(|source| {
            source.path.as_ref().map(|path| {
                (
                    path.as_path().into(),
                    Some((
                        frame.line.saturating_sub(1),
                        frame.end_line.unwrap_or(frame.line).saturating_sub(1),
                    )),
                )
            })
        })
    });
    cx.push_layer(Box::new(picker))
}
/// `:debug-breakpoints`：picker 列出全部断点，Enter 跳转。
pub fn debug_breakpoints_picker(cx: &mut crate::compositor::Context) {
    let job = Box::pin(async move {
        let call: Callback = Callback::EditorCompositor(Box::new(
            |editor: &mut Editor, compositor: &mut Compositor, _js| {
                let items: Vec<(PathBuf, usize, String)> = editor
                    .breakpoints
                    .list(None)
                    .into_iter()
                    .map(|(path, bp)| {
                        let mut extra = String::new();
                        if let Some(cond) = &bp.condition {
                            extra.push_str(&format!(" cond:{cond}"));
                        }
                        if let Some(log) = &bp.log_message {
                            extra.push_str(&format!(" log:{log}"));
                        }
                        if !bp.verified {
                            extra.push_str(" (unverified)");
                        }
                        let mark = if bp.enabled { "●" } else { "◯" };
                        (
                            path.to_path_buf(),
                            bp.line,
                            format!(
                                "{mark} {}:{} {}{}",
                                path.display(),
                                bp.line + 1,
                                bp.message.clone().unwrap_or_default(),
                                extra
                            ),
                        )
                    })
                    .collect();
                if items.is_empty() {
                    editor.set_status("没有断点");
                    return;
                }
                let columns = [ui::PickerColumn::new(
                    "breakpoints",
                    |item: &(PathBuf, usize, String), _| item.2.as_str().into(),
                )];
                let picker = Picker::new(columns, 0, items, (), move |cx, item, _action| {
                    let (path, line, _) = item;
                    open_path_at_line(cx.editor, path, *line);
                })
                .with_title("debug breakpoints");
                compositor.push(Box::new(picker));
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
/// `:debug-exception-filters`：picker 切换异常过滤器。
pub fn debug_exception_filters_picker(cx: &mut crate::compositor::Context) {
    let Some(client) = cx.editor.debug_adapters.get_active_client() else {
        cx.editor.set_error("没有活动调试会话（先 :debug-start）");
        return;
    };
    let filters: Vec<(String, String, bool, bool)> = client
        .caps
        .as_ref()
        .and_then(|c| c.exception_breakpoint_filters.as_ref())
        .map(|list| {
            list.iter()
                .map(|f| {
                    let enabled = client.exception_filters.contains(&f.filter);
                    (
                        f.filter.clone(),
                        f.label.clone(),
                        f.supports_condition.unwrap_or(false),
                        enabled,
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if filters.is_empty() {
        cx.editor.set_status("这个 adapter 没有异常过滤器");
        return;
    }
    let job = Box::pin(async move {
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |_editor: &mut Editor, compositor: &mut Compositor, _js| {
                let items: Vec<(String, String, bool)> = filters
                    .into_iter()
                    .map(|(filter, label, _cond, enabled)| {
                        let mark = if enabled { "[x]" } else { "[ ]" };
                        (filter, format!("{mark} {label}"), enabled)
                    })
                    .collect();
                let columns = [ui::PickerColumn::new(
                    "exception filter",
                    |item: &(String, String, bool), _| item.1.as_str().into(),
                )];
                let picker = Picker::new(columns, 0, items, (), move |cx, item, _action| {
                    let filter = item.0.clone();
                    let Some(client) = cx.editor.debug_adapters.get_active_client_mut() else {
                        cx.editor.set_error("没有活动调试会话");
                        return;
                    };
                    if let Some(pos) = client.exception_filters.iter().position(|f| *f == filter) {
                        client.exception_filters.remove(pos);
                    } else {
                        client.exception_filters.push(filter);
                    }
                    let active = client.exception_filters.clone();
                    cx.editor.dap_intents.push(DapIntent::Request {
                        kind: "set_exception_breakpoints".to_string(),
                        params: json!({ "filters": active }),
                    });
                    cx.editor.set_status(format!(
                        "异常过滤器: {}",
                        if active.is_empty() {
                            "(none)".into()
                        } else {
                            active.join(", ")
                        }
                    ));
                })
                .with_title("debug exception filters");
                compositor.push(Box::new(picker));
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
/// `:debug-modules` / `:debug-loaded-sources`：异步拉取后用原生 picker 展示。
pub fn modules_picker(cx: &mut crate::compositor::Context, loaded_sources: bool) {
    let (handle, _, _) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let job = Box::pin(async move {
        let items: Vec<(Option<PathBuf>, String)> = if loaded_sources {
            match handle.loaded_sources().await {
                Ok(sources) => sources
                    .into_iter()
                    .map(|s| {
                        let path = s.path;
                        let label = format!(
                            "{}  {}",
                            s.name.unwrap_or_default(),
                            path.as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_else(|| "<no path>".into())
                        );
                        (path, label)
                    })
                    .collect(),
                Err(err) => {
                    let call: Callback =
                        Callback::EditorCompositor(Box::new(move |editor, _, _| {
                            editor.set_error(format!("debug-loaded-sources 失败: {err}"));
                        }));
                    return Ok(call);
                }
            }
        } else {
            match handle.modules(None, None).await {
                Ok(modules) => modules
                    .into_iter()
                    .map(|m| {
                        let path = m.path;
                        let label = format!(
                            "{}  {}  {}",
                            m.name,
                            m.version.unwrap_or_default(),
                            path.as_ref()
                                .map(|p| p.display().to_string())
                                .unwrap_or_default()
                        );
                        (path, label)
                    })
                    .collect(),
                Err(err) => {
                    let call: Callback =
                        Callback::EditorCompositor(Box::new(move |editor, _, _| {
                            editor.set_error(format!("debug-modules 失败: {err}"));
                        }));
                    return Ok(call);
                }
            }
        };
        let title = if loaded_sources {
            "debug loaded sources"
        } else {
            "debug modules"
        };
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, _js| {
                if items.is_empty() {
                    editor.set_status("列表为空");
                    return;
                }
                let columns = [ui::PickerColumn::new(
                    "item",
                    |item: &(Option<PathBuf>, String), _| item.1.as_str().into(),
                )];
                let picker = Picker::new(columns, 0, items, (), move |cx, item, _action| {
                    if let Some(path) = &item.0 {
                        open_path_at_line(cx.editor, path, 0);
                    } else {
                        cx.editor.set_status("没有本地路径");
                    }
                })
                .with_title(title);
                compositor.push(Box::new(picker));
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
/// `:debug-sessions`（多会话切换）
///
/// Picker **在回调里构造**：`Picker` 的回调不是 `Send`，先建好再搬进 job 会编译不过
/// （`theme` / LSP code action 那些 typed 命令也是这么写的）。
pub fn typed_sessions(cx: &mut crate::compositor::Context) {
    let ids = cx.editor.debug_adapters.session_list();
    if ids.is_empty() {
        cx.editor.set_error("没有调试会话（先 :debug-start）");
        return;
    }
    let active = cx.editor.debug_adapters.active_id();
    let items: Vec<(DebugAdapterId, String)> = ids
        .into_iter()
        .map(|(public, id)| {
            let client = cx.editor.debug_adapters.get_client(id);
            let name = client
                .and_then(|c| c.config.as_ref().map(|cfg| cfg.name.clone()))
                .unwrap_or_else(|| "adapter".to_string());
            let state = if client.map(|c| c.thread_id.is_some()).unwrap_or(false) {
                "stopped"
            } else {
                "running"
            };
            let mark = if Some(id) == active { "▸" } else { " " };
            (id, format!("{mark} #{public} {name} ({state})"))
        })
        .collect();

    let job = Box::pin(async move {
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |_editor: &mut Editor, compositor: &mut Compositor, mut _js| {
                let columns = [ui::PickerColumn::new(
                    "session",
                    |item: &(DebugAdapterId, String), _| item.1.as_str().into(),
                )];
                let picker = Picker::new(columns, 0, items, (), move |cx, (id, label), _action| {
                    cx.editor.debug_adapters.set_active_client(*id);
                    cx.editor
                        .set_status(format!("Active debug session: {}", label.trim()));
                })
                .with_title("dap sessions");
                compositor.push(Box::new(picker));
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
