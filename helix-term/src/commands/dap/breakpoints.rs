//! 断点领域操作：本地表变更、快照/事件通知、adapter 同步与回填。
//!
//! `helix.dap.set_breakpoint` / `remove_breakpoint` / `clear_breakpoints` 与
//! `DapIntent::SyncBreakpoints` 共享这里的本地变更与 [`sync_to_active`]，
//! 避免两条路径在选项处理、能力检查或回填上漂移。

use super::action::DapAction;
use super::dispatch::dap_callback;
use super::refresh_dap_snapshots;
use super::views::active_debug_handle;
use crate::commands::Context;
use crate::compositor::Compositor;
use crate::debug_ui;
use crate::job::{Callback, Jobs};
use crate::ui::{self, overlay::overlaid, Picker, Prompt, PromptEvent};
use helix_dap as dap;
use helix_view::editor::{Breakpoint, DapIntent};
use helix_view::handlers::dap::check_breakpoint_caps;
use helix_view::Editor;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// `set_breakpoint` 可选 `opts`（字段缺省沿用旧行为：清掉条件类字段）。
#[derive(Debug, Default, Clone)]
pub(crate) struct BreakpointOptions {
    pub condition: Option<String>,
    pub hit_condition: Option<String>,
    pub log_message: Option<String>,
    pub column: Option<usize>,
    pub enabled: Option<bool>,
}

impl BreakpointOptions {
    pub(crate) fn from_params(params: &Value) -> Option<Self> {
        let opts = params.get("opts")?;
        Some(Self {
            condition: opts
                .get("condition")
                .and_then(Value::as_str)
                .map(String::from),
            hit_condition: opts.get("hit").and_then(Value::as_str).map(String::from),
            log_message: opts.get("log").and_then(Value::as_str).map(String::from),
            // DAP 列号 1 起始；None/缺省 = 沿用原断点的列
            column: opts
                .get("column")
                .and_then(Value::as_u64)
                .map(|c| c as usize),
            enabled: opts.get("enabled").and_then(Value::as_bool),
        })
    }
}

/// 一次本地断点变更后要推给 adapter 的载荷。
#[derive(Debug, Clone)]
pub(crate) struct BreakpointChange {
    pub path: PathBuf,
    pub snapshot: Vec<dap::SourceBreakpoint>,
}

/// 先刷快照再发事件：`helix.dap.list_breakpoints()` 读的是缓存快照，
/// 不能让插件读到变更前的中间状态。
pub(crate) fn emit_breakpoints_changed(editor: &mut Editor) {
    refresh_dap_snapshots(editor, None);
    editor.emit_dap_event("dap-breakpoints", serde_json::json!({}));
}

fn finish_change(editor: &mut Editor, path: PathBuf) -> BreakpointChange {
    let snapshot = editor.breakpoints.source_breakpoints(&path);
    emit_breakpoints_changed(editor);
    BreakpointChange { path, snapshot }
}

fn queue_sync(editor: &mut Editor, path: PathBuf) {
    editor.dap_intents.push(DapIntent::SyncBreakpoints(path));
}

pub(crate) fn apply_set(
    editor: &mut Editor,
    path: PathBuf,
    row: usize,
    opts: Option<&BreakpointOptions>,
) -> BreakpointChange {
    let mut bp = editor
        .breakpoints
        .get(&path, row)
        .cloned()
        .unwrap_or_else(|| Breakpoint::new(row));
    if let Some(opts) = opts {
        bp.condition = opts.condition.clone();
        bp.hit_condition = opts.hit_condition.clone();
        bp.log_message = opts.log_message.clone();
        if let Some(column) = opts.column {
            bp.column = Some(column);
        }
        if let Some(enabled) = opts.enabled {
            bp.enabled = enabled;
            if !enabled {
                bp.adapters.clear();
                bp.refresh_view();
            }
        }
    }
    editor.breakpoints.set(path.clone(), bp);
    finish_change(editor, path)
}

pub(crate) fn apply_remove(editor: &mut Editor, path: PathBuf, row: usize) -> BreakpointChange {
    editor.breakpoints.remove(&path, row);
    finish_change(editor, path)
}

pub(crate) fn apply_clear(editor: &mut Editor, path: Option<PathBuf>) -> Vec<BreakpointChange> {
    match path {
        Some(path) => {
            editor.breakpoints.clear(Some(&path));
            vec![finish_change(editor, path)]
        }
        None => {
            let paths = editor.breakpoints.paths();
            editor.breakpoints.clear(None);
            emit_breakpoints_changed(editor);
            paths
                .into_iter()
                .map(|path| BreakpointChange {
                    path,
                    snapshot: Vec::new(),
                })
                .collect()
        }
    }
}

/// `:debug-toggle-breakpoint` / gutter 点击：改本地表并排一次同步。
pub(crate) fn toggle_and_sync(editor: &mut Editor, path: PathBuf, line: usize) -> bool {
    let set = editor.breakpoints.toggle(path.clone(), line);
    let _ = finish_change(editor, path.clone());
    queue_sync(editor, path);
    set
}

/// `:debug-run-to-cursor` 的临时断点：覆盖成默认断点并排同步。
pub(crate) fn set_default_and_sync(editor: &mut Editor, path: PathBuf, line: usize) {
    editor.breakpoints.set(path.clone(), Breakpoint::new(line));
    let _ = finish_change(editor, path.clone());
    queue_sync(editor, path);
}

/// 选中 `breakpointLocations` 结果落成断点。
pub(crate) fn set_at_location_and_sync(
    editor: &mut Editor,
    path: &Path,
    loc: &dap::requests::BreakpointLocation,
) {
    let row = loc.line.saturating_sub(1);
    let mut bp = editor
        .breakpoints
        .get(path, row)
        .cloned()
        .unwrap_or_else(|| Breakpoint::new(row));
    bp.line = row;
    bp.column = loc.column;
    let path = path.to_path_buf();
    editor.breakpoints.set(path.clone(), bp);
    let _ = finish_change(editor, path.clone());
    queue_sync(editor, path);
}

/// 条件/日志编辑：按 id/path+line 写回字段，改完刷新并排同步。
pub(crate) fn edit_field_and_sync(
    editor: &mut Editor,
    id: Option<usize>,
    path: &Path,
    line: usize,
    f: impl FnOnce(&mut Breakpoint),
) -> Option<PathBuf> {
    let (changed_path, _) = editor.breakpoints.update_at(path, line, id, f)?;
    let _ = finish_change(editor, changed_path.clone());
    queue_sync(editor, changed_path.clone());
    Some(changed_path)
}

/// 把本地断点表里某文件的当前状态推给活动会话（intent 路径入口：行号漂移、launch 重放等）。
pub(crate) fn sync_path_to_active(editor: &mut Editor, jobs: &mut Jobs, path: PathBuf) {
    let snapshot = editor.breakpoints.source_breakpoints(&path);
    sync_to_active(
        editor,
        jobs,
        vec![BreakpointChange { path, snapshot }],
        None,
    );
}

/// JS API 请求入口：先做本地变更，再把结果同步给活动会话。
pub(crate) fn dispatch_request(
    editor: &mut Editor,
    jobs: &mut Jobs,
    action: &DapAction,
    request_id: u64,
) {
    let request_id = (request_id != 0).then_some(request_id);
    let changes = match action {
        DapAction::SetBreakpoint { path, row, opts } => {
            vec![apply_set(editor, path.clone(), *row, opts.as_ref())]
        }
        DapAction::RemoveBreakpoint { path, row } => {
            vec![apply_remove(editor, path.clone(), *row)]
        }
        DapAction::ClearBreakpoints { path } => apply_clear(editor, path.clone()),
        _ => return,
    };
    sync_to_active(editor, jobs, changes, request_id);
}

/// 共享的 adapter 同步/回填实现。
///
/// 没有会话时仅保留本地状态（launch 后由 `initialized` 重放）；
/// 有会话则逐文件 `setBreakpoints`，回主线程后回填 `verified/id/message`。
/// `request_id` 为 `Some` 时表示 JS Promise，需要刷新快照后兑现。
pub(crate) fn sync_to_active(
    editor: &mut Editor,
    jobs: &mut Jobs,
    changes: Vec<BreakpointChange>,
    request_id: Option<u64>,
) {
    let Some(debugger) = editor.debug_adapters.get_active_client() else {
        if let Some(id) = request_id {
            schedule_js_finish(jobs, id, helix_js::dap::DapOutcome::unit());
        }
        return;
    };
    let handle = debugger.handle();
    let session = editor.debug_adapters.public_id(debugger.id()).unwrap_or(0);
    let caps_error = {
        let caps = debugger.caps.as_ref();
        changes.iter().find_map(|change| {
            check_breakpoint_caps(caps, &editor.breakpoints.for_path(&change.path)).err()
        })
    };
    if let Some(err) = caps_error {
        let message = format!("Failed to set breakpoints: {}", err);
        editor.set_error(message);
        if let Some(id) = request_id {
            schedule_js_finish(
                jobs,
                id,
                helix_js::dap::DapOutcome::err(format!("设置断点失败: {err}")),
            );
        }
        return;
    }

    let job = Box::pin(async move {
        let mut results = Vec::with_capacity(changes.len());
        for change in changes {
            let response = handle
                .set_breakpoints(change.path.clone(), change.snapshot)
                .await;
            results.push((change.path, response));
        }
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, mut js| {
                let mut first_error: Option<String> = None;
                for (path, response) in results {
                    match response {
                        Ok(Some(breakpoints)) => {
                            editor
                                .breakpoints
                                .apply_response(session, &path, &breakpoints);
                        }
                        Ok(None) => {}
                        Err(err) => {
                            editor.set_error(format!("Failed to set breakpoints: {}", err));
                            if first_error.is_none() {
                                first_error = Some(err.to_string());
                            }
                        }
                    }
                }
                match request_id {
                    Some(id) => {
                        let outcome = match first_error {
                            Some(err) => {
                                helix_js::dap::DapOutcome::err(format!("设置断点失败: {err}"))
                            }
                            None => helix_js::dap::DapOutcome::unit(),
                        };
                        finish_js_request(editor, js.as_deref_mut(), id, outcome);
                    }
                    None => {
                        refresh_dap_snapshots(editor, js.as_deref_mut());
                        helix_event::request_redraw();
                    }
                }
            },
        ));
        Ok(call)
    });
    jobs.callback(job);
}

fn schedule_js_finish(jobs: &mut Jobs, request_id: u64, outcome: helix_js::dap::DapOutcome) {
    let job = Box::pin(async move {
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, js| {
                finish_js_request(editor, js, request_id, outcome);
            },
        ));
        Ok(call)
    });
    jobs.callback(job);
}

fn finish_js_request(
    editor: &mut Editor,
    mut js: Option<&mut helix_js::host::JsHost>,
    request_id: u64,
    outcome: helix_js::dap::DapOutcome,
) {
    refresh_dap_snapshots(editor, js.as_deref_mut());
    let st = js
        .as_deref()
        .map(|host| std::rc::Rc::clone(host.state_rc()))
        .or_else(|| crate::session_host::get(editor));
    if let Some(st) = st.as_deref() {
        let _ = helix_js::dap::resolve(st, request_id, outcome);
        if let Err(err) = helix_js::pump_jobs_in(st) {
            log::error!("dap resolve pump: {err}");
        }
    }
    helix_event::request_redraw();
}

/// 当前行的断点：`(path, line, 断点)`。
///
/// 以前返回的是"该文件断点 Vec 里的下标" —— 那个下标在 `BreakpointStore` 里没有意义
/// （表是 `path → line → bp`，行的顺序由 BTreeMap 保证）。用 `(path, line)` 定位更稳：
/// adapter 回填时可能把行号挪走，下标立刻失效。
pub(super) fn get_breakpoint_at_current_line(
    editor: &mut Editor,
) -> Option<(PathBuf, usize, Breakpoint)> {
    let (view, doc) = current!(editor);
    let text = doc.text().slice(..);

    let line = doc.selection(view.id).primary().cursor_line(text);
    let path = doc.path()?;
    let bp = editor.breakpoints.get(path, line)?.clone();
    Some((path.to_path_buf(), line, bp))
}
/// 当前 buffer 的 `(绝对路径, 光标行)`。断点相关命令（键位 + `:`）共用。
pub(super) fn current_path_line(editor: &mut Editor) -> Option<(PathBuf, usize)> {
    let (view, doc) = current!(editor);
    let path = doc.path()?.to_owned();
    let text = doc.text().slice(..);
    let line = doc.selection(view.id).primary().cursor_line(text);
    Some((path, line))
}
pub fn dap_toggle_breakpoint(cx: &mut Context) {
    let Some((path, line)) = current_path_line(cx.editor) else {
        cx.editor
            .set_error("Can't set breakpoint: document has no path");
        return;
    };
    dap_toggle_breakpoint_impl(cx, path, line);
}
pub fn dap_toggle_breakpoint_impl(cx: &mut Context, path: PathBuf, line: usize) {
    // 编辑引起的行号漂移由 `helix_view::breakpoint_remap` 在事件循环里统一重映射，
    // 这里只负责当前行。
    toggle_and_sync(cx.editor, path, line);
}
/// 选中一个 `breakpointLocations` 结果并落成断点。
pub(super) fn set_breakpoint_at_location(
    editor: &mut Editor,
    path: &std::path::Path,
    loc: &dap::requests::BreakpointLocation,
) {
    let row = loc.line.saturating_sub(1);
    set_at_location_and_sync(editor, path, loc);
    editor.set_status(format!(
        "断点 {}:{}{}",
        path.display(),
        row + 1,
        loc.column.map(|c| format!(":{}", c)).unwrap_or_default()
    ));
}
/// `:debug-breakpoint-locations`：查询当前行所有可打断点的位置。
///
/// 模板/内联代码可能在同一行展开成多处（不同列）；adapter 支持
/// `supportsBreakpointLocationsRequest` 时用 Picker 让人选，选中的列写进断点。
pub fn dap_breakpoint_locations(cx: &mut Context) {
    let Some((path, line)) = current_path_line(cx.editor) else {
        cx.editor.set_error("当前文档没有路径");
        return;
    };
    let debugger = debugger!(cx.editor);
    if !debugger
        .caps
        .as_ref()
        .and_then(|c| c.supports_breakpoint_locations_request)
        .unwrap_or(false)
    {
        cx.editor
            .set_error("这个 adapter 不支持 breakpointLocations");
        return;
    }
    let handle = debugger.handle();
    let args = dap::requests::BreakpointLocationsArguments {
        source: dap::Source {
            path: Some(handle.to_remote_path(&path)),
            name: None,
            source_reference: None,
            presentation_hint: None,
            origin: None,
            sources: None,
            adapter_data: None,
            checksums: None,
        },
        line: line + 1,
        column: None,
        end_line: None,
        end_column: None,
    };
    let request = handle.call::<dap::requests::BreakpointLocations>(args);
    dap_callback(
        cx.jobs,
        request,
        move |editor, compositor, response: dap::requests::BreakpointLocationsResponse| {
            let locations = response.breakpoints;
            if locations.is_empty() {
                editor.set_status(format!(
                    "{}:{} 没有可用的断点位置",
                    path.display(),
                    line + 1
                ));
                return;
            }
            if locations.len() == 1 {
                set_breakpoint_at_location(editor, &path, &locations[0]);
                return;
            }
            let columns = [
                ui::PickerColumn::new("line", |item: &dap::requests::BreakpointLocation, _| {
                    item.line.to_string().into()
                }),
                ui::PickerColumn::new("column", |item: &dap::requests::BreakpointLocation, _| {
                    item.column
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| "-".to_string())
                        .into()
                }),
            ];
            let path_for_pick = path.clone();
            let picker = Picker::new(columns, 0, locations, (), move |cx, loc, _action| {
                set_breakpoint_at_location(cx.editor, &path_for_pick, loc);
            })
            .with_title(format!(
                "breakpoint locations {}:{}",
                path.display(),
                line + 1
            ));
            compositor.push(Box::new(overlaid(picker)));
        },
    );
}
pub fn dap_edit_condition(cx: &mut Context) {
    if let Some((path, line, breakpoint)) = get_breakpoint_at_current_line(cx.editor) {
        let bp_id = breakpoint.id;
        let callback = Box::pin(async move {
            let call: Callback =
                Callback::EditorCompositor(Box::new(move |editor, compositor, mut _js| {
                    let mut prompt = Prompt::new(
                        "condition:".into(),
                        None,
                        ui::completers::none,
                        move |cx, input: &str, event: PromptEvent| {
                            if event != PromptEvent::Validate {
                                return;
                            }
                            let value = match input {
                                "" => None,
                                input => Some(input.to_owned()),
                            };
                            if edit_field_and_sync(cx.editor, bp_id, &path, line, |bp| {
                                bp.condition = value
                            })
                            .is_none()
                            {
                                cx.editor.set_error("断点已不存在（可能被 adapter 移除）");
                            }
                        },
                    );
                    if let Some(condition) = breakpoint.condition {
                        prompt.insert_str(&condition, editor)
                    }
                    compositor.push(Box::new(prompt));
                }));
            Ok(call)
        });
        cx.jobs.callback(callback);
    }
}
pub fn dap_edit_log(cx: &mut Context) {
    if let Some((path, line, breakpoint)) = get_breakpoint_at_current_line(cx.editor) {
        let bp_id = breakpoint.id;
        let callback = Box::pin(async move {
            let call: Callback =
                Callback::EditorCompositor(Box::new(move |editor, compositor, mut _js| {
                    let mut prompt = Prompt::new(
                        "log-message:".into(),
                        None,
                        ui::completers::none,
                        move |cx, input: &str, event: PromptEvent| {
                            if event != PromptEvent::Validate {
                                return;
                            }
                            let value = match input {
                                "" => None,
                                input => Some(input.to_owned()),
                            };
                            if edit_field_and_sync(cx.editor, bp_id, &path, line, |bp| {
                                bp.log_message = value
                            })
                            .is_none()
                            {
                                cx.editor.set_error("断点已不存在（可能被 adapter 移除）");
                            }
                        },
                    );
                    if let Some(log_message) = breakpoint.log_message {
                        prompt.insert_str(&log_message, editor)
                    }
                    compositor.push(Box::new(prompt));
                }));
            Ok(call)
        });
        cx.jobs.callback(callback);
    }
}
/// `:debug-function-breakpoint <name>`
pub fn function_breakpoint(cx: &mut crate::compositor::Context, name: String) {
    if name.trim().is_empty() {
        cx.editor.set_error("debug-function-breakpoint: 需要函数名");
        return;
    }
    let (handle, _, session) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let job = Box::pin(async move {
        let result = handle
            .set_function_breakpoints(vec![dap::requests::FunctionBreakpoint {
                name: name.clone(),
                condition: None,
                hit_condition: None,
            }])
            .await;
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, _js| match result {
                Ok(bps) => {
                    let line = format!(
                        "function breakpoint {name}: {} verified",
                        bps.iter().filter(|b| b.verified).count()
                    );
                    editor.push_debug_output(session, "breakpoint", &line);
                    debug_ui::refresh_output(editor, false);
                    editor.set_status(line);
                }
                Err(err) => editor.set_error(format!("debug-function-breakpoint 失败: {err}")),
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}
/// `:debug-toggle-breakpoint`
pub fn typed_toggle_breakpoint(cx: &mut crate::compositor::Context) {
    let Some((path, line)) = current_path_line(cx.editor) else {
        cx.editor
            .set_error("Can't set breakpoint: document has no path");
        return;
    };
    let set = toggle_and_sync(cx.editor, path, line);
    cx.editor.set_status(if set {
        format!("Breakpoint set: {}", line + 1)
    } else {
        format!("Breakpoint cleared: {}", line + 1)
    });
}
