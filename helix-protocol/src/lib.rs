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
    diff_frame, diff_ui, UiInputEvent, UiKeyOutcome, UiNode, UiNodeKind, UiNodeLayout, UiPatch,
    UiPatchBatch, UiTextSpan,
};

/// Current wire protocol version. Bumped on breaking changes.
pub const PROTOCOL_VERSION: u16 = 3;

/// Manifest declaration schema version supported by contract v3.
pub const MANIFEST_SCHEMA_VERSION: u32 = 3;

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

/// Encode a worker-owned picker source for a host UI request. The host UI opens
/// the native picker and routes action/preview back to the owning protocol
/// runtime through this qualified source.
pub fn protocol_picker_source(plugin: &str, source: &str) -> String {
    format!("protocol:{plugin}:{source}")
}

/// Split a qualified protocol picker source into `(plugin, source)`.
pub fn unqualify_protocol_picker_source(source: &str) -> Option<(&str, &str)> {
    let rest = source.strip_prefix("protocol:")?;
    let (plugin, raw) = rest.split_once(':')?;
    (!plugin.is_empty() && !raw.is_empty()).then_some((plugin, raw))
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

/// Check the protocol version carried by an `Init` call. v1 is rejected with an
/// explicit migration hint instead of being silently accepted.
pub fn ensure_protocol_version(version: u16) -> Result<(), RpcError> {
    if version == PROTOCOL_VERSION {
        Ok(())
    } else {
        Err(RpcError::new(
            ErrorCode::Unsupported,
            format!(
                "protocol version {version} unsupported (expected {PROTOCOL_VERSION}); older plugins must migrate to contract v3 (see docs/plugin-migration-v3.md)"
            ),
        ))
    }
}

/// Static manifest `schema_version` must be exactly [`MANIFEST_SCHEMA_VERSION`].
pub fn ensure_manifest_schema_version(version: Option<u32>) -> Result<(), String> {
    match version {
        Some(v) if v == MANIFEST_SCHEMA_VERSION => Ok(()),
        Some(v) if v < MANIFEST_SCHEMA_VERSION => Err(format!(
            "plugin.json schema_version {v} 已不再支持；请升到 schema_version: {MANIFEST_SCHEMA_VERSION}（契约 v3，见 docs/plugin-migration-v3.md）"
        )),
        None => Err(format!(
            "plugin.json 缺少 schema_version；契约 v3 需要 schema_version: {MANIFEST_SCHEMA_VERSION}"
        )),
        Some(v) => Err(format!(
            "plugin.json schema_version {v} 与本编辑器支持的 {MANIFEST_SCHEMA_VERSION} 不一致"
        )),
    }
}

/// An edit proposal based on a stale document revision is rejected as a whole.
pub fn ensure_edit_revision(
    proposal: &EditProposal,
    current_revision: u64,
) -> Result<(), RpcError> {
    if proposal.base_revision != current_revision {
        return Err(RpcError::new(
            ErrorCode::StaleRevision,
            format!(
                "edit.propose base_revision {} != current revision {current_revision}",
                proposal.base_revision
            ),
        ));
    }
    Ok(())
}

/// Subscription resource kinds for revisioned incremental snapshots (contract v2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Buffer,
    Layout,
    Diagnostics,
    Config,
    Registry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Subscription {
    pub kind: ResourceKind,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SnapshotDelta {
    pub kind: ResourceKind,
    pub key: String,
    pub base_revision: u64,
    pub revision: u64,
    pub delta: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EditRange {
    pub start_row: u32,
    pub start_col: u32,
    pub end_row: u32,
    pub end_col: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TextEdit {
    pub range: EditRange,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EditProposal {
    pub doc_id: String,
    pub base_revision: u64,
    pub edits: Vec<TextEdit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
}

/// Declarative surface registration (contract v3).
///
/// `panel == false` declares a popup: geometry/anchoring fields apply.
/// `panel == true` declares a layout panel: side/size/rail/scope fields apply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct SurfaceDecl {
    pub surface_id: u64,
    pub panel: bool,
    pub focusable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    // popup geometry
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<[u16; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub center: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bottom: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_pane_mode: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delegate_unhandled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_pct: Option<[u16; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub esc_blur: Option<bool>,
    // panel geometry / routing
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rail: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

impl Default for SurfaceDecl {
    fn default() -> Self {
        Self {
            surface_id: 0,
            panel: false,
            focusable: false,
            title: None,
            width: None,
            height: None,
            position: None,
            layer: None,
            center: None,
            bottom: None,
            keep_pane_mode: None,
            delegate_unhandled: None,
            size_pct: None,
            native: None,
            esc_blur: None,
            side: None,
            size: None,
            rail: None,
            at: None,
            scope: None,
            owner: None,
        }
    }
}

/// Frame-batched surface input (contract v2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SurfaceInputEvent {
    Key {
        event: UiInputEvent,
    },
    Paste {
        surface_id: u64,
        target: String,
        text: String,
    },
    Node {
        surface_id: u64,
        target: String,
        event: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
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
    SnapshotDelta {
        delta: SnapshotDelta,
    },
    SurfaceInput {
        event: SurfaceInputEvent,
    },
    /// Notify the worker of a surface's viewport/focus geometry change; the
    /// worker answers with updated trees for its open surfaces.
    SurfaceViewport {
        surface_id: u64,
        width: u16,
        height: u16,
        #[serde(default)]
        focus: Option<String>,
    },
    /// v1 迁移诊断：由 `surface_input` 取代，行 7 删除。
    UiInput {
        event: UiInputEvent,
    },
    /// v1 迁移诊断：由 `surface_input` 取代，行 7 删除。
    UiPaste {
        surface_id: u64,
        target: String,
        text: String,
    },
    Statusline {
        context: Value,
    },
    /// Invoke a picker source's selection callback in the owning plugin.
    PickerAction {
        source: String,
        payload: Vec<String>,
    },
    /// Ask a picker source for preview metadata for the selected row.
    PickerPreview {
        source: String,
        payload: Vec<String>,
    },
    /// Evaluate the plugin's keymap-prefix hint hook for the given entries.
    KeymapHint {
        title: String,
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        prefix: Option<String>,
        #[serde(default)]
        entries: Vec<Value>,
    },
    /// Publish the host's current pane-mode snapshot to the worker.
    PaneMode {
        snapshot: Value,
    },
    /// Notify the worker that the host closed one of its surfaces.
    CloseSurface {
        surface_id: u64,
    },
    /// Render one command-line frame through the plugin's prompt hook.
    PromptRender {
        state: Value,
    },
    /// Render one picker frame through the plugin's picker-render hook.
    PickerRender {
        state: Value,
    },
    /// Deliver host-computed rows for a worker `helix.server.rows` request.
    ServerRowsResult {
        request_id: u64,
        rows: Vec<ui::HelixServersSnapshot>,
    },
    /// Forward one background server-manager task event into the worker.
    ServerTaskEvent {
        event: ui::HelixServerTaskEvent,
    },
    /// v1 迁移诊断：宿主不再每帧回调 render（改为插件 `surface.update`），行 7 删除。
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
    /// v1 迁移诊断：由 `surface.declare` / `surface.update` 取代，行 7 删除。
    #[serde(rename = "ui.popup")]
    UiPopup { request: Value },
    /// v1 迁移诊断：由 `surface.declare` / `surface.update` 取代，行 7 删除。
    #[serde(rename = "ui.panel")]
    UiPanel { request: Value },
    /// v1 迁移诊断：由 manifest `contributes.statusline` 取代，行 7 删除。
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
    /// v1 迁移诊断：由 `subscribe` + `snapshot_delta` 取代，行 7 删除。
    #[serde(rename = "state.snapshot")]
    StateSnapshot { kind: SnapshotKind },
    #[serde(rename = "subscribe")]
    Subscribe { subscriptions: Vec<Subscription> },
    #[serde(rename = "unsubscribe")]
    Unsubscribe { subscriptions: Vec<Subscription> },
    #[serde(rename = "edit.propose")]
    EditPropose { proposal: EditProposal },
    #[serde(rename = "surface.declare")]
    SurfaceDeclare { surface: SurfaceDecl },
    #[serde(rename = "surface.update")]
    SurfaceUpdate {
        surface_id: u64,
        #[serde(default)]
        revision: u64,
        tree: UiNode,
    },
    #[serde(rename = "log")]
    Log { level: LogLevel, message: String },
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
    StaleRevision,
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
            HostCall::PickerAction {
                source: "filetree-find".into(),
                payload: vec!["/tmp/a.rs".into()],
            },
            HostCall::PickerPreview {
                source: "filetree-find".into(),
                payload: vec!["/tmp/a.rs".into()],
            },
            HostCall::KeymapHint {
                title: "g".into(),
                mode: Some("normal".into()),
                prefix: Some("g".into()),
                entries: vec![serde_json::json!({"keys":"d","doc":"goto"})],
            },
            HostCall::PaneMode {
                snapshot: serde_json::json!({"mode":"C-w","title":"C-w","keys":[]}),
            },
            HostCall::CloseSurface { surface_id: 7 },
            HostCall::PromptRender {
                state: serde_json::json!({"prefix": ":", "line": "sp", "width": 80, "height": 24}),
            },
            HostCall::PickerRender {
                state: serde_json::json!({"title": "files", "rows": [["a.rs"]], "width": 80, "height": 24}),
            },
            HostCall::ServerRowsResult {
                request_id: 4,
                rows: vec![ui::HelixServersSnapshot {
                    name: "demo".into(),
                    kind: "lsp".into(),
                    languages: vec![],
                    availability: ui::ServerAvailability::Missing,
                    installed: false,
                    local: false,
                    version: None,
                    description: String::new(),
                    homepage: None,
                    installable: true,
                    upgradable: false,
                    needs_version: false,
                    bin: None,
                    source: None,
                    requires: vec![],
                    missing_requires: vec![],
                }],
            },
            HostCall::ServerTaskEvent {
                event: ui::HelixServerTaskEvent {
                    task_id: 9,
                    seq: 0,
                    name: "demo".into(),
                    kind: "progress".into(),
                    msg: None,
                    bytes: None,
                    total: None,
                },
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

    #[test]
    fn protocol_v3_rejects_older_frames() {
        let req: HostRequest = decode_frame(
            br#"{"id":1,"method":"init","protocol_version":1,"plugin":{"name":"old","permissions":{}},"config":{}}"#,
        )
        .unwrap();
        let HostCall::Init {
            protocol_version, ..
        } = req.call
        else {
            panic!("expected init");
        };
        assert_eq!(protocol_version, 1);
        let err = ensure_protocol_version(protocol_version).unwrap_err();
        assert_eq!(err.code, ErrorCode::Unsupported);
        assert!(err.message.contains("expected 3"), "{}", err.message);
        assert!(ensure_protocol_version(PROTOCOL_VERSION).is_ok());
    }

    #[test]
    fn manifest_schema_v3_accepts_only_current() {
        assert!(ensure_manifest_schema_version(Some(3)).is_ok());
        for version in [None, Some(1), Some(2)] {
            let err = ensure_manifest_schema_version(version).unwrap_err();
            assert!(err.contains("schema_version"), "{err}");
        }
        assert!(ensure_manifest_schema_version(Some(4)).is_err());
    }

    #[test]
    fn stale_revision_edit_rejected() {
        let proposal = EditProposal {
            doc_id: "doc-1".into(),
            base_revision: 3,
            edits: vec![TextEdit {
                range: EditRange {
                    start_row: 0,
                    start_col: 0,
                    end_row: 0,
                    end_col: 0,
                },
                text: "x".into(),
            }],
            metadata: None,
        };
        assert!(ensure_edit_revision(&proposal, 3).is_ok());
        let err = ensure_edit_revision(&proposal, 4).unwrap_err();
        assert_eq!(err.code, ErrorCode::StaleRevision);
    }

    #[test]
    fn roundtrip_all_v2_messages() {
        let key_event = UiInputEvent {
            surface_id: 7,
            target: Some("btn".into()),
            key: "Enter".into(),
            shift: false,
            ctrl: false,
            alt: false,
        };
        let host_calls = [
            HostCall::SnapshotDelta {
                delta: SnapshotDelta {
                    kind: ResourceKind::Buffer,
                    key: "doc-1".into(),
                    base_revision: 2,
                    revision: 3,
                    delta: serde_json::json!({"lines": 1}),
                },
            },
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Key {
                    event: key_event.clone(),
                },
            },
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Paste {
                    surface_id: 7,
                    target: "inp".into(),
                    text: "hi".into(),
                },
            },
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Node {
                    surface_id: 7,
                    target: "btn".into(),
                    event: "press".into(),
                },
            },
        ];
        for call in host_calls {
            let req = HostRequest::new(11, call);
            let decoded: HostRequest = decode_frame(&encode_frame(&req).unwrap()).unwrap();
            assert_eq!(decoded, req);
        }

        let plugin_calls = [
            PluginCall::Subscribe {
                subscriptions: vec![Subscription {
                    kind: ResourceKind::Buffer,
                    key: "doc-1".into(),
                }],
            },
            PluginCall::Unsubscribe {
                subscriptions: vec![Subscription {
                    kind: ResourceKind::Config,
                    key: "plugins.demo".into(),
                }],
            },
            PluginCall::EditPropose {
                proposal: EditProposal {
                    doc_id: "doc-1".into(),
                    base_revision: 3,
                    edits: vec![TextEdit {
                        range: EditRange {
                            start_row: 0,
                            start_col: 0,
                            end_row: 0,
                            end_col: 1,
                        },
                        text: "y".into(),
                    }],
                    metadata: Some(serde_json::json!({"owner": "demo"})),
                },
            },
            PluginCall::SurfaceDeclare {
                surface: SurfaceDecl {
                    surface_id: 9,
                    panel: true,
                    focusable: true,
                    title: Some("Demo".into()),
                    ..Default::default()
                },
            },
            PluginCall::SurfaceUpdate {
                surface_id: 9,
                revision: 1,
                tree: UiNode::new(
                    "root",
                    UiNodeKind::Text {
                        text: "hello".into(),
                        style: None,
                    },
                ),
            },
            PluginCall::Log {
                level: LogLevel::Info,
                message: "hello".into(),
            },
        ];
        for call in plugin_calls {
            let req = PluginRequest::new(12, call);
            let text = String::from_utf8(encode_frame(&req).unwrap()).unwrap();
            let decoded: PluginRequest = decode_frame(text.as_bytes()).unwrap();
            assert_eq!(decoded, req);
        }
    }
}
