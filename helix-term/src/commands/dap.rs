use super::{Context, Editor};
use crate::{
    compositor::{self, Compositor},
    job::{Callback, Jobs},
    ui::{self, overlay::overlaid, Picker, Prompt, PromptEvent},
};
use dap::{StackFrame, Thread, ThreadStates};
use helix_core::syntax::config::{DebugAdapterConfig, DebugConfigCompletion, DebugTemplate};
use helix_core::Selection;
use helix_dap::{
    self as dap,
    requests::{DisconnectArguments, TerminateArguments},
};
use helix_view::editor::Breakpoint;

use serde_json::{json, to_value, Value};

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;

use anyhow::{anyhow, bail};

use crate::dap_config;
use crate::debug_ui::{self, DebugVariablesUi, VarKind, VarNode};
use helix_dap::registry::DebugAdapterId;
use helix_view::editor::{DapIntent, DapTerminalRequest};
use helix_view::handlers::dap::{check_breakpoint_caps, jump_to_stack_frame};

fn thread_picker(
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

/// 当前行的断点：`(path, line, 断点)`。
///
/// 以前返回的是"该文件断点 Vec 里的下标" —— 那个下标在 `BreakpointStore` 里没有意义
/// （表是 `path → line → bp`，行的顺序由 BTreeMap 保证）。用 `(path, line)` 定位更稳：
/// adapter 回填时可能把行号挪走，下标立刻失效。
fn get_breakpoint_at_current_line(editor: &mut Editor) -> Option<(PathBuf, usize, Breakpoint)> {
    let (view, doc) = current!(editor);
    let text = doc.text().slice(..);

    let line = doc.selection(view.id).primary().cursor_line(text);
    let path = doc.path()?;
    let bp = editor.breakpoints.get(path, line)?.clone();
    Some((path.to_path_buf(), line, bp))
}

/// 把某个文件的断点推给 adapter（**不阻塞 UI**）。
///
/// 没有活动会话时**什么都不做**：断点已经进表，launch 之后 adapter 的 `initialized` 事件会
/// 全量重放（见 `helix-view/src/handlers/dap.rs` 的 `Event::Initialized`）。
/// 断点表**本地**变了（切花/删除/条件/日志/编辑重映射）⇒ 通知插件刷新。
///
/// 为什么单独发一个事件:adapter 的 `dap-breakpoint` 只在 `setBreakpoints` **回包**时发，
/// 而"还没启动会话就打断点"根本没有回包 ⇒ 断点标记会一直是旧的。
fn emit_breakpoints_changed(editor: &mut Editor) {
    // **先刷快照再发事件**：`helix.dap.list_breakpoints()` 读的是缓存快照，
    // 而快照平时只在"有 DAP 请求完成"时才刷新 —— 没会话时打断点就没人刷，
    // 插件拿到的还是旧的空表（现象：打了断点，行首标记/断点页都不动）。
    refresh_dap_snapshots(editor, None);
    editor.emit_dap_event("dap-breakpoints", serde_json::json!({}));
}

fn push_breakpoints(editor: &mut Editor, path: PathBuf) {
    emit_breakpoints_changed(editor);
    editor.dap_intents.push(DapIntent::SyncBreakpoints(path));
}

/// 冲刷 [`Editor::dap_intents`]：把每个意图变成"异步请求 + 主线程回填"的 job。
///
/// **事件循环专用**（`application.rs::pump_term_events`）—— 那是唯一同时握着 `&mut Editor`
/// 与 `&mut Jobs` 的地方。命令与 Picker 回调只负责 `push`，一次都不等 adapter。
pub fn dispatch_dap_intents(editor: &mut Editor, jobs: &mut Jobs) {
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
        dispatch_one(editor, jobs, intent);
    }
}

fn dispatch_one(editor: &mut Editor, jobs: &mut Jobs, intent: DapIntent) {
    match intent {
        DapIntent::StartRequest { request, args } => {
            let Some(debugger) = editor.debug_adapters.get_active_client() else {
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
            let Some(debugger) = editor.debug_adapters.get_active_client() else {
                // 没有会话：断点已在表里，launch 后由 `initialized` 事件全量重放
                return;
            };
            if let Err(err) =
                check_breakpoint_caps(debugger.caps.as_ref(), &editor.breakpoints.for_path(&path))
            {
                editor.set_error(format!("Failed to set breakpoints: {}", err));
                return;
            }
            let handle = debugger.handle();
            let session = editor.debug_adapters.public_id(debugger.id()).unwrap_or(0);
            let source_breakpoints = editor.breakpoints.source_breakpoints(&path);
            let job = Box::pin(async move {
                let response = handle
                    .set_breakpoints(path.clone(), source_breakpoints)
                    .await;
                let call: Callback =
                    Callback::EditorCompositor(Box::new(move |editor, _compositor, mut _js| {
                        match response {
                            Ok(Some(breakpoints)) => {
                                // 回填 verified/id/message（异步结果 ⇒ 必须回主线程改状态）
                                editor
                                    .breakpoints
                                    .apply_response(session, &path, &breakpoints);
                            }
                            Ok(None) => {}
                            Err(err) => {
                                editor.set_error(format!("Failed to set breakpoints: {}", err))
                            }
                        }
                    }));
                Ok(call)
            });
            jobs.callback(job);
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
            let expanded = debug_ui::variables_ui(editor).expanded;
            let watches = editor.debug_watches.clone();
            let job = Box::pin(async move {
                let fetched = fetch_variables_ui(&handle, frame_id, expanded, watches).await;
                let call: Callback = Callback::EditorCompositor(Box::new(
                    move |editor: &mut Editor, _compositor: &mut Compositor, mut _js| match fetched
                    {
                        Ok(mut ui) => {
                            let text = render_variables_ui(&mut ui);
                            debug_ui::set_variables_ui(editor, ui);
                            debug_ui::open_debug_view(
                                editor,
                                debug_ui::VARIABLES_KEY,
                                debug_ui::VARIABLES_TITLE,
                                &text,
                                focus,
                            );
                        }
                        Err(err) => editor.set_error(format!("debug-variables: {err}")),
                    },
                ));
                Ok(call)
            });
            jobs.callback(job);
        }
    }
}

fn collect_variables<'a>(
    handle: &'a helix_dap::DapHandle,
    reference: usize,
    depth: usize,
    parent_path: &'a str,
    expanded: &'a HashSet<String>,
    nodes: &'a mut Vec<VarNode>,
) -> futures_util::future::BoxFuture<'a, helix_dap::Result<()>> {
    Box::pin(async move {
        let vars = handle.variables(reference).await?;
        for var in vars {
            let path = format!("{parent_path}/{}", var.name);
            let has_children = var.variables_reference > 0;
            let is_expanded = has_children && expanded.contains(&path);
            nodes.push(VarNode {
                name: var.name.clone(),
                value: var.value,
                ty: var.ty.unwrap_or_default(),
                variables_reference: var.variables_reference,
                parent_ref: Some(reference),
                parent_name: Some(var.name.clone()),
                path: path.clone(),
                depth,
                kind: VarKind::Variable,
                has_children,
                expanded: is_expanded,
            });
            if is_expanded && depth < 4 && var.variables_reference > 0 {
                collect_variables(
                    handle,
                    var.variables_reference,
                    depth + 1,
                    &path,
                    expanded,
                    nodes,
                )
                .await?;
            }
        }
        Ok(())
    })
}

async fn fetch_variables_ui(
    handle: &helix_dap::DapHandle,
    frame_id: usize,
    expanded: HashSet<String>,
    watches: Vec<String>,
) -> Result<DebugVariablesUi, String> {
    let scopes = handle
        .scopes(frame_id)
        .await
        .map_err(|e| format!("scopes 失败: {e}"))?;
    let mut nodes = Vec::new();
    for scope in scopes {
        if scope.name.eq_ignore_ascii_case("registers") {
            continue;
        }
        let scope_path = format!("scope:{}", scope.name);
        nodes.push(VarNode {
            name: scope.name.clone(),
            value: String::new(),
            ty: String::new(),
            variables_reference: scope.variables_reference,
            parent_ref: None,
            parent_name: None,
            path: scope_path.clone(),
            depth: 0,
            kind: VarKind::Scope,
            has_children: true,
            expanded: true,
        });
        if let Err(err) = collect_variables(
            handle,
            scope.variables_reference,
            1,
            &scope_path,
            &expanded,
            &mut nodes,
        )
        .await
        {
            nodes.push(VarNode {
                name: "<error>".to_string(),
                value: format!("{err}"),
                ty: String::new(),
                variables_reference: 0,
                parent_ref: Some(scope.variables_reference),
                parent_name: None,
                path: format!("{scope_path}/<error>"),
                depth: 1,
                kind: VarKind::Variable,
                has_children: false,
                expanded: false,
            });
        }
    }
    for expr in watches {
        let path = format!("watch:{expr}");
        let result = handle
            .request::<dap::requests::Evaluate>(dap::requests::EvaluateArguments {
                expression: expr.clone(),
                frame_id: Some(frame_id),
                context: None,
                format: None,
            })
            .await;
        let node = match result {
            Ok(resp) => VarNode {
                name: expr,
                value: resp.result,
                ty: resp.ty.unwrap_or_default(),
                variables_reference: resp.variables_reference,
                parent_ref: None,
                parent_name: None,
                path,
                depth: 0,
                kind: VarKind::Watch,
                has_children: false,
                expanded: false,
            },
            Err(err) => VarNode {
                name: expr,
                value: format!("<error: {err}>"),
                ty: String::new(),
                variables_reference: 0,
                parent_ref: None,
                parent_name: None,
                path,
                depth: 0,
                kind: VarKind::Watch,
                has_children: false,
                expanded: false,
            },
        };
        nodes.push(node);
    }
    Ok(DebugVariablesUi {
        nodes,
        line_nodes: Vec::new(),
        expanded,
        frame_id: Some(frame_id),
    })
}

fn render_variables_ui(ui: &mut DebugVariablesUi) -> String {
    let mut lines: Vec<(String, Option<usize>)> = Vec::new();
    lines.push(("Debug Variables (read-only)".to_string(), None));
    lines.push((String::new(), None));
    if ui.nodes.is_empty() {
        lines.push(("(no variables)".to_string(), None));
    }
    for (idx, node) in ui.nodes.iter().enumerate() {
        let line = match node.kind {
            VarKind::Scope => format!("▾ {}", node.name),
            VarKind::Variable => {
                let mark = if node.has_children {
                    if node.expanded {
                        "▾"
                    } else {
                        "▸"
                    }
                } else {
                    " "
                };
                let ty = if node.ty.is_empty() {
                    String::new()
                } else {
                    format!(" :{}", node.ty)
                };
                format!(
                    "{}{} {} = {}{}",
                    "  ".repeat(node.depth),
                    mark,
                    node.name,
                    node.value,
                    ty
                )
            }
            VarKind::Watch => {
                let ty = if node.ty.is_empty() {
                    String::new()
                } else {
                    format!(" :{}", node.ty)
                };
                format!("⌚ {} = {}{}", node.name, node.value, ty)
            }
        };
        lines.push((line, Some(idx)));
    }
    let mut text = String::new();
    ui.line_nodes.clear();
    for (line, node) in lines {
        text.push_str(&line);
        text.push('\n');
        ui.line_nodes.push(node);
    }
    text
}

// -- DAP

fn dap_callback<T, F>(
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

/// 起会话的**唯一**实现：给定 adapter 配置 + 请求 + 参数，后台 spawn + initialize + 请求，
/// 回主线程插入会话并回填 caps。
///
/// 三个入口共用它（`:debug-start` 模板、`launch.toml`/`launch.json` 配置、`helix.dap.launch`）。
/// 起会话（只依赖 `Editor + Jobs`，所以命令层/`commands::Context` 都能调）。
#[allow(clippy::too_many_arguments)]
fn start_session_with(
    editor: &mut Editor,
    jobs: &mut Jobs,
    debugger_cfg: helix_core::syntax::config::DebugAdapterConfig,
    request: String,
    args: Value,
    socket: Option<std::net::SocketAddr>,
    build: Option<String>,
    language: Option<String>,
) -> Result<(), anyhow::Error> {
    // Refuse to spawn a debug adapter in workspace trust restricted mode.
    let workspace = doc!(editor).workspace_root().to_path_buf();
    if !editor
        .workspace_trust
        .query(&workspace, helix_loader::workspace_trust::TrustQuery::Dap)
        .is_trusted()
    {
        bail!("Workspace is not trusted. Run `:workspace-trust` to enable the debug adapter.");
    }
    // 不支持的请求要在**起进程之前**拒掉（别留一个孤儿 adapter）
    match request.as_str() {
        "launch" | "attach" => {}
        other => bail!("Unsupported request '{}'", other),
    }

    let id = editor.debug_adapters.reserve();
    let adapter_name = debugger_cfg.name.clone();
    let request_for_record = request.clone();
    let path_mappings = helix_dap::PathMapping::from_launch_args(&args);
    // 记录**原始**参数（含映射）：重启/重建时要能重新解析映射。
    // 真正发给 adapter 的 launch/attach 参数用 `send_args`（已剥离非 DAP 字段）。
    let args_for_record = args.clone();
    let send_args = helix_dap::PathMapping::strip_launch_args(&args);
    let build_for_record = build.clone();
    let language_for_record = language.clone();
    let callback = Box::pin(async move {
        let (mut client, receiver) =
            helix_dap::registry::Registry::spawn_raw(id, socket, &debugger_cfg)
                .await
                .map_err(|e| {
                    let hint = if matches!(&e, helix_dap::Error::ExecutableNotFound(_)) {
                        format!(
                            "\n调试器 `{}` 未安装。可用 `:server install {adapter_name}` 通过 server-manager 安装。",
                            debugger_cfg.command
                        )
                    } else {
                        String::new()
                    };
                    anyhow!("Failed to start debug client: {e}{hint}")
                })?;
        // 必须在 handle() 之前装：句柄与 client 共享同一份映射。
        client.set_path_mappings(path_mappings);
        let handle = client.handle();
        let caps = handle
            .request::<dap::requests::Initialize>(helix_dap::initialize_arguments(&adapter_name))
            .await
            .map_err(|e| anyhow!("Failed to initialize debug adapter: {}", e))?;
        // launch/attach 不在这里 await（见 `DapIntent::StartRequest`）：debugpy 之类
        // 要等 `configurationDone` 才回包，而 configurationDone 由 `initialized` 事件驱动 ——
        // 事件只有在 receiver 进了 registry 之后才泵得动。

        Ok(Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, mut _js| {
                match editor
                    .debug_adapters
                    .insert_client(id, client, receiver, &debugger_cfg, true)
                {
                    Ok(_) => {
                        if let Some(client) = editor.debug_adapters.get_client_mut(id) {
                            client.caps = Some(caps);
                            // 记住启动参数：`r`（重启）要用它重放
                            client.remember_start(&request_for_record, &args_for_record);
                            // `r` 重启时用它先重建（否则改了代码跑的还是旧产物）
                            client.remember_build(build_for_record.clone());
                            client.language = language_for_record.clone();
                        }
                        // 与 API 路径一致：起好了就发 `dap-session`（插件据此更新会话列表/状态栏）
                        let public = editor.debug_adapters.public_id(id).unwrap_or(0);
                        editor.emit_dap_event(
                            "dap-session",
                            json!({
                                "id": public,
                                "kind": "created",
                                "name": adapter_name,
                                "language": language_for_record.clone(),
                                "state": "running",
                            }),
                        );
                        editor.dap_intents.push(DapIntent::StartRequest {
                            request: request_for_record.clone(),
                            args: send_args.clone(),
                        });
                    }
                    Err(err) => editor.set_error(format!("Failed to attach debugger: {err}")),
                }
            },
        )))
    });
    jobs.callback(callback);
    // 关于"要不要等 initialized 再放行命令"（老 TODO）：
    // **不缓冲**。① 未就绪时的每一条命令都已经有明确报错（`调试会话还没就绪（adapter 启动中）`），
    // 不会静默失败；② 缓冲的代价是"几秒前按的 next 突然执行"，比报错更难理解；
    // ③ 真正的初始化动作（断点重放 + `configurationDone`）已经在
    // `helix-view/src/handlers/dap.rs` 的 `Event::Initialized` 分支里做完了。
    Ok(())
}

/// `:debug-start [模板名] [参数…]`：走 `languages.toml` 的模板（保留原有的参数提示流程）。
pub fn dap_start_impl(
    cx: &mut compositor::Context,
    name: Option<&str>,
    socket: Option<std::net::SocketAddr>,
    params: Option<Vec<std::borrow::Cow<str>>>,
    release: bool,
) -> Result<(), anyhow::Error> {
    // 方案 A：`name` 命中三级配置（launch.toml / launch.json / 语言模板）
    let (configs, warnings) = load_launch_configs(cx.editor);
    if !warnings.is_empty() {
        cx.editor.set_error(warnings.join("; "));
    }
    if let Some(named) = name
        .and_then(|n| configs.iter().find(|c| c.name == n))
        .cloned()
    {
        if named.source != dap_config::Source::Lang {
            return start_with_launch_config(cx, named, socket);
        }
    }

    // `:debug-start` 无参 = 配置 picker（与 `space G l` 同一入口）；只有没有
    // 用户配置时才退回语言模板/项目检测。这样多 target 不必记每个名字。
    if name.is_none() && configs.iter().any(|c| c.source != dap_config::Source::Lang) {
        // 从 typed command 的 compositor context 推 Picker：这里没有 commands::Context，
        // 用 job 在命令边界里构造并 push（与 `dap_launch` 的 picker 同一实现）。
        crate::job::dispatch_blocking(|editor, compositor, _js| {
            if let Some(layer) = launch_picker(editor) {
                compositor.push(layer);
            }
        });
        return Ok(());
    }

    // 方案 B：语言模板（保留参数提示/占位替换）
    let doc = doc!(cx.editor);
    let config = doc
        .language_config()
        .and_then(|config| config.debugger.as_ref())
        .ok_or_else(|| anyhow!("No debug adapter available for language"))?;
    let config = config.clone();

    // 配置不是每帧读了：`load_launch_configs` 走的是宿主快照（8208d0225「配置快照不再每帧读盘」）。
    // 这里只剩"按名字从已加载的 templates 里挑一条"，O(模板数)。
    let template = match name {
        Some(name) => config.templates.iter().find(|t| t.name == name).cloned(),
        None => config.templates.first().cloned(),
    }
    .ok_or_else(|| anyhow!("No debug config with given name"))?;

    // `:debug-start binary`（不带参数）= 模板占位没填 ⇒ 先看能不能从项目检测里推出来。
    // 以前这里会把 `{0}` 原样当成 program（产物不存在 → 起不来），现在：
    //   · 单字段模板 + 检测到产物 ⇒ 直接用；
    //   · 其它情况 ⇒ 弹参数 Prompt（第一格预填检测到的路径）。
    let detected = doc_ctx(cx.editor).map(|(workspace, _)| {
        let file = current_doc_file(cx.editor);
        crate::dap_build::detect(file.as_deref(), &workspace, release)
    });
    let detected_program = detected
        .as_ref()
        .and_then(|d| d.program.as_ref())
        .map(|p| p.to_string_lossy().into_owned());
    let params: Option<Vec<std::borrow::Cow<'static, str>>> = match params {
        Some(p) if !p.is_empty() => Some(
            p.iter()
                .map(|x| std::borrow::Cow::Owned(x.to_string()))
                .collect(),
        ),
        _ if template.completion.is_empty() => None,
        _ => {
            let single_filename = template.completion.len() == 1
                && matches!(
                    template.completion.first(),
                    Some(DebugConfigCompletion::Advanced(cfg))
                        if matches!(cfg.completion.as_deref(), Some("filename" | "directory"))
                );
            if single_filename {
                match detected_program.clone() {
                    Some(program) => Some(vec![std::borrow::Cow::Owned(program)]),
                    None => {
                        // 推不出来 ⇒ 问用户（不要拿 `{0}` 硬起）
                        let completions = template.completion.clone();
                        let name = template.name.clone();
                        let callback = Box::pin(async move {
                            let call: Callback = Callback::EditorCompositor(Box::new(
                                move |_editor, compositor, mut _js| {
                                    let prompt =
                                        debug_parameter_prompt(completions, name, Vec::new());
                                    compositor.push(Box::new(prompt));
                                },
                            ));
                            Ok(call)
                        });
                        cx.jobs.callback(callback);
                        return Ok(());
                    }
                }
            } else {
                // 多字段模板（如 gdbserver attach）：弹 Prompt，第一格预填检测结果
                let completions = template.completion.clone();
                let name = template.name.clone();
                let prefill = detected_program.clone();
                let callback = Box::pin(async move {
                    let call: Callback =
                        Callback::EditorCompositor(Box::new(move |editor, compositor, mut _js| {
                            let mut prompt = debug_parameter_prompt(completions, name, Vec::new());
                            if let Some(p) = prefill {
                                prompt.insert_str(&p, editor);
                            }
                            compositor.push(Box::new(prompt));
                        }));
                    Ok(call)
                });
                cx.jobs.callback(callback);
                return Ok(());
            }
        }
    };

    let mut args: HashMap<&str, Value> = if let Some(params) = params.as_ref() {
        let preprocessed = prepare_dap_params(&template, params);
        template
            .args
            .iter()
            .map(|(k, v)| (k.as_str(), map_value(v, &preprocessed)))
            .collect()
    } else {
        template
            .args
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect()
    };
    args.insert("cwd", to_value(helix_stdx::env::current_working_dir())?);
    let args = to_value(args).unwrap();

    // 模板路径同样支持"产物不存在就先构建"（检测结果兜底；`launch.toml` 的 build 在上游已处理）
    let build = detected.and_then(|d| d.build);
    let language = doc!(cx.editor).language_name().map(str::to_string);
    launch_or_build(
        cx.editor,
        cx.jobs,
        config,
        template.request.clone(),
        args,
        socket,
        build,
        BuildPolicy::IfMissing,
        language,
    )
}

/// 用一条 `launch.toml` / `launch.json` 配置起会话（参数已做过变量替换）。
fn start_with_launch_config(
    cx: &mut compositor::Context,
    cfg: dap_config::LaunchConfig,
    socket: Option<std::net::SocketAddr>,
) -> Result<(), anyhow::Error> {
    if cfg.source == dap_config::Source::Compound {
        return start_compound(cx, cfg);
    }
    let Some(debugger_cfg) = debugger_for(cx.editor, cfg.adapter.as_deref()) else {
        bail!(
            "配置 {:?} 找不到可用的调试适配器（type={:?}）；先给该语言配 [language.debugger]",
            cfg.name,
            cfg.adapter
        );
    };
    // 显式配置（`.helix/launch.toml` / `.vscode/launch.json`）里写了 `build` ⇒ **每次都跑**，
    // 等价 VS Code 的 preLaunchTask：改了源码再按 `l`，不会拿旧二进制去单步
    // （旧 DWARF 行号表会让断点/单步落在旧行号上，看起来像"跳错文件"）。
    // cargo 增量时这一步通常 <0.3s，代价远小于"调试一个过期产物"。
    launch_or_build(
        cx.editor,
        cx.jobs,
        debugger_cfg,
        cfg.request,
        cfg.args,
        socket,
        cfg.build.clone(),
        BuildPolicy::Always,
        cfg.language.clone(),
    )
}

fn prepare_dap_params(template: &DebugTemplate, params: &[std::borrow::Cow<str>]) -> Vec<String> {
    params
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let mut param = x.to_string();
            if let Some(DebugConfigCompletion::Advanced(cfg)) = template.completion.get(i) {
                if matches!(cfg.completion.as_deref(), Some("filename" | "directory")) {
                    param = std::fs::canonicalize(x.as_ref())
                        .ok()
                        .and_then(|pb| pb.into_os_string().into_string().ok())
                        .unwrap_or_else(|| x.to_string());
                }
            }
            param
        })
        .collect()
}

fn map_value(value: &Value, params: &[String]) -> Value {
    match value {
        Value::String(string) => {
            let mut string = string.clone();
            for (i, x) in params.iter().enumerate() {
                let pattern = format!("{{{}}}", i);
                string = string.replace(&pattern, x);
            }
            if let Ok(integer) = string.parse::<usize>() {
                to_value(integer).unwrap()
            } else {
                to_value(string).unwrap()
            }
        }
        Value::Array(array) => Value::Array(array.iter().map(|x| map_value(x, params)).collect()),
        Value::Object(object) => Value::Object(
            object
                .iter()
                .map(|(k, v)| (k.clone(), map_value(v, params)))
                .collect(),
        ),

        _ => value.clone(),
    }
}

/// 一条 Picker 项：统一展示三级配置（`launch.toml` / `launch.json` / 语言模板）。
#[derive(Clone)]
struct LaunchEntry {
    cfg: dap_config::LaunchConfig,
}

pub fn dap_launch(cx: &mut Context) {
    if let Some(layer) = launch_picker(cx.editor) {
        cx.push_layer(layer);
    }
}

/// 构造 launch 配置 Picker（不推层）：`:debug-start` 无参时要从
/// `compositor::Context` 的 job 里推层，不能复用 `commands::Context::push_layer`。
fn launch_picker(editor: &mut Editor) -> Option<Box<dyn compositor::Component>> {
    // 多会话：不再拒绝第二个调试器（新会话会成为 `active`；用 `:debug-sessions` 切换）。
    let (configs, warnings) = load_launch_configs(editor);
    if configs.is_empty() {
        let msg = if warnings.is_empty() {
            "没有可用的调试配置：给这个语言配 [language.debugger]，或写 .helix/launch.toml"
                .to_string()
        } else {
            warnings.join("; ")
        };
        editor.set_error(msg);
        return None;
    }
    // 告警只在这里（用户主动开 Picker）显示一次
    if !warnings.is_empty() {
        editor.set_error(warnings.join("; "));
    }

    let entries: Vec<LaunchEntry> = configs.into_iter().map(|cfg| LaunchEntry { cfg }).collect();

    // 用**真列**：宽度由 picker 自己算并逐行对齐。
    // 早先手写 `{:<12} {:<7} …` 拼成一行 ⇒ 终端字体/中文字符宽度一变就"没对齐"。
    let columns = [
        ui::PickerColumn::new("配置", |item: &LaunchEntry, _| {
            item.cfg.name.as_str().into()
        }),
        ui::PickerColumn::new("请求", |item: &LaunchEntry, _| {
            item.cfg.request.as_str().into()
        }),
        ui::PickerColumn::new("来源", |item: &LaunchEntry, _| {
            item.cfg.source.as_str().into()
        }),
        // 语言 + 需要外部终端的告警合在一列（列太多时 picker 会把中间列压成 `…`）
        ui::PickerColumn::new("语言", |item: &LaunchEntry, _| {
            item.cfg
                .language
                .clone()
                .unwrap_or_else(|| "-".into())
                .into()
        }),
    ];

    Some(Box::new(overlaid(Picker::new(
        columns,
        0,
        entries,
        (),
        |cx, entry, _action| {
            let cfg = entry.cfg.clone();
            // 语言模板且带参数提示：保留原来的 Prompt 流程（`{0}` 占位要填）
            if cfg.source == dap_config::Source::Lang {
                let template = doc!(cx.editor)
                    .language_config()
                    .and_then(|c| c.debugger.as_ref())
                    .and_then(|d| d.templates.iter().find(|t| t.name == cfg.name).cloned());
                if let Some(template) = template {
                    if !template.completion.is_empty() {
                        // 单字段且是 filename 类 ⇒ 用检测结果直接启动（不再弹空白 Prompt）
                        let first_is_filename = template
                            .completion
                            .first()
                            .map(|c| {
                                matches!(
                                    c,
                                    DebugConfigCompletion::Advanced(cfg)
                                        if matches!(
                                            cfg.completion.as_deref(),
                                            Some("filename" | "directory")
                                        )
                                )
                            })
                            .unwrap_or(false);
                        if template.completion.len() == 1 && first_is_filename {
                            if let Some((workspace, _lang)) = doc_ctx(cx.editor) {
                                let file = current_doc_file(cx.editor);
                                let detected =
                                    crate::dap_build::detect(file.as_deref(), &workspace, false);
                                if let Some(program) = detected.program {
                                    let args = vec![std::borrow::Cow::Owned(
                                        program.to_string_lossy().into_owned(),
                                    )];
                                    if let Err(err) = dap_start_impl(
                                        cx,
                                        Some(&template.name),
                                        None,
                                        Some(args),
                                        false,
                                    ) {
                                        cx.editor.set_error(err.to_string());
                                    }
                                    return;
                                }
                            }
                        }
                        let completions = template.completion.clone();
                        let name = template.name.clone();
                        let callback = Box::pin(async move {
                            let call: Callback = Callback::EditorCompositor(Box::new(
                                move |_editor, compositor, mut _js| {
                                    let prompt =
                                        debug_parameter_prompt(completions, name, Vec::new());
                                    compositor.push(Box::new(prompt));
                                },
                            ));
                            Ok(call)
                        });
                        cx.jobs.callback(callback);
                        return;
                    }
                }
            }
            start_or_pick_attach_process(cx, cfg, None);
        },
    ))))
}

/// attach 配置没有 processId/远程地址时，先弹一个进程选择器。
///
/// 不改变普通 launch / 远程 attach；只对"本机按进程 attach"的配置生效。
#[derive(Clone, Debug)]
struct DapProcessEntry {
    pid: u32,
    name: String,
    cmd: String,
    /// 选中后重新扫描进程列表，而不是 attach。
    refresh: bool,
    /// 选中后进入"结束进程"二级 Picker。
    kill_menu: bool,
}

fn start_or_pick_attach_process(
    cx: &mut compositor::Context,
    cfg: dap_config::LaunchConfig,
    socket: Option<std::net::SocketAddr>,
) {
    let args = &cfg.args;
    let has_process = args.get("processId").is_some() || args.get("pid").is_some();
    let is_remote = args.get("port").is_some()
        || args.get("host").is_some()
        || args.get("url").is_some()
        || args.get("connect").is_some();
    if cfg.request != "attach" || has_process || is_remote {
        if let Err(err) = start_or_build(cx, cfg, socket) {
            cx.editor.set_error(err.to_string());
        }
        return;
    }

    let procs = match list_processes() {
        Ok(list) if !list.is_empty() => list,
        Ok(_) => {
            cx.editor.set_error("没有找到可 attach 的进程");
            return;
        }
        Err(err) => {
            cx.editor.set_error(format!(
                "列进程失败: {err}（可直接在 launch 配置里填 processId）"
            ));
            return;
        }
    };
    let procs_for_kill = procs.clone();
    let mut entries = vec![
        DapProcessEntry {
            pid: 0,
            name: "（直接启动 / 不附加进程）".into(),
            cmd: String::new(),
            refresh: false,
            kill_menu: false,
        },
        DapProcessEntry {
            pid: 0,
            name: "（刷新进程列表）".into(),
            cmd: String::new(),
            refresh: true,
            kill_menu: false,
        },
        DapProcessEntry {
            pid: 0,
            name: "（结束一个进程…）".into(),
            cmd: String::new(),
            refresh: false,
            kill_menu: true,
        },
    ];
    entries.extend(procs);

    let callback: Callback =
        Callback::EditorCompositor(Box::new(move |_editor, compositor, _js| {
            // 关掉上一层的配置 picker，换成进程 picker。
            compositor.pop();
            let columns = [
                ui::PickerColumn::new("PID", |p: &DapProcessEntry, _| p.pid.to_string().into()),
                ui::PickerColumn::new("进程", |p: &DapProcessEntry, _| p.name.as_str().into()),
                ui::PickerColumn::new("命令", |p: &DapProcessEntry, _| p.cmd.as_str().into()),
            ];
            let cfg = cfg.clone();
            let picker = Picker::new(columns, 0, entries, (), move |cx, entry, _action| {
                if entry.kill_menu {
                    let entries = procs_for_kill.clone();
                    let callback: Callback =
                        Callback::EditorCompositor(Box::new(move |_editor, compositor, _js| {
                            let cols = [
                                ui::PickerColumn::new("PID", |p: &DapProcessEntry, _| {
                                    p.pid.to_string().into()
                                }),
                                ui::PickerColumn::new("进程", |p: &DapProcessEntry, _| {
                                    p.name.as_str().into()
                                }),
                                ui::PickerColumn::new("命令", |p: &DapProcessEntry, _| {
                                    p.cmd.as_str().into()
                                }),
                            ];
                            let picker = Picker::new(cols, 0, entries, (), |cx, entry, _| {
                                if entry.pid == 0 {
                                    return;
                                }
                                match kill_process(entry.pid) {
                                    Ok(()) => cx.editor.set_status(format!(
                                        "已向 {} ({}) 发送结束请求",
                                        entry.name, entry.pid
                                    )),
                                    Err(err) => cx
                                        .editor
                                        .set_error(format!("结束进程 {} 失败: {err}", entry.pid)),
                                }
                                let pop: Callback = Callback::EditorCompositor(Box::new(
                                    |_editor, compositor, _js| {
                                        compositor.pop();
                                    },
                                ));
                                cx.jobs.callback(Box::pin(async move { Ok(pop) }));
                            });
                            compositor.push(Box::new(overlaid(picker)));
                        }));
                    cx.jobs.callback(Box::pin(async move { Ok(callback) }));
                    return;
                }
                if entry.refresh {
                    start_or_pick_attach_process(cx, cfg.clone(), socket);
                    return;
                }
                let mut cfg = cfg.clone();
                if entry.pid != 0 {
                    match cfg.args.as_object_mut() {
                        Some(obj) => {
                            obj.insert("processId".into(), serde_json::json!(entry.pid));
                        }
                        None => {
                            cfg.args = serde_json::json!({ "processId": entry.pid });
                        }
                    }
                }
                if let Err(err) = start_or_build(cx, cfg, socket) {
                    cx.editor.set_error(err.to_string());
                }
            });
            compositor.push(Box::new(overlaid(picker)));
        }));
    cx.jobs.callback(Box::pin(async move { Ok(callback) }));
}

#[cfg(unix)]
fn kill_process(pid: u32) -> Result<(), String> {
    let rc = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

#[cfg(windows)]
fn kill_process(pid: u32) -> Result<(), String> {
    use std::process::Command;
    let pid_arg = pid.to_string();
    let out = Command::new("taskkill")
        .args(["/PID", pid_arg.as_str()])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            "taskkill 失败".to_string()
        })
    }
}

#[cfg(not(any(unix, windows)))]
fn kill_process(_pid: u32) -> Result<(), String> {
    Err("当前平台没有进程结束实现".to_string())
}

/// `tasklist /FO CSV /NH` 的一行 → 进程条目。
///
/// Windows 分支用；`#[cfg(test)]` 也编进来，便于在非 Windows 上测 CSV 解析。
#[cfg(any(windows, test))]
fn parse_tasklist_csv(text: &str, me: u32) -> Vec<DapProcessEntry> {
    let mut list = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // 形如 `"chrome.exe","1234","Console","1","123,456 K"`。
        let body = line.strip_prefix('"').unwrap_or(line);
        let body = body.strip_suffix('"').unwrap_or(body);
        let fields: Vec<&str> = body.split("\",\"").collect();
        if fields.len() < 2 {
            continue;
        }
        let name = fields[0].replace("\"\"", "\"");
        let Some(pid) = fields[1].parse::<u32>().ok() else {
            continue;
        };
        // 自己不可 attach；系统伪进程不是可调试目标。
        let system = matches!(
            name.as_str(),
            "" | "System"
                | "System Idle Process"
                | "Registry"
                | "Memory Compression"
                | "Secure System"
        );
        if pid == 0 || pid == me || system {
            continue;
        }
        list.push(DapProcessEntry {
            pid,
            name,
            // tasklist 不给命令行；保留列结构，命令列留空。
            cmd: String::new(),
            refresh: false,
            kill_menu: false,
        });
    }
    list.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.pid.cmp(&b.pid))
    });
    list
}

fn list_processes() -> Result<Vec<DapProcessEntry>, String> {
    #[cfg(unix)]
    {
        use std::process::Command;
        let out = Command::new("ps")
            .args(["-eo", "pid=,uid=,comm=,args="])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        let me = std::process::id();
        // 普通用户通常不能 attach 别人的进程；先按当前 uid 收窄。
        let uid = unsafe { libc::getuid() };
        let mut list = Vec::new();
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut it = line.split_whitespace();
            let Some(pid) = it.next().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Some(proc_uid) = it.next().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let name = it.next().unwrap_or("?").to_string();
            let cmd = it.collect::<Vec<_>>().join(" ");
            // 自己不可 attach；别人的进程通常也没权限；内核线程（`[kworker/…]`）不是可调试进程。
            if pid == me || proc_uid != uid || name.starts_with('[') || cmd.starts_with('[') {
                continue;
            }
            list.push(DapProcessEntry {
                pid,
                name,
                cmd,
                refresh: false,
                kill_menu: false,
            });
        }
        // 按名字排（PID 顺序会把 init/systemd 这类噪声放最前），同名的再按 PID。
        list.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.pid.cmp(&b.pid))
        });
        Ok(list)
    }
    #[cfg(windows)]
    {
        use std::process::Command;
        let mut cmd = Command::new("tasklist");
        cmd.args(["/FO", "CSV", "/NH"]);
        // 普通用户通常不能 attach 别人的进程 ⇒ 只列当前用户（tasklist 的 USERNAME 过滤）。
        if let Ok(user) = std::env::var("USERNAME") {
            let mut user = user.trim().to_string();
            // tasklist 的 USERNAME 一般写成 `DOMAIN\user`。
            if let Ok(domain) = std::env::var("USERDOMAIN") {
                let domain = domain.trim();
                if !domain.is_empty() && !user.contains('\\') {
                    user = format!("{domain}\\{user}");
                }
            }
            if !user.is_empty() {
                let filter = format!("USERNAME eq {user}");
                cmd.args(["/FI", filter.as_str()]);
            }
        }
        let out = cmd.output().map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
        }
        return Ok(parse_tasklist_csv(
            &String::from_utf8_lossy(&out.stdout),
            std::process::id(),
        ));
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err("当前平台没有进程列表实现；请在 launch 配置里写 processId".into())
    }
}

// ============================ 构建（`:debug-build` / 构建并启动） ============================

/// 构建完成之后要起的会话（构建是异步的，参数先排好队）。
///
/// `build` 一起排队：构建完起会话时得把它交给 `start_session_with` 记住，
/// 否则构建完按 `r`（重启）就拿不到构建命令，又变回“跑旧二进制”。
pub struct PendingLaunch {
    pub adapter: helix_core::syntax::config::DebugAdapterConfig,
    pub request: String,
    pub args: Value,
    pub socket: Option<std::net::SocketAddr>,
    pub build: Option<String>,
    pub language: Option<String>,
}

/// 会话级待启动队列（挂在 `Editor` 扩展槽里）。
#[derive(Default)]
struct PendingLaunches(Vec<PendingLaunch>);

/// 排空“构建完就该起的会话”。由 `dispatch_dap_intents`（事件循环，握有 jobs）调用。
pub fn take_pending_launches(editor: &Editor) -> Vec<PendingLaunch> {
    editor.with_extension::<PendingLaunches, _>(|q| std::mem::take(&mut q.0))
}

/// 构建命令**首个可执行名**（`meson setup build && …` → `meson`）。
fn build_tool(cmd: &str) -> String {
    cmd.split_whitespace().next().unwrap_or(cmd).to_string()
}

/// 起不来（spawn 失败）时的文案：模块缺失/权限这类要让用户知道**缺哪个程序**。
fn toolchain_hint(build: &str, err: &str) -> String {
    let tool = build_tool(build);
    format!("构建命令无法执行：需要工具链 `{tool}`（不在 PATH？）—— {err}")
}

/// 非 0 退出：127 视为"命令找不到"（= 缺工具链），其余照旧报 exit code。
fn build_failure_text(build: &str, status: std::process::ExitStatus) -> String {
    match status.code() {
        Some(127) => format!(
            "构建失败：找不到命令 `{}`（不在 PATH？装好工具链后重试）",
            build_tool(build)
        ),
        Some(code) => format!("构建失败（exit {code}）"),
        None => "构建失败（被信号终止）".to_string(),
    }
}

fn shell_command(cmd: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        ("cmd".to_string(), vec!["/C".to_string(), cmd.to_string()])
    } else {
        ("sh".to_string(), vec!["-c".to_string(), cmd.to_string()])
    }
}

/// 首次自动构建时把检测结果落成 `.helix/launch.toml`；已存在就返回 `None`（不动用户配置）。
///
/// 只在"知道要启动哪个产物"时写：没有 `program` 的配置写了也起不来，反而把人坑到一份
/// 错配置上。写失败不算致命（构建照跑），只报一条错。
fn write_launch_toml_once(
    editor: &mut Editor,
    workspace: &std::path::Path,
    language: Option<&str>,
    program: &Option<String>,
    detected: &crate::dap_build::Detected,
    build: &str,
) -> Option<PathBuf> {
    let program: PathBuf = program
        .as_deref()
        .map(PathBuf::from)
        .or_else(|| detected.program.clone())?;
    let name = program
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("debug");
    let doc = crate::dap_build::launch_toml_document(name, language, &program, workspace, build);
    match crate::dap_build::write_launch_toml_if_absent(workspace, &doc) {
        Ok(path) => path,
        Err(err) => {
            editor.set_error(format!("写 .helix/launch.toml 失败: {err}"));
            None
        }
    }
}

/// `space G s`：无会话时打开 launch picker；暂停时 continue；运行中只提示。
pub fn dap_start_or_continue(cx: &mut Context) {
    if cx.editor.debug_adapters.active_id().is_none() {
        dap_launch(cx);
        return;
    }
    if cx.editor.is_debug_paused() {
        dap_continue(cx);
    } else {
        cx.editor
            .set_status("调试器正在运行；space G b 断点 · space G T 结束 · space G D 断开");
    }
}

/// 跑一次构建（**不阻塞 UI**：整段丢给 job，回主线程后再把输出与结果一次性落地）。
///
/// 输出走 `dap-output` 事件（`category: "build"`）⇒ 核心 Output 日志/命令直接显示，
/// 不需要新事件、也不需要新面板。
pub fn dap_build_run(
    editor: &mut Editor,
    jobs: &mut Jobs,
    release: bool,
    then: Option<PendingLaunch>,
    explicit_build: Option<String>,
) {
    let Some((workspace, lang)) = doc_ctx(editor) else {
        editor.set_error("构建：当前没有工作区");
        return;
    };
    let file = current_doc_file(editor);
    let detected = crate::dap_build::detect(file.as_deref(), &workspace, release);
    let build = explicit_build.or_else(|| detected.build.clone());
    let Some(build) = build else {
        editor.set_error(format!(
            "没认出构建方式（{}）；在 .helix/launch.toml 里写 build = \"…\"",
            detected.reason
        ));
        return;
    };
    let program = then.as_ref().and_then(|p| {
        p.args
            .get("program")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    });
    // 首次自动构建 ⇒ 把检测结果落成 `.helix/launch.toml`（已存在就一个字都不动）。
    // 有了这份显式配置，下次按 `l` 走的是「显式 `build` ⇒ 每次启动前构建」那条路，
    // 不会再拿旧二进制去单步（旧 DWARF 行号表 = 断点/单步落在旧行号上）。
    let generated = write_launch_toml_once(
        editor,
        &workspace,
        lang.as_deref(),
        &program,
        &detected,
        &build,
    );
    editor.set_status(match &generated {
        Some(path) => format!(
            "已生成 {}（build 将随每次启动执行）；构建中: {build}",
            path.display()
        ),
        None => format!("构建中: {build}"),
    });
    let (shell, argv) = shell_command(&build);
    let ws = workspace.clone();
    let reason = detected.reason.clone();
    let out_queue = crate::dap_output::queue(editor);
    let job = Box::pin(async move {
        // **流式**：stdout/stderr 各起一个 reader 任务逐行 push 到全局队列，
        // 主线程在 `pump_term_events` 里 drain 成 `dap-output` 事件 ⇒ 构建期间
        // Output 面板就有内容（早先 `output()` 一次性收集 ⇒ 空白像卡死）。
        let spawned = tokio::process::Command::new(&shell)
            .args(&argv)
            .current_dir(&ws)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn();
        let out = match spawned {
            Err(err) => Err(err),
            Ok(mut child) => {
                let mut readers = Vec::new();
                if let Some(stdout) = child.stdout.take() {
                    readers.push(tokio::spawn(stream_lines(
                        stdout,
                        "build",
                        out_queue.clone(),
                    )));
                }
                if let Some(stderr) = child.stderr.take() {
                    readers.push(tokio::spawn(stream_lines(
                        stderr,
                        "stderr",
                        out_queue.clone(),
                    )));
                }
                let status = child.wait().await;
                for r in readers {
                    let _ = r.await;
                }
                status
            }
        };
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor, _c, _js| match out {
                Err(err) => editor.set_error(toolchain_hint(&build, &err.to_string())),
                Ok(status) => {
                    if status.success() {
                        // 构建成功了，但"要启动什么"未必知道：没有 program 时给一条可执行的提示，
                        // 而不是「产物不存在: 」（空名字，看不出该做什么）。
                        let Some(program) = program.as_deref().filter(|p| !p.is_empty()) else {
                            editor.set_error(
                                "构建完成，但没检测到要启动的产物；用 `:debug-start <模板> <可执行文件>` \
                                 指定，或在 .helix/launch.toml 里写 program",
                            );
                            return;
                        };
                        if !std::path::Path::new(program).exists() {
                            editor.set_error(format!(
                                "构建完成但产物不存在: {program}（检测到: {reason}）"
                            ));
                            return;
                        }
                        editor.set_status("构建完成");
                        if let Some(pending) = then {
                            editor.with_extension::<PendingLaunches, _>(|q| q.0.push(pending));
                            editor.set_status("构建完成，正在启动…");
                        }
                    } else {
                        editor.set_error(format!(
                            "{}；先看 Output（:debug-output）",
                            build_failure_text(&build, status)
                        ));
                    }
                }
            },
        ));
        Ok(call)
    });
    jobs.callback(job);
}

/// 起会话前要不要先构建。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuildPolicy {
    /// 显式配置里写了 `build`（`.helix/launch.toml` / `.vscode/launch.json`）⇒ 每次都跑。
    /// 语义就是 preLaunchTask：用户写了构建命令，就是要它每次都跑。
    Always,
    /// 检测出来的 `build` ⇒ 只在产物缺失时跑。
    /// 为什么不能 `Always`：模板/检测的 `build` 是猜的（`make all`、`cmake --build …` 可能很慢），
    /// 不能因为按一下 `l` 就无谓地跑一遍。
    IfMissing,
}

impl BuildPolicy {
    /// 这次要不要先构建（`attach` 没有产物、没 `build` 都不构建）。
    fn wants_build(self, request: &str, program: Option<&str>, build: Option<&str>) -> bool {
        if request == "attach" || build.is_none() {
            return false;
        }
        match self {
            BuildPolicy::Always => true,
            BuildPolicy::IfMissing => program
                .map(|p| !std::path::Path::new(p).exists())
                .unwrap_or(false),
        }
    }
}

/// 按 VS Code 的 `console` 语义准备 launch 参数。
///
/// - 显式 `console` 最高优先级；否则用 adapter 的 `default_console`。
/// - lldb-dap <=20 只认 legacy `runInTerminal`，所以 integrated/external 终端时
///   补 `runInTerminal = true`；21+ 也会忽略多余字段。
/// - `internalConsole` 不补反向请求。
fn prepare_launch_args(adapter: &DebugAdapterConfig, args: Value) -> Value {
    let Value::Object(mut obj) = args else {
        return args;
    };

    let explicit_console = obj
        .get("console")
        .and_then(Value::as_str)
        .map(str::to_string);
    let console = explicit_console
        .or_else(|| adapter.default_console.clone())
        .or_else(|| (adapter.name == "lldb-dap").then(|| "integratedTerminal".to_string()));
    let Some(console) = console else {
        return Value::Object(obj);
    };

    obj.insert("console".to_string(), Value::String(console.clone()));

    if adapter.name == "lldb-dap" && !obj.contains_key("runInTerminal") {
        match console.as_str() {
            "integratedTerminal" | "externalTerminal" => {
                obj.insert("runInTerminal".to_string(), Value::Bool(true));
            }
            "internalConsole" => {}
            _ => {}
        }
    }

    Value::Object(obj)
}

/// `attach` 不需要 `console`/`runInTerminal`；只有 launch 走默认终端准备。
fn prepare_launch_args_for_request(
    request: &str,
    adapter: &DebugAdapterConfig,
    args: Value,
) -> Value {
    if request == "launch" {
        prepare_launch_args(adapter, args)
    } else {
        args
    }
}

/// 起会话的统一出口：按 `policy` 决定"先构建再启动"还是直接起。
#[allow(clippy::too_many_arguments)]
fn launch_or_build(
    editor: &mut Editor,
    jobs: &mut Jobs,
    adapter: helix_core::syntax::config::DebugAdapterConfig,
    request: String,
    args: Value,
    socket: Option<std::net::SocketAddr>,
    build: Option<String>,
    policy: BuildPolicy,
    language: Option<String>,
) -> Result<(), anyhow::Error> {
    let args = prepare_launch_args_for_request(&request, &adapter, args);
    let program = args
        .get("program")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    if policy.wants_build(&request, program.as_deref(), build.as_deref()) {
        dap_build_run(
            editor,
            jobs,
            false,
            Some(PendingLaunch {
                adapter,
                request,
                args,
                socket,
                build: build.clone(),
                language: language.clone(),
            }),
            build,
        );
        return Ok(());
    }
    start_session_with(
        editor, jobs, adapter, request, args, socket, build, language,
    )
}

/// 启动一条配置；缺 `program` 时用检测结果补齐，产物不存在且有构建命令时**先构建再启动**。
///
/// 这就是"不用手填二进制"的主路径（设计 §3.3）。
/// 从当前配置快照里解析 compound 的子配置；缺项单独报错。
fn resolve_compound_children(
    configs: &[dap_config::LaunchConfig],
    names: &[String],
) -> (Vec<dap_config::LaunchConfig>, Vec<String>) {
    let mut children = Vec::new();
    let mut failures = Vec::new();
    for name in names {
        match configs
            .iter()
            .find(|c| c.name == *name && c.source != dap_config::Source::Compound)
            .cloned()
        {
            Some(child) => children.push(child),
            None => failures.push(format!("找不到配置 {name:?}")),
        }
    }
    (children, failures)
}

/// 启动 VS Code `compounds` / `launch.toml [[compound]]`：按名字依次启动子配置。
fn start_compound(
    cx: &mut compositor::Context,
    cfg: dap_config::LaunchConfig,
) -> Result<(), anyhow::Error> {
    let names: Vec<String> = cfg
        .args
        .get("configurations")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if names.is_empty() {
        bail!("compound {:?} 没有 configurations", cfg.name);
    }

    let (configs, warnings) = load_launch_configs_inner(cx.editor, true);
    if !warnings.is_empty() {
        cx.editor.set_error(warnings.join("; "));
    }

    let (children, mut failures) = resolve_compound_children(&configs, &names);
    for child in children {
        let name = child.name.clone();
        // 显式 launch 配置走和 `:debug-start <name>` 相同的 `Always` build 语义；
        // 语言模板仍走项目检测（`IfMissing`）。
        let result = if child.source == dap_config::Source::Lang {
            start_or_build(cx, child, None)
        } else {
            start_with_launch_config(cx, child, None)
        };
        if let Err(err) = result {
            failures.push(format!("{name}: {err}"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        bail!("compound {:?} 启动失败: {}", cfg.name, failures.join("; "))
    }
}

pub fn start_or_build(
    cx: &mut compositor::Context,
    mut cfg: dap_config::LaunchConfig,
    socket: Option<std::net::SocketAddr>,
) -> Result<(), anyhow::Error> {
    if cfg.source == dap_config::Source::Compound {
        return start_compound(cx, cfg);
    }
    let Some((workspace, _lang)) = doc_ctx(cx.editor) else {
        bail!("没有工作区");
    };
    let file = current_doc_file(cx.editor);
    let detected = crate::dap_build::detect(file.as_deref(), &workspace, false);

    // ① 缺 program ⇒ 检测结果兜底（只对 launch；attach 不需要 program）
    if cfg.request != "attach" {
        let has_program = cfg
            .args
            .get("program")
            .and_then(|v| v.as_str())
            .is_some_and(|p| !p.is_empty());
        if !has_program {
            if let Some(program) = &detected.program {
                match cfg.args.as_object_mut() {
                    Some(obj) => {
                        obj.insert("program".into(), json!(program.to_string_lossy()));
                    }
                    None => cfg.args = json!({ "program": program.to_string_lossy() }),
                }
            }
        }
    }

    let build = cfg.build.clone().or_else(|| detected.build.clone());
    // ② 统一出口：产物缺失 + 有 build ⇒ 构建并启动
    let Some(debugger_cfg) = debugger_for(cx.editor, cfg.adapter.as_deref()) else {
        bail!(
            "配置 {:?} 找不到可用的调试适配器（type={:?}）；先给该语言配 [language.debugger]",
            cfg.name,
            cfg.adapter
        );
    };
    launch_or_build(
        cx.editor,
        cx.jobs,
        debugger_cfg,
        cfg.request,
        cfg.args,
        socket,
        build,
        BuildPolicy::IfMissing,
        cfg.language.clone(),
    )
}

/// 重启调试会话。
///
/// 两条路：
///
/// 1. **adapter 支持 DAP `restart`** ⇒ 直接发请求（最快，进程不换、断点确认不丢）；
/// 2. **不支持**（lldb-dap 就是 `supportsRestartRequest: false`）⇒ **客户端重启**：
///    用本编辑器记住的 `(adapter 配置, launch/attach, 参数, socket)` 开一个新会话，
///    旧会话随后 disconnect（`terminate_debuggee` 视能力）。多会话内核允许两者短暂并存，
///    断点表由新会话的 `initialized` 自动重放。
pub fn dap_restart(cx: &mut Context) {
    let Some(debugger) = cx.editor.debug_adapters.get_active_client() else {
        cx.editor.set_error("Debugger is not running");
        return;
    };
    let args = debugger.starting_request_args().cloned();
    let socket = debugger.socket;
    let adapter = debugger.config.clone();
    let language = debugger.language.clone();
    let kind = debugger.connection_type();
    let dap_restart_ok = debugger
        .caps
        .as_ref()
        .and_then(|c| c.supports_restart_request)
        .unwrap_or(false);

    // ① adapter 自己会重启
    if dap_restart_ok && args.is_some() {
        let request = debugger.restart();
        dap_callback(cx.jobs, request, |editor, _compositor, _resp: Value| {
            editor.set_status("Debugging session restarted")
        });
        return;
    }

    // ①' 记住过构建命令 ⇒ **先停旧会话，再"构建 + 启动"**。
    // 否则改了代码按 `r` 跑的还是旧二进制（`cargo build` 的产物没更新）。
    if let Some(build) = debugger.starting_build() {
        let old = cx
            .editor
            .debug_adapters
            .get_active_client()
            .map(|c| c.handle());
        if let Some(handle) = old {
            let job = Box::pin(async move {
                let _ = handle
                    .call::<dap::requests::Disconnect>(Some(dap::requests::DisconnectArguments {
                        restart: Some(false),
                        terminate_debuggee: Some(true),
                        suspend_debuggee: None,
                    }))
                    .await;
                let call: Callback = Callback::EditorCompositor(Box::new(
                    |_editor: &mut Editor, _compositor: &mut Compositor, _js| {},
                ));
                Ok(call)
            });
            cx.jobs.callback(job);
        }
        if let (Some(a), Some(ad), Some(kind)) = (args.clone(), adapter.clone(), kind) {
            let request = match kind {
                dap::ConnectionType::Launch => "launch",
                dap::ConnectionType::Attach => "attach",
            };
            cx.editor.set_status(format!("重启：先构建（{build}）…"));
            dap_build_run(
                cx.editor,
                cx.jobs,
                false,
                Some(PendingLaunch {
                    adapter: ad,
                    request: request.to_string(),
                    args: a,
                    socket,
                    build: Some(build.clone()),
                    language: language.clone(),
                }),
                Some(build),
            );
            return;
        }
    }

    // ② 客户端重启
    let (Some(args), Some(adapter), Some(kind)) = (args, adapter, kind) else {
        cx.editor.set_error(
            "无法重启：这条会话不是本编辑器起的（或没记住启动参数），用 :debug-start 重开",
        );
        return;
    };
    let request = match kind {
        dap::ConnectionType::Launch => "launch",
        dap::ConnectionType::Attach => "attach",
    };
    // 旧会话先留 handle：新会话起来之后再收尸，避免 terminate 的 terminated 事件抢在
    // 新会话的 stopped 之前清理旧的调试视图状态。
    let old = cx
        .editor
        .debug_adapters
        .get_active_client()
        .map(|c| c.handle());
    match start_session_with(
        cx.editor,
        cx.jobs,
        adapter,
        request.to_string(),
        args,
        socket,
        None, // 重启路径不带构建（要重建走上面 ①' 的分支）
        language,
    ) {
        Ok(()) => {
            cx.editor
                .set_status("重启中：新会话已启动（旧会话正在关闭）");
            if let Some(handle) = old {
                let job = Box::pin(async move {
                    let _ = handle
                        .call::<dap::requests::Disconnect>(Some(
                            dap::requests::DisconnectArguments {
                                restart: Some(false),
                                terminate_debuggee: Some(true),
                                suspend_debuggee: None,
                            },
                        ))
                        .await;
                    let call: Callback = Callback::EditorCompositor(Box::new(
                        |_editor: &mut Editor, _compositor: &mut Compositor, _js| {},
                    ));
                    Ok(call)
                });
                cx.jobs.callback(job);
            }
        }
        Err(err) => cx.editor.set_error(format!("重启失败: {err}")),
    }
}

fn debug_parameter_prompt(
    completions: Vec<DebugConfigCompletion>,
    config_name: String,
    mut params: Vec<String>,
) -> Prompt {
    let completion = completions.get(params.len()).unwrap();
    let field_type = if let DebugConfigCompletion::Advanced(cfg) = completion {
        cfg.completion.as_deref().unwrap_or("")
    } else {
        ""
    };
    let name = match completion {
        DebugConfigCompletion::Advanced(cfg) => cfg.name.as_deref().unwrap_or(field_type),
        DebugConfigCompletion::Named(name) => name.as_str(),
    };
    let default_val = match completion {
        DebugConfigCompletion::Advanced(cfg) => cfg.default.as_deref().unwrap_or(""),
        _ => "",
    }
    .to_owned();

    let completer = match field_type {
        "filename" => |editor: &Editor, input: &str| {
            ui::completers::filename_with_git_ignore(editor, input, false)
        },
        "directory" => |editor: &Editor, input: &str| {
            ui::completers::directory_with_git_ignore(editor, input, false)
        },
        _ => ui::completers::none,
    };

    Prompt::new(
        format!("{}: ", name).into(),
        None,
        completer,
        move |cx, input: &str, event: PromptEvent| {
            if event != PromptEvent::Validate {
                return;
            }

            let mut value = input.to_owned();
            if value.is_empty() {
                value = default_val.clone();
            }
            params.push(value);

            if params.len() < completions.len() {
                let completions = completions.clone();
                let config_name = config_name.clone();
                let params = params.clone();
                let callback = Box::pin(async move {
                    let call: Callback = Callback::EditorCompositor(Box::new(
                        move |_editor, compositor, mut _js| {
                            let prompt = debug_parameter_prompt(completions, config_name, params);
                            compositor.push(Box::new(prompt));
                        },
                    ));
                    Ok(call)
                });
                cx.jobs.callback(callback);
            } else if let Err(err) = dap_start_impl(
                cx,
                Some(&config_name),
                None,
                Some(params.iter().map(|x| x.into()).collect()),
                false,
            ) {
                cx.editor.set_error(err.to_string());
            }
        },
    )
}

/// 当前 buffer 的 `(绝对路径, 光标行)`。断点相关命令（键位 + `:`）共用。
fn current_path_line(editor: &mut Editor) -> Option<(PathBuf, usize)> {
    let (view, doc) = current!(editor);
    let path = doc.path()?.to_owned();
    let text = doc.text().slice(..);
    let line = doc.selection(view.id).primary().cursor_line(text);
    Some((path, line))
}

/// 光标下的标识符（用于 `K` 求值）。取不到就返回 None。
fn word_under_cursor(editor: &mut Editor) -> Option<String> {
    let (view, doc) = current!(editor);
    let text = doc.text().slice(..);
    let pos = doc.selection(view.id).primary().cursor(text);
    let is_word =
        |c: char| c.is_alphanumeric() || c == '_' || c == '.' || c == ':' || c == '>' || c == '-';

    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return None;
    }
    let start_at = pos.min(chars.len() - 1);
    // 往回找起点
    let mut start = start_at;
    while start > 0 && is_word(chars[start - 1]) {
        start -= 1;
    }
    // 往后找终点
    let mut end = start_at;
    while end + 1 < chars.len() && is_word(chars[end + 1]) {
        end += 1;
    }
    let word: String = chars[start..=end].iter().collect();
    let word = word
        .trim_matches(|c: char| !c.is_alphanumeric() && c != '_')
        .to_string();
    if word.is_empty() {
        None
    } else {
        Some(word)
    }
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
    let mut bp = Breakpoint::new(line);
    bp.condition = None;
    cx.editor.breakpoints.set(path.clone(), bp);
    cx.editor.debug_temp_breakpoint = Some((path.clone(), line));
    cx.editor
        .set_status(format!("跑到光标：{}:{}", path.display(), line + 1));
    push_breakpoints(cx.editor, path);
    dap_continue(cx);
}

/// `K`（调试态）/ `:debug-eval-under-cursor`：对光标下的标识符求值，结果显示在状态栏。
pub fn dap_eval_under_cursor(cx: &mut Context) {
    let Some(expr) = word_under_cursor(cx.editor) else {
        cx.editor.set_error("光标下没有可求值的标识符");
        return;
    };
    let debugger = match cx.editor.debug_adapters.get_active_client() {
        Some(d) => d,
        None => {
            cx.editor
                .set_error("求值：没有活动调试会话（先 :debug-start）");
            return;
        }
    };
    if debugger.caps.is_none() {
        cx.editor
            .set_error("求值：调试会话还没就绪（adapter 启动中）");
        return;
    }
    let handle = debugger.handle();
    // 带上**当前栈帧 id**：不带的话 lldb-dap 会拒绝（`context: hover` + 无帧 ⇒ success:false）
    let frame_id = debugger.current_stack_frame().map(|f| f.id);
    let args = dap::requests::EvaluateArguments {
        expression: expr.clone(),
        frame_id,
        context: Some("hover".to_string()),
        format: None,
    };
    let request = handle.call::<dap::requests::Evaluate>(args);
    // 不走 `dap_callback`：那个把失败吞进日志（表达式写错时"按了没反应"）。
    // 这里成功/失败都给状态栏一条消息。
    cx.jobs.callback(async move {
        let call: anyhow::Result<Callback> = match request.await {
            Ok(json) => {
                let resp: dap::requests::EvaluateResponse = serde_json::from_value(json)?;
                let ty = resp.ty.unwrap_or_default();
                let mut body = String::new();
                if !ty.is_empty() {
                    body.push_str(&format!("`{ty}`\n\n"));
                }
                body.push_str("```text\n");
                body.push_str(&resp.result);
                body.push_str("\n```");
                Ok(Callback::EditorCompositor(Box::new(
                    move |editor: &mut Editor, compositor: &mut Compositor, _js| {
                        use crate::ui::{lsp::hover::Hover, Popup};
                        let hover = helix_lsp::lsp::Hover {
                            contents: helix_lsp::lsp::HoverContents::Markup(
                                helix_lsp::lsp::MarkupContent {
                                    kind: helix_lsp::lsp::MarkupKind::Markdown,
                                    value: format!("DAP: `{expr}`\n\n{body}"),
                                },
                            ),
                            range: None,
                        };
                        let contents =
                            Hover::new(vec![("DAP".to_string(), hover)], editor.syn_loader.clone());
                        let popup = Popup::new(Hover::ID, contents).auto_close(true);
                        compositor.replace_or_push(Hover::ID, popup);
                    },
                )))
            }
            Err(err) => Ok(Callback::EditorCompositor(Box::new(
                move |editor: &mut Editor, _c: &mut Compositor, _js| {
                    editor.set_error(format!("求值 {expr} 失败: {err:#}"))
                },
            ))),
        };
        call
    });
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
    cx.editor.breakpoints.toggle(path.clone(), line);
    push_breakpoints(cx.editor, path);
    emit_breakpoints_changed(cx.editor);
}

/// 选中一个 `breakpointLocations` 结果并落成断点。
fn set_breakpoint_at_location(
    editor: &mut Editor,
    path: &std::path::Path,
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
    editor.breakpoints.set(path.to_path_buf(), bp);
    push_breakpoints(editor, path.to_path_buf());
    emit_breakpoints_changed(editor);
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

pub fn dap_continue(cx: &mut Context) {
    let debugger = debugger!(cx.editor);

    if let Some(thread_id) = debugger.thread_id {
        let request = debugger.continue_thread(thread_id);

        dap_callback(
            cx.jobs,
            request,
            |editor, _compositor, _response: dap::requests::ContinueResponse| {
                debugger!(editor).resume_application();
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
    let debugger = debugger!(cx.editor);

    if let Some(thread_id) = debugger.thread_id {
        let request = debugger.step_in(thread_id);

        dap_callback(cx.jobs, request, |editor, _compositor, _response: ()| {
            debugger!(editor).resume_application();
        });
    } else {
        cx.editor
            .set_error("Currently active thread is not stopped. Switch the thread.");
    }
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
                let debugger = debugger!(cx.editor);
                let request = debugger.step_in_with_target(thread_id, Some(target.id));
                dap_callback(cx.jobs, request, |editor, _, _response: Value| {
                    debugger!(editor).resume_application();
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
                let debugger = debugger!(cx.editor);
                let request = debugger.goto(thread_id, target.id);
                dap_callback(cx.jobs, request, |editor, _, _response: Value| {
                    debugger!(editor).resume_application();
                });
            })
            .with_title("goto targets");
            compositor.push(Box::new(overlaid(picker)));
        },
    );
}

/// `space G u`：反向单步（`stepBack`，adapter 需支持）。
pub fn dap_step_back(cx: &mut Context) {
    let debugger = debugger!(cx.editor);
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
    dap_callback(cx.jobs, request, |editor, _compositor, _response: Value| {
        debugger!(editor).resume_application();
    });
}

/// `:debug-reverse-continue`：反向继续（`reverseContinue`，与 `stepBack`
/// 共用 `supportsStepBack`）。
pub fn dap_reverse_continue(cx: &mut Context) {
    let debugger = debugger!(cx.editor);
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
    dap_callback(cx.jobs, request, |editor, _compositor, _response: Value| {
        debugger!(editor).resume_application();
        editor.set_status("Reverse continuing");
    });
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
    let debugger = debugger!(cx.editor);

    if let Some(thread_id) = debugger.thread_id {
        let request = debugger.step_out(thread_id);
        dap_callback(cx.jobs, request, |editor, _compositor, _response: ()| {
            debugger!(editor).resume_application();
        });
    } else {
        cx.editor
            .set_error("Currently active thread is not stopped. Switch the thread.");
    }
}

pub fn dap_next(cx: &mut Context) {
    let debugger = debugger!(cx.editor);

    if let Some(thread_id) = debugger.thread_id {
        let request = debugger.next(thread_id);
        dap_callback(cx.jobs, request, |editor, _compositor, _response: ()| {
            debugger!(editor).resume_application();
        });
    } else {
        cx.editor
            .set_error("Currently active thread is not stopped. Switch the thread.");
    }
}

pub fn dap_variables(cx: &mut Context) {
    // 前置条件全在这里挡住（同步、错误明确）；真正拉数据交给 `dispatch_dap_intents`
    // —— 那是异步的，不能 `block_on` 卡 UI（一次变量视图要 1+2N 次往返）。
    let debugger = debugger!(cx.editor);

    if debugger.thread_id.is_none() {
        cx.editor
            .set_status("Cannot access variables while target is running.");
        return;
    }
    let (frame, thread_id) = match (debugger.active_frame, debugger.thread_id) {
        (Some(frame), Some(thread_id)) => (frame, thread_id),
        _ => {
            cx.editor
                .set_status("Cannot find current stack frame to access variables.");
            return;
        }
    };

    let frame_id = match debugger
        .stack_frames
        .get(&thread_id)
        .and_then(|frames| frames.get(frame))
    {
        Some(stack_frame) => stack_frame.id,
        None => {
            cx.editor.set_error(format!(
                "Failed to get stack frame for thread {thread_id} and frame {frame}."
            ));
            return;
        }
    };

    cx.editor.dap_intents.push(DapIntent::Variables {
        frame_id,
        focus: true,
    });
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

pub fn dap_terminate(cx: &mut Context) {
    cx.editor.set_status("Terminating debug session...");
    // 我们**主动**结束会话时，adapter 未必再回 `terminated` 事件（有的直接断连接）。
    // 所以这里自己发一条 `dap-terminated`：核心据此收起旧会话状态，
    // 核心据此关掉"本次会话打开的文档"。早先漏了 ⇒ 按 `T` 之后面板/多余 buffer 一直留着。
    // 注意顺序：`debugger!` 会拿走 `&mut`，所有只读查询都要在它之前做完。
    let active = cx.editor.debug_adapters.active_id();
    if let Some(public) = active.and_then(|id| cx.editor.debug_adapters.public_id(id)) {
        cx.editor.emit_dap_event(
            "dap-terminated",
            serde_json::json!({ "id": public, "restart": serde_json::Value::Null }),
        );
    }
    cx.editor.close_debug_opened_docs();
    let debugger = debugger!(cx.editor);

    if debugger
        .caps
        .as_ref()
        .is_some_and(|c| c.supports_terminate_request.unwrap_or_default())
    {
        let terminate_arguments = Some(TerminateArguments {
            restart: Some(false),
        });

        let request = debugger.terminate(terminate_arguments);
        dap_callback(
            cx.jobs,
            request,
            move |editor, _compositor, _response: ()| {
                // **摘掉会话本身**（不能只 unset_active）：
                // 早先只清 active ⇒ registry 里还留着这个 client，`helix.dap.sessions()` 照样返回它
                // ⇒ 状态栏一直挂着 `#1 ⏸ t…`，插件也以为会话还在。
                teardown_session(editor, active);
            },
        );
    } else {
        teardown_session(cx.editor, active);
    }
}

/// `D` / `:debug-detach`：断开调试器，但**不终止被调试进程**（attach 场景）。
///
/// 与 `dap_terminate` 的区别只在 `terminateDebuggee: false`；会话本身仍从 registry 移除，
/// UI 走同一条 `dap-terminated` 收尾。
pub fn dap_detach(cx: &mut Context) {
    dap_detach_impl(cx.editor, cx.jobs);
}

/// `dap_detach` 的 editor/jobs 版：typed command（compositor::Context）与静态命令共用。
pub fn dap_detach_impl(editor: &mut Editor, jobs: &mut Jobs) {
    let active = match editor.debug_adapters.active_id() {
        Some(id) => id,
        None => {
            editor.set_status("没有活动调试会话");
            return;
        }
    };
    if let Some(public) = editor.debug_adapters.public_id(active) {
        editor.emit_dap_event(
            "dap-terminated",
            serde_json::json!({ "id": public, "restart": serde_json::Value::Null }),
        );
    }
    editor.close_debug_opened_docs();
    let Some(debugger) = editor.debug_adapters.get_client_mut(active) else {
        return;
    };
    let request = debugger.disconnect(Some(DisconnectArguments {
        restart: Some(false),
        terminate_debuggee: Some(false),
        suspend_debuggee: None,
    }));
    editor.set_status("Detached (process keeps running)");
    dap_callback(jobs, request, move |editor, _compositor, _response: ()| {
        teardown_session(editor, Some(active));
    });
}

/// 结束一条会话后的统一收尾（`T` 与 Terminated 两条路径一致）。
fn teardown_session(editor: &mut Editor, id: Option<DebugAdapterId>) {
    let public = id.and_then(|id| editor.debug_adapters.public_id(id));
    if let Some(id) = id {
        editor.debug_adapters.remove_client(id);
    }
    editor.debug_adapters.unset_active_client();
    // 只清这个会话的回填；还有别的会话时它们的 ● 不该跟着变 ◯
    match public {
        Some(public) => {
            editor.breakpoints.invalidate_session(public);
        }
        None => {
            editor.breakpoints.invalidate_all();
        }
    }
    emit_breakpoints_changed(editor);
}

pub fn dap_enable_exceptions(cx: &mut Context) {
    let debugger = debugger!(cx.editor);

    let filters: Vec<String> = match &debugger.capabilities().exception_breakpoint_filters {
        Some(filters) => filters.iter().map(|f| f.filter.clone()).collect(),
        None => return,
    };

    let request = debugger.set_exception_breakpoints(filters.clone());
    if let Some(debugger) = cx.editor.debug_adapters.get_active_client_mut() {
        debugger.exception_filters = filters;
    }

    dap_callback(
        cx.jobs,
        request,
        |_editor, _compositor, _response: dap::requests::SetExceptionBreakpointsResponse| {
            // editor.set_error(format!("Failed to set up exception breakpoints: {}", e));
        },
    )
}

pub fn dap_disable_exceptions(cx: &mut Context) {
    let debugger = debugger!(cx.editor);

    let request = debugger.set_exception_breakpoints(Vec::new());
    if let Some(debugger) = cx.editor.debug_adapters.get_active_client_mut() {
        debugger.exception_filters.clear();
    }

    dap_callback(
        cx.jobs,
        request,
        |_editor, _compositor, _response: dap::requests::SetExceptionBreakpointsResponse| {
            // editor.set_error(format!("Failed to set up exception breakpoints: {}", e));
        },
    )
}

/// 写回"某个字段"的公共路径：**优先按 adapter id 定位**。
///
/// 为什么不能只用 `(path, line)`：Prompt 打开期间 adapter 可能回填 `breakpoint` 事件、
/// 把这条断点挪到别的行（原 TODO 说的"offsets can change"）—— 按旧行号写回会改到**别人**身上，
/// 或者悄无声息地什么都不改。id 是 adapter 分配且稳定的；没有 id（还没起会话）才回退到行号。
fn edit_breakpoint_field(
    editor: &mut Editor,
    id: Option<usize>,
    path: &std::path::Path,
    line: usize,
    f: impl FnOnce(&mut Breakpoint),
) -> Option<PathBuf> {
    // 先按 path+line（最精确），行被 adapter 挪走后再回退到 id
    editor
        .breakpoints
        .update_at(path, line, id, f)
        .map(|(p, _)| p)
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
                            match edit_breakpoint_field(cx.editor, bp_id, &path, line, |bp| {
                                bp.condition = value
                            }) {
                                Some(p) => push_breakpoints(cx.editor, p),
                                None => cx.editor.set_error("断点已不存在（可能被 adapter 移除）"),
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
                            match edit_breakpoint_field(cx.editor, bp_id, &path, line, |bp| {
                                bp.log_message = value
                            }) {
                                Some(p) => push_breakpoints(cx.editor, p),
                                None => cx.editor.set_error("断点已不存在（可能被 adapter 移除）"),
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

    let frames = debugger.stack_frames[&thread_id]
        .iter()
        .cloned()
        .enumerate()
        .collect::<Vec<_>>();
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

// ============================ `helix.dap.*` 的派发面 ============================

/// 从参数里取会话：显式 `id`（对外数字 id）优先，否则活动会话。
fn dap_client_handle(editor: &Editor, params: &Value) -> Result<helix_dap::DapHandle, String> {
    let registry = &editor.debug_adapters;
    let id = match params.get("id").and_then(|v| v.as_u64()) {
        Some(public) => registry
            .by_public_id(public)
            .ok_or_else(|| format!("没有 id={public} 的调试会话")),
        None => registry
            .active_id()
            .ok_or_else(|| "没有活动调试会话（先 helix.dap.launch 或 :debug-start）".to_string()),
    }?;
    registry
        .get_client(id)
        .map(|c| c.handle())
        .ok_or_else(|| "调试会话还没就绪（adapter 启动中）".to_string())
}

/// 会话快照 → JSON（`sessions()` 的数据源）。
pub fn dap_sessions_json(editor: &Editor) -> String {
    let registry = &editor.debug_adapters;
    let active = registry.active_id();
    let items: Vec<Value> = registry
        .session_list()
        .into_iter()
        .map(|(public, id)| {
            let client = registry.get_client(id);
            let name = client
                .and_then(|c| c.config.as_ref().map(|cfg| cfg.name.clone()))
                .unwrap_or_else(|| "adapter".to_string());
            // 被调试的程序名（`/a/b/hello` → `hello`）：多会话时靠它区分"哪个进程"
            // 被调试的程序名（`/a/b/hello` → `hello`）：多会话时靠它区分"哪个进程"。
            // 从**启动参数**里取（adapter 配置里没有 program）。
            let language = client.and_then(|c| c.language.clone());
            let program = client
                .and_then(|c| c.starting_request_args())
                .and_then(|args| args.get("program"))
                .and_then(|v| v.as_str())
                .and_then(|p| {
                    std::path::Path::new(p)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                });
            let thread = client.and_then(|c| c.thread_id);
            let state = if client.is_none() {
                "starting"
            } else if thread.is_some() {
                "stopped"
            } else {
                "running"
            };
            let frame = client.and_then(|client| {
                let thread = client.thread_id?;
                let frame = client.active_frame?;
                let f = client.stack_frames.get(&thread)?.get(frame)?;
                Some(json!({
                    "id": f.id,
                    "name": f.name,
                    // DAP 的 frame.line 是 1 起始 ⇒ 对外统一 0 起始
                    "line": f.line.saturating_sub(1),
                    "column": f.column.saturating_sub(1),
                }))
            });
            // 异常断点过滤器来自 adapter 的 capabilities（每个会话一份，UI 据此渲染勾选表）
            let filters: Vec<Value> = client
                .and_then(|c| c.caps.as_ref())
                .and_then(|caps| caps.exception_breakpoint_filters.as_ref())
                .map(|list| {
                    list.iter()
                        .map(|f| {
                            json!({
                                "filter": f.filter,
                                "label": f.label,
                                "default": f.default.unwrap_or(false),
                                "supportsCondition": f.supports_condition.unwrap_or(false),
                                "conditionDescription": f.condition_description,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            // 能力矩阵（`?` 帮助/文档里显示"这个 adapter 到底会什么"，别让人按了才知道）
            let caps = client.and_then(|c| c.caps.as_ref()).map(|c| {
                let flag = |v: Option<bool>| v.unwrap_or(false);
                json!({
                    "conditional": flag(c.supports_conditional_breakpoints),
                    "hitConditional": flag(c.supports_hit_conditional_breakpoints),
                    "logPoints": flag(c.supports_log_points),
                    "restart": flag(c.supports_restart_request),
                    "restartFrame": flag(c.supports_restart_frame),
                    "stepBack": flag(c.supports_step_back),
                    "setVariable": flag(c.supports_set_variable),
                    "dataBreakpoints": flag(c.supports_data_breakpoints),
                    "terminate": flag(c.supports_terminate_request),
                    "modules": flag(c.supports_modules_request),
                    "memory": flag(c.supports_read_memory_request),
                    "writeMemory": flag(c.supports_write_memory_request),
                    "disassemble": flag(c.supports_disassemble_request),
                    "instructionBreakpoints": flag(c.supports_instruction_breakpoints),
                    "loadedSources": flag(c.supports_loaded_sources_request),
                    "breakpointLocations": flag(c.supports_breakpoint_locations_request),
                    "setExpression": flag(c.supports_set_expression),
                    "terminateThreads": flag(c.supports_terminate_threads_request),
                    "completions": flag(c.supports_completions_request),
                    "exceptionInfo": flag(c.supports_exception_info_request),
                    "exceptionFilters": c
                        .exception_breakpoint_filters
                        .as_ref()
                        .map(|f| f.len())
                        .unwrap_or(0),
                })
            });
            json!({
                "id": public,
                "name": name,
                "language": language,
                "program": program,
                "state": state,
                "active": active == Some(id),
                "thread": thread.and_then(|t| t.to_string().parse::<i64>().ok()),
                "frame": frame,
                "filters": filters,
                "caps": caps,
            })
        })
        .collect();
    Value::Array(items).to_string()
}

/// 断点快照 → JSON（`list_breakpoints()` 的数据源，顺序稳定）。
pub fn dap_breakpoints_json(editor: &Editor) -> String {
    let items: Vec<Value> = editor
        .breakpoints
        .list(None)
        .into_iter()
        .map(|(path, bp)| {
            json!({
                "path": path.to_string_lossy(),
                "line": bp.line,
                "column": bp.column,
                "condition": bp.condition,
                "hit": bp.hit_condition,
                "log": bp.log_message,
                "verified": bp.verified,
                "message": bp.message,
                "id": bp.id,
                "enabled": bp.enabled,
            })
        })
        .collect();
    Value::Array(items).to_string()
}

/// 当前文档上下文：`(workspace, language)`。没有文档/焦点时 `None`（快照退化成空列表）。
/// 当前缓冲的文件路径（检测项目类型用）。
fn current_doc_file(editor: &Editor) -> Option<PathBuf> {
    let view = editor.views.try_get(editor.views.focus)?;
    editor
        .documents
        .get(&view.doc)
        .and_then(|d| d.path().map(ToOwned::to_owned))
}

fn doc_ctx(editor: &Editor) -> Option<(PathBuf, Option<String>)> {
    let view = editor.views.try_get(editor.views.focus)?;
    let doc = editor.documents.get(&view.doc)?;
    Some((
        doc.workspace_root().to_path_buf(),
        doc.language_name().map(str::to_string),
    ))
}

/// `dap_configs_json` 的缓存指纹：工作区 + 语言 + 两个配置文件的 mtime。
///
/// 为什么需要缓存：`refresh_dap_snapshots` 在 `pump_term_events` 里**每帧**跑，而配置快照要
/// 读 + 解析两个磁盘文件。每帧两次 `open`+`parse` 是纯白烧（且每次都要重新分配一堆 String）。
/// 用 mtime 做钥匙：内容没变就复用（两次 `stat` 是微秒级，且不分配）。
#[derive(PartialEq, Eq, Clone)]
struct ConfigsFingerprint {
    workspace: PathBuf,
    language: Option<String>,
    toml: Option<std::time::SystemTime>,
    json: Option<std::time::SystemTime>,
}

/// 会话级 DAP 配置快照缓存（挂在 `Editor` 扩展槽里）。
#[derive(Default)]
struct DapConfigsCache(Option<(ConfigsFingerprint, String)>);

fn file_mtime(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

/// 读三级启动配置（`launch.toml` → `launch.json` → `languages.toml` 模板）。
///
/// 返回 `(配置列表, 告警)`。告警**只在用户主动开 Picker / 起会话时**显示 —— 这个函数也会被
/// 每帧的快照刷新调用，每帧弹告警等于刷屏。
pub fn load_launch_configs(editor: &Editor) -> (Vec<dap_config::LaunchConfig>, Vec<String>) {
    load_launch_configs_inner(editor, false)
}

/// compounds 可以跨语言引用配置，因此查找子配置时不按当前文档语言过滤。
fn load_launch_configs_inner(
    editor: &Editor,
    all_languages: bool,
) -> (Vec<dap_config::LaunchConfig>, Vec<String>) {
    let Some((workspace, language)) = doc_ctx(editor) else {
        return (Vec::new(), Vec::new());
    };
    let language = if all_languages { None } else { language };
    let Some(view) = editor.views.try_get(editor.views.focus) else {
        return (Vec::new(), Vec::new());
    };
    let Some(doc) = editor.documents.get(&view.doc) else {
        return (Vec::new(), Vec::new());
    };
    let file = doc.path().map(ToOwned::to_owned);
    let templates: Vec<dap_config::LangTemplate> = doc
        .language_config()
        .and_then(|c| c.debugger.as_ref())
        .map(|d| {
            d.templates
                .iter()
                .map(|t| dap_config::LangTemplate {
                    name: t.name.clone(),
                    request: t.request.clone(),
                    args: to_value(&t.args).unwrap_or(Value::Null),
                })
                .collect()
        })
        .unwrap_or_default();
    // 检测项目类型：`${cargoBin}` / `${cargoProfile}` 靠它，`build` 缺省也靠它
    let detected = crate::dap_build::detect(file.as_deref(), &workspace, false);
    let ctx = dap_config::VarCtx {
        workspace: workspace.clone(),
        file: file.clone(),
        cwd: std::env::current_dir().unwrap_or_else(|_| workspace.clone()),
        cargo_bin: detected
            .program
            .as_ref()
            .filter(|_| detected.reason.starts_with("Cargo.toml"))
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned()),
        cargo_profile: "debug".to_string(),
        program: None,
    };
    dap_config::load(&workspace, language.as_deref(), &templates, &ctx)
}

/// 按 `type`（= adapter 名）找 `[language.debugger]`：先看当前文档，再全语言搜。
///
/// `launch.json` 的 `type` 是 adapter 名（`lldb-dap` / `codelldb`），与"当前文档的语言"未必
/// 一致（比如在 `main.rs` 里跑一条 `type: "codelldb"` 的配置）。
/// 找 `dapDebugServer.js`（js-debug 的 DAP 入口）的常见安装位置。
///
/// 为什么要这个:javascript 的 `[language.debugger]` 模板**不带 command**（adapter 不随
/// 编辑器分发），早先报「Command not provided」。这里按常见位置探测，探测到就等于
/// node 也零配置了；探测不到仍旧给"怎么配"的提示。
fn find_js_debug_server() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
    find_js_debug_server_in(&home)
}

/// 同上，但显式给 home（单测用，避免改进程级 HOME）。
fn find_js_debug_server_in(home: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut roots = vec![
        home.join(".vscode/extensions"),
        home.join(".vscode-server/extensions"),
        home.join(".vscode-insiders/extensions"),
    ];
    roots.push(home.join("vscode-js-debug")); // 手动 git clone 的常见位置
    for root in roots {
        // `vscode-js-debug` checkout：直接 src/dapDebugServer.js
        let direct = root.join("src/dapDebugServer.js");
        if direct.is_file() {
            return Some(direct);
        }
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut best: Option<(std::path::PathBuf, std::time::SystemTime)> = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("ms-vscode.js-debug") {
                continue;
            }
            let candidate = entry.path().join("src/dapDebugServer.js");
            if !candidate.is_file() {
                continue;
            }
            // 多版本并存时取"最近修改"的那个
            let mtime = candidate
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            if best.as_ref().map(|(_, t)| mtime > *t).unwrap_or(true) {
                best = Some((candidate, mtime));
            }
        }
        if let Some((path, _)) = best {
            return Some(path);
        }
    }
    None
}

/// 给"没配 command"的 adapter 填上探测到的启动命令（目前只有 js-debug-dap）。
fn fill_missing_command(
    mut cfg: helix_core::syntax::config::DebugAdapterConfig,
) -> helix_core::syntax::config::DebugAdapterConfig {
    if !cfg.command.is_empty() {
        return cfg;
    }
    if cfg.name == "js-debug-dap" {
        if let Some(server) = find_js_debug_server() {
            cfg.command = "node".to_string();
            cfg.args = vec![server.to_string_lossy().into_owned()];
        }
    }
    cfg
}

fn debugger_for(
    editor: &Editor,
    adapter: Option<&str>,
) -> Option<helix_core::syntax::config::DebugAdapterConfig> {
    let current = editor
        .documents
        .get(&editor.views.try_get(editor.views.focus)?.doc)
        .and_then(|d| d.language_config())
        .and_then(|c| c.debugger.clone());
    let Some(want) = adapter else {
        return current.map(fill_missing_command);
    };
    if current.as_ref().is_some_and(|c| c.name == want) {
        return current.map(fill_missing_command);
    }
    let loader = editor.syn_loader.load();
    let found = loader
        .language_configs()
        .filter_map(|cfg| cfg.debugger.clone())
        .find(|d| d.name == want);
    found.or(current).map(fill_missing_command)
}

/// 可用调试配置 → JSON（`configs()` 的数据源）。
///
/// P1 只有 `source: "lang"`（`languages.toml` 的 `[language.debugger]` 模板）；
/// `.helix/launch.toml` 与 `.vscode/launch.json` 是 P2。
pub fn dap_configs_json(editor: &Editor) -> String {
    // 每帧跑（刷新快照）⇒ 必须 panic-free、不弹告警、**不重复读盘**。
    let Some((workspace, language)) = doc_ctx(editor) else {
        return "[]".to_string();
    };
    let toml_path = workspace.join(".helix").join("launch.toml");
    let json_path = workspace.join(".vscode").join("launch.json");
    let key = ConfigsFingerprint {
        workspace: workspace.clone(),
        language: language.clone(),
        toml: file_mtime(&toml_path),
        json: file_mtime(&json_path),
    };
    if let Some(cached) = editor.with_extension::<DapConfigsCache, _>(|c| {
        c.0.as_ref()
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| v.clone())
    }) {
        return cached;
    }

    let (configs, _warnings) = load_launch_configs(editor);
    let adapter_name = editor
        .documents
        .get(
            &editor
                .views
                .try_get(editor.views.focus)
                .map(|v| v.doc)
                .unwrap_or_default(),
        )
        .and_then(|d| d.language_config())
        .and_then(|c| c.debugger.as_ref())
        .map(|d| d.name.clone());
    let items: Vec<Value> = configs
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "request": c.request,
                "language": c.language,
                "source": c.source.as_str(),
                "adapter": c.adapter.clone().or_else(|| adapter_name.clone()),
            })
        })
        .collect();
    let out = Value::Array(items).to_string();
    editor.with_extension::<DapConfigsCache, _>(|c| c.0 = Some((key, out.clone())));
    out
}

/// 刷新三份快照缓存（`pump_term_events` 每轮调一次；数据是几十条，成本可忽略）。
pub fn refresh_dap_snapshots(editor: &Editor, host: Option<&mut helix_js::host::JsHost>) {
    let sessions = dap_sessions_json(editor);
    let breakpoints = dap_breakpoints_json(editor);
    let configs = dap_configs_json(editor);
    let st = host
        .map(|h| h.state_rc().clone())
        .or_else(|| crate::session_host::get(editor));
    if let Some(st) = st {
        helix_js::dap::cache_snapshots(&st, &sessions, &breakpoints, &configs);
    }
}

fn thread_id_from(n: i64) -> Option<helix_dap::ThreadId> {
    serde_json::from_value(json!(n)).ok()
}

fn reply_run_in_terminal(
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
    let terminal = editor.config().terminal.clone();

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
                    at: None,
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

    if let Some(config) = terminal {
        let (reply, error) = match std::process::Command::new(&config.command)
            .args(&config.args)
            .args(&args)
            .spawn()
        {
            Ok(process) => (
                Ok(json!(dap::requests::RunInTerminalResponse {
                    process_id: Some(process.id()),
                    shell_process_id: None,
                })),
                None,
            ),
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

    // 切换 active 会话：纯本地状态变更（同步做、立刻刷新快照再兑现），不需要 adapter 往返
    if kind == "switch_session" {
        let public = params.get("id").and_then(|v| v.as_u64());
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
    if kind == "switch_frame" {
        let frame = params.get("frame").and_then(|v| v.as_u64());
        let outcome = match frame {
            None => DapOutcome::err("switch_frame: 需要 frame".to_string()),
            Some(fid) => match editor.debug_adapters.get_active_client_mut() {
                None => DapOutcome::err("switch_frame: 没有活动调试会话".to_string()),
                Some(client) => {
                    let idx = client.thread_id.and_then(|tid| {
                        client
                            .stack_frames
                            .get(&tid)
                            .and_then(|frames| frames.iter().position(|f| f.id as u64 == fid))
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
    // 有会话就顺带推给 adapter；没会话留给 `initialized` 事件全量重放
    // （`DapIntent::SyncBreakpoints` 已经这么处理了）。
    let local_only = matches!(
        kind.as_str(),
        "set_breakpoint" | "remove_breakpoint" | "clear_breakpoints"
    );
    let handle = match dap_client_handle(editor, &params) {
        Ok(handle) => Some(handle),
        Err(_) if local_only => None,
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

    let mut params = params;

    // 需要**先**改本地状态的（断点）：同步改完，把要推的载荷快照交给后台任务
    let mut breakpoint_push: Option<(PathBuf, Vec<dap::SourceBreakpoint>)> = None;
    match kind.as_str() {
        "set_breakpoint" => {
            let path = PathBuf::from(params["path"].as_str().unwrap_or_default());
            let row = params["row"].as_u64().unwrap_or(0) as usize;
            let mut bp = editor
                .breakpoints
                .get(&path, row)
                .cloned()
                .unwrap_or_else(|| Breakpoint::new(row));
            if let Some(opts) = params.get("opts") {
                bp.condition = opts
                    .get("condition")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                bp.hit_condition = opts.get("hit").and_then(|v| v.as_str()).map(String::from);
                bp.log_message = opts.get("log").and_then(|v| v.as_str()).map(String::from);
                // DAP 列号 1 起始；None/缺省 = 沿用原断点的列
                if let Some(column) = opts.get("column").and_then(|v| v.as_u64()) {
                    bp.column = Some(column as usize);
                }
                if let Some(enabled) = opts.get("enabled").and_then(|v| v.as_bool()) {
                    bp.enabled = enabled;
                    if !enabled {
                        bp.adapters.clear();
                        bp.refresh_view();
                    }
                }
            }
            editor.breakpoints.set(path.clone(), bp);
            breakpoint_push = Some((path.clone(), editor.breakpoints.source_breakpoints(&path)));
        }
        "remove_breakpoint" => {
            let path = PathBuf::from(params["path"].as_str().unwrap_or_default());
            let row = params["row"].as_u64().unwrap_or(0) as usize;
            editor.breakpoints.remove(&path, row);
            emit_breakpoints_changed(editor);
            breakpoint_push = Some((path.clone(), editor.breakpoints.source_breakpoints(&path)));
        }
        "clear_breakpoints" => {
            match params.get("path").and_then(|v| v.as_str()) {
                Some(path) => {
                    let path = PathBuf::from(path);
                    editor.breakpoints.clear(Some(&path));
                    breakpoint_push =
                        Some((path.clone(), editor.breakpoints.source_breakpoints(&path)));
                }
                None => {
                    let paths = editor.breakpoints.paths();
                    editor.breakpoints.clear(None);
                    // 全部清空：每个曾有的文件都推一次空列表，否则 adapter 侧还留着旧断点
                    for path in paths {
                        editor.dap_intents.push(DapIntent::SyncBreakpoints(path));
                    }
                    breakpoint_push = None;
                }
            }
        }
        _ => {}
    }

    // 线程缺省值：走"当前停止的线程"
    let need_thread = matches!(
        kind.as_str(),
        "continue" | "reverse_continue" | "pause" | "step_in" | "step_out" | "next"
    );
    if need_thread && params.get("thread").is_none() {
        if let Some(thread) = client_thread {
            params["thread"] = json!(thread.to_string().parse::<i64>().unwrap_or(0));
        }
    }

    let kind_for_job = kind.clone();
    let params_for_job = params.clone();
    let job = Box::pin(async move {
        let outcome = match kind_for_job.as_str() {
            // 断点：本地表已经改好；有会话才推，没会话就只兑现本地状态
            "set_breakpoint" | "remove_breakpoint" | "clear_breakpoints" => {
                match (handle, breakpoint_push) {
                    (Some(handle), Some((path, source_breakpoints))) => {
                        match handle.set_breakpoints(path, source_breakpoints).await {
                            Ok(_) => DapOutcome::unit(),
                            Err(e) => DapOutcome::err(format!("设置断点失败: {e}")),
                        }
                    }
                    _ => DapOutcome::unit(),
                }
            }
            kind => match handle {
                Some(handle) => match kind {
                    "restart" => match handle.call::<dap::requests::Restart>(restart_args).await {
                        Ok(_) => DapOutcome::unit(),
                        Err(e) => DapOutcome::err(format!("restart 失败: {e}")),
                    },
                    _ => run_dap_request(&handle, &kind_for_job, &params_for_job).await,
                },
                // 非断点类请求在上面已挡过“没会话”，这里只是防御
                None => DapOutcome::err("没有活动调试会话（先 :debug-start）".to_string()),
            },
        };
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, mut js| {
                // 副作用在**兑现之前**做：Promise 的 .then 里读快照必须已是新状态
                apply_dap_side_effects(editor, &kind_for_job, &outcome);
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
fn apply_dap_side_effects(editor: &mut Editor, kind: &str, outcome: &helix_js::dap::DapOutcome) {
    if matches!(outcome, helix_js::dap::DapOutcome::Err(_)) {
        return;
    }
    match kind {
        "continue" | "reverse_continue" | "step_in" | "step_out" | "next" => {
            if let Some(debugger) = editor.debug_adapters.get_active_client_mut() {
                debugger.resume_application();
            }
        }
        "terminate" => {
            if let Some(id) = editor.debug_adapters.active_id() {
                let public = editor.debug_adapters.public_id(id).unwrap_or(0);
                editor.debug_adapters.remove_client(id);
                editor.debug_adapters.unset_active_client();
                editor.emit_dap_event("dap-session", json!({ "id": public, "kind": "removed" }));
                editor.breakpoints.invalidate_session(public);
            } else {
                editor.breakpoints.invalidate_all();
            }
            editor.set_status("调试会话已结束");
        }
        _ => {}
    }
}

/// 把 `modules` / `loadedSources` 这类 raw 响应里的源码路径映射回本地。
///
/// 这两个请求走 `helix.dap.request` 逃生口，绕过了 `Client::stack_trace` /
/// `set_breakpoints` 的映射点；不补这一步，容器/远程路径在 Picker 里会打不开。
fn map_source_paths_in_response(handle: &helix_dap::DapHandle, command: &str, value: &mut Value) {
    let (key, fields): (&str, &[&str]) = match command {
        "modules" => ("modules", &["path", "symbolFilePath"]),
        "loadedSources" => ("sources", &["path"]),
        _ => return,
    };
    map_field_paths(value, key, fields, &|path| handle.to_local_path(path));
}

fn map_field_paths(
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
async fn run_dap_request(
    handle: &helix_dap::DapHandle,
    kind: &str,
    params: &Value,
) -> helix_js::dap::DapOutcome {
    use helix_js::dap::DapOutcome;
    let thread = || {
        params
            .get("thread")
            .and_then(|v| v.as_i64())
            .and_then(thread_id_from)
    };
    match kind {
        "terminate" => match handle
            .call::<dap::requests::Terminate>(Some(dap::requests::TerminateArguments {
                restart: None,
            }))
            .await
        {
            Ok(_) => DapOutcome::unit(),
            Err(e) => DapOutcome::err(format!("terminate 失败: {e}")),
        },
        "continue" => match thread() {
            Some(tid) => match handle
                .call::<dap::requests::Continue>(dap::requests::ContinueArguments {
                    thread_id: tid,
                })
                .await
            {
                Ok(_) => DapOutcome::unit(),
                Err(e) => DapOutcome::err(format!("continue 失败: {e}")),
            },
            None => DapOutcome::err("continue: 当前没有停止的线程（先 :debug-sessions 切换会话）"),
        },
        "pause" => match thread() {
            Some(tid) => match handle
                .call::<dap::requests::Pause>(dap::requests::PauseArguments { thread_id: tid })
                .await
            {
                Ok(_) => DapOutcome::unit(),
                Err(e) => DapOutcome::err(format!("pause 失败: {e}")),
            },
            None => DapOutcome::err("pause: 需要 thread"),
        },
        "step_in" | "step_out" | "next" => {
            let Some(tid) = thread() else {
                return DapOutcome::err(format!("{kind}: 当前没有停止的线程"));
            };
            let sent = match kind {
                "step_in" => {
                    handle
                        .call::<dap::requests::StepIn>(dap::requests::StepInArguments {
                            thread_id: tid,
                            target_id: None,
                            granularity: None,
                        })
                        .await
                }
                "step_out" => {
                    handle
                        .call::<dap::requests::StepOut>(dap::requests::StepOutArguments {
                            thread_id: tid,
                            granularity: None,
                        })
                        .await
                }
                _ => {
                    handle
                        .call::<dap::requests::Next>(dap::requests::NextArguments {
                            thread_id: tid,
                            granularity: None,
                        })
                        .await
                }
            };
            match sent {
                Ok(_) => DapOutcome::unit(),
                Err(e) => DapOutcome::err(format!("{kind} 失败: {e}")),
            }
        }
        "reverse_continue" => match thread() {
            Some(tid) => match handle.reverse_continue(tid).await {
                Ok(_) => DapOutcome::unit(),
                Err(e) => DapOutcome::err(format!("reverse_continue 失败: {e}")),
            },
            None => DapOutcome::err("reverse_continue: 当前没有停止的线程"),
        },
        "terminate_threads" => {
            let ids: Vec<helix_dap::ThreadId> = params
                .get("threads")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_i64())
                        .filter_map(thread_id_from)
                        .collect()
                })
                .unwrap_or_default();
            if ids.is_empty() {
                return DapOutcome::err("terminate_threads: 需要至少一个 thread id");
            }
            match handle.terminate_threads(ids).await {
                Ok(_) => DapOutcome::unit(),
                Err(e) => DapOutcome::err(format!("terminate_threads 失败: {e}")),
            }
        }
        "threads" => {
            match handle
                .request::<dap::requests::Threads>(Some(dap::requests::ThreadsArguments {}))
                .await
            {
                Ok(resp) => DapOutcome::json(
                    resp.threads
                        .into_iter()
                        .map(|t| json!({"id": t.id.to_string().parse::<i64>().unwrap_or(0), "name": t.name}))
                        .collect::<Vec<_>>(),
                ),
                Err(e) => DapOutcome::err(format!("threads 失败: {e}")),
            }
        }
        "stack_frames" => {
            let Some(tid) = thread() else {
                return DapOutcome::err("stack_frames: 需要 thread");
            };
            match handle.stack_trace(tid).await {
                Ok((frames, _)) => DapOutcome::json(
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
                        .collect::<Vec<_>>(),
                ),
                Err(e) => DapOutcome::err(format!("stack_frames 失败: {e}")),
            }
        }
        "scopes" => {
            let Some(frame) = params.get("frame").and_then(|v| v.as_u64()) else {
                return DapOutcome::err("scopes: 需要 frame");
            };
            match handle.scopes(frame as usize).await {
                Ok(scopes) => DapOutcome::json(
                    scopes
                        .into_iter()
                        .map(|s| {
                            json!({
                                "name": s.name,
                                "variablesReference": s.variables_reference,
                                "expensive": s.expensive,
                            })
                        })
                        .collect::<Vec<_>>(),
                ),
                Err(e) => DapOutcome::err(format!("scopes 失败: {e}")),
            }
        }
        "variables" => {
            let Some(reference) = params.get("reference").and_then(|v| v.as_u64()) else {
                return DapOutcome::err("variables: 需要 reference");
            };
            let start = params
                .get("start")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let count = params
                .get("count")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            match handle
                .variables_paged(reference as usize, start, count)
                .await
            {
                Ok(vars) => DapOutcome::json(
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
                        .collect::<Vec<_>>(),
                ),
                Err(e) => DapOutcome::err(format!("variables 失败: {e}")),
            }
        }
        "eval" => {
            let expr = params
                .get("expr")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let frame = params
                .get("frame")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let args = dap::requests::EvaluateArguments {
                expression: expr,
                frame_id: frame,
                context: None,
                format: None,
            };
            match handle.request::<dap::requests::Evaluate>(args).await {
                Ok(resp) => DapOutcome::json(json!({
                    "result": resp.result,
                    "type": resp.ty,
                    "variablesReference": resp.variables_reference,
                })),
                Err(e) => DapOutcome::err(format!("eval 失败: {e}")),
            }
        }
        "set_expression" => {
            let expr = params
                .get("expr")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let value = params
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let frame = params
                .get("frame")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            match handle.set_expression(expr, value, frame).await {
                Ok(resp) => DapOutcome::json(json!({
                    "value": resp.value,
                    "type": resp.ty,
                    "variablesReference": resp.variables_reference,
                })),
                Err(e) => DapOutcome::err(format!("set_expression 失败: {e}")),
            }
        }
        "disassemble" => {
            let memory_reference = params
                .get("memoryReference")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let count = params.get("count").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let offset = params
                .get("offset")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let instruction_offset = params.get("instructionOffset").and_then(|v| v.as_i64());
            match handle
                .disassemble(memory_reference, count, offset, instruction_offset)
                .await
            {
                Ok(instructions) => DapOutcome::json(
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
                        .collect::<Vec<_>>(),
                ),
                Err(e) => DapOutcome::err(format!("disassemble 失败: {e}")),
            }
        }
        "read_memory" => {
            let memory_reference = params
                .get("memoryReference")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let count = params.get("count").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let offset = params
                .get("offset")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            match handle.read_memory(memory_reference, count, offset).await {
                Ok(r) => DapOutcome::json(json!({
                    "address": r.address,
                    "data": r.data,
                    "unreadableBytes": r.unreadable_bytes,
                })),
                Err(e) => DapOutcome::err(format!("read_memory 失败: {e}")),
            }
        }
        "write_memory" => {
            let memory_reference = params
                .get("memoryReference")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let data = params
                .get("data")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let offset = params
                .get("offset")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let allow_partial = params.get("allowPartial").and_then(|v| v.as_bool());
            match handle
                .write_memory(memory_reference, data, offset, allow_partial)
                .await
            {
                Ok(r) => DapOutcome::json(json!({
                    "bytesWritten": r.bytes_written,
                    "offset": r.offset,
                })),
                Err(e) => DapOutcome::err(format!("write_memory 失败: {e}")),
            }
        }
        "data_breakpoint_info" => {
            let reference = params
                .get("reference")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let frame = params
                .get("frame")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            match handle.data_breakpoint_info(reference, name, frame).await {
                Ok(r) => DapOutcome::json(json!({
                    "dataId": r.data_id,
                    "description": r.description,
                    "accessTypes": r.access_types,
                    "canPersist": r.can_persist,
                })),
                Err(e) => DapOutcome::err(format!("data_breakpoint_info 失败: {e}")),
            }
        }
        "set_data_breakpoints" => {
            let list = match serde_json::from_value::<Vec<dap::requests::DataBreakpoint>>(
                params.get("breakpoints").cloned().unwrap_or_default(),
            ) {
                Ok(v) => v,
                Err(e) => return DapOutcome::err(format!("set_data_breakpoints: {e}")),
            };
            match handle.set_data_breakpoints(list).await {
                Ok(bps) => {
                    DapOutcome::json(serde_json::to_value(bps).unwrap_or(serde_json::Value::Null))
                }
                Err(e) => DapOutcome::err(format!("set_data_breakpoints 失败: {e}")),
            }
        }
        "set_function_breakpoints" => {
            let list = match serde_json::from_value::<Vec<dap::requests::FunctionBreakpoint>>(
                params.get("breakpoints").cloned().unwrap_or_default(),
            ) {
                Ok(v) => v,
                Err(e) => return DapOutcome::err(format!("set_function_breakpoints: {e}")),
            };
            match handle.set_function_breakpoints(list).await {
                Ok(bps) => {
                    DapOutcome::json(serde_json::to_value(bps).unwrap_or(serde_json::Value::Null))
                }
                Err(e) => DapOutcome::err(format!("set_function_breakpoints 失败: {e}")),
            }
        }
        "set_instruction_breakpoints" => {
            let list = match serde_json::from_value::<Vec<dap::requests::InstructionBreakpoint>>(
                params.get("breakpoints").cloned().unwrap_or_default(),
            ) {
                Ok(v) => v,
                Err(e) => return DapOutcome::err(format!("set_instruction_breakpoints: {e}")),
            };
            match handle.set_instruction_breakpoints(list).await {
                Ok(bps) => {
                    DapOutcome::json(serde_json::to_value(bps).unwrap_or(serde_json::Value::Null))
                }
                Err(e) => DapOutcome::err(format!("set_instruction_breakpoints 失败: {e}")),
            }
        }
        "modules" => {
            let start = params
                .get("start")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let count = params
                .get("count")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            match handle.modules(start, count).await {
                Ok(modules) => DapOutcome::json(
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
                        .collect::<Vec<_>>(),
                ),
                Err(e) => DapOutcome::err(format!("modules 失败: {e}")),
            }
        }
        "loaded_sources" => match handle.loaded_sources().await {
            Ok(sources) => DapOutcome::json(
                sources
                    .into_iter()
                    .map(|s| {
                        json!({
                            "name": s.name,
                            "path": s.path.map(|p| p.to_string_lossy().to_string()),
                            "sourceReference": s.source_reference,
                        })
                    })
                    .collect::<Vec<_>>(),
            ),
            Err(e) => DapOutcome::err(format!("loaded_sources 失败: {e}")),
        },
        "set_variable" => {
            let reference = params.get("reference").and_then(|v| v.as_u64());
            let name = params.get("name").and_then(|v| v.as_str());
            let value = params.get("value").and_then(|v| v.as_str());
            let (Some(reference), Some(name), Some(value)) = (reference, name, value) else {
                return DapOutcome::err("set_variable: 需要 reference/name/value".to_string());
            };
            match handle
                .set_variable(reference as usize, name.to_string(), value.to_string())
                .await
            {
                Ok(resp) => DapOutcome::json(json!({
                    "value": resp.value,
                    "type": resp.ty,
                    "variablesReference": resp.variables_reference,
                })),
                Err(e) => DapOutcome::err(format!("set_variable 失败: {e}")),
            }
        }
        "completions" => {
            let text = params
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let column = params.get("column").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let frame = params
                .get("frame")
                .and_then(|v| v.as_u64())
                .map(|v| v as usize);
            match handle.completions(text, column, frame).await {
                Ok(items) => DapOutcome::json(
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
                        .collect::<Vec<_>>(),
                ),
                Err(e) => DapOutcome::err(format!("completions 失败: {e}")),
            }
        }
        "exception_info" => {
            let Some(tid) = thread() else {
                return DapOutcome::err("exception_info: 需要 thread".to_string());
            };
            match handle.exception_info(tid).await {
                Ok(info) => DapOutcome::json(json!({
                    "exceptionId": info.exception_id,
                    "description": info.description,
                    "breakMode": info.break_mode,
                    "details": info.details,
                })),
                Err(e) => DapOutcome::err(format!("exception_info 失败: {e}")),
            }
        }
        "breakpoint_locations" => {
            let path = PathBuf::from(
                params
                    .get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default(),
            );
            let row = params.get("row").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let opts = params.get("opts");
            let opt = |key: &str| opts.and_then(|o| o.get(key)).and_then(|v| v.as_u64());
            match handle
                .breakpoint_locations(
                    path,
                    row.saturating_add(1),
                    opt("column").map(|v| v as usize),
                    opt("end_row").map(|v| v as usize + 1),
                    opt("end_column").map(|v| v as usize),
                )
                .await
            {
                Ok(locations) => DapOutcome::json(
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
                        .collect::<Vec<_>>(),
                ),
                Err(e) => DapOutcome::err(format!("breakpoint_locations 失败: {e}")),
            }
        }
        "set_exception_breakpoints" => {
            let filters: Vec<String> = params
                .get("filters")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            match handle
                .call::<dap::requests::SetExceptionBreakpoints>(
                    dap::requests::SetExceptionBreakpointsArguments { filters },
                )
                .await
            {
                Ok(_) => DapOutcome::unit(),
                Err(e) => DapOutcome::err(format!("set_exception_breakpoints 失败: {e}")),
            }
        }
        "request" => {
            let name = params
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let args = params.get("args").cloned();
            match handle.call_raw(name, args).await {
                Ok(mut v) => {
                    map_source_paths_in_response(handle, name, &mut v);
                    DapOutcome::json(v)
                }
                Err(e) => DapOutcome::err(format!("request({name}) 失败: {e}")),
            }
        }
        other => DapOutcome::err(format!("helix.dap.{other} 还没实现")),
    }
}

/// 在主线程回调中兑现 DAP 请求（供后台任务提前失败的路径使用；不跨线程携带 Rc）。
fn resolve_dap_outcome_callback(request_id: u64, outcome: helix_js::dap::DapOutcome) -> Callback {
    Callback::EditorCompositor(Box::new(move |editor, _compositor, _js| {
        if let Some(st) = crate::session_host::get(editor) {
            let _ = helix_js::dap::resolve(&st, request_id, outcome);
        }
    }))
}

/// `helix.dap.launch` / `attach`：与 `:debug-start` 同一条路（reserve → 后台 spawn → 回调插入）。
fn dispatch_dap_start(
    editor: &mut Editor,
    jobs: &mut Jobs,
    request_id: u64,
    kind: String,
    params: Value,
) {
    use helix_js::dap::DapOutcome;
    let session_host = crate::session_host::get(editor);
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

    let job = Box::pin(async move {
        let spawned =
            helix_dap::registry::Registry::spawn_raw(start_id, None, &config_for_job).await;
        let (mut client, receiver) = match spawned {
            Ok(v) => v,
            Err(e) => {
                return Ok(resolve_dap_outcome_callback(
                    request_id,
                    DapOutcome::err(format!("启动 adapter 失败: {e}")),
                ));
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
                return Ok(resolve_dap_outcome_callback(
                    request_id,
                    DapOutcome::err(format!("initialize 失败: {e}")),
                ));
            }
        };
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
                refresh_dap_snapshots(editor, js.as_deref_mut());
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

// ============================ `:` 命令（与键位同一实现） ============================
//
// 为什么要有：DAP 动作原先**只有键位**（`<space>G b` 之类），`:` 补全里一个都看不到 ——
// 用户的原话就是"完全找不到怎么进入"。这里把常用的几个接成 typed 命令，
// 实现一律走 `DapIntent`（与键位路径完全同一条代码）。

// ============================ 核心调试视图命令 ============================

fn open_path_at_line(editor: &mut Editor, path: &std::path::Path, line: usize) -> bool {
    if let Err(err) = editor.open(path, helix_view::editor::Action::Replace) {
        editor.set_error(format!("无法打开 {}: {err}", path.display()));
        return false;
    }
    let (view, doc) = current!(editor);
    let last = doc.text().len_lines().saturating_sub(1);
    let pos = doc.text().line_to_char(line.min(last));
    doc.set_selection(view.id, Selection::point(pos));
    true
}

fn active_debug_handle(
    editor: &Editor,
) -> Result<(helix_dap::DapHandle, Option<usize>, u64), String> {
    let client = editor
        .debug_adapters
        .get_active_client()
        .ok_or_else(|| "没有活动调试会话（先 :debug-start）".to_string())?;
    let public = editor
        .debug_adapters
        .active_id()
        .and_then(|id| editor.debug_adapters.public_id(id))
        .unwrap_or(0);
    Ok((
        client.handle(),
        client.current_stack_frame().map(|f| f.id),
        public,
    ))
}

fn refresh_variables_intent(editor: &mut Editor, focus: bool) -> bool {
    let Some(client) = editor.debug_adapters.get_active_client() else {
        editor.set_error("没有活动调试会话（先 :debug-start）");
        return false;
    };
    let Some(frame_id) = client.current_stack_frame().map(|f| f.id) else {
        editor.set_status("Cannot access variables while target is running.");
        return false;
    };
    editor
        .dap_intents
        .push(DapIntent::Variables { frame_id, focus });
    true
}

/// `:debug-output`
pub fn debug_output_open(editor: &mut Editor) {
    if debug_ui::refresh_output(editor, true).is_none() {
        editor.set_error("无法打开调试输出 buffer");
    }
}

/// `:debug-output-clear`
pub fn debug_output_clear(editor: &mut Editor) {
    editor.debug_output.clear();
    debug_ui::refresh_output(editor, false);
    editor.set_status("调试输出已清空");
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

/// `:debug-eval [expr]`：无参数时打开提示符（预填选区/光标词）。
pub fn eval_expression(cx: &mut crate::compositor::Context, expr: String) {
    if expr.trim().is_empty() {
        cx.editor.set_error("debug-eval: 需要一个表达式");
        return;
    }
    let (handle, frame_id, session) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let job = Box::pin(async move {
        let result = handle
            .request::<dap::requests::Evaluate>(dap::requests::EvaluateArguments {
                expression: expr.clone(),
                frame_id,
                context: None,
                format: None,
            })
            .await;
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, _js| match result {
                Ok(resp) => {
                    let ty = resp
                        .ty
                        .filter(|t| !t.is_empty())
                        .map(|t| format!(" :{t}"))
                        .unwrap_or_default();
                    let line = format!("{expr} = {}{ty}", resp.result);
                    editor.push_debug_output(session, "eval", &line);
                    debug_ui::refresh_output(editor, false);
                    editor.set_status(line);
                }
                Err(err) => editor.set_error(format!("debug-eval 失败: {err}")),
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}

pub fn eval_prompt(cx: &mut crate::compositor::Context) {
    let prefill = selected_expression(cx.editor).unwrap_or_default();
    let job = Box::pin(async move {
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, compositor: &mut Compositor, _js| {
                let mut prompt = Prompt::new(
                    "debug-eval:".into(),
                    None,
                    ui::completers::none,
                    move |cx, input: &str, event: PromptEvent| {
                        if event == PromptEvent::Validate {
                            eval_expression(cx, input.to_string());
                        }
                    },
                );
                if !prefill.is_empty() {
                    prompt.insert_str(&prefill, editor);
                }
                compositor.push(Box::new(prompt));
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}

fn selected_expression(editor: &mut Editor) -> Option<String> {
    let selected = {
        let (view, doc) = current!(editor);
        let sel = doc.selection(view.id).primary();
        doc.text().slice(sel.from()..sel.to()).to_string()
    };
    let trimmed = selected.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_string());
    }
    word_under_cursor(editor)
}

/// `:debug-add-watch [expr]`
pub fn add_watch(cx: &mut crate::compositor::Context, expr: Option<String>) {
    let expr = match expr {
        Some(expr) if !expr.trim().is_empty() => expr,
        _ => match selected_expression(cx.editor) {
            Some(e) => e,
            None => {
                cx.editor
                    .set_error("debug-add-watch: 需要表达式或光标下的词");
                return;
            }
        },
    };
    if !cx.editor.debug_watches.contains(&expr) {
        cx.editor.debug_watches.push(expr.clone());
    }
    let focus = cx.editor.debug_variables_doc.is_none();
    if !refresh_variables_intent(cx.editor, focus) {
        return;
    }
    cx.editor.set_status(format!("Watch: {expr}"));
}

/// `:debug-clear-watches`
pub fn clear_watches(cx: &mut crate::compositor::Context) {
    cx.editor.debug_watches.clear();
    if cx.editor.debug_variables_doc.is_some() {
        refresh_variables_intent(cx.editor, false);
    }
    cx.editor.set_status("Watches 已清空");
}

/// `:debug-copy-value`：复制当前变量行 / 选区的值。
pub fn copy_value(cx: &mut crate::compositor::Context) {
    let value = if let Some(node) = debug_ui::node_at_cursor(cx.editor) {
        node.value
    } else {
        let selected = {
            let (view, doc) = current_ref!(cx.editor);
            let sel = doc.selection(view.id).primary();
            doc.text().slice(sel.from()..sel.to()).to_string()
        };
        if selected.trim().is_empty() {
            cx.editor
                .set_error("debug-copy-value: 光标不在变量行且没有选区");
            return;
        }
        selected
    };
    let _ = cx.editor.registers.write('"', vec![value.clone()]);
    let _ = cx.editor.registers.write('+', vec![value.clone()]);
    cx.editor.set_status(format!("已复制: {value}"));
}

/// `:debug-set-value <value>`
pub fn set_value(cx: &mut crate::compositor::Context, value: String) {
    let Some(node) = debug_ui::node_at_cursor(cx.editor) else {
        cx.editor.set_error("debug-set-value: 光标不在变量/监视行");
        return;
    };
    let (handle, frame_id, _) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let job = Box::pin(async move {
        let result = match node.kind {
            VarKind::Watch => handle
                .set_expression(node.name.clone(), value.clone(), frame_id)
                .await
                .map(|r| r.value),
            VarKind::Variable => match (node.parent_ref, node.parent_name.clone()) {
                (Some(reference), Some(name)) => handle
                    .set_variable(reference, name, value.clone())
                    .await
                    .map(|r| r.value),
                _ => Err(helix_dap::Error::Other(anyhow::anyhow!(
                    "这个节点没有父引用，无法设值"
                ))),
            },
            VarKind::Scope => Err(helix_dap::Error::Other(anyhow::anyhow!("作用域不能设值"))),
        };
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, _js| match result {
                Ok(now) => {
                    let line = format!("{} = {now}", node.name);
                    let session = editor
                        .debug_adapters
                        .active_id()
                        .and_then(|id| editor.debug_adapters.public_id(id))
                        .unwrap_or(0);
                    editor.push_debug_output(session, "set", &line);
                    debug_ui::refresh_output(editor, false);
                    editor.set_status(format!("已设值: {line}"));
                    refresh_variables_intent(editor, false);
                }
                Err(err) => editor.set_error(format!("debug-set-value 失败: {err}")),
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}

/// `:debug-expand` / `:debug-collapse`
pub fn set_expanded(cx: &mut crate::compositor::Context, expand: bool) {
    let Some(node) = debug_ui::node_at_cursor(cx.editor) else {
        cx.editor.set_error("debug-expand: 光标不在变量行");
        return;
    };
    if !node.has_children {
        cx.editor.set_status("该变量没有子节点");
        return;
    }
    let mut ui = debug_ui::variables_ui(cx.editor);
    if expand {
        ui.expanded.insert(node.path.clone());
    } else {
        ui.expanded.remove(&node.path);
    }
    debug_ui::set_variables_ui(cx.editor, ui);
    refresh_variables_intent(cx.editor, false);
}

fn frame_instruction_pointer(editor: &Editor) -> Option<String> {
    editor
        .debug_adapters
        .get_active_client()
        .and_then(|c| c.current_stack_frame())
        .and_then(|f| f.instruction_pointer_reference.clone())
}

fn parse_count(args: &[String], idx: usize, default: usize) -> usize {
    args.get(idx)
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(default)
}

/// `:debug-disassemble [address]`
pub fn disassemble(cx: &mut crate::compositor::Context, args: &[String]) {
    let (handle, _frame_id, _) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let address = args
        .first()
        .cloned()
        .or_else(|| frame_instruction_pointer(cx.editor));
    let Some(address) = address else {
        cx.editor
            .set_error("debug-disassemble: 需要地址（当前帧没有 instructionPointerReference）");
        return;
    };
    let count = parse_count(args, 1, 32);
    let job = Box::pin(async move {
        let result = handle.disassemble(address.clone(), count, None, None).await;
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, _js| match result {
                Ok(instructions) => {
                    let mut text = format!("Disassembly @ {address}\n\n");
                    for ins in instructions {
                        let symbol = ins.symbol.unwrap_or_default();
                        let location = ins
                            .location
                            .and_then(|s| s.path)
                            .map(|p| format!(" {}", p.display()))
                            .unwrap_or_default();
                        text.push_str(&format!(
                            "{}  {}{}  {}\n",
                            ins.address, ins.instruction, location, symbol
                        ));
                    }
                    debug_ui::open_debug_view(
                        editor,
                        debug_ui::DISASSEMBLY_KEY,
                        debug_ui::DISASSEMBLY_TITLE,
                        &text,
                        true,
                    );
                }
                Err(err) => editor.set_error(format!("debug-disassemble 失败: {err}")),
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
}

fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => continue,
        } as u32;
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    out
}

/// `:debug-memory [address] [count]`
pub fn memory(cx: &mut crate::compositor::Context, args: &[String]) {
    let (handle, _frame_id, _) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let address = args
        .first()
        .cloned()
        .or_else(|| frame_instruction_pointer(cx.editor));
    let Some(address) = address else {
        cx.editor
            .set_error("debug-memory: 需要地址（当前帧没有 instructionPointerReference）");
        return;
    };
    let count = parse_count(args, 1, 64);
    let job = Box::pin(async move {
        let result = handle.read_memory(address.clone(), count, None).await;
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, _js| match result {
                Ok(resp) => {
                    let bytes = decode_base64(&resp.data);
                    let base = u64::from_str_radix(
                        resp.address
                            .trim_start_matches("0x")
                            .trim_start_matches("0X"),
                        16,
                    )
                    .ok();
                    let mut text = format!("Memory @ {}\n\n", resp.address);
                    for (chunk_idx, chunk) in bytes.chunks(16).enumerate() {
                        let addr = base.map(|b| b + (chunk_idx * 16) as u64);
                        let mut hex = String::new();
                        for (i, byte) in chunk.iter().enumerate() {
                            if i == 8 {
                                hex.push(' ');
                            }
                            hex.push_str(&format!("{byte:02x} "));
                        }
                        let ascii: String = chunk
                            .iter()
                            .map(|b| {
                                if (0x20..0x7f).contains(b) {
                                    *b as char
                                } else {
                                    '.'
                                }
                            })
                            .collect();
                        if let Some(addr) = addr {
                            text.push_str(&format!("{addr:016x}  {:<48}  {ascii}\n", hex));
                        } else {
                            text.push_str(&format!(
                                "{:<16}  {:<48}  {ascii}\n",
                                chunk_idx * 16,
                                hex
                            ));
                        }
                    }
                    if let Some(n) = resp.unreadable_bytes {
                        if n > 0 {
                            text.push_str(&format!("\nunreadable bytes: {n}\n"));
                        }
                    }
                    debug_ui::open_debug_view(
                        editor,
                        debug_ui::MEMORY_KEY,
                        debug_ui::MEMORY_TITLE,
                        &text,
                        true,
                    );
                }
                Err(err) => editor.set_error(format!("debug-memory 失败: {err}")),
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

/// `:debug-exception-info`：把当前线程的异常详情写成只读 buffer。
pub fn exception_info(cx: &mut crate::compositor::Context) {
    let (handle, _, _) = match active_debug_handle(cx.editor) {
        Ok(v) => v,
        Err(err) => {
            cx.editor.set_error(err);
            return;
        }
    };
    let Some(thread_id) = cx
        .editor
        .debug_adapters
        .get_active_client()
        .and_then(|c| c.thread_id)
    else {
        cx.editor
            .set_error("debug-exception-info: 当前没有停止线程");
        return;
    };
    let job = Box::pin(async move {
        let result = handle.exception_info(thread_id).await;
        let call: Callback = Callback::EditorCompositor(Box::new(
            move |editor: &mut Editor, _compositor: &mut Compositor, _js| match result {
                Ok(info) => {
                    let mut text = String::new();
                    text.push_str(&format!("Exception: {}\n", info.exception_id));
                    if let Some(desc) = info.description {
                        text.push_str(&format!("Description: {desc}\n"));
                    }
                    if let Some(mode) = info.break_mode {
                        text.push_str(&format!("Break mode: {mode}\n"));
                    }
                    if let Some(details) = info.details {
                        text.push_str(&format!(
                            "Details:\n{}\n",
                            serde_json::to_string_pretty(&details).unwrap_or_default()
                        ));
                    }
                    debug_ui::open_debug_view(
                        editor,
                        debug_ui::EXCEPTIONS_KEY,
                        debug_ui::EXCEPTIONS_TITLE,
                        &text,
                        true,
                    );
                }
                Err(err) => editor.set_error(format!("debug-exception-info 失败: {err}")),
            },
        ));
        Ok(call)
    });
    cx.jobs.callback(job);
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
    let set = cx.editor.breakpoints.toggle(path.clone(), line);
    push_breakpoints(cx.editor, path);
    cx.editor.set_status(if set {
        format!("Breakpoint set: {}", line + 1)
    } else {
        format!("Breakpoint cleared: {}", line + 1)
    });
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

/// `:debug-variables`（弹层列作用域/变量）
pub fn typed_variables(cx: &mut crate::compositor::Context) {
    let Some(debugger) = cx.editor.debug_adapters.get_active_client() else {
        cx.editor.set_error("没有活动调试会话（先 :debug-start）");
        return;
    };
    let (Some(thread_id), Some(frame)) = (debugger.thread_id, debugger.active_frame) else {
        cx.editor
            .set_status("Cannot access variables while target is running.");
        return;
    };
    let Some(frame_id) = debugger
        .stack_frames
        .get(&thread_id)
        .and_then(|frames| frames.get(frame))
        .map(|f| f.id)
    else {
        cx.editor
            .set_error(format!("Failed to get stack frame for thread {thread_id}"));
        return;
    };
    cx.editor.dap_intents.push(DapIntent::Variables {
        frame_id,
        focus: true,
    });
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

/// 把一个 stdout/stderr 逐行灌进流式通道（构建输出）。
async fn stream_lines<R>(
    reader: R,
    category: &'static str,
    queue: crate::dap_output::DapOutputQueue,
) where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncBufReadExt;
    let mut lines = tokio::io::BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        crate::dap_output::push(&queue, category, format!("[build] {line}"));
    }
}

#[cfg(test)]
mod compound_tests {
    use super::resolve_compound_children;
    use crate::dap_config::{LaunchConfig, Source};
    use serde_json::json;

    fn cfg(name: &str, source: Source) -> LaunchConfig {
        LaunchConfig {
            name: name.to_string(),
            request: "launch".to_string(),
            language: None,
            adapter: None,
            args: json!({}),
            build: None,
            source,
        }
    }

    #[test]
    fn resolves_named_children_and_reports_missing() {
        let configs = vec![
            cfg("server", Source::Toml),
            cfg("worker", Source::Json),
            cfg("all", Source::Compound),
        ];
        let names = vec!["server".into(), "worker".into(), "missing".into()];
        let (children, failures) = resolve_compound_children(&configs, &names);
        assert_eq!(
            children.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            vec!["server", "worker"]
        );
        assert_eq!(failures.len(), 1);
        assert!(failures[0].contains("missing"));
        assert!(children.iter().all(|c| c.source != Source::Compound));
    }
}

#[cfg(test)]
mod launch_console_tests {
    use super::{prepare_launch_args, prepare_launch_args_for_request};
    use helix_core::syntax::config::DebugAdapterConfig;
    use serde_json::json;

    fn adapter(name: &str, default_console: Option<&str>) -> DebugAdapterConfig {
        DebugAdapterConfig {
            name: name.to_string(),
            transport: "stdio".to_string(),
            command: "x".to_string(),
            args: Vec::new(),
            port_arg: None,
            default_console: default_console.map(str::to_string),
            templates: Vec::new(),
            quirks: Default::default(),
        }
    }

    #[test]
    fn lldb_integrated_gets_legacy_run_in_terminal() {
        let args = prepare_launch_args(&adapter("lldb-dap", None), json!({"program": "a"}));
        assert_eq!(args["console"], "integratedTerminal");
        assert_eq!(args["runInTerminal"], true);
    }

    #[test]
    fn explicit_internal_console_wins_for_lldb() {
        let args = prepare_launch_args(
            &adapter("lldb-dap", Some("integratedTerminal")),
            json!({"program": "a", "console": "internalConsole"}),
        );
        assert_eq!(args["console"], "internalConsole");
        assert!(args.get("runInTerminal").is_none());
    }

    #[test]
    fn attach_does_not_get_launch_terminal_defaults() {
        let args = prepare_launch_args_for_request(
            "attach",
            &adapter("lldb-dap", Some("integratedTerminal")),
            json!({"pid": 1}),
        );
        assert!(args.get("console").is_none());
        assert!(args.get("runInTerminal").is_none());
    }

    #[test]
    fn non_lldb_is_not_forced_into_terminal() {
        let args = prepare_launch_args(&adapter("debugpy", None), json!({"program": "a"}));
        assert!(args.get("console").is_none());
        assert!(args.get("runInTerminal").is_none());
    }
}

#[cfg(test)]
mod js_debug_probe_tests {
    use super::find_js_debug_server_in;

    /// 按 VS Code 扩展目录结构探测；多版本取最近修改。
    #[test]
    fn finds_dap_debug_server_in_vscode_extensions() {
        let root = std::env::temp_dir().join(format!("hx-jsdebug-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ext = root.join(".vscode/extensions/ms-vscode.js-debug-9.9.9/src");
        std::fs::create_dir_all(&ext).unwrap();
        let server = ext.join("dapDebugServer.js");
        std::fs::write(&server, "// fake").unwrap();

        let got = find_js_debug_server_in(&root).expect("应探测到 dapDebugServer.js");
        assert_eq!(got, server);

        // 没有扩展目录 ⇒ None（不 panic）
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(find_js_debug_server_in(&empty).is_none());

        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod build_tool_hint_tests {
    #[test]
    fn build_tool_hint_names_the_tool() {
        assert_eq!(
            super::build_tool("meson setup build && meson compile -C build"),
            "meson"
        );
        assert_eq!(super::build_tool("cargo build"), "cargo");
        let hint = super::toolchain_hint("meson compile -C build", "No such file or directory");
        assert!(hint.contains("meson"), "{hint}");
    }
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

#[cfg(all(test, unix))]
mod attach_process_tests {
    #[test]
    fn process_list_skips_self_and_sorts_by_name() {
        let list = super::list_processes().expect("ps 应可用");
        let me = std::process::id();
        assert!(
            !list.iter().any(|p| p.pid == me),
            "进程列表不应包含 hx 自身"
        );
        assert!(
            list.windows(2).all(|w| {
                let a = w[0].name.to_lowercase();
                let b = w[1].name.to_lowercase();
                a < b || (a == b && w[0].pid <= w[1].pid)
            }),
            "进程列表应按名字（同名按 PID）排序"
        );
    }

    #[test]
    fn parses_tasklist_csv_and_skips_system_and_self() {
        let text = concat!(
            "\"zeta.exe\",\"300\",\"Console\",\"1\",\"10,000 K\"\r\n",
            "\"Alpha.exe\",\"200\",\"Console\",\"1\",\"20,000 K\"\r\n",
            "\"System\",\"4\",\"Services\",\"0\",\"100 K\"\r\n",
            "\"hx.exe\",\"999\",\"Console\",\"1\",\"30,000 K\"\r\n",
            "\"broken line\r\n",
        );
        let list = super::parse_tasklist_csv(text, 999);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Alpha.exe");
        assert_eq!(list[0].pid, 200);
        assert_eq!(list[1].name, "zeta.exe");
        assert!(list.iter().all(|p| p.pid != 999), "应跳过自身");
        assert!(list.iter().all(|p| p.cmd.is_empty()), "tasklist 没有命令行");
    }
}

#[cfg(test)]
mod debug_view_tests {
    use super::*;

    #[test]
    fn renders_variables_tree_lines_and_node_map() {
        let mut ui = DebugVariablesUi {
            nodes: vec![
                VarNode {
                    name: "Locals".into(),
                    value: String::new(),
                    ty: String::new(),
                    variables_reference: 1,
                    parent_ref: None,
                    parent_name: None,
                    path: "scope:Locals".into(),
                    depth: 0,
                    kind: VarKind::Scope,
                    has_children: true,
                    expanded: true,
                },
                VarNode {
                    name: "a".into(),
                    value: "2".into(),
                    ty: "i32".into(),
                    variables_reference: 0,
                    parent_ref: Some(1),
                    parent_name: Some("a".into()),
                    path: "scope:Locals/a".into(),
                    depth: 1,
                    kind: VarKind::Variable,
                    has_children: false,
                    expanded: false,
                },
                VarNode {
                    name: "a + b".into(),
                    value: "5".into(),
                    ty: "i32".into(),
                    variables_reference: 0,
                    parent_ref: None,
                    parent_name: None,
                    path: "watch:a + b".into(),
                    depth: 0,
                    kind: VarKind::Watch,
                    has_children: false,
                    expanded: false,
                },
            ],
            line_nodes: Vec::new(),
            expanded: HashSet::new(),
            frame_id: Some(7),
        };
        let text = render_variables_ui(&mut ui);
        assert!(text.contains("Debug Variables (read-only)"), "{text}");
        assert!(text.contains("▾ Locals"), "{text}");
        assert!(text.contains("  a = 2 :i32"), "{text}");
        assert!(text.contains("⌚ a + b = 5 :i32"), "{text}");
        // 行映射与输出行一一对应；只有节点行有下标。
        assert_eq!(ui.line_nodes.len(), text.lines().count());
        assert!(ui.line_nodes[0].is_none());
        assert_eq!(ui.line_nodes[2], Some(0));
        assert_eq!(ui.line_nodes[3], Some(1));
        assert_eq!(ui.line_nodes[4], Some(2));
    }

    #[test]
    fn decodes_base64_for_memory_view() {
        assert_eq!(decode_base64("aGVsbG8="), b"hello");
        assert_eq!(decode_base64("AAEC"), vec![0, 1, 2]);
        assert_eq!(decode_base64(""), Vec::<u8>::new());
    }
}
