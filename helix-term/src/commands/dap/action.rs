//! `helix.dap.*` 请求的强类型内部动作。
//!
//! `DapAction::parse` 是唯一把成员名字符串解析成动作的边界；之后
//! `dispatch_dap_request`、`run_dap_request` 与 `apply_dap_side_effects`
//! 都按 [`DapAction`] 分支，不再重复匹配 `kind: String`。

use super::breakpoints::BreakpointOptions;
use helix_dap as dap;
use helix_dap::ThreadId;
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub(crate) enum DapAction {
    Continue {
        thread: Option<ThreadId>,
    },
    ReverseContinue {
        thread: Option<ThreadId>,
    },
    Pause {
        thread: Option<ThreadId>,
    },
    StepIn {
        thread: Option<ThreadId>,
    },
    StepOut {
        thread: Option<ThreadId>,
    },
    Next {
        thread: Option<ThreadId>,
    },
    Terminate,
    Restart,
    TerminateThreads {
        ids: Vec<ThreadId>,
    },
    Threads,
    StackFrames {
        thread: Option<ThreadId>,
    },
    Scopes {
        frame: usize,
    },
    Variables {
        reference: usize,
        start: Option<usize>,
        count: Option<usize>,
    },
    Eval {
        expr: String,
        frame: Option<usize>,
    },
    SetExpression {
        expr: String,
        value: String,
        frame: Option<usize>,
    },
    Disassemble {
        memory_reference: String,
        count: usize,
        offset: Option<usize>,
        instruction_offset: Option<i64>,
    },
    ReadMemory {
        memory_reference: String,
        count: usize,
        offset: Option<usize>,
    },
    WriteMemory {
        memory_reference: String,
        data: String,
        offset: Option<usize>,
        allow_partial: Option<bool>,
    },
    DataBreakpointInfo {
        reference: Option<usize>,
        name: String,
        frame: Option<usize>,
    },
    SetDataBreakpoints {
        breakpoints: Vec<dap::requests::DataBreakpoint>,
    },
    SetFunctionBreakpoints {
        breakpoints: Vec<dap::requests::FunctionBreakpoint>,
    },
    SetInstructionBreakpoints {
        breakpoints: Vec<dap::requests::InstructionBreakpoint>,
    },
    Modules {
        start: Option<usize>,
        count: Option<usize>,
    },
    LoadedSources,
    SetVariable {
        reference: usize,
        name: String,
        value: String,
    },
    Completions {
        text: String,
        column: usize,
        frame: Option<usize>,
    },
    ExceptionInfo {
        thread: Option<ThreadId>,
    },
    BreakpointLocations {
        path: PathBuf,
        row: usize,
        column: Option<usize>,
        end_row: Option<usize>,
        end_column: Option<usize>,
    },
    SetExceptionBreakpoints {
        filters: Vec<String>,
    },
    Request {
        name: String,
        args: Option<Value>,
    },
    SwitchSession {
        id: Option<u64>,
    },
    SwitchFrame {
        frame: Option<u64>,
    },
    SetBreakpoint {
        path: PathBuf,
        row: usize,
        opts: Option<BreakpointOptions>,
    },
    RemoveBreakpoint {
        path: PathBuf,
        row: usize,
    },
    ClearBreakpoints {
        path: Option<PathBuf>,
    },
}

impl DapAction {
    /// 唯一的 `kind: String` → 动作解析入口；保留原有字段默认值与校验错误。
    pub(crate) fn parse(kind: &str, params: &Value) -> Result<Self, String> {
        let action = match kind {
            "terminate" => DapAction::Terminate,
            "restart" => DapAction::Restart,
            "continue" => DapAction::Continue {
                thread: thread_param(params),
            },
            "reverse_continue" => DapAction::ReverseContinue {
                thread: thread_param(params),
            },
            "pause" => DapAction::Pause {
                thread: thread_param(params),
            },
            "step_in" => DapAction::StepIn {
                thread: thread_param(params),
            },
            "step_out" => DapAction::StepOut {
                thread: thread_param(params),
            },
            "next" => DapAction::Next {
                thread: thread_param(params),
            },
            "terminate_threads" => {
                let ids: Vec<ThreadId> = params
                    .get("threads")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_i64)
                            .filter_map(thread_id_from)
                            .collect()
                    })
                    .unwrap_or_default();
                if ids.is_empty() {
                    return Err("terminate_threads: 需要至少一个 thread id".to_string());
                }
                DapAction::TerminateThreads { ids }
            }
            "threads" => DapAction::Threads,
            "stack_frames" => DapAction::StackFrames {
                thread: thread_param(params),
            },
            "scopes" => {
                let Some(frame) = params.get("frame").and_then(Value::as_u64) else {
                    return Err("scopes: 需要 frame".to_string());
                };
                DapAction::Scopes {
                    frame: frame as usize,
                }
            }
            "variables" => {
                let Some(reference) = params.get("reference").and_then(Value::as_u64) else {
                    return Err("variables: 需要 reference".to_string());
                };
                DapAction::Variables {
                    reference: reference as usize,
                    start: params
                        .get("start")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize),
                    count: params
                        .get("count")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize),
                }
            }
            "eval" => DapAction::Eval {
                expr: string_param(params, "expr"),
                frame: usize_param(params, "frame"),
            },
            "set_expression" => DapAction::SetExpression {
                expr: string_param(params, "expr"),
                value: string_param(params, "value"),
                frame: usize_param(params, "frame"),
            },
            "disassemble" => DapAction::Disassemble {
                memory_reference: string_param(params, "memoryReference"),
                count: params.get("count").and_then(Value::as_u64).unwrap_or(1) as usize,
                offset: usize_param(params, "offset"),
                instruction_offset: params.get("instructionOffset").and_then(Value::as_i64),
            },
            "read_memory" => DapAction::ReadMemory {
                memory_reference: string_param(params, "memoryReference"),
                count: params.get("count").and_then(Value::as_u64).unwrap_or(1) as usize,
                offset: usize_param(params, "offset"),
            },
            "write_memory" => DapAction::WriteMemory {
                memory_reference: string_param(params, "memoryReference"),
                data: string_param(params, "data"),
                offset: usize_param(params, "offset"),
                allow_partial: params.get("allowPartial").and_then(Value::as_bool),
            },
            "data_breakpoint_info" => DapAction::DataBreakpointInfo {
                reference: usize_param(params, "reference"),
                name: string_param(params, "name"),
                frame: usize_param(params, "frame"),
            },
            "set_data_breakpoints" => DapAction::SetDataBreakpoints {
                breakpoints: parse_breakpoint_list(params, kind)?,
            },
            "set_function_breakpoints" => DapAction::SetFunctionBreakpoints {
                breakpoints: parse_breakpoint_list(params, kind)?,
            },
            "set_instruction_breakpoints" => DapAction::SetInstructionBreakpoints {
                breakpoints: parse_breakpoint_list(params, kind)?,
            },
            "modules" => DapAction::Modules {
                start: usize_param(params, "start"),
                count: usize_param(params, "count"),
            },
            "loaded_sources" => DapAction::LoadedSources,
            "set_variable" => {
                let reference = params.get("reference").and_then(Value::as_u64);
                let name = params.get("name").and_then(Value::as_str);
                let value = params.get("value").and_then(Value::as_str);
                let (Some(reference), Some(name), Some(value)) = (reference, name, value) else {
                    return Err("set_variable: 需要 reference/name/value".to_string());
                };
                DapAction::SetVariable {
                    reference: reference as usize,
                    name: name.to_string(),
                    value: value.to_string(),
                }
            }
            "completions" => DapAction::Completions {
                text: string_param(params, "text"),
                column: params.get("column").and_then(Value::as_u64).unwrap_or(1) as usize,
                frame: usize_param(params, "frame"),
            },
            "exception_info" => DapAction::ExceptionInfo {
                thread: thread_param(params),
            },
            "breakpoint_locations" => {
                let opts = params.get("opts");
                let opt = |key: &str| opts.and_then(|o| o.get(key)).and_then(Value::as_u64);
                DapAction::BreakpointLocations {
                    path: PathBuf::from(string_param(params, "path")),
                    row: params.get("row").and_then(Value::as_u64).unwrap_or(0) as usize,
                    column: opt("column").map(|v| v as usize),
                    end_row: opt("end_row").map(|v| v as usize),
                    end_column: opt("end_column").map(|v| v as usize),
                }
            }
            "set_exception_breakpoints" => DapAction::SetExceptionBreakpoints {
                filters: params
                    .get("filters")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            "request" => DapAction::Request {
                name: string_param(params, "name"),
                args: params.get("args").cloned(),
            },
            "switch_session" => DapAction::SwitchSession {
                id: params.get("id").and_then(Value::as_u64),
            },
            "switch_frame" => DapAction::SwitchFrame {
                frame: params.get("frame").and_then(Value::as_u64),
            },
            "set_breakpoint" => DapAction::SetBreakpoint {
                path: PathBuf::from(params["path"].as_str().unwrap_or_default()),
                row: params["row"].as_u64().unwrap_or(0) as usize,
                opts: BreakpointOptions::from_params(params),
            },
            "remove_breakpoint" => DapAction::RemoveBreakpoint {
                path: PathBuf::from(params["path"].as_str().unwrap_or_default()),
                row: params["row"].as_u64().unwrap_or(0) as usize,
            },
            "clear_breakpoints" => DapAction::ClearBreakpoints {
                path: params
                    .get("path")
                    .and_then(Value::as_str)
                    .map(PathBuf::from),
            },
            other => return Err(format!("helix.dap.{other} 还没实现")),
        };
        Ok(action)
    }

    /// 线程类动作省略 `thread` 时沿用当前停止的线程（由 dispatch 提供默认值）。
    pub(crate) fn fill_default_thread(&mut self, default: Option<ThreadId>) {
        let Some(default) = default else {
            return;
        };
        let thread = match self {
            DapAction::Continue { thread }
            | DapAction::ReverseContinue { thread }
            | DapAction::Pause { thread }
            | DapAction::StepIn { thread }
            | DapAction::StepOut { thread }
            | DapAction::Next { thread } => thread,
            _ => return,
        };
        if thread.is_none() {
            *thread = Some(default);
        }
    }
}

fn thread_id_from(n: i64) -> Option<ThreadId> {
    serde_json::from_value(serde_json::json!(n)).ok()
}

fn thread_param(params: &Value) -> Option<ThreadId> {
    params
        .get("thread")
        .and_then(Value::as_i64)
        .and_then(thread_id_from)
}

fn string_param(params: &Value, key: &str) -> String {
    params
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn usize_param(params: &Value, key: &str) -> Option<usize> {
    params.get(key).and_then(Value::as_u64).map(|n| n as usize)
}

fn parse_breakpoint_list<T: serde::de::DeserializeOwned>(
    params: &Value,
    kind: &str,
) -> Result<Vec<T>, String> {
    serde_json::from_value(params.get("breakpoints").cloned().unwrap_or_default())
        .map_err(|e| format!("{kind}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_js::api::{Target, API};
    use serde_json::json;

    const NON_ACTION_APIS: &[&str] = &[
        "sessions",
        "configs",
        "list_breakpoints",
        "launch",
        "attach",
        "reply_run_in_terminal",
    ];

    fn sample_params(name: &str) -> Value {
        match name {
            "terminate" | "restart" | "continue" | "pause" | "step_in" | "step_out" | "next"
            | "threads" | "stack_frames" | "loaded_sources" | "reverse_continue"
            | "switch_session" | "switch_frame" | "clear_breakpoints" | "set_breakpoint"
            | "remove_breakpoint" | "modules" | "completions" => json!({}),
            "scopes" => json!({ "frame": 1 }),
            "variables" => json!({ "reference": 1 }),
            "eval" => json!({ "expr": "x" }),
            "set_expression" => json!({ "expr": "x", "value": "1" }),
            "disassemble" | "read_memory" => {
                json!({ "memoryReference": "0x0", "count": 1 })
            }
            "write_memory" => json!({ "memoryReference": "0x0", "data": "AA==" }),
            "data_breakpoint_info" => json!({ "name": "x" }),
            "set_data_breakpoints" => json!({ "breakpoints": [{ "dataId": "d" }] }),
            "set_function_breakpoints" => json!({ "breakpoints": [{ "name": "f" }] }),
            "set_instruction_breakpoints" => {
                json!({ "breakpoints": [{ "instructionReference": "0x1" }] })
            }
            "set_variable" => json!({ "reference": 1, "name": "x", "value": "1" }),
            "exception_info" => json!({ "thread": 1 }),
            "breakpoint_locations" => json!({ "path": "/tmp/a.rs", "row": 1 }),
            "set_exception_breakpoints" => json!({ "filters": [] }),
            "request" => json!({ "name": "custom" }),
            "terminate_threads" => json!({ "threads": [1] }),
            other => panic!("missing sample params for helix.dap.{other}"),
        }
    }

    #[test]
    fn parse_covers_every_exported_ordinary_action() {
        let ordinary: Vec<&str> = API
            .iter()
            .filter_map(|entry| match entry.target {
                Target::Ns("dap") if !NON_ACTION_APIS.contains(&entry.name) => Some(entry.name),
                _ => None,
            })
            .collect();
        assert!(
            ordinary.contains(&"request"),
            "逃生口 request 必须纳入动作表"
        );
        for name in ordinary {
            let params = sample_params(name);
            DapAction::parse(name, &params)
                .unwrap_or_else(|err| panic!("helix.dap.{name} 应可解析: {err}"));
        }
    }

    #[test]
    fn parse_rejects_unknown_kind() {
        let err = DapAction::parse("nope", &json!({})).unwrap_err();
        assert_eq!(err, "helix.dap.nope 还没实现");
    }

    #[test]
    fn parse_preserves_defaults_and_validation_errors() {
        match DapAction::parse("disassemble", &json!({})).unwrap() {
            DapAction::Disassemble {
                memory_reference,
                count,
                offset,
                instruction_offset,
            } => {
                assert_eq!(memory_reference, "");
                assert_eq!(count, 1);
                assert_eq!(offset, None);
                assert_eq!(instruction_offset, None);
            }
            other => panic!("unexpected action: {other:?}"),
        }
        match DapAction::parse("continue", &json!({})).unwrap() {
            DapAction::Continue { thread } => assert!(thread.is_none()),
            other => panic!("unexpected action: {other:?}"),
        }
        assert_eq!(
            DapAction::parse("scopes", &json!({})).unwrap_err(),
            "scopes: 需要 frame"
        );
        assert_eq!(
            DapAction::parse("variables", &json!({})).unwrap_err(),
            "variables: 需要 reference"
        );
        assert_eq!(
            DapAction::parse("set_variable", &json!({})).unwrap_err(),
            "set_variable: 需要 reference/name/value"
        );
        assert_eq!(
            DapAction::parse("terminate_threads", &json!({ "threads": [] })).unwrap_err(),
            "terminate_threads: 需要至少一个 thread id"
        );
    }

    #[test]
    fn parse_request_escape_hatch_keeps_command_and_args() {
        let action = DapAction::parse(
            "request",
            &json!({ "name": "customRequest", "args": { "x": 1 } }),
        )
        .unwrap();
        match action {
            DapAction::Request { name, args } => {
                assert_eq!(name, "customRequest");
                assert_eq!(args, Some(json!({ "x": 1 })));
            }
            other => panic!("unexpected action: {other:?}"),
        }
    }
}
