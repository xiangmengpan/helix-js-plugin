use crate::editor::DapIntent;
use crate::editor::{Action, Breakpoint};
use crate::{align_view, Align, Editor};
use anyhow::bail;
use dap::requests::DisconnectArguments;
use dap::requests::ThreadsArguments;
use helix_core::Selection;
use helix_dap::{
    self as dap, registry::DebugAdapterId, Client, ConnectionType, Payload, Request, ThreadId,
};
use log::{error, warn};
use serde_json::{json, Value};
use std::fmt::Write;

#[macro_export]
macro_rules! debugger {
    ($editor:expr) => {{
        let Some(debugger) = $editor.debug_adapters.get_active_client_mut() else {
            return;
        };
        debugger
    }};
}

/// lldb-dap<=20 的 `runInTerminal` 会再起一个 lldb-dap helper（argv[0] 是实际
/// `.../bin/lldb-dap`），绕过 PATH 里的 wrapper。若 basename 与配置的 adapter
/// command 相同，改回配置 command（通常是 wrapper，负责 LD_LIBRARY_PATH）。
fn rewrite_run_in_terminal_command(command: &str, args: &mut [String]) {
    if command.is_empty() {
        return;
    }
    let Some(first) = args.first_mut() else {
        return;
    };
    let same_name =
        std::path::Path::new(first).file_name() == std::path::Path::new(command).file_name();
    if same_name && first != command {
        *first = command.to_string();
    }
}

// general utils:
pub fn dap_pos_to_pos(doc: &helix_core::Rope, line: usize, column: usize) -> Option<usize> {
    // 1-indexing to 0 indexing
    let line_start = doc.try_line_to_char(line - 1).ok()?;
    // DAP 的 column 以 UTF-16 code unit 计（adapter 基本都按 VS Code 的内部表示回包）。
    // 直接当 char 数会把 CJK/emoji 之前的列算少，光标落到错误位置。
    let target = column.saturating_sub(1);
    let mut utf16 = 0usize;
    let mut chars = 0usize;
    for ch in doc.line(line - 1).chars() {
        // `Rope::line` 含行尾换行符；列号永远不应越过它
        if ch == '\n' || ch == '\r' {
            break;
        }
        if utf16 >= target {
            break;
        }
        utf16 += ch.len_utf16();
        chars += 1;
    }
    Some(line_start + chars)
}

pub async fn select_thread_id(
    editor: &mut Editor,
    adapter_id: Option<DebugAdapterId>,
    thread_id: ThreadId,
    force: bool,
) {
    let debugger = match adapter_id {
        Some(id) => match editor.debug_adapters.get_client_mut(id) {
            Some(debugger) => debugger,
            None => return,
        },
        None => match editor.debug_adapters.get_active_client_mut() {
            Some(debugger) => debugger,
            None => return,
        },
    };

    if !force && debugger.thread_id.is_some() {
        return;
    }

    debugger.thread_id = Some(thread_id);
    fetch_stack_trace(debugger, thread_id).await;

    let frame = debugger
        .stack_frames
        .get(&thread_id)
        .and_then(|frames| frames.first())
        .cloned();
    if let Some(frame) = &frame {
        jump_to_stack_frame(editor, frame);
    }
}

pub async fn fetch_stack_trace(debugger: &mut Client, thread_id: ThreadId) {
    let (frames, _) = match debugger.stack_trace(thread_id).await {
        Ok(frames) => frames,
        Err(_) => {
            debugger.stack_frames.remove(&thread_id);
            debugger.active_frame = None;
            return;
        }
    };
    debugger.stack_frames.insert(thread_id, frames);
    debugger.active_frame = Some(0);
}

pub fn jump_to_stack_frame(editor: &mut Editor, frame: &helix_dap::StackFrame) {
    let path = if let Some(helix_dap::Source {
        path: Some(ref path),
        ..
    }) = frame.source
    {
        path.clone()
    } else {
        editor.set_status("停止帧没有源码位置（adapter 未提供 source.path）；可试 :debug-source");
        return;
    };

    if let Err(e) = editor.open(&path, Action::Replace) {
        editor.set_error(format!("Unable to jump to stack frame: {}", e));
        return;
    }

    let (view, doc) = current!(editor);
    // 记下来：会话结束时把"我们打开、且用户没改过"的文档关掉
    let opened_id = doc.id();
    if !editor.debug_docs_before.contains(&opened_id) {
        editor.debug_opened_docs.insert(opened_id);
    }

    let text_end = doc.text().len_chars().saturating_sub(1);
    let start = dap_pos_to_pos(doc.text(), frame.line, frame.column).unwrap_or(0);
    let end = frame
        .end_line
        .and_then(|end_line| dap_pos_to_pos(doc.text(), end_line, frame.end_column.unwrap_or(0)))
        .unwrap_or(start);

    let selection = Selection::single(start.min(text_end), end.min(text_end));
    doc.set_selection(view.id, selection);
    align_view(doc, view, Align::Center);
}

/// 断点能力检查：条件断点 / 命中条件 / 日志断点。
///
/// 抽出来是因为有**两条路径**都要查（命令的同步路径、`initialized` 的重放路径），
/// 而错误文案必须一致 —— 用户看到的该是"这个 adapter 不支持 X"，不是"设断点失败"。
pub fn check_breakpoint_caps(
    caps: Option<&dap::DebuggerCapabilities>,
    breakpoints: &[Breakpoint],
) -> Result<(), anyhow::Error> {
    let Some(caps) = caps else { return Ok(()) };
    if breakpoints.iter().any(|b| b.condition.is_some())
        && !caps.supports_conditional_breakpoints.unwrap_or_default()
    {
        bail!("Can't edit breakpoint: debugger does not support conditional breakpoints")
    }
    if breakpoints.iter().any(|b| b.hit_condition.is_some())
        && !caps
            .supports_hit_conditional_breakpoints
            .unwrap_or_default()
    {
        bail!("Can't edit breakpoint: debugger does not support hit conditional breakpoints")
    }
    if breakpoints.iter().any(|b| b.log_message.is_some())
        && !caps.supports_log_points.unwrap_or_default()
    {
        bail!("Can't edit breakpoint: debugger does not support logpoints")
    }
    Ok(())
}

/// 把某个文件的断点推给 adapter，并把响应回填进 `store`（**唯一**的推断点实现）。
///
/// 不并行推多个文件：回填要 `&mut store`，并行就得同时持有多份可变借用（不可能）。
/// 断点规模是几十条，"按文件串行"完全够，而且顺序稳定（`paths()` 是 BTreeMap 序）。
pub async fn sync_breakpoints(
    session: u64,
    debugger: &dap::Client,
    store: &mut helix_dap::breakpoints::BreakpointStore,
    path: &std::path::Path,
) -> Result<(), anyhow::Error> {
    check_breakpoint_caps(debugger.caps.as_ref(), &store.for_path(path))?;
    let source_breakpoints = store.source_breakpoints(path);
    let response = debugger
        .set_breakpoints(path.to_path_buf(), source_breakpoints)
        .await?;
    if let Some(breakpoints) = response {
        store.apply_response(session, path, &breakpoints);
    }
    Ok(())
}

impl Editor {
    pub async fn handle_debugger_message(
        &mut self,
        id: DebugAdapterId,
        payload: helix_dap::Payload,
    ) -> bool {
        use helix_dap::{events, Event};

        let adapter_id = id;
        match payload {
            Payload::Event(event) => {
                let event = match Event::parse(&event.event, event.body) {
                    Ok(event) => event,
                    Err(dap::Error::Unhandled) => {
                        log::info!("Discarding unknown DAP event '{}'", event.event);
                        return false;
                    }
                    Err(err) => {
                        log::warn!("Discarding invalid DAP event '{}': {err}", event.event);
                        return false;
                    }
                };
                match event {
                    Event::Stopped(events::StoppedBody {
                        thread_id,
                        description,
                        text,
                        reason,
                        all_threads_stopped,
                        ..
                    }) => {
                        // "跑到光标"的临时断点：命中就摘掉（不留进用户的断点表）
                        // 注意：要在取 `&mut debugger` **之前**做 —— `self` 的其它字段
                        // 和 `debug_adapters` 的可变借用不能同时活着。
                        if let Some((path, row)) = self.debug_temp_breakpoint.take() {
                            self.breakpoints.remove(&path, row);
                            self.dap_intents
                                .push(DapIntent::SyncBreakpoints(path.clone()));
                            self.set_status(format!(
                                "已到光标：{}:{}（临时断点已移除）",
                                path.display(),
                                row + 1
                            ));
                        }
                        let debugger = match self.debug_adapters.get_client_mut(id) {
                            Some(debugger) => debugger,
                            None => return false,
                        };

                        let all_threads_stopped = all_threads_stopped.unwrap_or_default();

                        if all_threads_stopped {
                            // 只刷新线程状态，**不预抓每个线程的栈**：
                            // 线程多时（JVM/JS/Go）N 次串行 `stackTrace` 会把首个
                            // `dap-stopped` 拖慢好几秒，而且当前线程马上还会再抓一次。
                            // 非当前线程由线程 Picker 选中时按需拉取。
                            if let Ok(response) = debugger
                                .request::<dap::requests::Threads>(Some(ThreadsArguments {}))
                                .await
                            {
                                for thread in response.threads {
                                    debugger.thread_states.insert(thread.id, reason.clone());
                                }
                            }
                        } else if let Some(tid) = thread_id {
                            debugger.thread_states.insert(tid, reason.clone()); // TODO: dap uses "type" || "reason"
                            fetch_stack_trace(debugger, tid).await;
                        }

                        // gdb 式：记下"停在哪"（这是借用 `debugger` 的**最后一处** —— 之后
                        // 才能 `select_thread_id(self, …)` 与移动光标）
                        let stop_point = debugger.current_stack_frame().and_then(|f| {
                            let path = f.source.as_ref()?.path.as_ref()?.clone();
                            Some((f.name.clone(), path, f.line))
                        });

                        let scope = match thread_id {
                            Some(id) => format!("Thread {}", id),
                            None => "Target".to_owned(),
                        };

                        // 借用结束：选线程（会动 self）。
                        // `force = true`：即使 `thread_id` 已有值也重新抓栈帧 —— 停止事件
                        // 可能没有配对的 `continued`（attach/pause），旧 frames 不可信。
                        if let Some(tid) = thread_id {
                            select_thread_id(self, Some(adapter_id), tid, true).await;
                        }
                        if self
                            .debug_variables_doc
                            .is_some_and(|id| self.documents.contains_key(&id))
                        {
                            if let Some(frame_id) = self
                                .debug_adapters
                                .get_client(adapter_id)
                                .and_then(|c| c.current_stack_frame())
                                .map(|f| f.id)
                            {
                                self.dap_intents.push(DapIntent::Variables {
                                    frame_id,
                                    focus: false,
                                });
                            }
                        }

                        let text_for_event = text.clone();
                        let mut status = format!("{} stopped because of {}", scope, reason);
                        if let Some(ref desc) = description {
                            write!(status, " {}", desc).unwrap();
                        }
                        if let Some(text) = text {
                            write!(status, " {}", text).unwrap();
                        }
                        if all_threads_stopped {
                            status.push_str(" (all threads stopped)");
                        }

                        // 状态栏："函数 — Thread N  file:line"（比只报 reason 有用），
                        // 并把光标/视口跟到停止行 —— gdb 单步后你总看得见自己在哪
                        if let Some((name, path, row)) = stop_point {
                            status =
                                format!("{}  —  {}  {}:{}", name, scope, path.display(), row + 1);
                            let (view, doc) = crate::current!(self);
                            if doc.path().map(|p| p.to_path_buf()).as_deref()
                                == Some(path.as_path())
                            {
                                let text = doc.text().slice(..);
                                let last = text.len_lines().saturating_sub(1);
                                let line_start = text.line_to_char(row.min(last));
                                let view_id = view.id;
                                doc.set_selection(view_id, Selection::point(line_start));
                                align_view(doc, view, Align::Center);
                            }
                        }
                        self.set_status(status);
                        // 事件放在栈帧抓取**之后**（上面那段已经 await 完）：插件收到事件立刻
                        // `stack_frames()` 才拿得到新帧。
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        if public != 0 {
                            self.dap_intents.push(DapIntent::ApplyLayout {
                                preset: None,
                                session: public,
                            });
                        }
                        self.emit_dap_event(
                            "dap-stopped",
                            json!({
                                "id": public,
                                "reason": reason,
                                "thread_id": thread_id.map(|t| t.to_string().parse::<i64>().unwrap_or(0)),
                                "text": text_for_event,
                                "description": description.clone(),
                                "all_threads_stopped": all_threads_stopped,
                            }),
                        );
                    }
                    Event::Continued(events::ContinuedBody { thread_id, .. }) => {
                        let debugger = match self.debug_adapters.get_client_mut(id) {
                            Some(debugger) => debugger,
                            None => return false,
                        };

                        debugger
                            .thread_states
                            .insert(thread_id, "running".to_owned());
                        if debugger.thread_id == Some(thread_id) {
                            debugger.resume_application();
                        }
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.emit_dap_event(
                            "dap-continued",
                            json!({
                                "id": public,
                                "thread_id": thread_id.to_string().parse::<i64>().unwrap_or(0),
                            }),
                        );
                    }
                    Event::Thread(thread) => {
                        self.set_status(format!("Thread {}: {}", thread.thread_id, thread.reason));
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.emit_dap_event(
                            "dap-thread",
                            json!({
                                "id": public,
                                "reason": thread.reason,
                                "thread_id": thread.thread_id.to_string().parse::<i64>().unwrap_or(0),
                            }),
                        );
                        let debugger = match self.debug_adapters.get_client_mut(id) {
                            Some(debugger) => debugger,
                            None => return false,
                        };

                        debugger.thread_id = Some(thread.thread_id);
                        // set the stack frame for the thread
                    }
                    Event::Breakpoint(events::BreakpointBody { reason, breakpoint }) => {
                        match &reason[..] {
                            "new" => {
                                if let Some(source) = breakpoint.source {
                                    let Some(path) = source.path else {
                                        warn!("DAP breakpoint event missing source path");
                                        return false;
                                    };
                                    // adapter 可能回远程/容器路径；断点表始终用本地路径。
                                    let path = self
                                        .debug_adapters
                                        .get_client(id)
                                        .map(|c| c.to_local_path(&path))
                                        .unwrap_or(path);
                                    let Some(line) = breakpoint.line else {
                                        warn!("DAP breakpoint event missing line");
                                        return false;
                                    };
                                    let path_for_event = path.to_string_lossy().to_string();
                                    self.breakpoints.set(
                                        path,
                                        Breakpoint {
                                            id: breakpoint.id,
                                            verified: breakpoint.verified,
                                            message: breakpoint.message.clone(),
                                            line: line.saturating_sub(1),
                                            column: breakpoint.column,
                                            ..Default::default()
                                        },
                                    );
                                    if let Some(message) = &breakpoint.message {
                                        self.set_status(format!("Breakpoint: {}", message));
                                    }
                                    let public = self.debug_adapters.public_id(id).unwrap_or(0);
                                    self.emit_dap_event(
                                        "dap-breakpoint",
                                        json!({
                                            "id": public,
                                            "path": path_for_event,
                                            "line": line.saturating_sub(1),
                                            "verified": breakpoint.verified,
                                            "message": breakpoint.message,
                                        }),
                                    );
                                }
                            }
                            "changed" => {
                                let Some(id) = breakpoint.id else {
                                    warn!("DAP breakpoint event missing id");
                                    return false;
                                };
                                if let Some(source) = &breakpoint.source {
                                    if source.path.is_none() {
                                        warn!("DAP breakpoint event missing source path");
                                    }
                                }
                                if breakpoint.line.is_none() {
                                    warn!("DAP breakpoint event missing line");
                                }
                                // 按“会话 + id”回填（多会话 id 可能相同）+ 必要时按新行号重排
                                let session =
                                    self.debug_adapters.public_id(adapter_id).unwrap_or(0);
                                if self
                                    .breakpoints
                                    .apply_changed(
                                        session,
                                        id,
                                        breakpoint.verified,
                                        breakpoint.message.clone(),
                                        breakpoint.line.map(|l| l.saturating_sub(1)),
                                        breakpoint.column,
                                    )
                                    .is_none()
                                {
                                    warn!("DAP breakpoint {} not found in store", id);
                                }
                                if let Some(message) = &breakpoint.message {
                                    self.set_status(format!("Breakpoint: {}", message));
                                }
                            }
                            "removed" => {
                                let Some(id) = breakpoint.id else {
                                    warn!("DAP breakpoint event missing id");
                                    return false;
                                };
                                let public = self.debug_adapters.public_id(adapter_id).unwrap_or(0);
                                match self.breakpoints.remove_by_id(public, id) {
                                    Some((path, line)) => {
                                        self.emit_dap_event(
                                            "dap-breakpoint",
                                            json!({
                                                "id": public,
                                                "path": path.to_string_lossy(),
                                                "line": line,
                                                "verified": false,
                                                "removed": true,
                                            }),
                                        );
                                    }
                                    None => warn!("DAP breakpoint {} not found in store", id),
                                }
                            }
                            reason => {
                                warn!("Unknown breakpoint event: {}", reason);
                            }
                        }
                    }
                    Event::Output(events::OutputBody {
                        category, output, ..
                    }) => {
                        let category_for_event = category.clone();
                        let prefix = match category {
                            Some(category) => {
                                if &category == "telemetry" {
                                    return false;
                                }
                                format!("Debug ({}):", category)
                            }
                            None => "Debug:".to_owned(),
                        };

                        log::info!("{}", output);
                        self.set_status(format!("{} {}", prefix, output));
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.push_debug_output(
                            public,
                            category_for_event.as_deref().unwrap_or("console"),
                            &output,
                        );
                        self.emit_dap_event(
                            "dap-output",
                            json!({
                                "id": public,
                                "category": category_for_event,
                                "output": output,
                            }),
                        );
                    }
                    Event::ProgressStart(body) => {
                        let status = {
                            let debugger = match self.debug_adapters.get_client_mut(id) {
                                Some(debugger) => debugger,
                                None => return false,
                            };

                            debugger.progress_start(body.clone())
                        };

                        self.set_status(status);
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.emit_dap_event(
                            "dap-progress",
                            json!({
                                "id": public,
                                "kind": "start",
                                "text": body.title,
                                "percentage": body.percentage,
                            }),
                        );
                    }
                    Event::ProgressUpdate(body) => {
                        let status = {
                            let debugger = match self.debug_adapters.get_client_mut(id) {
                                Some(debugger) => debugger,
                                None => return false,
                            };

                            debugger.progress_update(body.clone())
                        };

                        if let Some(status) = status {
                            self.set_status(status);
                        }
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.emit_dap_event(
                            "dap-progress",
                            json!({
                                "id": public,
                                "kind": "update",
                                "text": body.message,
                                "percentage": body.percentage,
                            }),
                        );
                    }
                    Event::ProgressEnd(body) => {
                        let status = {
                            let debugger = match self.debug_adapters.get_client_mut(id) {
                                Some(debugger) => debugger,
                                None => return false,
                            };

                            debugger.progress_end(body.clone())
                        };

                        if let Some(status) = status {
                            self.set_status(status);
                        }
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.emit_dap_event(
                            "dap-progress",
                            json!({
                                "id": public,
                                "kind": "end",
                                "text": body.message,
                            }),
                        );
                    }
                    Event::Invalidated(body) => {
                        // adapter 说某些引用失效（setVariable / 内存写 / JIT 重编译）。
                        // 核心负责转发；变量视图按需重取。
                        let Some(debugger) = self.debug_adapters.get_client_mut(id) else {
                            return false;
                        };
                        if body
                            .areas
                            .iter()
                            .any(|a| a == "threads" || a == "stacks" || a == "all")
                        {
                            // 栈帧引用变了：丢掉缓存，下次按需重拉
                            debugger.stack_frames.clear();
                            debugger.active_frame = None;
                        }
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.emit_dap_event(
                            "dap-invalidated",
                            json!({
                                "id": public,
                                "areas": body.areas,
                                "thread_id": body.thread_id.map(|t| t.to_string().parse::<i64>().unwrap_or(0)),
                                "stack_frame_id": body.stack_frame_id,
                            }),
                        );
                    }
                    Event::Capabilities(body) => {
                        // 增量合并：事件里没有的字段保持原值
                        if let Some(debugger) = self.debug_adapters.get_client_mut(id) {
                            debugger.merge_capabilities(body.capabilities);
                        }
                    }
                    Event::Process(body) => {
                        // 进程名/PID 对 attach 场景很有用，先写进 Output；会话节点/状态栏
                        // 以后要用也能从这条事件拿。
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.emit_dap_event(
                            "dap-process",
                            json!({
                                "id": public,
                                "name": body.name,
                                "system_process_id": body.system_process_id,
                                "is_local_process": body.is_local_process,
                                "start_method": body.start_method,
                            }),
                        );
                    }
                    Event::Module(body) => {
                        // 模块加载/卸载事件转发给外部扩展。
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.emit_dap_event(
                            "dap-module",
                            json!({
                                "id": public,
                                "reason": body.reason,
                                "module": body.module,
                            }),
                        );
                    }
                    Event::LoadedSource(body) => {
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.emit_dap_event(
                            "dap-loaded-source",
                            json!({
                                "id": public,
                                "reason": body.reason,
                                "source": body.source,
                            }),
                        );
                    }
                    Event::Memory(body) => {
                        log::debug!("dap memory event: {:?}", body);
                    }
                    Event::Initialized(_) => {
                        self.set_status("Debugger initialized...");
                        // 把已有断点全量推给 adapter。`debug_adapters`（不可变借）与
                        // `breakpoints`（可变借）是**不同字段** ⇒ 同时借是合法的，不用先克隆客户端。
                        let paths = self.breakpoints.paths();
                        log::debug!("dap: initialized -> 重放 {} 个文件的断点", paths.len());
                        let session = self.debug_adapters.public_id(id).unwrap_or(0);
                        let mut failure = None;
                        for path in paths {
                            let Some(debugger) = self.debug_adapters.get_client(id) else {
                                break;
                            };
                            if let Err(err) =
                                sync_breakpoints(session, debugger, &mut self.breakpoints, &path)
                                    .await
                            {
                                failure = Some(err);
                                break;
                            }
                        }
                        if let Some(err) = failure {
                            self.set_error(format!("Failed to set breakpoints: {}", err));
                        }

                        let Some(debugger) = self.debug_adapters.get_client(id) else {
                            return false;
                        };
                        if let Err(err) = debugger.configuration_done().await {
                            self.set_error(format!("Debugger configuration failed: {}", err));
                        } else {
                            self.set_status("Debugged application started");
                            // 会话此刻才算真正开始：记下**已经开着**的文档，
                            // 结束时只关"这次会话新打开的"（见 `close_debug_opened_docs`）
                            self.debug_docs_before = self.documents.keys().copied().collect();
                            self.debug_opened_docs.clear();
                            let public = self.debug_adapters.public_id(id).unwrap_or(0);
                            if public != 0 {
                                self.dap_intents.push(DapIntent::ApplyLayout {
                                    preset: None,
                                    session: public,
                                });
                            }
                        }

                        self.debug_adapters.set_active_client(id);
                    }
                    Event::Terminated(terminated) => {
                        // 跑到光标没命中就结束了 ⇒ 临时断点也要摘掉（别留在用户断点表里）
                        if let Some((path, row)) = self.debug_temp_breakpoint.take() {
                            self.breakpoints.remove(&path, row);
                            self.dap_intents.push(DapIntent::SyncBreakpoints(path));
                        }
                        // 先发事件再取可变借用：`public_id` 只读 registry，顺序反了会撞借用检查
                        let public = self.debug_adapters.public_id(adapter_id).unwrap_or(0);
                        let restart_for_event = terminated.as_ref().and_then(|t| t.restart.clone());
                        self.emit_dap_event(
                            "dap-terminated",
                            json!({ "id": public, "restart": restart_for_event }),
                        );
                        self.close_debug_opened_docs();
                        let debugger = match self.debug_adapters.get_client_mut(id) {
                            Some(debugger) => debugger,
                            None => return false,
                        };

                        let restart_arg = if let Some(terminated) = terminated {
                            terminated.restart
                        } else {
                            None
                        };

                        let restart_bool = restart_arg
                            .as_ref()
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let disconnect_args = Some(DisconnectArguments {
                            restart: Some(restart_bool),
                            terminate_debuggee: None,
                            suspend_debuggee: None,
                        });

                        if let Err(err) = debugger.disconnect(disconnect_args).await {
                            self.set_error(format!(
                                "Cannot disconnect debugger upon terminated event receival {:?}",
                                err
                            ));
                            return false;
                        }

                        match restart_arg {
                            Some(Value::Bool(false)) | None => {
                                let public = self.debug_adapters.public_id(id).unwrap_or(0);
                                self.debug_adapters.remove_client(id);
                                self.debug_adapters.unset_active_client();
                                self.set_status(
                                    "Terminated debugging session and disconnected debugger.",
                                );

                                // 只清这个会话的回填：多会话时其它会话的 ● 仍然有效
                                self.breakpoints.invalidate_session(public);
                            }
                            Some(val) => {
                                log::info!("Attempting to restart debug session.");
                                let connection_type = match debugger.connection_type() {
                                    Some(connection_type) => connection_type,
                                    None => {
                                        self.set_error("No starting request found, to be used in restarting the debugging session.");
                                        return false;
                                    }
                                };

                                let relaunch_resp = if let ConnectionType::Launch = connection_type
                                {
                                    debugger.launch(val).await
                                } else {
                                    debugger.attach(val).await
                                };

                                if let Err(err) = relaunch_resp {
                                    self.set_error(format!(
                                        "Failed to restart debugging session: {:?}",
                                        err
                                    ));
                                }
                            }
                        }
                    }
                    Event::Exited(resp) => {
                        if let Some((path, row)) = self.debug_temp_breakpoint.take() {
                            self.breakpoints.remove(&path, row);
                            self.dap_intents.push(DapIntent::SyncBreakpoints(path));
                        }
                        let exit_code = resp.exit_code;
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        self.emit_dap_event(
                            "dap-exited",
                            json!({ "id": public, "exit_code": exit_code }),
                        );
                        if exit_code != 0 {
                            self.set_error(format!(
                                "Debuggee failed to exit successfully (exit code: {exit_code})."
                            ));
                        }
                    }
                }
            }
            Payload::Response(_) => unreachable!(),
            Payload::Cancel(_) => {}
            Payload::Request(request) => {
                let reply = match Request::parse(&request.command, request.arguments) {
                    Ok(Request::RunInTerminal(mut arguments)) => {
                        // 不在 helix-view 里起进程/回复：runInTerminal 经常发生在 launch
                        // 阶段（早于第一次 stop）. 把请求
                        // 排队给 `application.rs::pump_term_events` 走外部终端兜底
                        // ；并回复 adapter。
                        //
                        // lldb-dap <=20 的 runInTerminal 会再启动一个 **lldb-dap 自己**：
                        //   argv[0] = /prefix/lib/llvm-20/bin/lldb-dap --comm-file ... --launch-target ...
                        // 直接执行 argv[0] 会绕过用户 PATH 里的 wrapper（它负责设 LD_LIBRARY_PATH），
                        // 终端里就只剩 liblldb-20.so.1 not found。若 argv[0] 的 basename 与
                        // 配置里的 adapter command 相同，改用配置 command（通常是 wrapper）。
                        if let Some(debugger) = self.debug_adapters.get_client(id) {
                            if let Some(cfg) = debugger.config.as_ref() {
                                rewrite_run_in_terminal_command(&cfg.command, &mut arguments.args);
                            }
                        }
                        let public = self.debug_adapters.public_id(id).unwrap_or(0);
                        let console = self
                            .debug_adapters
                            .get_client(id)
                            .and_then(|client| client.starting_request_args())
                            .and_then(|args| args.get("console"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let body = serde_json::to_string(&arguments).unwrap_or_default();
                        helix_dap::transcript::record("<-", "runInTerminal", request.seq, &body);
                        self.dap_terminal_requests
                            .push(crate::editor::DapTerminalRequest {
                                id: public,
                                adapter_id: id,
                                request_seq: request.seq,
                                command: request.command.clone(),
                                arguments,
                                console,
                            });
                        return true;
                    }
                    Ok(Request::StartDebugging(arguments)) => {
                        let debugger = match self.debug_adapters.get_client_mut(id) {
                            Some(debugger) => debugger,
                            None => {
                                self.set_error("No active debugger found.");
                                return true;
                            }
                        };
                        // Currently we only support starting a child debugger if the parent is using the TCP transport
                        let socket = match debugger.socket {
                            Some(socket) => socket,
                            None => {
                                self.set_error("Child debugger can only be started if the parent debugger is using TCP transport.");
                                return true;
                            }
                        };

                        let config = match debugger.config.clone() {
                            Some(config) => config,
                            None => {
                                error!("No configuration found for the debugger.");
                                return true;
                            }
                        };
                        // 子会话默认继承父会话的源码映射；子配置显式带映射则以子为准。
                        let inherited_mappings = debugger.path_mappings();
                        let child_mappings = dap::PathMapping::inherit_for_child(
                            &inherited_mappings,
                            &arguments.configuration,
                        );
                        // `pathMappings` 只给编辑器；别原样发给 adapter。
                        let child_args =
                            dap::PathMapping::strip_launch_args(&arguments.configuration);

                        let result = self
                            .debug_adapters
                            .start_client(Some(socket), &config)
                            .await;

                        let client_id = match result {
                            Ok(child) => child,
                            Err(err) => {
                                self.set_error(format!(
                                    "Failed to create child debugger: {:?}",
                                    err
                                ));
                                return true;
                            }
                        };

                        let client = match self.debug_adapters.get_client_mut(client_id) {
                            Some(child) => child,
                            None => {
                                self.set_error("Failed to get child debugger.");
                                return true;
                            }
                        };
                        client.set_path_mappings(child_mappings);

                        let relaunch_resp = if let ConnectionType::Launch = arguments.request {
                            client.launch(child_args).await
                        } else {
                            client.attach(child_args).await
                        };
                        if let Err(err) = relaunch_resp {
                            self.set_error(format!("Failed to start debugging session: {:?}", err));
                            return true;
                        }

                        Ok(json!({
                            "success": true,
                        }))
                    }
                    Err(err) => Err(err),
                };

                if let Some(debugger) = self.debug_adapters.get_client_mut(id) {
                    debugger
                        .reply(request.seq, &request.command, reply)
                        .await
                        .ok();
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{dap_pos_to_pos, rewrite_run_in_terminal_command};
    use helix_core::Rope;

    #[test]
    fn run_in_terminal_uses_configured_adapter_wrapper() {
        let mut args = vec![
            "/opt/llvm/bin/lldb-dap".to_string(),
            "--comm-file".to_string(),
            "x".to_string(),
        ];
        rewrite_run_in_terminal_command("lldb-dap", &mut args);
        assert_eq!(args[0], "lldb-dap");
        assert_eq!(args[1], "--comm-file");

        let mut unrelated = vec!["/tmp/app".to_string()];
        rewrite_run_in_terminal_command("lldb-dap", &mut unrelated);
        assert_eq!(unrelated[0], "/tmp/app");
    }

    #[test]
    fn dap_columns_are_utf16_code_units() {
        let rope = Rope::from("a中b\n");
        assert_eq!(dap_pos_to_pos(&rope, 1, 1), Some(0));
        assert_eq!(
            dap_pos_to_pos(&rope, 1, 2),
            Some(1),
            "1 个 UTF-16 单元 = 'a'"
        );
        assert_eq!(dap_pos_to_pos(&rope, 1, 3), Some(2), "过 'a中' 两个单元");
        assert_eq!(dap_pos_to_pos(&rope, 1, 4), Some(3), "过 'a中b'");
        // 超出范围夹到行尾，不 panic
        assert_eq!(dap_pos_to_pos(&rope, 1, 999), Some(3));
    }
}
