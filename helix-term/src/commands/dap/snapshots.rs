use super::sessions::{
    doc_ctx, file_mtime, load_launch_configs, ConfigsFingerprint, DapConfigsCache,
};
use helix_view::Editor;
use serde_json::{json, Value};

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
