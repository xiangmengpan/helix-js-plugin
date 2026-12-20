use super::sessions::{
    doc_ctx, file_mtime, load_launch_configs, ConfigsFingerprint, DapConfigsCache,
};
use helix_view::Editor;
use serde::Serialize;

// 字段声明顺序与原手拼 JSON（serde_json 默认按 key 排序）序列化后的顺序一致，
// 保证快照字符串逐字节稳定；字段名和 null 行为与旧手拼 JSON 完全一致。

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SessionSnapshot {
    pub active: bool,
    pub caps: Option<CapabilitySnapshot>,
    pub filters: Vec<FilterSnapshot>,
    pub frame: Option<FrameSnapshot>,
    pub id: u64,
    pub language: Option<String>,
    pub name: String,
    pub program: Option<String>,
    pub state: &'static str,
    pub thread: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct FrameSnapshot {
    pub column: usize,
    pub id: usize,
    pub line: usize,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FilterSnapshot {
    pub condition_description: Option<String>,
    pub default: bool,
    pub filter: String,
    pub label: String,
    pub supports_condition: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CapabilitySnapshot {
    pub breakpoint_locations: bool,
    pub completions: bool,
    pub conditional: bool,
    pub data_breakpoints: bool,
    pub disassemble: bool,
    pub exception_filters: usize,
    pub exception_info: bool,
    pub hit_conditional: bool,
    pub instruction_breakpoints: bool,
    pub loaded_sources: bool,
    pub log_points: bool,
    pub memory: bool,
    pub modules: bool,
    pub restart: bool,
    pub restart_frame: bool,
    pub set_expression: bool,
    pub set_variable: bool,
    pub step_back: bool,
    pub terminate: bool,
    pub terminate_threads: bool,
    pub write_memory: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct BreakpointSnapshot {
    pub column: Option<usize>,
    pub condition: Option<String>,
    pub enabled: bool,
    pub hit: Option<String>,
    pub id: Option<usize>,
    pub line: usize,
    pub log: Option<String>,
    pub message: Option<String>,
    pub path: String,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ConfigSnapshot {
    pub adapter: Option<String>,
    pub language: Option<String>,
    pub name: String,
    pub request: String,
    pub source: &'static str,
}

fn snapshot_json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "[]".to_string())
}

/// 会话快照 → JSON（`sessions()` 的数据源）。
pub fn dap_sessions_json(editor: &Editor) -> String {
    let registry = &editor.debug_adapters;
    let active = registry.active_id();
    let items: Vec<SessionSnapshot> = registry
        .session_list()
        .into_iter()
        .map(|(public, id)| {
            let client = registry.get_client(id);
            let name = client
                .and_then(|c| c.config.as_ref().map(|cfg| cfg.name.clone()))
                .unwrap_or_else(|| "adapter".to_string());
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
                // DAP 的 frame.line 是 1 起始 ⇒ 对外统一 0 起始
                Some(FrameSnapshot {
                    column: f.column.saturating_sub(1),
                    id: f.id,
                    line: f.line.saturating_sub(1),
                    name: f.name.clone(),
                })
            });
            // 异常断点过滤器来自 adapter 的 capabilities（每个会话一份，UI 据此渲染勾选表）
            let filters: Vec<FilterSnapshot> = client
                .and_then(|c| c.caps.as_ref())
                .and_then(|caps| caps.exception_breakpoint_filters.as_ref())
                .map(|list| {
                    list.iter()
                        .map(|f| FilterSnapshot {
                            condition_description: f.condition_description.clone(),
                            default: f.default.unwrap_or(false),
                            filter: f.filter.clone(),
                            label: f.label.clone(),
                            supports_condition: f.supports_condition.unwrap_or(false),
                        })
                        .collect()
                })
                .unwrap_or_default();
            // 能力矩阵（`?` 帮助/文档里显示"这个 adapter 到底会什么"，别让人按了才知道）
            let caps = client.and_then(|c| c.caps.as_ref()).map(|c| {
                let flag = |v: Option<bool>| v.unwrap_or(false);
                CapabilitySnapshot {
                    breakpoint_locations: flag(c.supports_breakpoint_locations_request),
                    completions: flag(c.supports_completions_request),
                    conditional: flag(c.supports_conditional_breakpoints),
                    data_breakpoints: flag(c.supports_data_breakpoints),
                    disassemble: flag(c.supports_disassemble_request),
                    exception_filters: c
                        .exception_breakpoint_filters
                        .as_ref()
                        .map(|f| f.len())
                        .unwrap_or(0),
                    exception_info: flag(c.supports_exception_info_request),
                    hit_conditional: flag(c.supports_hit_conditional_breakpoints),
                    instruction_breakpoints: flag(c.supports_instruction_breakpoints),
                    loaded_sources: flag(c.supports_loaded_sources_request),
                    log_points: flag(c.supports_log_points),
                    memory: flag(c.supports_read_memory_request),
                    modules: flag(c.supports_modules_request),
                    restart: flag(c.supports_restart_request),
                    restart_frame: flag(c.supports_restart_frame),
                    set_expression: flag(c.supports_set_expression),
                    set_variable: flag(c.supports_set_variable),
                    step_back: flag(c.supports_step_back),
                    terminate: flag(c.supports_terminate_request),
                    terminate_threads: flag(c.supports_terminate_threads_request),
                    write_memory: flag(c.supports_write_memory_request),
                }
            });
            SessionSnapshot {
                active: active == Some(id),
                caps,
                filters,
                frame,
                id: public,
                language,
                name,
                program,
                state,
                thread: thread.and_then(|t| t.to_string().parse::<i64>().ok()),
            }
        })
        .collect();
    snapshot_json(&items)
}
/// 断点快照 → JSON（`list_breakpoints()` 的数据源，顺序稳定）。
pub fn dap_breakpoints_json(editor: &Editor) -> String {
    let items: Vec<BreakpointSnapshot> = editor
        .breakpoints
        .list(None)
        .into_iter()
        .map(|(path, bp)| BreakpointSnapshot {
            column: bp.column,
            condition: bp.condition,
            enabled: bp.enabled,
            hit: bp.hit_condition,
            id: bp.id,
            line: bp.line,
            log: bp.log_message,
            message: bp.message,
            path: path.to_string_lossy().into_owned(),
            verified: bp.verified,
        })
        .collect();
    snapshot_json(&items)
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
    let items: Vec<ConfigSnapshot> = configs
        .iter()
        .map(|c| ConfigSnapshot {
            adapter: c.adapter.clone().or_else(|| adapter_name.clone()),
            language: c.language.clone(),
            name: c.name.clone(),
            request: c.request.clone(),
            source: c.source.as_str(),
        })
        .collect();
    let out = snapshot_json(&items);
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_str, to_string, to_value, Value};

    /// 用旧手拼 JSON 的 `Value` 作为期望值：同时锁字段名、类型、null 与 key 顺序。
    fn assert_matches_legacy_json(value: &impl Serialize, expected_json: &str) {
        let expected: Value = from_str(expected_json).expect("期望 JSON 必须合法");
        assert_eq!(to_value(value).unwrap(), expected);
        assert_eq!(
            to_string(value).unwrap(),
            expected.to_string(),
            "序列化后的 key 顺序必须与旧 Value::to_string 一致"
        );
    }

    #[test]
    fn session_snapshot_matches_legacy_json_shape() {
        let full = SessionSnapshot {
            active: true,
            caps: Some(CapabilitySnapshot {
                breakpoint_locations: true,
                completions: true,
                conditional: true,
                data_breakpoints: true,
                disassemble: true,
                exception_filters: 2,
                exception_info: true,
                hit_conditional: true,
                instruction_breakpoints: true,
                loaded_sources: true,
                log_points: true,
                memory: true,
                modules: true,
                restart: true,
                restart_frame: true,
                set_expression: true,
                set_variable: true,
                step_back: true,
                terminate: true,
                terminate_threads: true,
                write_memory: true,
            }),
            filters: vec![FilterSnapshot {
                condition_description: Some("hit count".into()),
                default: true,
                filter: "all".into(),
                label: "All Exceptions".into(),
                supports_condition: true,
            }],
            frame: Some(FrameSnapshot {
                column: 4,
                id: 100,
                line: 2,
                name: "main".into(),
            }),
            id: 7,
            language: Some("rust".into()),
            name: "lldb-dap".into(),
            program: Some("hello".into()),
            state: "stopped",
            thread: Some(1),
        };
        assert_matches_legacy_json(
            &full,
            r#"{"active":true,"caps":{"breakpointLocations":true,"completions":true,"conditional":true,"dataBreakpoints":true,"disassemble":true,"exceptionFilters":2,"exceptionInfo":true,"hitConditional":true,"instructionBreakpoints":true,"loadedSources":true,"logPoints":true,"memory":true,"modules":true,"restart":true,"restartFrame":true,"setExpression":true,"setVariable":true,"stepBack":true,"terminate":true,"terminateThreads":true,"writeMemory":true},"filters":[{"conditionDescription":"hit count","default":true,"filter":"all","label":"All Exceptions","supportsCondition":true}],"frame":{"column":4,"id":100,"line":2,"name":"main"},"id":7,"language":"rust","name":"lldb-dap","program":"hello","state":"stopped","thread":1}"#,
        );

        let minimal = SessionSnapshot {
            active: false,
            caps: None,
            filters: Vec::new(),
            frame: None,
            id: 1,
            language: None,
            name: "adapter".into(),
            program: None,
            state: "starting",
            thread: None,
        };
        assert_matches_legacy_json(
            &[minimal],
            r#"[{"active":false,"caps":null,"filters":[],"frame":null,"id":1,"language":null,"name":"adapter","program":null,"state":"starting","thread":null}]"#,
        );
    }

    #[test]
    fn breakpoint_snapshot_matches_legacy_json_shape() {
        let full = BreakpointSnapshot {
            column: Some(4),
            condition: Some("x > 0".into()),
            enabled: true,
            hit: Some("3".into()),
            id: Some(12),
            line: 5,
            log: Some("x={x}".into()),
            message: Some("verified".into()),
            path: "/tmp/a.rs".into(),
            verified: true,
        };
        let minimal = BreakpointSnapshot {
            column: None,
            condition: None,
            enabled: false,
            hit: None,
            id: None,
            line: 1,
            log: None,
            message: None,
            path: "/tmp/b.rs".into(),
            verified: false,
        };
        assert_matches_legacy_json(
            &vec![full, minimal],
            r#"[{"column":4,"condition":"x > 0","enabled":true,"hit":"3","id":12,"line":5,"log":"x={x}","message":"verified","path":"/tmp/a.rs","verified":true},{"column":null,"condition":null,"enabled":false,"hit":null,"id":null,"line":1,"log":null,"message":null,"path":"/tmp/b.rs","verified":false}]"#,
        );
    }

    #[test]
    fn config_snapshot_matches_legacy_json_shape() {
        let full = ConfigSnapshot {
            adapter: Some("lldb-dap".into()),
            language: Some("rust".into()),
            name: "run".into(),
            request: "launch".into(),
            source: "toml",
        };
        let minimal = ConfigSnapshot {
            adapter: None,
            language: None,
            name: "binary".into(),
            request: "attach".into(),
            source: "lang",
        };
        assert_matches_legacy_json(
            &vec![full, minimal],
            r#"[{"adapter":"lldb-dap","language":"rust","name":"run","request":"launch","source":"toml"},{"adapter":null,"language":null,"name":"binary","request":"attach","source":"lang"}]"#,
        );
    }
}
