//! `helix-protocol`: typed plugin-host RPC surface.
//!
//! The protocol is newline-delimited JSON. Host→plugin calls cover the plugin
//! lifecycle (`init`, `activate`, `command`, `event`, `deactivate`). Plugin→host
//! calls cover capability requests and host services. Capabilities are checked by
//! the host; plugins never receive direct host Rust access.

use std::fmt;

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod schema;
pub mod ui;
pub use schema::{schema_document, typescript_declarations};
pub use ui::{
    diff_frame, diff_ui, UiInputEvent, UiKeyOutcome, UiNode, UiNodeKind, UiPatch, UiPatchBatch,
};

/// Current wire protocol version. Bumped on breaking changes.
pub const PROTOCOL_VERSION: u16 = 1;

/// Maximum accepted single JSON frame (bytes, excluding the trailing newline).
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;

pub type RequestId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum RuntimeKind {
    #[serde(rename = "inprocess")]
    InProcess,
    #[serde(rename = "process")]
    Process,
}

/// Resolve effective runtime policy (Phase 5E).
///
/// Built-in plugins keep the zero-overhead in-process default; third-party
/// plugins default to isolated process runtime unless they explicitly opt into
/// `inprocess`.
pub fn effective_runtime(declared: Option<RuntimeKind>, builtin: bool) -> RuntimeKind {
    declared.unwrap_or(if builtin {
        RuntimeKind::InProcess
    } else {
        RuntimeKind::Process
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct PermissionSet {
    pub process: bool,
    pub fs_read: bool,
    pub fs_write: bool,
    pub editor: bool,
}

impl PermissionSet {
    pub fn allows(&self, capability: Capability) -> bool {
        match capability {
            Capability::Process => self.process,
            Capability::FsRead => self.fs_read,
            Capability::FsWrite => self.fs_write,
            Capability::Editor => self.editor,
            // UI/config/state are host policy surfaces rather than manifest permissions.
            Capability::Ui | Capability::Config | Capability::State => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Process,
    FsRead,
    FsWrite,
    Editor,
    Ui,
    Config,
    State,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginDescriptor {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub main: Option<String>,
    #[serde(default)]
    pub runtime: Option<RuntimeKind>,
    #[serde(default)]
    pub permissions: PermissionSet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActivationReason {
    Startup,
    Command { name: String },
    Event { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotKind {
    Buffers,
    Windows,
    Panes,
    Layout,
    Config,
    Diagnostics,
}

/// Host→plugin call. Serialized with an internal `method` tag.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum HostCall {
    Init {
        protocol_version: u16,
        plugin: PluginDescriptor,
        config: Value,
    },
    Activate {
        reason: ActivationReason,
    },
    Command {
        name: String,
        args: Vec<String>,
        context: Value,
    },
    Event {
        name: String,
        payload: Value,
    },
    UiInput {
        event: UiInputEvent,
    },
    UiPaste {
        surface_id: u64,
        target: String,
        text: String,
    },
    Statusline {
        context: Value,
    },
    RenderSurface {
        surface_id: u64,
        width: u16,
        height: u16,
        #[serde(default)]
        focus: Option<String>,
    },
    Deactivate {
        #[serde(default = "default_deactivate_timeout_ms")]
        timeout_ms: u64,
    },
}

fn default_deactivate_timeout_ms() -> u64 {
    2_000
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HostRequest {
    pub id: RequestId,
    #[serde(flatten)]
    pub call: HostCall,
}

impl HostRequest {
    pub fn new(id: RequestId, call: HostCall) -> Self {
        Self { id, call }
    }
}

/// Plugin→host call. Capability checks happen on the host before execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "method")]
pub enum PluginCall {
    #[serde(rename = "cap.request")]
    CapRequest {
        capability: Capability,
        #[serde(default)]
        reason: String,
    },
    #[serde(rename = "fs.read")]
    FsRead { path: String },
    #[serde(rename = "fs.write")]
    FsWrite { path: String, content: String },
    #[serde(rename = "process.run")]
    ProcessRun {
        argv: Vec<String>,
        #[serde(default)]
        cwd: Option<String>,
    },
    #[serde(rename = "ui.popup")]
    UiPopup { request: Value },
    #[serde(rename = "ui.panel")]
    UiPanel { request: Value },
    #[serde(rename = "ui.statusline")]
    UiStatusline { content: Value },
    #[serde(rename = "keymap.bind")]
    KeymapBind {
        mode: String,
        key: String,
        command: String,
    },
    #[serde(rename = "config.get")]
    ConfigGet {
        #[serde(default)]
        path: Option<String>,
    },
    #[serde(rename = "state.snapshot")]
    StateSnapshot { kind: SnapshotKind },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginRequest {
    pub id: RequestId,
    #[serde(flatten)]
    pub call: PluginCall,
}

impl PluginRequest {
    pub fn new(id: RequestId, call: PluginCall) -> Self {
        Self { id, call }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidParams,
    CapabilityDenied,
    Timeout,
    ScriptError,
    NotRunning,
    Unsupported,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RpcError {
    pub code: ErrorCode,
    pub message: String,
}

impl RpcError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Response {
    pub id: RequestId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl Response {
    pub fn ok(id: RequestId, result: Value) -> Self {
        Self {
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn empty(id: RequestId) -> Self {
        Self {
            id,
            result: None,
            error: None,
        }
    }

    pub fn err(id: RequestId, error: RpcError) -> Self {
        Self {
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// Any frame decoded from the wire: request/response direction is determined by context.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Frame {
    Response(Response),
    HostRequest(HostRequest),
    PluginRequest(PluginRequest),
}

#[derive(Debug)]
pub enum FrameError {
    TooLarge(usize),
    Json(serde_json::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(n) => write!(f, "frame too large: {n} bytes (max {MAX_FRAME_BYTES})"),
            Self::Json(e) => write!(f, "invalid JSON frame: {e}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<serde_json::Error> for FrameError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

/// Encode one newline-delimited JSON frame (no trailing newline).
pub fn encode_frame<T: Serialize>(message: &T) -> Result<Vec<u8>, FrameError> {
    let bytes = serde_json::to_vec(message)?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge(bytes.len()));
    }
    Ok(bytes)
}

/// Decode one newline-delimited JSON frame (without the trailing newline).
pub fn decode_frame<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, FrameError> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(FrameError::TooLarge(bytes.len()));
    }
    Ok(serde_json::from_slice(bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_calls_roundtrip_as_tagged_json() {
        let init = HostRequest::new(
            1,
            HostCall::Init {
                protocol_version: PROTOCOL_VERSION,
                plugin: PluginDescriptor {
                    name: "demo".into(),
                    version: Some("0.1".into()),
                    main: Some("plugin.js".into()),
                    runtime: Some(RuntimeKind::Process),
                    permissions: PermissionSet {
                        fs_read: true,
                        ..Default::default()
                    },
                },
                config: serde_json::json!({"enabled": true}),
            },
        );
        let bytes = encode_frame(&init).unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.contains("\"method\":\"init\""));
        assert!(text.contains("\"id\":1"));
        let decoded: HostRequest = decode_frame(&bytes).unwrap();
        assert_eq!(decoded, init);

        for call in [
            HostCall::Activate {
                reason: ActivationReason::Command {
                    name: "demo.run".into(),
                },
            },
            HostCall::Command {
                name: "demo.run".into(),
                args: vec!["a".into()],
                context: serde_json::json!({"doc": "x"}),
            },
            HostCall::Event {
                name: "doc-change".into(),
                payload: serde_json::json!({"id": 7}),
            },
            HostCall::UiInput {
                event: UiInputEvent {
                    surface_id: 3,
                    target: Some("btn".into()),
                    key: "Enter".into(),
                    shift: false,
                    ctrl: false,
                    alt: false,
                },
            },
            HostCall::UiPaste {
                surface_id: 12,
                target: "inp".into(),
                text: "pasted".into(),
            },
            HostCall::Statusline {
                context: serde_json::json!({"mode": "normal", "path": "src/main.rs"}),
            },
            HostCall::RenderSurface {
                surface_id: 12,
                width: 80,
                height: 24,
                focus: Some("btn".into()),
            },
            HostCall::Deactivate { timeout_ms: 2000 },
        ] {
            let req = HostRequest::new(9, call);
            let decoded: HostRequest = decode_frame(&encode_frame(&req).unwrap()).unwrap();
            assert_eq!(decoded, req);
        }
    }

    #[test]
    fn deactivate_defaults_timeout() {
        let req: HostRequest = decode_frame(br#"{"id":2,"method":"deactivate"}"#).unwrap();
        assert_eq!(
            req.call,
            HostCall::Deactivate {
                timeout_ms: default_deactivate_timeout_ms()
            }
        );
    }

    #[test]
    fn capability_and_host_calls_use_dotted_methods() {
        let cases = [
            (
                PluginCall::CapRequest {
                    capability: Capability::FsRead,
                    reason: "read config".into(),
                },
                "cap.request",
            ),
            (
                PluginCall::FsRead {
                    path: "/tmp/a".into(),
                },
                "fs.read",
            ),
            (
                PluginCall::FsWrite {
                    path: "/tmp/a".into(),
                    content: "x".into(),
                },
                "fs.write",
            ),
            (
                PluginCall::ProcessRun {
                    argv: vec!["echo".into()],
                    cwd: None,
                },
                "process.run",
            ),
            (
                PluginCall::UiPopup {
                    request: serde_json::json!({"id": 1}),
                },
                "ui.popup",
            ),
            (
                PluginCall::UiPanel {
                    request: serde_json::json!({"id": 1}),
                },
                "ui.panel",
            ),
            (
                PluginCall::UiStatusline {
                    content: serde_json::json!("hi"),
                },
                "ui.statusline",
            ),
            (
                PluginCall::KeymapBind {
                    mode: "normal".into(),
                    key: "C-b".into(),
                    command: "demo.run".into(),
                },
                "keymap.bind",
            ),
            (PluginCall::ConfigGet { path: None }, "config.get"),
            (
                PluginCall::StateSnapshot {
                    kind: SnapshotKind::Buffers,
                },
                "state.snapshot",
            ),
        ];
        for (call, method) in cases {
            let req = PluginRequest::new(3, call);
            let text = String::from_utf8(encode_frame(&req).unwrap()).unwrap();
            assert!(text.contains(&format!("\"method\":\"{method}\"")), "{text}");
            let decoded: PluginRequest = decode_frame(text.as_bytes()).unwrap();
            assert_eq!(decoded, req);
        }
    }

    #[test]
    fn response_serializes_result_or_error_and_parses() {
        let ok = Response::ok(1, serde_json::json!({"ok": true}));
        let text = String::from_utf8(encode_frame(&ok).unwrap()).unwrap();
        assert!(text.contains("\"result\""));
        assert!(!text.contains("\"error\""));
        let decoded: Response = decode_frame(text.as_bytes()).unwrap();
        assert_eq!(decoded, ok);

        let err = Response::err(
            2,
            RpcError::new(ErrorCode::CapabilityDenied, "fs_read not declared"),
        );
        let text = String::from_utf8(encode_frame(&err).unwrap()).unwrap();
        assert!(text.contains("\"code\":\"capability_denied\""));
        let decoded: Response = decode_frame(text.as_bytes()).unwrap();
        assert_eq!(decoded, err);

        let empty = Response::empty(3);
        assert_eq!(
            decode_frame::<Response>(&encode_frame(&empty).unwrap()).unwrap(),
            empty
        );
    }

    #[test]
    fn permissions_allow_only_declared_and_policy_capabilities() {
        let perms = PermissionSet {
            fs_read: true,
            ..Default::default()
        };
        assert!(perms.allows(Capability::FsRead));
        assert!(!perms.allows(Capability::FsWrite));
        assert!(!perms.allows(Capability::Process));
        assert!(perms.allows(Capability::Ui));
        assert!(perms.allows(Capability::Config));
        assert!(perms.allows(Capability::State));
    }

    #[test]
    fn effective_runtime_defaults_builtin_inprocess_third_party_process() {
        assert_eq!(effective_runtime(None, true), RuntimeKind::InProcess);
        assert_eq!(effective_runtime(None, false), RuntimeKind::Process);
        assert_eq!(
            effective_runtime(Some(RuntimeKind::Process), true),
            RuntimeKind::Process
        );
        assert_eq!(
            effective_runtime(Some(RuntimeKind::InProcess), false),
            RuntimeKind::InProcess
        );
    }

    #[test]
    fn frame_roundtrip_latency_stays_within_budget() {
        let request = HostRequest::new(
            7,
            HostCall::Command {
                name: "demo.run".into(),
                args: vec!["a".into(), "b".into()],
                context: serde_json::json!({"path": "src/main.rs", "cursor": [10, 2]}),
            },
        );
        for _ in 0..20 {
            let bytes = encode_frame(&request).unwrap();
            let _: HostRequest = decode_frame(&bytes).unwrap();
        }
        let iterations = 200;
        let mut samples = Vec::with_capacity(iterations);
        for _ in 0..iterations {
            let start = std::time::Instant::now();
            let bytes = encode_frame(&request).unwrap();
            let decoded: HostRequest = decode_frame(&bytes).unwrap();
            assert_eq!(decoded, request);
            samples.push(start.elapsed());
        }
        samples.sort_unstable();
        let p50 = samples[iterations / 2];
        let p95 = samples[iterations * 95 / 100];
        let max = *samples.last().unwrap();
        eprintln!(
            "frame encode/decode latency (n={iterations}): p50={p50:?} p95={p95:?} max={max:?}"
        );
        assert!(
            p95 <= std::time::Duration::from_millis(5),
            "frame encode/decode p95 {p95:?} exceeded 5ms budget (p50={p50:?}, max={max:?})"
        );
    }

    #[test]
    fn frame_limits_and_invalid_json_are_rejected() {
        let huge = vec![b'x'; MAX_FRAME_BYTES + 1];
        assert!(matches!(
            decode_frame::<Response>(&huge),
            Err(FrameError::TooLarge(_))
        ));
        assert!(matches!(
            decode_frame::<Response>(b"{not json"),
            Err(FrameError::Json(_))
        ));
    }
}
