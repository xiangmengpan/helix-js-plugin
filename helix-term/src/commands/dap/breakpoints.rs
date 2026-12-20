//! 断点领域操作：本地表变更、快照/事件通知、adapter 同步与回填。
//!
//! `helix.dap.set_breakpoint` / `remove_breakpoint` / `clear_breakpoints` 与
//! `DapIntent::SyncBreakpoints` 共享这里的本地变更与 [`sync_to_active`]，
//! 避免两条路径在选项处理、能力检查或回填上漂移。

use super::refresh_dap_snapshots;
use crate::compositor::Compositor;
use crate::job::{Callback, Jobs};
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
    kind: &str,
    params: &Value,
    request_id: u64,
) {
    let request_id = (request_id != 0).then_some(request_id);
    let changes = match kind {
        "set_breakpoint" => {
            let path = PathBuf::from(params["path"].as_str().unwrap_or_default());
            let row = params["row"].as_u64().unwrap_or(0) as usize;
            let opts = BreakpointOptions::from_params(params);
            vec![apply_set(editor, path, row, opts.as_ref())]
        }
        "remove_breakpoint" => {
            let path = PathBuf::from(params["path"].as_str().unwrap_or_default());
            let row = params["row"].as_u64().unwrap_or(0) as usize;
            vec![apply_remove(editor, path, row)]
        }
        "clear_breakpoints" => {
            let path = params
                .get("path")
                .and_then(Value::as_str)
                .map(PathBuf::from);
            apply_clear(editor, path)
        }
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
