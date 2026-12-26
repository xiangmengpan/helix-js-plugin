//! Isolated plugin host skeleton (Phase 5B).
//!
//! A worker thread owns its own `!Send` Boa `JsHost`. The main thread talks to
//! it through `helix_protocol` messages and never touches the JS engine directly.
//! Transport failures, panics, and timeouts become typed RPC errors instead of
//! corrupting the caller.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use helix_js::host::JsHost;
use helix_js::{take_messages_in, unload_plugin, CommandContext, DocSnapshot};
use helix_protocol::{
    decode_frame, diff_frame, encode_frame, ensure_edit_revision, ensure_protocol_version,
    Capability, EditProposal, ErrorCode, HostCall, HostRequest, LogLevel, PluginCall,
    PluginDescriptor, RequestId, ResourceKind, Response, RpcError, RuntimeKind, SnapshotDelta,
    SnapshotKind, Subscription, SurfaceDecl, SurfaceInputEvent, TemplateKind, UiNode, UiPatchBatch,
    MAX_FRAME_BYTES, PROTOCOL_VERSION,
};
use serde_json::{json, Value};

/// Run the newline-delimited JSON worker protocol over stdin/stdout.
///
/// Used by the `helix-plugin-host` helper binary and by `hx` when it is
/// re-executed in plugin-host mode. The loop bounds each frame by
/// [`MAX_FRAME_BYTES`] and turns malformed frames into typed error responses
/// instead of terminating the reader.
pub fn run_stdio_host() -> i32 {
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut worker = PluginWorker::new();
    let mut buf = Vec::new();
    let limit = MAX_FRAME_BYTES.saturating_add(2);

    loop {
        buf.clear();
        let read = {
            let mut limited = (&mut reader).take(limit as u64);
            limited.read_until(b'\n', &mut buf)
        };
        let n = match read {
            Ok(0) => break,
            Ok(n) => n,
            Err(error) => {
                eprintln!("helix-plugin-host: failed to read request: {error}");
                return 1;
            }
        };
        if !buf.ends_with(b"\n") && n >= limit {
            let response = Response::err(
                0,
                RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("plugin request frame exceeds {MAX_FRAME_BYTES} bytes"),
                ),
            );
            let _ = write_stdio_response(&mut out, &response);
            return 1;
        }
        if buf.last() == Some(&b'\n') {
            buf.pop();
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
        }
        if buf.is_empty() {
            continue;
        }
        if buf.len() > MAX_FRAME_BYTES {
            let response = Response::err(
                0,
                RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("plugin request frame exceeds {MAX_FRAME_BYTES} bytes"),
                ),
            );
            let _ = write_stdio_response(&mut out, &response);
            return 1;
        }

        let request: HostRequest = match decode_frame(&buf) {
            Ok(request) => request,
            Err(error) => {
                let id = serde_json::from_slice::<Value>(&buf)
                    .ok()
                    .and_then(|value| value.get("id").and_then(Value::as_u64))
                    .unwrap_or(0);
                let response = Response::err(
                    id,
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        format!("invalid plugin request frame: {error}"),
                    ),
                );
                if write_stdio_response(&mut out, &response).is_err() {
                    return 1;
                }
                continue;
            }
        };
        let id = request.id;
        let outcome = catch_unwind(AssertUnwindSafe(|| worker.handle(request)));
        let (response, shutdown) = match outcome {
            Ok((response, shutdown)) => (response, shutdown),
            Err(_) => (
                Response::err(
                    id,
                    RpcError::new(ErrorCode::Internal, "plugin worker panicked"),
                ),
                true,
            ),
        };
        if write_stdio_response(&mut out, &response).is_err() {
            return 1;
        }
        if shutdown {
            break;
        }
    }
    0
}

fn write_stdio_response(out: &mut impl Write, response: &Response) -> std::io::Result<()> {
    let bytes = encode_frame(response)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string()))?;
    out.write_all(&bytes)?;
    out.write_all(b"\n")?;
    out.flush()
}

/// One plugin worker: owns the Boa host and handles host RPC calls sequentially.
pub struct PluginWorker {
    host: JsHost,
    plugin_name: Option<String>,
    initialized: bool,
    surface_viewports: std::collections::HashMap<u64, (u16, u16, Option<String>)>,
    surface_revisions: std::collections::HashMap<u64, u64>,
    resource_revisions: std::collections::HashMap<ResourceKind, u64>,
    /// Worker-local promise ids awaiting a host `BufferTextResult`.
    pending_buffer_text: HashSet<u64>,
    /// Host-roundtrip actions extracted before settling local promises.
    pending_actions: Vec<Value>,
}

impl PluginWorker {
    pub fn new() -> Self {
        Self {
            host: JsHost::new(),
            plugin_name: None,
            initialized: false,
            surface_viewports: std::collections::HashMap::new(),
            surface_revisions: std::collections::HashMap::new(),
            resource_revisions: std::collections::HashMap::new(),
            pending_buffer_text: HashSet::new(),
            pending_actions: Vec::new(),
        }
    }

    /// Handle one request. Returns the response and whether the worker should stop.
    pub fn handle(&mut self, request: HostRequest) -> (Response, bool) {
        let id = request.id;
        let viewport_surface_id = match &request.call {
            HostCall::SurfaceViewport { surface_id, .. } => Some(*surface_id),
            _ => None,
        };
        let collect_updates = matches!(
            &request.call,
            HostCall::Init { .. }
                | HostCall::Activate { .. }
                | HostCall::Command { .. }
                | HostCall::Event { .. }
                | HostCall::SnapshotDelta { .. }
                | HostCall::SurfaceInput { .. }
                | HostCall::SurfaceViewport { .. }
                | HostCall::ServerRowsResult { .. }
                | HostCall::BufferTextResult { .. }
                | HostCall::WatchEvent { .. }
                | HostCall::ServerTaskEvent { .. }
        );
        let (mut response, stop) = match request.call {
            HostCall::Init {
                protocol_version,
                plugin,
                config,
            } => (
                self.handle_init(id, protocol_version, plugin, config),
                false,
            ),
            HostCall::Activate { reason } => (self.handle_activate(id, reason), false),
            HostCall::Command {
                name,
                args,
                context,
            } => (self.handle_command(id, name, args, context), false),
            HostCall::Event { name, payload } => (self.handle_event(id, name, payload), false),
            HostCall::SnapshotDelta { delta } => (self.handle_snapshot_delta(id, delta), false),
            HostCall::SurfaceInput { event } => (self.handle_surface_input(id, event), false),
            HostCall::SurfaceViewport {
                surface_id,
                width,
                height,
                focus,
            } => (
                self.handle_surface_viewport(id, surface_id, width, height, focus),
                false,
            ),
            HostCall::PickerAction { source, payload } => {
                (self.handle_picker_action(id, source, payload), false)
            }
            HostCall::PickerPreview { source, payload } => {
                (self.handle_picker_preview(id, source, payload), false)
            }
            HostCall::PaneMode { snapshot } => (self.handle_pane_mode(id, snapshot), false),
            HostCall::CloseSurface { surface_id } => {
                (self.handle_close_surface(id, surface_id), false)
            }
            HostCall::TemplateRender { kind, state } => {
                (self.handle_template_render(id, kind, state), false)
            }
            HostCall::ServerRowsResult { request_id, rows } => {
                (self.handle_server_rows_result(id, request_id, rows), false)
            }
            HostCall::BufferTextResult {
                request_id,
                text,
                error,
            } => (
                self.handle_buffer_text_result(id, request_id, text, error),
                false,
            ),
            HostCall::WatchEvent { watch_id, changes } => {
                (self.handle_watch_event(id, watch_id, changes), false)
            }
            HostCall::ServerTaskEvent { event } => {
                (self.handle_server_task_event(id, event), false)
            }
            HostCall::Deactivate { timeout_ms: _ } => {
                let response = self.handle_deactivate(id);
                (response, true)
            }
        };
        if collect_updates && !stop && response.error.is_none() && self.initialized {
            let updates = self.collect_surface_updates();
            if let Some(object) = response.result.as_mut().and_then(Value::as_object_mut) {
                if let Some(surface_id) = viewport_surface_id {
                    let node = updates
                        .iter()
                        .find(|update| {
                            update.get("surface_id").and_then(Value::as_u64) == Some(surface_id)
                        })
                        .and_then(|update| update.get("tree"))
                        .cloned()
                        .or_else(|| {
                            helix_js::cached_surface_frame_in(self.host.state(), surface_id)
                                .and_then(|frame| frame.tree)
                                .and_then(|node| serde_json::to_value(node).ok())
                        });
                    if let Some(node) = node {
                        object.insert("node".into(), node);
                    }
                }
                if !updates.is_empty() {
                    object.insert("updates".into(), Value::Array(updates));
                }
            }
        }
        (response, stop)
    }

    fn handle_surface_viewport(
        &mut self,
        id: RequestId,
        surface_id: u64,
        width: u16,
        height: u16,
        focus: Option<String>,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        self.surface_viewports
            .insert(surface_id, (width, height, focus.clone()));
        helix_js::note_surface_viewport_in(
            self.host.state(),
            surface_id,
            width,
            height,
            focus.as_deref(),
        );
        Response::ok(id, json!({ "ok": true }))
    }

    /// Refresh open surfaces at state/viewport boundaries and return changed
    /// keyed trees ready to be sent as `surface.update` calls.
    fn collect_surface_updates(&mut self) -> Vec<Value> {
        helix_js::refresh_surface_frames_in(self.host.state());
        let ids = helix_js::popup_ids_in(self.host.state());
        self.surface_viewports.retain(|id, _| ids.contains(id));
        self.surface_revisions.retain(|id, _| ids.contains(id));
        let mut updates = Vec::new();
        for surface_id in ids {
            if !self.surface_viewports.contains_key(&surface_id) {
                continue;
            }
            let Some(frame) = helix_js::cached_surface_frame_in(self.host.state(), surface_id)
            else {
                continue;
            };
            let Some(tree) = frame.tree else {
                continue;
            };
            let sent = self
                .surface_revisions
                .get(&surface_id)
                .copied()
                .unwrap_or(0);
            if frame.revision <= sent {
                continue;
            }
            self.surface_revisions.insert(surface_id, frame.revision);
            updates.push(json!({
                "surface_id": surface_id,
                "revision": frame.revision,
                "tree": tree,
            }));
        }
        updates
    }

    fn handle_init(
        &mut self,
        id: RequestId,
        protocol_version: u16,
        plugin: PluginDescriptor,
        config: Value,
    ) -> Response {
        if let Err(error) = ensure_protocol_version(protocol_version) {
            return Response::err(id, error);
        }
        let script = match script_from_config(&config) {
            Ok(script) => script,
            Err(message) => {
                return Response::err(id, RpcError::new(ErrorCode::InvalidParams, message))
            }
        };
        let settings_schema = config
            .get("settings_schema")
            .and_then(Value::as_str)
            .map(str::to_string);
        helix_js::seed_host_permissions_in(
            self.host.state(),
            &plugin.name,
            helix_js::PluginPermissions {
                process: plugin.permissions.process,
                fs_read: plugin.permissions.fs_read,
                fs_write: plugin.permissions.fs_write,
                editor: plugin.permissions.editor,
            },
        );
        if config
            .get("builtin")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            helix_js::mark_builtin_in(self.host.state(), &plugin.name, true);
        }
        helix_js::set_remote_terminal_in(self.host.state(), true);
        if let Some(roots) = config
            .get("plugin_roots")
            .and_then(|value| serde_json::from_value::<Vec<std::path::PathBuf>>(value.clone()).ok())
        {
            self.host.set_plugin_roots(roots);
        }
        if let Some(dirs) = config
            .get("runtime_dirs")
            .and_then(|value| serde_json::from_value::<Vec<std::path::PathBuf>>(value.clone()).ok())
        {
            self.host.set_runtime_dirs(dirs);
        }
        if let Some(dir) = config.get("config_dir").and_then(Value::as_str) {
            self.host.set_config_dir(std::path::PathBuf::from(dir));
        }
        if let Some([width, height]) =
            config
                .get("viewport")
                .and_then(Value::as_array)
                .and_then(|pair| {
                    Some([
                        pair.first()?.as_u64()? as u16,
                        pair.get(1)?.as_u64()? as u16,
                    ])
                })
        {
            helix_js::set_viewport_in(self.host.state(), width, height);
        }
        let plugin_overrides = config.get("plugin_overrides").map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| value.to_string())
        });
        if let Some(overrides) = plugin_overrides.as_deref() {
            helix_js::apply_plugin_overrides_in(self.host.state(), overrides);
        }
        if let Some(schema) = settings_schema.as_deref() {
            self.host.seed_config_schema(&plugin.name, schema);
        }
        let entry_path = config.get("entry").and_then(Value::as_str);
        if let Err(error) =
            helix_js::load_script_at(self.host.state(), &plugin.name, entry_path, &script)
        {
            return Response::err(id, RpcError::new(ErrorCode::ScriptError, error.to_string()));
        }
        if let Some(overrides) = plugin_overrides.as_deref() {
            helix_js::apply_plugin_overrides_in(self.host.state(), overrides);
        } else {
            let _ = helix_js::refresh_plugin_configs_in(self.host.state());
        }
        self.host.pump_jobs().ok();
        self.plugin_name = Some(plugin.name.clone());
        self.initialized = true;
        let messages = take_messages_in(self.host.state());
        let (keymaps, surfaces, actions) = self.take_ui_effects();
        Response::ok(
            id,
            json!({
                "plugin": plugin.name,
                "protocol_version": PROTOCOL_VERSION,
                "messages": messages,
                "commands": self.commands_json(),
                "events": self.events_json(),
                "keymaps": keymaps,
                "surfaces": surfaces,
                "actions": actions,
                "providers": self.providers_json(),
                "keymap_scopes": self.keymap_scopes_json(),
                "statusline": self.statusline_registered(),
                "keymap_hint": self.keymap_hint_registered(),
                "prompt_render": helix_js::prompt_template::has_prompt_render_in(self.host.state()),
                "picker_render": helix_js::picker_template::has_picker_render_in(self.host.state()),
            }),
        )
    }

    fn statusline_registered(&self) -> bool {
        helix_js::statusline_hook_registered_in(self.host.state())
    }

    fn keymap_hint_registered(&self) -> bool {
        helix_js::keymap_hint_registered_in(self.host.state())
    }

    fn commands_json(&self) -> Vec<Value> {
        helix_js::command_names_in(self.host.state())
            .into_iter()
            .map(|name| {
                let doc = helix_js::command_doc_in(self.host.state(), &name).unwrap_or_default();
                json!({"name": name, "doc": doc})
            })
            .collect()
    }

    fn events_json(&self) -> Vec<String> {
        helix_js::event_names_in(self.host.state())
    }

    fn providers_json(&self) -> Vec<Value> {
        helix_js::content_api::providers(self.host.state())
            .into_iter()
            .map(|provider| provider.to_json())
            .collect()
    }

    fn keymap_scopes_json(&self) -> Vec<Value> {
        self.plugin_name
            .as_deref()
            .map(|name| helix_js::keymap_scope::scopes_json_for_owner(self.host.state(), name))
            .unwrap_or_default()
    }

    fn buffer_text_action(req: &helix_js::BufferTextReq) -> Value {
        json!({
            "kind": "buffer_text",
            "request_id": req.promise,
            "id": req.id,
            "start": req.start.map(|(row, col)| json!([row, col])),
            "end": req.end.map(|(row, col)| json!([row, col])),
        })
    }

    /// Move `helix.buffer.text` requests out of the UI queue before settling
    /// local promises, so the host can answer them over its editor snapshot
    /// without the worker's 2s settle budget waiting on itself.
    fn extract_buffer_text_requests(&mut self) {
        let requests = helix_js::take_ui_requests_in(self.host.state());
        let mut keep = Vec::with_capacity(requests.len());
        for request in requests {
            match request {
                helix_js::UiRequest::BufferText(req) => {
                    self.pending_buffer_text.insert(req.promise);
                    self.pending_actions.push(Self::buffer_text_action(&req));
                }
                other => keep.push(other),
            }
        }
        for request in keep {
            helix_js::push_ui_request_in(self.host.state(), request);
        }
    }

    /// Drain declarative UI requests queued by worker-side scripts into keymap
    /// bindings, open-surface metadata and host actions for the host to apply.
    fn take_ui_effects(&mut self) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
        let mut keymaps = Vec::new();
        let mut surfaces = Vec::new();
        let mut actions = std::mem::take(&mut self.pending_actions);
        for request in helix_js::take_ui_requests_in(self.host.state()) {
            match request {
                helix_js::UiRequest::MapKey(map) => keymaps.push(json!({
                    "mode": map.mode,
                    "key": map.key,
                    "command": map.command,
                    "unbind": map.unbind,
                    "doc": map.doc,
                    "scope": map.scope,
                })),
                helix_js::UiRequest::OpenPopup(req) => surfaces.push(json!({
                    "kind": "popup",
                    "id": req.id,
                    "width": req.width,
                    "height": req.height,
                    "position": req.position.map(|(row, col)| json!([row, col])),
                    "layer": req.layer,
                    "center": req.center,
                    "bottom": req.bottom,
                    "keep_pane_mode": req.keep_pane_mode,
                    "delegate_unhandled": req.delegate_unhandled,
                    "size_pct": req.size_pct.map(|(w, h)| json!([w, h])),
                    "native": req.native
                        || helix_js::is_native_dialog_in(self.host.state(), req.id),
                    "scope": req.scope,
                    "esc_blur": req.esc_blur,
                })),
                helix_js::UiRequest::OpenPanel(req) => surfaces.push(json!({
                    "kind": "panel",
                    "id": req.id,
                    "side": req.side,
                    "size": req.size,
                    "focusable": req.focusable,
                    "rail": req.rail,
                    "at": req.at,
                    "scope": req.scope,
                    "owner": req.owner,
                })),
                helix_js::UiRequest::OpenFile(req) => actions.push(json!({
                    "kind": "open_file",
                    "path": req.path,
                    "row": req.row,
                    "col": req.col,
                })),
                helix_js::UiRequest::FocusBuffer(req) => actions.push(json!({
                    "kind": "focus_buffer",
                    "id": req.id,
                })),
                helix_js::UiRequest::MoveBuffer(req) => actions.push(json!({
                    "kind": "move_buffer",
                    "id": req.id,
                    "to": req.to,
                })),
                helix_js::UiRequest::FoldOpen(req) => actions.push(json!({
                    "kind": "fold_open",
                    "line": req.line,
                })),
                helix_js::UiRequest::FoldClose(req) => actions.push(json!({
                    "kind": "fold_close",
                    "line": req.line,
                })),
                helix_js::UiRequest::FoldToggle(req) => actions.push(json!({
                    "kind": "fold_toggle",
                    "line": req.line,
                })),
                helix_js::UiRequest::FoldOpenAll => {
                    actions.push(json!({ "kind": "fold_open_all" }))
                }
                helix_js::UiRequest::FoldCloseAll => {
                    actions.push(json!({ "kind": "fold_close_all" }))
                }
                helix_js::UiRequest::SetTheme(req) => actions.push(json!({
                    "kind": "set_theme",
                    "name": req.name,
                })),
                helix_js::UiRequest::SetReadonly(req) => actions.push(json!({
                    "kind": "set_readonly",
                    "on": req.on,
                    "all": req.all,
                })),
                helix_js::UiRequest::FocusPanel(req) => actions.push(json!({
                    "kind": "focus_panel",
                    "id": req.id,
                })),
                helix_js::UiRequest::MovePanel(req) => actions.push(json!({
                    "kind": "move_panel",
                    "id": req.id,
                    "side": req.side,
                })),
                helix_js::UiRequest::SetPaneBuffer(req) => actions.push(json!({
                    "kind": "set_pane_buffer",
                    "pane": req.pane,
                    "buffer": req.buffer,
                })),
                helix_js::UiRequest::ContentOp(req) => match &req.op {
                    helix_js::ContentOp::SetPaneContent { pane, content } => actions.push(json!({
                        "kind": "content_op",
                        "op": "set_pane_content",
                        "pane": pane,
                        "content": content,
                    })),
                    helix_js::ContentOp::CloseContent { content } => actions.push(json!({
                        "kind": "content_op",
                        "op": "close_content",
                        "content": content,
                    })),
                },
                helix_js::UiRequest::OpenBufferLeaf(req) => actions.push(json!({
                    "kind": "open_buffer_leaf",
                    "path": req.path,
                    "split": req.split,
                })),
                helix_js::UiRequest::ObjectOp(req) => {
                    let selection_json = |s: &helix_js::BufferSelection| json!({ "anchor": [s.anchor.0, s.anchor.1], "head": [s.head.0, s.head.1] });
                    let action = match &req.op {
                        helix_js::ObjectOp::BufferSetSelection { id, selections } => json!({
                            "kind": "object_op",
                            "op": "buffer_set_selection",
                            "id": id,
                            "selections": selections.iter().map(selection_json).collect::<Vec<_>>(),
                        }),
                        helix_js::ObjectOp::BufferSave { id } => json!({
                            "kind": "object_op",
                            "op": "buffer_save",
                            "id": id,
                        }),
                        helix_js::ObjectOp::BufferSetReadonly { id, on } => json!({
                            "kind": "object_op",
                            "op": "buffer_set_readonly",
                            "id": id,
                            "on": on,
                        }),
                        helix_js::ObjectOp::WindowFocus { id } => json!({
                            "kind": "object_op",
                            "op": "window_focus",
                            "id": id,
                        }),
                        helix_js::ObjectOp::WindowSetBuffer { id, buffer_id } => json!({
                            "kind": "object_op",
                            "op": "window_set_buffer",
                            "id": id,
                            "buffer_id": buffer_id,
                        }),
                        helix_js::ObjectOp::WindowSetSelection { id, selections } => json!({
                            "kind": "object_op",
                            "op": "window_set_selection",
                            "id": id,
                            "selections": selections.iter().map(selection_json).collect::<Vec<_>>(),
                        }),
                    };
                    actions.push(action);
                }
                helix_js::UiRequest::OpenScratchFile(req) => actions.push(json!({
                    "kind": "open_scratch_file",
                    "path": req.path,
                })),
                helix_js::UiRequest::FocusLeaf(req) => actions.push(json!({
                    "kind": "focus_leaf",
                    "id": req.id,
                })),
                helix_js::UiRequest::ClosePopup(req) => actions.push(json!({
                    "kind": "close_popup",
                    "id": req.id,
                })),
                helix_js::UiRequest::ClosePanel(req) => actions.push(json!({
                    "kind": "close_panel",
                    "id": req.id,
                })),
                helix_js::UiRequest::OpenTerminal(req) => actions.push(json!({
                    "kind": "open_terminal",
                    "view_id": req.view_id,
                    "pty_id": req.pty_id,
                    "cmd": req.cmd,
                    "argv": req.argv,
                    "cwd": req.cwd,
                    "env": req.env,
                    "side": req.side,
                    "size": req.size,
                    "at": req.at,
                    "owner": req.owner,
                    "embed": req.embed,
                })),
                helix_js::UiRequest::TermShow(req) => actions.push(json!({
                    "kind": "term_show",
                    "view_id": req.view_id,
                    "visible": req.visible,
                })),
                helix_js::UiRequest::TermClear(req) => actions.push(json!({
                    "kind": "term_clear",
                    "view_id": req.view_id,
                })),
                helix_js::UiRequest::TermSave(req) => actions.push(json!({
                    "kind": "term_save",
                    "view_id": req.view_id,
                    "path": req.path,
                })),
                helix_js::UiRequest::TermResize(req) => actions.push(json!({
                    "kind": "term_resize",
                    "view_id": req.view_id,
                    "size": req.size,
                })),
                helix_js::UiRequest::TermClose(req) => actions.push(json!({
                    "kind": "term_close",
                    "view_id": req.view_id,
                })),
                helix_js::UiRequest::TermFeed(req) => actions.push(json!({
                    "kind": "term_feed",
                    "view_id": req.view_id,
                    "chunk": req.chunk,
                })),
                helix_js::UiRequest::OpenPicker(req) => {
                    let source = self
                        .plugin_name
                        .as_deref()
                        .map(|name| helix_protocol::protocol_picker_source(name, &req.source))
                        .unwrap_or(req.source);
                    actions.push(json!({
                        "kind": "open_picker",
                        "source": source,
                        "columns": req.columns,
                        "rows": req.rows,
                    }));
                }
                helix_js::UiRequest::ServerOp(req) => actions.push(json!({
                    "kind": "server_op",
                    "op": req.op,
                    "arg": req.arg,
                })),
                helix_js::UiRequest::SetRegister(req) => actions.push(json!({
                    "kind": "set_register",
                    "text": req.text,
                    "register": req.register,
                })),
                helix_js::UiRequest::ServerListRows(req) => actions.push(json!({
                    "kind": "server_rows",
                    "id": req.id,
                })),
                helix_js::UiRequest::ServerTask(req) => actions.push(json!({
                    "kind": "server_task",
                    "task_id": req.task_id,
                    "items": req.items,
                })),
                helix_js::UiRequest::Quit => actions.push(json!({ "kind": "quit" })),
                helix_js::UiRequest::ReloadPlugins => {
                    actions.push(json!({ "kind": "reload_plugins" }))
                }
                helix_js::UiRequest::BufferText(req) => {
                    self.pending_buffer_text.insert(req.promise);
                    actions.push(Self::buffer_text_action(&req));
                }
                helix_js::UiRequest::Watch(req) => actions.push(json!({
                    "kind": "watch",
                    "id": req.id,
                    "path": req.path,
                })),
                helix_js::UiRequest::Unwatch(req) => actions.push(json!({
                    "kind": "unwatch",
                    "id": req.id,
                })),
                _ => {}
            }
        }
        for req in self.host.take_native_commands() {
            let command_kind = match req.kind {
                helix_js::NativeCommandKind::Auto => "auto",
                helix_js::NativeCommandKind::Static => "static",
                helix_js::NativeCommandKind::Typed => "typed",
            };
            actions.push(json!({
                "kind": "native_command",
                "name": req.name,
                "args": req.args,
                "command_kind": command_kind,
                "raw": req.raw,
            }));
        }
        (keymaps, surfaces, actions)
    }

    /// Contract requests are synchronous, so resolve awaited process/fs work
    /// before collecting UI effects. Mirrors the host event-pump semantics for
    /// async picker item sources (`rg --files`) and filesystem helpers.
    fn settle_async_promises(&mut self) {
        let deadline = Instant::now() + Duration::from_millis(2000);
        loop {
            self.extract_buffer_text_requests();
            let st = self.host.state();
            let term_events = helix_js::drain_term_events_in(st);
            let async_events = helix_js::drain_async_events_in(st);
            let had_events = !term_events.is_empty() || !async_events.is_empty();
            for event in term_events {
                let id = match &event {
                    helix_js::TermEvent::Spawn(id, _)
                    | helix_js::TermEvent::Chunk(id, _)
                    | helix_js::TermEvent::Exit(id, _, _) => *id,
                };
                let _ = helix_js::resolve_term_event(st, id, event);
            }
            for event in async_events {
                let id = match &event {
                    helix_js::AsyncEvent::FsRead(id, _)
                    | helix_js::AsyncEvent::FsWrite(id, _)
                    | helix_js::AsyncEvent::FsStat(id, _)
                    | helix_js::AsyncEvent::FsGlob(id, _)
                    | helix_js::AsyncEvent::BufferText(id, _)
                    | helix_js::AsyncEvent::FsTree(id, _) => *id,
                };
                let _ = helix_js::resolve_async_event(st, id, event);
            }
            self.host.pump_jobs().ok();
            if !helix_js::has_pending_promises_except_in(
                self.host.state(),
                &self.pending_buffer_text,
            ) || Instant::now() >= deadline
            {
                break;
            }
            if !had_events {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    fn handle_server_rows_result(
        &mut self,
        id: RequestId,
        request_id: u64,
        rows: Vec<helix_protocol::ui::HelixServersSnapshot>,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let rows: Vec<helix_js::HelixServersSnapshot> = rows;
        if let Err(error) = helix_js::server_rows::deliver_in(self.host.state(), request_id, rows) {
            return Response::err(id, RpcError::new(ErrorCode::ScriptError, error.to_string()));
        }
        self.settle_async_promises();
        let messages = take_messages_in(self.host.state());
        let (keymaps, surfaces, actions) = self.take_ui_effects();
        Response::ok(
            id,
            json!({
                "messages": messages,
                "commands": self.commands_json(),
                "events": self.events_json(),
                "keymaps": keymaps,
                "surfaces": surfaces,
                "actions": actions,
                "providers": self.providers_json(),
                "keymap_scopes": self.keymap_scopes_json(),
                "statusline": self.statusline_registered(),
            }),
        )
    }

    fn handle_buffer_text_result(
        &mut self,
        id: RequestId,
        request_id: u64,
        text: Option<String>,
        error: Option<String>,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let result = if let Some(error) = error {
            Err(error)
        } else if let Some(text) = text {
            Ok(text)
        } else {
            Err("host returned no buffer text".to_string())
        };
        self.pending_buffer_text.remove(&request_id);
        if let Err(error) = helix_js::resolve_async_event(
            self.host.state(),
            request_id,
            helix_js::AsyncEvent::BufferText(request_id, result),
        ) {
            return Response::err(id, RpcError::new(ErrorCode::ScriptError, error.to_string()));
        }
        self.settle_async_promises();
        let messages = take_messages_in(self.host.state());
        let (keymaps, surfaces, actions) = self.take_ui_effects();
        Response::ok(
            id,
            json!({
                "messages": messages,
                "commands": self.commands_json(),
                "events": self.events_json(),
                "keymaps": keymaps,
                "surfaces": surfaces,
                "actions": actions,
                "providers": self.providers_json(),
                "keymap_scopes": self.keymap_scopes_json(),
                "statusline": self.statusline_registered(),
            }),
        )
    }

    fn handle_watch_event(
        &mut self,
        id: RequestId,
        watch_id: u64,
        changes: Vec<helix_protocol::WatchChange>,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let changes = changes
            .into_iter()
            .map(|change| helix_js::WatchChange {
                kind: change.kind,
                path: change.path,
            })
            .collect();
        if let Err(error) =
            helix_js::watch::deliver_watch_event_in(self.host.state(), watch_id, changes)
        {
            return Response::err(id, RpcError::new(ErrorCode::ScriptError, error.to_string()));
        }
        self.settle_async_promises();
        let messages = take_messages_in(self.host.state());
        let (keymaps, surfaces, actions) = self.take_ui_effects();
        Response::ok(
            id,
            json!({
                "messages": messages,
                "commands": self.commands_json(),
                "events": self.events_json(),
                "keymaps": keymaps,
                "surfaces": surfaces,
                "actions": actions,
                "providers": self.providers_json(),
                "keymap_scopes": self.keymap_scopes_json(),
                "statusline": self.statusline_registered(),
            }),
        )
    }

    fn handle_server_task_event(
        &mut self,
        id: RequestId,
        event: helix_protocol::ui::HelixServerTaskEvent,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let event: helix_js::ServerTaskEvent = event;
        if let Err(error) = helix_js::server_tasks::deliver_event_in(self.host.state(), event) {
            return Response::err(id, RpcError::new(ErrorCode::ScriptError, error.to_string()));
        }
        self.settle_async_promises();
        let messages = take_messages_in(self.host.state());
        let (keymaps, surfaces, actions) = self.take_ui_effects();
        Response::ok(
            id,
            json!({
                "messages": messages,
                "commands": self.commands_json(),
                "events": self.events_json(),
                "keymaps": keymaps,
                "surfaces": surfaces,
                "actions": actions,
                "providers": self.providers_json(),
                "keymap_scopes": self.keymap_scopes_json(),
                "statusline": self.statusline_registered(),
            }),
        )
    }

    fn handle_activate(
        &mut self,
        id: RequestId,
        reason: helix_protocol::ActivationReason,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let messages = take_messages_in(self.host.state());
        let (keymaps, surfaces, actions) = self.take_ui_effects();
        Response::ok(
            id,
            json!({
                "activated": true,
                "reason": reason,
                "messages": messages,
                "commands": self.commands_json(),
                "events": self.events_json(),
                "keymaps": keymaps,
                "surfaces": surfaces,
                "actions": actions,
                "providers": self.providers_json(),
                "keymap_scopes": self.keymap_scopes_json(),
                "statusline": self.statusline_registered(),
                "keymap_hint": self.keymap_hint_registered(),
                "prompt_render": helix_js::prompt_template::has_prompt_render_in(self.host.state()),
                "picker_render": helix_js::picker_template::has_picker_render_in(self.host.state()),
            }),
        )
    }

    fn handle_command(
        &mut self,
        id: RequestId,
        name: String,
        args: Vec<String>,
        context: Value,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let ctx = command_context_from_value(&context);
        helix_js::set_command_args(self.host.state(), args);
        let outcome = self.host.run_command(&name, &ctx);
        helix_js::clear_command_args(self.host.state());
        match outcome {
            Ok(handled) => {
                self.settle_async_promises();
                let messages = take_messages_in(self.host.state());
                let (keymaps, surfaces, actions) = self.take_ui_effects();
                Response::ok(
                    id,
                    json!({
                        "handled": handled,
                        "messages": messages,
                        "commands": self.commands_json(),
                        "events": self.events_json(),
                        "keymaps": keymaps,
                        "surfaces": surfaces,
                        "actions": actions,
                        "providers": self.providers_json(),
                        "keymap_scopes": self.keymap_scopes_json(),
                        "statusline": self.statusline_registered(),
                    }),
                )
            }
            Err(error) => {
                Response::err(id, RpcError::new(ErrorCode::ScriptError, error.to_string()))
            }
        }
    }

    fn handle_picker_action(
        &mut self,
        id: RequestId,
        source: String,
        payload: Vec<String>,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        helix_js::picker::invoke_action_in(self.host.state(), &source, &payload);
        self.settle_async_promises();
        let messages = take_messages_in(self.host.state());
        let (keymaps, surfaces, actions) = self.take_ui_effects();
        Response::ok(
            id,
            json!({
                "messages": messages,
                "commands": self.commands_json(),
                "events": self.events_json(),
                "keymaps": keymaps,
                "surfaces": surfaces,
                "actions": actions,
                "providers": self.providers_json(),
                "keymap_scopes": self.keymap_scopes_json(),
                "statusline": self.statusline_registered(),
            }),
        )
    }

    fn handle_picker_preview(
        &mut self,
        id: RequestId,
        source: String,
        payload: Vec<String>,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let preview = helix_js::picker::invoke_preview(self.host.state(), &source, &payload)
            .map(|(path, line)| json!({ "path": path, "line": line }));
        Response::ok(id, json!({ "preview": preview }))
    }

    fn handle_keymap_hint(
        &mut self,
        id: RequestId,
        title: String,
        mode: Option<String>,
        prefix: Option<String>,
        entries: Vec<Value>,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let entries: Vec<helix_js::KeymapHintEntry> = entries
            .iter()
            .filter_map(|entry| {
                let keys = entry.get("keys")?.as_str()?.to_string();
                let doc = entry
                    .get("doc")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let command = entry
                    .get("command")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let owner = entry
                    .get("owner")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let kind = match entry.get("kind").and_then(Value::as_str) {
                    Some("node") => "node",
                    Some("macro") => "macro",
                    Some("sequence") => "sequence",
                    _ => "command",
                };
                Some(helix_js::KeymapHintEntry {
                    keys,
                    doc,
                    command,
                    owner,
                    kind,
                })
            })
            .collect();
        let hint = helix_js::keymap_hint_ctx_in(
            self.host.state(),
            &title,
            mode.as_deref(),
            prefix.as_deref(),
            &entries,
        );
        self.settle_async_promises();
        let messages = take_messages_in(self.host.state());
        let (keymaps, surfaces, actions) = self.take_ui_effects();
        let hint = match hint {
            None => Value::Null,
            Some(helix_js::KeymapHint::Hide) => json!({ "kind": "hide" }),
            Some(helix_js::KeymapHint::Text { text, position }) => {
                json!({ "kind": "text", "text": text, "position": position })
            }
        };
        Response::ok(
            id,
            json!({
                "hint": hint,
                "messages": messages,
                "commands": self.commands_json(),
                "events": self.events_json(),
                "keymaps": keymaps,
                "surfaces": surfaces,
                "actions": actions,
                "providers": self.providers_json(),
                "keymap_scopes": self.keymap_scopes_json(),
                "statusline": self.statusline_registered(),
                "keymap_hint": self.keymap_hint_registered(),
            }),
        )
    }

    fn handle_close_surface(&mut self, id: RequestId, surface_id: u64) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        if helix_js::popup_exists_in(self.host.state(), surface_id) {
            if helix_js::panel_exists_in(self.host.state(), surface_id) {
                helix_js::close_panel_state_in(self.host.state(), surface_id);
            } else {
                let _ = helix_js::close_popup_in(self.host.state(), surface_id);
            }
        }
        self.surface_viewports.remove(&surface_id);
        self.surface_revisions.remove(&surface_id);
        self.settle_async_promises();
        let messages = take_messages_in(self.host.state());
        let (keymaps, surfaces, actions) = self.take_ui_effects();
        Response::ok(
            id,
            json!({
                "ok": true,
                "messages": messages,
                "keymaps": keymaps,
                "surfaces": surfaces,
                "actions": actions,
                "statusline": self.statusline_registered(),
            }),
        )
    }

    fn handle_template_render(
        &mut self,
        id: RequestId,
        kind: TemplateKind,
        state: Value,
    ) -> Response {
        match kind {
            TemplateKind::Prompt => self.handle_prompt_render(id, state),
            TemplateKind::Picker => self.handle_picker_render(id, state),
            TemplateKind::Statusline => self.handle_statusline(id, state),
            TemplateKind::KeymapHint => {
                let title = state
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let mode = state
                    .get("mode")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let prefix = state
                    .get("prefix")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let entries = state
                    .get("entries")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                self.handle_keymap_hint(id, title, mode, prefix, entries)
            }
        }
    }

    fn handle_prompt_render(&mut self, id: RequestId, state: Value) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let width = state.get("width").and_then(Value::as_u64).unwrap_or(80) as u16;
        let height = state.get("height").and_then(Value::as_u64).unwrap_or(24) as u16;
        let text = |key: &str| state.get(key).and_then(Value::as_str).map(str::to_string);
        let completions = state
            .get("completions")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| helix_js::prompt_template::PromptCompletion {
                        text: entry
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        style: entry
                            .get("style")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        doc: entry.get("doc").and_then(Value::as_str).map(str::to_string),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let selected = state
            .get("selected")
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let prompt_state = helix_js::prompt_template::PromptTemplateState {
            prefix: text("prefix").unwrap_or_default(),
            line: text("line").unwrap_or_default(),
            cursor: state.get("cursor").and_then(Value::as_u64).unwrap_or(0) as u16,
            suggestion: text("suggestion"),
            doc: text("doc"),
            completions,
            selected,
            width,
            height,
        };
        let content = helix_js::prompt_template::render_prompt_in(
            self.host.state(),
            &prompt_state,
            width,
            height,
        );
        let content = content.map(protocol_content_json).unwrap_or(Value::Null);
        Response::ok(id, json!({ "content": content }))
    }

    fn handle_picker_render(&mut self, id: RequestId, state: Value) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let width = state.get("width").and_then(Value::as_u64).unwrap_or(80) as u16;
        let height = state.get("height").and_then(Value::as_u64).unwrap_or(24) as u16;
        let text = |key: &str| state.get(key).and_then(Value::as_str).map(str::to_string);
        let count = |key: &str| state.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
        use helix_js::picker_template::{
            PickerHint, PickerRowKind, PickerRowMeta, PickerTemplateKind,
        };
        let picker_state = helix_js::picker_template::PickerTemplateState {
            kind: match text("kind").as_deref() {
                Some("ibuffer") => PickerTemplateKind::Ibuffer,
                _ => PickerTemplateKind::Picker,
            },
            title: text("title").unwrap_or_default(),
            query: text("query").unwrap_or_default(),
            prompt_cursor: count("prompt_cursor") as u16,
            matched: count("matched"),
            total: count("total"),
            cursor: count("cursor"),
            offset: count("offset"),
            running: state
                .get("running")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            preview: state
                .get("preview")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            rows: state
                .get("rows")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .map(|row| {
                            row.as_array()
                                .map(|cells| {
                                    cells
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_string)
                                        .collect()
                                })
                                .unwrap_or_default()
                        })
                        .collect()
                })
                .unwrap_or_default(),
            columns: state
                .get("columns")
                .and_then(Value::as_array)
                .map(|columns| {
                    columns
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            rows_meta: state
                .get("rows_meta")
                .and_then(Value::as_array)
                .map(|rows| {
                    rows.iter()
                        .map(|meta| PickerRowMeta {
                            kind: match meta.get("kind").and_then(Value::as_str) {
                                Some("group") => PickerRowKind::Group,
                                _ => PickerRowKind::Item,
                            },
                            group: meta
                                .get("group")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            selected: meta
                                .get("selected")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            marked: meta.get("marked").and_then(Value::as_bool).unwrap_or(false),
                            current: meta
                                .get("current")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            visible: meta
                                .get("visible")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            modified: meta
                                .get("modified")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                            collapsed: meta
                                .get("collapsed")
                                .and_then(Value::as_bool)
                                .unwrap_or(false),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            footer_left: text("footer_left").unwrap_or_default(),
            hints: state
                .get("hints")
                .and_then(Value::as_array)
                .map(|hints| {
                    hints
                        .iter()
                        .filter_map(|hint| {
                            Some(PickerHint {
                                keys: hint.get("keys")?.as_str()?.to_string(),
                                label: hint.get("label")?.as_str()?.to_string(),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
        let content = helix_js::picker_template::render_picker_in(
            self.host.state(),
            &picker_state,
            width,
            height,
        );
        let content = content.map(protocol_content_json).unwrap_or(Value::Null);
        Response::ok(id, json!({ "content": content }))
    }

    fn handle_pane_mode(&mut self, id: RequestId, snapshot: Value) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        helix_js::cache_pane_mode(self.host.state(), &snapshot.to_string());
        Response::ok(id, json!({ "ok": true }))
    }

    fn handle_surface_input(&mut self, id: RequestId, event: SurfaceInputEvent) -> Response {
        match event {
            SurfaceInputEvent::Key { event } => self.handle_ui_input(id, event),
            SurfaceInputEvent::Paste {
                surface_id,
                target,
                text,
            } => self.handle_ui_paste(id, surface_id, target, text),
            SurfaceInputEvent::Node {
                surface_id,
                target,
                event,
            } => {
                if !self.initialized {
                    return Response::err(
                        id,
                        RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
                    );
                }
                let key = if event == "press" {
                    None
                } else {
                    Some(event.as_str())
                };
                match helix_js::dispatch_node_event(self.host.state(), surface_id, &target, key) {
                    Ok(()) => {
                        self.settle_async_promises();
                        let messages = take_messages_in(self.host.state());
                        let (keymaps, surfaces, actions) = self.take_ui_effects();
                        Response::ok(
                            id,
                            json!({
                                "ok": true,
                                "messages": messages,
                                "commands": self.commands_json(),
                                "events": self.events_json(),
                                "keymaps": keymaps,
                                "surfaces": surfaces,
                                "actions": actions,
                                "providers": self.providers_json(),
                                "keymap_scopes": self.keymap_scopes_json(),
                                "statusline": self.statusline_registered(),
                                "outcome": "handled",
                            }),
                        )
                    }
                    Err(error) => {
                        Response::err(id, RpcError::new(ErrorCode::ScriptError, error.to_string()))
                    }
                }
            }
        }
    }

    fn handle_snapshot_delta(&mut self, id: RequestId, delta: SnapshotDelta) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        if matches!(delta.kind, ResourceKind::Registry) {
            return Response::err(
                id,
                RpcError::new(
                    ErrorCode::Unsupported,
                    "snapshot_delta Registry resources land in a later contract slice",
                ),
            );
        }
        let current = self
            .resource_revisions
            .get(&delta.kind)
            .copied()
            .unwrap_or(0);
        if delta.base_revision != current {
            return Response::err(
                id,
                RpcError::new(
                    ErrorCode::StaleRevision,
                    format!(
                        "snapshot_delta base_revision {} != published revision {current}",
                        delta.base_revision
                    ),
                ),
            );
        }
        let payload = delta.delta.to_string();
        let st = self.host.state();
        let published_kind = match delta.kind {
            ResourceKind::Buffer => {
                helix_js::cache_buffers(st, &payload);
                Some(helix_js::SnapshotKind::Buffers)
            }
            ResourceKind::Diagnostics => {
                helix_js::cache_diagnostics(st, &payload);
                Some(helix_js::SnapshotKind::Diagnostics)
            }
            ResourceKind::Layout => {
                helix_js::cache_layout(st, &payload);
                None
            }
            ResourceKind::Config => {
                helix_js::apply_plugin_overrides_in(st, &payload);
                None
            }
            ResourceKind::Registry => unreachable!("handled above"),
        };
        if let Some(kind) = published_kind {
            helix_js::set_snapshot_published_in(st, kind, delta.revision);
        }
        self.resource_revisions.insert(delta.kind, delta.revision);
        Response::ok(
            id,
            json!({
                "applied": true,
                "kind": delta.kind,
                "key": delta.key,
                "revision": delta.revision,
            }),
        )
    }

    fn handle_ui_input(&mut self, id: RequestId, event: helix_protocol::UiInputEvent) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let ctx = empty_command_context();
        // Native dialogs (`helix.dialog.*`) render and dispatch keys inside the
        // worker; forward the key before generic popup routing.
        let native_key = helix_js::PluginKey {
            name: event.key.clone(),
            shift: event.shift,
            ctrl: event.ctrl,
            alt: event.alt,
        };
        match helix_js::native_dialog_input_outcome_in(
            self.host.state(),
            event.surface_id,
            &native_key,
        ) {
            Ok(Some(outcome)) => {
                self.settle_async_promises();
                let messages = take_messages_in(self.host.state());
                let (keymaps, surfaces, actions) = self.take_ui_effects();
                return Response::ok(
                    id,
                    json!({
                        "ok": true,
                        "messages": messages,
                        "commands": self.commands_json(),
                        "events": self.events_json(),
                        "keymaps": keymaps,
                        "surfaces": surfaces,
                        "actions": actions,
                        "providers": self.providers_json(),
                        "keymap_scopes": self.keymap_scopes_json(),
                        "statusline": self.statusline_registered(),
                        "outcome": outcome,
                    }),
                );
            }
            Ok(None) => {}
            Err(error) => {
                return Response::err(id, RpcError::new(ErrorCode::ScriptError, error));
            }
        }
        // Real popup/panel surfaces registered in the worker route keys through
        // surface_key_dispatch / node callbacks instead of the generic component-event hook.
        if helix_js::popup_exists_in(self.host.state(), event.surface_id) {
            let is_panel = helix_js::panel_exists_in(self.host.state(), event.surface_id);
            let outcome = if let Some(target) = event.target.as_deref() {
                match node_input_outcome(self.host.state(), event.surface_id, target, &event.key) {
                    Ok(Some(outcome)) => outcome,
                    Ok(None) => {
                        let key = helix_js::PluginKey {
                            name: event.key.clone(),
                            shift: event.shift,
                            ctrl: event.ctrl,
                            alt: event.alt,
                        };
                        match surface_key_outcome(
                            self.host.state(),
                            event.surface_id,
                            is_panel,
                            &key,
                            &ctx,
                        ) {
                            Ok(outcome) => outcome,
                            Err(error) => {
                                return Response::err(
                                    id,
                                    RpcError::new(ErrorCode::ScriptError, error),
                                )
                            }
                        }
                    }
                    Err(error) => {
                        return Response::err(id, RpcError::new(ErrorCode::ScriptError, error))
                    }
                }
            } else if is_panel && !helix_js::panel_has_onkey_in(self.host.state(), event.surface_id)
            {
                "ignored"
            } else {
                let key = helix_js::PluginKey {
                    name: event.key.clone(),
                    shift: event.shift,
                    ctrl: event.ctrl,
                    alt: event.alt,
                };
                match surface_key_outcome(self.host.state(), event.surface_id, is_panel, &key, &ctx)
                {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        return Response::err(id, RpcError::new(ErrorCode::ScriptError, error))
                    }
                }
            };
            self.settle_async_promises();
            let messages = take_messages_in(self.host.state());
            let (keymaps, surfaces, actions) = self.take_ui_effects();
            return Response::ok(
                id,
                json!({
                    "ok": true,
                    "messages": messages,
                    "commands": self.commands_json(),
                    "events": self.events_json(),
                    "keymaps": keymaps,
                    "surfaces": surfaces,
                    "actions": actions,
                    "providers": self.providers_json(),
                    "keymap_scopes": self.keymap_scopes_json(),
                    "statusline": self.statusline_registered(),
                    "outcome": outcome,
                }),
            );
        }
        // Reuse the existing whitelisted `component-event` hook; the first JS
        // argument carries the JSON-encoded UiInputEvent and its string return
        // value maps to UiKeyOutcome (`close`/`ignored`/`pass` -> handled otherwise).
        let payload = serde_json::to_string(&event).unwrap_or_else(|_| "{}".into());
        let handlers = helix_js::event_handler_count_in(self.host.state(), "component-event");
        match helix_js::emit_event_outcome_in(
            self.host.state(),
            "component-event",
            &ctx,
            Some(&payload),
        ) {
            Ok(outcome) => {
                let outcome = if handlers == 0 {
                    "ignored"
                } else {
                    match outcome.as_deref() {
                        Some("close") => "close",
                        Some("ignored") | Some("pass") => "ignored",
                        _ => "handled",
                    }
                };
                self.settle_async_promises();
                let messages = take_messages_in(self.host.state());
                let (keymaps, surfaces, actions) = self.take_ui_effects();
                Response::ok(
                    id,
                    json!({
                        "ok": true,
                        "messages": messages,
                        "commands": self.commands_json(),
                        "events": self.events_json(),
                        "keymaps": keymaps,
                        "surfaces": surfaces,
                        "actions": actions,
                        "providers": self.providers_json(),
                        "keymap_scopes": self.keymap_scopes_json(),
                        "statusline": self.statusline_registered(),
                        "outcome": outcome,
                    }),
                )
            }
            Err(error) => {
                Response::err(id, RpcError::new(ErrorCode::ScriptError, error.to_string()))
            }
        }
    }

    fn handle_ui_paste(
        &mut self,
        id: RequestId,
        surface_id: u64,
        target: String,
        text: String,
    ) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let outcome = if helix_js::popup_exists_in(self.host.state(), surface_id)
            && helix_js::input_has_state_in(self.host.state(), surface_id, &target)
        {
            match helix_js::dispatch_input_paste(self.host.state(), surface_id, &target, &text) {
                Ok(()) => "handled",
                Err(error) => {
                    return Response::err(
                        id,
                        RpcError::new(ErrorCode::ScriptError, error.to_string()),
                    )
                }
            }
        } else {
            "ignored"
        };
        self.settle_async_promises();
        let messages = take_messages_in(self.host.state());
        let (keymaps, surfaces, actions) = self.take_ui_effects();
        Response::ok(
            id,
            json!({
                "ok": true,
                "messages": messages,
                "commands": self.commands_json(),
                "events": self.events_json(),
                "keymaps": keymaps,
                "surfaces": surfaces,
                "actions": actions,
                "providers": self.providers_json(),
                "keymap_scopes": self.keymap_scopes_json(),
                "statusline": self.statusline_registered(),
                "outcome": outcome,
            }),
        )
    }

    fn handle_event(&mut self, id: RequestId, name: String, payload: Value) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let ctx = empty_command_context();
        let extra = payload.as_str();
        if name == "pane-mode-change" {
            let mode = payload.as_str().unwrap_or("Normal");
            helix_js::emit_pane_mode_change_in(self.host.state(), mode);
            self.settle_async_promises();
            let messages = take_messages_in(self.host.state());
            let (keymaps, surfaces, actions) = self.take_ui_effects();
            return Response::ok(
                id,
                json!({
                    "ok": true,
                    "messages": messages,
                    "commands": self.commands_json(),
                    "events": self.events_json(),
                    "keymaps": keymaps,
                    "surfaces": surfaces,
                    "actions": actions,
                    "providers": self.providers_json(),
                    "keymap_scopes": self.keymap_scopes_json(),
                    "statusline": self.statusline_registered(),
                }),
            );
        }
        match self.host.emit_event(&name, &ctx, extra) {
            Ok(()) => {
                self.settle_async_promises();
                let messages = take_messages_in(self.host.state());
                let (keymaps, surfaces, actions) = self.take_ui_effects();
                Response::ok(
                    id,
                    json!({
                        "ok": true,
                        "messages": messages,
                        "commands": self.commands_json(),
                        "events": self.events_json(),
                        "keymaps": keymaps,
                        "surfaces": surfaces,
                        "actions": actions,
                        "providers": self.providers_json(),
                        "keymap_scopes": self.keymap_scopes_json(),
                        "statusline": self.statusline_registered(),
                    }),
                )
            }
            Err(error) => {
                Response::err(id, RpcError::new(ErrorCode::ScriptError, error.to_string()))
            }
        }
    }

    fn handle_statusline(&mut self, id: RequestId, context: Value) -> Response {
        if !self.initialized {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin not initialized"),
            );
        }
        let ctx = statusline_ctx_from_value(&context);
        let parts = helix_js::statusline_parts(self.host.state(), &ctx).map(|parts| {
            parts
                .into_iter()
                .map(|part| {
                    json!({
                        "text": part.text,
                        "style": part.style,
                        "zone": part.zone,
                    })
                })
                .collect::<Vec<_>>()
        });
        let replace = helix_js::statusline_replaces(self.host.state());
        let zones = helix_js::statusline_zones(self.host.state());
        Response::ok(
            id,
            json!({
                "parts": parts,
                "replace": replace,
                "zones": zones,
            }),
        )
    }

    fn handle_deactivate(&mut self, id: RequestId) -> Response {
        if self.initialized {
            if let Some(name) = self.plugin_name.clone() {
                unload_plugin(self.host.state(), &name);
            }
        }
        self.initialized = false;
        let messages = take_messages_in(self.host.state());
        Response::ok(id, json!({ "deactivated": true, "messages": messages }))
    }
}

impl Default for PluginWorker {
    fn default() -> Self {
        Self::new()
    }
}

fn node_input_outcome(
    st: &helix_js::host::HostState,
    surface_id: u64,
    target: &str,
    key: &str,
) -> Result<Option<&'static str>, String> {
    let has_input = helix_js::input_has_state_in(st, surface_id, target);
    let multiline = helix_js::input_is_multiline_in(st, surface_id, target);
    match key {
        "Click" => {
            helix_js::dispatch_node_event(st, surface_id, target, None)
                .map_err(|error| error.to_string())?;
            Ok(Some("handled"))
        }
        "Enter" => {
            if has_input && multiline {
                helix_js::dispatch_input_key(st, surface_id, target, key)
                    .map_err(|error| error.to_string())?;
            } else if has_input {
                helix_js::dispatch_node_event(st, surface_id, target, Some(key))
                    .map_err(|error| error.to_string())?;
            } else {
                helix_js::dispatch_node_event(st, surface_id, target, None)
                    .map_err(|error| error.to_string())?;
            }
            Ok(Some("handled"))
        }
        "Left" | "Right" | "Home" | "End" if has_input => {
            helix_js::dispatch_input_key(st, surface_id, target, key)
                .map_err(|error| error.to_string())?;
            Ok(Some("handled"))
        }
        "Up" | "Down" if has_input => {
            if multiline {
                helix_js::dispatch_input_key(st, surface_id, target, key)
                    .map_err(|error| error.to_string())?;
            } else {
                helix_js::dispatch_node_event(st, surface_id, target, Some(key))
                    .map_err(|error| error.to_string())?;
            }
            Ok(Some("handled"))
        }
        key if key.chars().count() == 1 || key == "Backspace" || key == "Delete" => {
            if has_input {
                helix_js::dispatch_input_key(st, surface_id, target, key)
                    .map_err(|error| error.to_string())?;
            } else {
                helix_js::dispatch_node_event(st, surface_id, target, Some(key))
                    .map_err(|error| error.to_string())?;
            }
            Ok(Some("handled"))
        }
        _ => Ok(None),
    }
}

fn surface_key_outcome(
    st: &helix_js::host::HostState,
    surface_id: u64,
    is_panel: bool,
    key: &helix_js::PluginKey,
    ctx: &CommandContext,
) -> Result<&'static str, String> {
    if is_panel && !helix_js::panel_has_onkey_in(st, surface_id) {
        return Ok("ignored");
    }
    match helix_js::dispatch_surface_key_in(st, surface_id, key, ctx) {
        Ok(helix_js::SurfaceKeyOutcome::Close) => Ok("close"),
        Ok(helix_js::SurfaceKeyOutcome::Handled) => Ok("handled"),
        Ok(helix_js::SurfaceKeyOutcome::Ignored) => Ok("ignored"),
        Err(error) => Err(error.to_string()),
    }
}

fn empty_command_context() -> CommandContext {
    CommandContext {
        path: None,
        text: String::new(),
        cursor: (0, 0),
        selection: ((0, 0), (0, 0)),
        docs: Vec::new(),
    }
}

fn statusline_ctx_from_value(value: &Value) -> helix_js::StatuslineCtx {
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
    let count = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
    let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    let cursor = value
        .get("cursor")
        .and_then(Value::as_array)
        .and_then(|cursor| {
            Some((
                cursor.first()?.as_u64()? as usize,
                cursor.get(1)?.as_u64()? as usize,
            ))
        })
        .unwrap_or((0, 0));
    helix_js::StatuslineCtx {
        path: text("path"),
        mode: text("mode").unwrap_or_else(|| "normal".into()),
        cursor,
        total_lines: count("total_lines"),
        diagnostics_error: count("diagnostics_error"),
        diagnostics_warning: count("diagnostics_warning"),
        window_mode: flag("window_mode"),
        active_leaf_type: text("active_leaf_type").unwrap_or_else(|| "editor".into()),
        active_leaf_path: text("active_leaf_path"),
        modified: flag("modified"),
        selections: count("selections"),
        selections_primary: count("selections_primary"),
        read_only: flag("read_only"),
        encoding: text("encoding").unwrap_or_else(|| "utf-8".into()),
        line_ending: text("line_ending").unwrap_or_else(|| "LF".into()),
        register: text("register"),
        primary_selection_length: count("primary_selection_length"),
        indent_style: text("indent_style").unwrap_or_default(),
        file_type: text("file_type"),
        cwd: text("cwd").unwrap_or_default(),
        code_action_hint: flag("code_action_hint"),
        workspace_diagnostics_error: count("workspace_diagnostics_error"),
        workspace_diagnostics_warning: count("workspace_diagnostics_warning"),
        workspace_diagnostics_info: count("workspace_diagnostics_info"),
        workspace_diagnostics_hint: count("workspace_diagnostics_hint"),
        spinner: text("spinner"),
        debug: text("debug"),
        git_branch: text("git_branch"),
        input_badges: text("input_badges").unwrap_or_default(),
        proc_stats: value.get("proc_stats").and_then(|stats| {
            if stats.is_null() {
                return None;
            }
            let cpu = stats.get("cpu_ms").and_then(Value::as_u64);
            let rss = stats.get("rss_kb").and_then(Value::as_u64);
            if cpu.is_none() && rss.is_none() {
                None
            } else {
                Some(helix_js::proc_stats::ProcStats {
                    cpu_ms: cpu,
                    rss_kb: rss,
                })
            }
        }),
        config_revision: value
            .get("config_revision")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        theme_revision: value
            .get("theme_revision")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    }
}

fn protocol_content_json(content: UiNode) -> Value {
    json!({ "kind": "node", "node": content })
}

fn script_from_config(config: &Value) -> Result<String, String> {
    if let Some(script) = config.get("script").and_then(Value::as_str) {
        return Ok(script.to_string());
    }
    if let Some(entry) = config.get("entry").and_then(Value::as_str) {
        return std::fs::read_to_string(entry)
            .map_err(|error| format!("failed to read plugin entry '{entry}': {error}"));
    }
    Err("init config must contain a string 'script' or 'entry' path".into())
}

fn command_context_from_value(value: &Value) -> CommandContext {
    let pair = |key: &str, fallback: (usize, usize)| -> (usize, usize) {
        let Some(array) = value.get(key).and_then(Value::as_array) else {
            return fallback;
        };
        let row = array
            .first()
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(fallback.0);
        let col = array
            .get(1)
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(fallback.1);
        (row, col)
    };
    let selection = value
        .get("selection")
        .and_then(Value::as_array)
        .filter(|a| a.len() == 2)
        .map(|a| {
            let read_pair = |v: &Value| {
                let arr = v.as_array();
                (
                    arr.and_then(|a| a.first())
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as usize,
                    arr.and_then(|a| a.get(1))
                        .and_then(Value::as_u64)
                        .unwrap_or(0) as usize,
                )
            };
            (read_pair(&a[0]), read_pair(&a[1]))
        })
        .unwrap_or(((0, 0), (0, 0)));
    let docs = value
        .get("docs")
        .and_then(Value::as_array)
        .map(|docs| {
            docs.iter()
                .filter_map(|doc| {
                    Some(DocSnapshot {
                        path: doc.get("path")?.as_str()?.to_string(),
                        text: doc
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    CommandContext {
        path: value
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_string),
        text: value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        cursor: pair("cursor", (0, 0)),
        selection,
        docs,
    }
}

const MAX_BROKER_FS_BYTES: usize = 4 * 1024 * 1024;
const MAX_BROKER_PROCESS_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const BROKER_PROCESS_TIMEOUT: Duration = Duration::from_secs(30);

struct LimitedProcessOutput {
    status: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

fn read_limited(mut stream: impl Read, limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if out.len() < limit {
                    let take = (limit - out.len()).min(n);
                    out.extend_from_slice(&buf[..take]);
                }
            }
        }
    }
    out
}

fn run_process_with_limits(
    mut command: Command,
    program: &str,
    timeout: Duration,
    max_output: usize,
) -> Result<LimitedProcessOutput, RpcError> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| {
        RpcError::new(
            ErrorCode::Internal,
            format!("process.run failed to start '{program}': {error}"),
        )
    })?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::Internal, "process.run stdout was not piped"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| RpcError::new(ErrorCode::Internal, "process.run stderr was not piped"))?;
    let limit = max_output.saturating_add(1);
    let stdout_reader = thread::spawn(move || read_limited(stdout, limit));
    let stderr_reader = thread::spawn(move || read_limited(stderr, limit));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RpcError::new(
                        ErrorCode::Timeout,
                        format!("process.run timed out after {timeout:?}"),
                    ));
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RpcError::new(
                    ErrorCode::Internal,
                    format!("process.run wait failed for '{program}': {error}"),
                ));
            }
        }
    };
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    if stdout.len() > max_output || stderr.len() > max_output {
        return Err(RpcError::new(
            ErrorCode::InvalidParams,
            format!("process.run output exceeds {max_output} bytes"),
        ));
    }
    Ok(LimitedProcessOutput {
        status: status.code(),
        stdout,
        stderr,
    })
}

/// Host-side capability broker for protocol `PluginCall`s.
///
/// Permissions are enforced fail-closed from the host descriptor; undeclared
/// capabilities return `ErrorCode::CapabilityDenied` before any I/O or process
/// execution happens. UI/config/state calls are rejected until Phase 5D.
pub struct CapabilityBroker {
    plugin: PluginDescriptor,
    /// Keyed UI surfaces by `(kind, surface_id)`; each frame is diffed to patches.
    ui_surfaces: std::collections::HashMap<(u8, u64), UiProxySurface>,
    config: Value,
    snapshots: std::collections::HashMap<SnapshotKind, Value>,
    keymap_bindings: Vec<KeymapBinding>,
    subscriptions: Vec<Subscription>,
    surface_decls: std::collections::HashMap<u64, SurfaceDecl>,
    surface_revisions: std::collections::HashMap<u64, u64>,
    revisions: std::collections::HashMap<String, u64>,
    pending_edits: Vec<EditProposal>,
    logs: Vec<(LogLevel, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapBinding {
    pub mode: String,
    pub key: String,
    pub command: String,
}

/// Host-side keyed UI surface that diffs each frame into incremental patches.
pub struct UiProxySurface {
    surface_id: u64,
    revision: u64,
    root: Option<UiNode>,
}

impl UiProxySurface {
    pub fn new(surface_id: u64) -> Self {
        Self {
            surface_id,
            revision: 0,
            root: None,
        }
    }

    pub fn apply_frame(&mut self, root: Option<UiNode>) -> UiPatchBatch {
        self.revision = self.revision.saturating_add(1);
        let batch = diff_frame(
            self.surface_id,
            self.revision,
            self.root.as_ref(),
            root.as_ref(),
        );
        self.root = root;
        batch
    }
}

impl CapabilityBroker {
    pub fn new(plugin: PluginDescriptor) -> Self {
        Self::with_config(plugin, json!({}))
    }

    pub fn with_config(plugin: PluginDescriptor, config: Value) -> Self {
        Self {
            plugin,
            ui_surfaces: std::collections::HashMap::new(),
            config,
            snapshots: std::collections::HashMap::new(),
            keymap_bindings: Vec::new(),
            subscriptions: Vec::new(),
            surface_decls: std::collections::HashMap::new(),
            surface_revisions: std::collections::HashMap::new(),
            revisions: std::collections::HashMap::new(),
            pending_edits: Vec::new(),
            logs: Vec::new(),
        }
    }

    pub fn set_snapshot(&mut self, kind: SnapshotKind, data: Value) {
        self.snapshots.insert(kind, data);
    }

    pub fn keymap_bindings(&self) -> &[KeymapBinding] {
        &self.keymap_bindings
    }

    pub fn descriptor(&self) -> &PluginDescriptor {
        &self.plugin
    }

    pub fn subscriptions(&self) -> &[Subscription] {
        &self.subscriptions
    }

    pub fn set_revision(&mut self, doc_id: impl Into<String>, revision: u64) {
        self.revisions.insert(doc_id.into(), revision);
    }

    pub fn take_pending_edits(&mut self) -> Vec<EditProposal> {
        std::mem::take(&mut self.pending_edits)
    }

    pub fn logs(&self) -> &[(LogLevel, String)] {
        &self.logs
    }

    pub fn dispatch(&mut self, call: PluginCall) -> Result<Value, RpcError> {
        match call {
            PluginCall::CapRequest { capability, .. } => {
                if self.plugin.permissions.allows(capability) {
                    Ok(json!({ "allowed": true }))
                } else {
                    Err(self.denied(capability, "cap.request"))
                }
            }
            PluginCall::FsRead { path } => {
                self.require(Capability::FsRead, "fs.read")?;
                let metadata = std::fs::metadata(&path).map_err(|error| {
                    RpcError::new(
                        ErrorCode::Internal,
                        format!("fs.read failed for '{path}': {error}"),
                    )
                })?;
                if metadata.len() > MAX_BROKER_FS_BYTES as u64 {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        format!(
                            "fs.read '{path}' exceeds {MAX_BROKER_FS_BYTES} bytes (got {} bytes)",
                            metadata.len()
                        ),
                    ));
                }
                let content = std::fs::read_to_string(&path).map_err(|error| {
                    RpcError::new(
                        ErrorCode::Internal,
                        format!("fs.read failed for '{path}': {error}"),
                    )
                })?;
                Ok(json!({ "content": content }))
            }
            PluginCall::FsWrite { path, content } => {
                self.require(Capability::FsWrite, "fs.write")?;
                let bytes = content.len();
                if bytes > MAX_BROKER_FS_BYTES {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        format!(
                            "fs.write '{path}' exceeds {MAX_BROKER_FS_BYTES} bytes (got {bytes} bytes)"
                        ),
                    ));
                }
                std::fs::write(&path, content).map_err(|error| {
                    RpcError::new(
                        ErrorCode::Internal,
                        format!("fs.write failed for '{path}': {error}"),
                    )
                })?;
                Ok(json!({ "bytes": bytes }))
            }
            PluginCall::ProcessRun { argv, cwd } => {
                self.require(Capability::Process, "process.run")?;
                let Some(program) = argv.first() else {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "process.run requires a non-empty argv",
                    ));
                };
                let mut command = std::process::Command::new(program);
                command.args(&argv[1..]);
                if let Some(cwd) = cwd {
                    command.current_dir(cwd);
                }
                let output = run_process_with_limits(
                    command,
                    program,
                    BROKER_PROCESS_TIMEOUT,
                    MAX_BROKER_PROCESS_OUTPUT_BYTES,
                )?;
                Ok(json!({
                    "status": output.status,
                    "stdout": String::from_utf8_lossy(&output.stdout),
                    "stderr": String::from_utf8_lossy(&output.stderr),
                }))
            }
            PluginCall::KeymapBind { mode, key, command } => {
                self.handle_keymap_bind(mode, key, command)
            }
            PluginCall::ConfigGet { path } => Ok(json!({
                "value": config_value_at(&self.config, path.as_deref())
            })),
            PluginCall::Subscribe { subscriptions } => {
                for subscription in subscriptions {
                    if !self.subscriptions.contains(&subscription) {
                        self.subscriptions.push(subscription);
                    }
                }
                Ok(json!({ "subscribed": self.subscriptions.len() }))
            }
            PluginCall::Unsubscribe { subscriptions } => {
                self.subscriptions
                    .retain(|existing| !subscriptions.contains(existing));
                Ok(json!({ "subscribed": self.subscriptions.len() }))
            }
            PluginCall::EditPropose { proposal } => {
                self.require(Capability::Editor, "edit.propose")?;
                let Some(&current) = self.revisions.get(&proposal.doc_id) else {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        format!("edit.propose: unknown document '{}'", proposal.doc_id),
                    ));
                };
                ensure_edit_revision(&proposal, current)?;
                let proposal_id = self.pending_edits.len() as u64;
                self.revisions
                    .insert(proposal.doc_id.clone(), current.saturating_add(1));
                self.pending_edits.push(proposal);
                Ok(json!({ "queued": true, "proposal_id": proposal_id }))
            }
            PluginCall::SurfaceDeclare { surface } => {
                if surface
                    .title
                    .as_deref()
                    .is_some_and(|title| title.len() > 256)
                {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "surface.declare title exceeds 256 bytes",
                    ));
                }
                self.surface_decls.insert(surface.surface_id, surface);
                Ok(json!({ "declared": true }))
            }
            PluginCall::SurfaceUpdate {
                surface_id,
                revision,
                tree,
            } => {
                helix_protocol::ui::validate_ui_tree(&tree)
                    .map_err(|message| RpcError::new(ErrorCode::InvalidParams, message))?;
                let kind = self
                    .surface_decls
                    .get(&surface_id)
                    .map(|decl| if decl.panel { 1 } else { 0 })
                    .unwrap_or(0);
                self.handle_surface_update(surface_id, revision, kind, tree)
            }
            PluginCall::Log { level, message } => {
                if message.len() > 4096 {
                    return Err(RpcError::new(
                        ErrorCode::InvalidParams,
                        "log message exceeds 4096 bytes",
                    ));
                }
                self.logs.push((level, message));
                Ok(json!({ "logged": true }))
            }
        }
    }

    fn handle_keymap_bind(
        &mut self,
        mode: String,
        key: String,
        command: String,
    ) -> Result<Value, RpcError> {
        if !matches!(mode.as_str(), "normal" | "insert" | "select") {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                format!("keymap.bind: invalid mode '{mode}'"),
            ));
        }
        if key.trim().is_empty() || command.trim().is_empty() {
            return Err(RpcError::new(
                ErrorCode::InvalidParams,
                "keymap.bind: key and command must be non-empty",
            ));
        }
        if let Some(existing) = self
            .keymap_bindings
            .iter_mut()
            .find(|binding| binding.mode == mode && binding.key == key)
        {
            existing.command = command;
        } else {
            self.keymap_bindings
                .push(KeymapBinding { mode, key, command });
        }
        Ok(json!({ "bound": true }))
    }

    fn handle_surface_update(
        &mut self,
        surface_id: u64,
        revision: u64,
        kind: u8,
        tree: UiNode,
    ) -> Result<Value, RpcError> {
        let last = self
            .surface_revisions
            .get(&surface_id)
            .copied()
            .unwrap_or(0);
        if revision != 0 && revision <= last {
            return Err(RpcError::new(
                ErrorCode::StaleRevision,
                format!(
                    "surface.update revision {revision} is stale for surface {surface_id} (current {last})"
                ),
            ));
        }
        if revision != 0 {
            self.surface_revisions.insert(surface_id, revision);
        }
        self.handle_ui_frame(kind, json!({ "surface_id": surface_id, "node": tree }))
    }

    fn handle_ui_frame(&mut self, kind: u8, request: Value) -> Result<Value, RpcError> {
        let surface_id = request
            .get("surface_id")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    "ui frame requires numeric 'surface_id'",
                )
            })?;
        let next = match request.get("node") {
            Some(value) if !value.is_null() => Some(
                serde_json::from_value::<UiNode>(value.clone()).map_err(|error| {
                    RpcError::new(
                        ErrorCode::InvalidParams,
                        format!("invalid ui node: {error}"),
                    )
                })?,
            ),
            _ => None,
        };
        let surface = self
            .ui_surfaces
            .entry((kind, surface_id))
            .or_insert_with(|| UiProxySurface::new(surface_id));
        let batch = surface.apply_frame(next);
        serde_json::to_value(batch)
            .map_err(|error| RpcError::new(ErrorCode::Internal, error.to_string()))
    }

    fn require(&self, capability: Capability, method: &str) -> Result<(), RpcError> {
        if self.plugin.permissions.allows(capability) {
            Ok(())
        } else {
            Err(self.denied(capability, method))
        }
    }

    fn denied(&self, capability: Capability, method: &str) -> RpcError {
        RpcError::new(
            ErrorCode::CapabilityDenied,
            format!(
                "plugin '{}' lacks capability {capability:?} for {method}",
                self.plugin.name
            ),
        )
    }
}

fn config_value_at(config: &Value, path: Option<&str>) -> Value {
    let Some(path) = path.filter(|p| !p.is_empty()) else {
        return config.clone();
    };
    let mut current = config;
    for segment in path.split('.') {
        let Some(next) = current.get(segment) else {
            return Value::Null;
        };
        current = next;
    }
    current.clone()
}

/// Host-side handle to one plugin instance over either transport.
///
/// Both transports carry the same `HostCall` messages; `InProcess` runs the
/// worker on the caller thread and cannot enforce a timeout or contain a hung
/// loop (matching the contract: only `process` promises crash/timeout isolation).
pub struct PluginHost {
    backend: PluginHostBackend,
}

enum PluginHostBackend {
    Process(IsolatedPluginHost),
    InProcess(InProcessPluginHost),
}

impl PluginHost {
    pub fn for_runtime(runtime: RuntimeKind, label: impl Into<String>) -> Self {
        Self::for_runtime_with_wake(runtime, label, None)
    }

    pub fn for_runtime_with_wake(
        runtime: RuntimeKind,
        label: impl Into<String>,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        match runtime {
            RuntimeKind::InProcess => Self {
                backend: PluginHostBackend::InProcess(InProcessPluginHost::new(label, wake)),
            },
            RuntimeKind::Process => Self {
                backend: PluginHostBackend::Process(IsolatedPluginHost::spawn_with_wake(
                    label.into(),
                    wake,
                )),
            },
        }
    }

    pub fn request(&mut self, call: HostCall, timeout: Duration) -> Response {
        match &mut self.backend {
            PluginHostBackend::Process(host) => host.request(call, timeout),
            PluginHostBackend::InProcess(host) => host.request(call, timeout),
        }
    }

    /// Send a request without waiting for its response. Responses are drained
    /// via [`PluginHost::poll_responses`].
    pub fn request_async(&mut self, call: HostCall) -> Result<RequestId, RpcError> {
        match &mut self.backend {
            PluginHostBackend::Process(host) => host.request_async(call),
            PluginHostBackend::InProcess(host) => host.request_async(call),
        }
    }

    /// Drain any responses that have already arrived, without blocking.
    pub fn poll_responses(&mut self) -> Vec<Response> {
        match &mut self.backend {
            PluginHostBackend::Process(host) => host.poll_responses(),
            PluginHostBackend::InProcess(host) => host.poll_responses(),
        }
    }

    /// Wait up to `timeout` for a specific async response without abandoning
    /// the request or marking the host dead on a short wait.
    pub fn wait_response(&mut self, id: RequestId, timeout: Duration) -> Option<Response> {
        match &mut self.backend {
            PluginHostBackend::Process(host) => host.wait_response(id, timeout),
            PluginHostBackend::InProcess(host) => host.wait_response(id, timeout),
        }
    }

    /// Abandon the worker after a timeout or protocol failure.
    pub fn mark_dead(&mut self) {
        match &mut self.backend {
            PluginHostBackend::Process(host) => host.mark_dead(),
            PluginHostBackend::InProcess(host) => host.mark_dead(),
        }
    }

    pub fn init(&mut self, plugin: PluginDescriptor, config: Value, timeout: Duration) -> Response {
        match &mut self.backend {
            PluginHostBackend::Process(host) => host.init(plugin, config, timeout),
            PluginHostBackend::InProcess(host) => host.init(plugin, config, timeout),
        }
    }

    pub fn command(
        &mut self,
        name: impl Into<String>,
        args: Vec<String>,
        context: Value,
        timeout: Duration,
    ) -> Response {
        match &mut self.backend {
            PluginHostBackend::Process(host) => host.command(name, args, context, timeout),
            PluginHostBackend::InProcess(host) => host.command(name, args, context, timeout),
        }
    }

    pub fn event(
        &mut self,
        name: impl Into<String>,
        payload: Value,
        timeout: Duration,
    ) -> Response {
        match &mut self.backend {
            PluginHostBackend::Process(host) => host.event(name, payload, timeout),
            PluginHostBackend::InProcess(host) => host.event(name, payload, timeout),
        }
    }

    pub fn deactivate(&mut self, timeout: Duration) -> Response {
        match &mut self.backend {
            PluginHostBackend::Process(host) => host.deactivate(timeout),
            PluginHostBackend::InProcess(host) => host.deactivate(timeout),
        }
    }
}

/// Synchronous in-process transport: same messages as the worker thread, no IPC.
pub struct InProcessPluginHost {
    next_id: RequestId,
    worker: PluginWorker,
    alive: bool,
    queued: VecDeque<(RequestId, HostCall)>,
    ready: VecDeque<Response>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl InProcessPluginHost {
    pub fn new(_label: impl Into<String>, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        Self {
            next_id: 1,
            worker: PluginWorker::new(),
            alive: true,
            queued: VecDeque::new(),
            ready: VecDeque::new(),
            wake,
        }
    }

    fn dispatch_queued(&mut self) {
        while let Some((id, call)) = self.queued.pop_front() {
            if !self.alive {
                self.queued.clear();
                return;
            }
            let response = self.dispatch(id, call);
            self.ready.push_back(response);
        }
    }

    fn dispatch(&mut self, id: RequestId, call: HostCall) -> Response {
        if !self.alive {
            return Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin host is not running"),
            );
        }
        let worker = &mut self.worker;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            worker.handle(HostRequest::new(id, call))
        }));
        match result {
            Ok((response, stop)) => {
                if stop {
                    self.alive = false;
                }
                response
            }
            Err(_) => {
                self.alive = false;
                Response::err(
                    id,
                    RpcError::new(ErrorCode::ScriptError, "plugin panicked in-process"),
                )
            }
        }
    }

    pub fn request(&mut self, call: HostCall, timeout: Duration) -> Response {
        let _ = timeout;
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.dispatch(id, call)
    }

    /// Queue a request for the next `poll_responses` / `wait_response` call.
    /// Execution stays on the caller thread, so an in-process plugin can still
    /// block the poller; only the process transport contains hung plugins.
    pub fn request_async(&mut self, call: HostCall) -> Result<RequestId, RpcError> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        if !self.alive {
            return Err(RpcError::new(
                ErrorCode::NotRunning,
                "plugin host is not running",
            ));
        }
        self.queued.push_back((id, call));
        if let Some(wake) = &self.wake {
            wake();
        }
        Ok(id)
    }

    pub fn poll_responses(&mut self) -> Vec<Response> {
        self.dispatch_queued();
        self.ready.drain(..).collect()
    }

    pub fn wait_response(&mut self, id: RequestId, _timeout: Duration) -> Option<Response> {
        self.dispatch_queued();
        let pos = self.ready.iter().position(|response| response.id == id)?;
        self.ready.remove(pos)
    }

    pub fn mark_dead(&mut self) {
        self.alive = false;
        self.queued.clear();
        self.ready.clear();
    }

    pub fn init(&mut self, plugin: PluginDescriptor, config: Value, timeout: Duration) -> Response {
        self.request(
            HostCall::Init {
                protocol_version: PROTOCOL_VERSION,
                plugin,
                config,
            },
            timeout,
        )
    }

    pub fn activate(
        &mut self,
        reason: helix_protocol::ActivationReason,
        timeout: Duration,
    ) -> Response {
        self.request(HostCall::Activate { reason }, timeout)
    }

    pub fn command(
        &mut self,
        name: impl Into<String>,
        args: Vec<String>,
        context: Value,
        timeout: Duration,
    ) -> Response {
        self.request(
            HostCall::Command {
                name: name.into(),
                args,
                context,
            },
            timeout,
        )
    }

    pub fn event(
        &mut self,
        name: impl Into<String>,
        payload: Value,
        timeout: Duration,
    ) -> Response {
        self.request(
            HostCall::Event {
                name: name.into(),
                payload,
            },
            timeout,
        )
    }

    pub fn deactivate(&mut self, timeout: Duration) -> Response {
        let response = self.request(HostCall::Deactivate { timeout_ms: 2000 }, timeout);
        self.alive = false;
        response
    }
}

/// Main-thread handle to an isolated plugin worker thread (test/dev fallback).
struct ThreadPluginHost {
    next_id: RequestId,
    request_tx: Option<Sender<HostRequest>>,
    response_rx: Receiver<Response>,
    join: Option<JoinHandle<()>>,
    alive: bool,
    label: String,
    pending_responses: HashMap<RequestId, Response>,
    async_ids: Arc<Mutex<HashSet<RequestId>>>,
}

impl ThreadPluginHost {
    fn spawn_with_wake(label: String, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        let (request_tx, request_rx) = mpsc::channel();
        let (response_tx, response_rx) = mpsc::channel();
        let async_ids = Arc::new(Mutex::new(HashSet::new()));
        let thread_async_ids = Arc::clone(&async_ids);
        let join = thread::Builder::new()
            .name(format!("helix-plugin-{label}"))
            .spawn(move || {
                let mut worker = PluginWorker::new();
                worker_loop(&mut worker, request_rx, response_tx, wake, thread_async_ids);
            })
            .ok();
        Self {
            next_id: 1,
            request_tx: Some(request_tx),
            response_rx,
            join,
            alive: true,
            label,
            pending_responses: HashMap::new(),
            async_ids,
        }
    }

    #[cfg(test)]
    fn spawn_with(
        label: String,
        body: impl FnOnce(Receiver<HostRequest>, Sender<Response>) + Send + 'static,
    ) -> Self {
        let (request_tx, request_rx) = mpsc::channel();
        let (response_tx, response_rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name(format!("helix-plugin-{label}"))
            .spawn(move || body(request_rx, response_tx))
            .ok();
        Self {
            next_id: 1,
            request_tx: Some(request_tx),
            response_rx,
            join,
            alive: true,
            label,
            pending_responses: HashMap::new(),
            async_ids: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn is_alive(&self) -> bool {
        self.alive
    }

    fn send_call(&mut self, call: HostCall, is_async: bool) -> Result<RequestId, Response> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        if !self.alive {
            return Err(Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin host is not running"),
            ));
        }
        let Some(tx) = self.request_tx.clone() else {
            self.alive = false;
            return Err(Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin host is not running"),
            ));
        };
        if tx.send(HostRequest::new(id, call)).is_err() {
            self.mark_dead();
            return Err(Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin host disconnected"),
            ));
        }
        if is_async {
            if let Ok(mut ids) = self.async_ids.lock() {
                ids.insert(id);
            }
        }
        Ok(id)
    }

    pub fn request_async(&mut self, call: HostCall) -> Result<RequestId, RpcError> {
        self.send_call(call, true).map_err(|response| {
            response
                .error
                .unwrap_or_else(|| RpcError::new(ErrorCode::Internal, "plugin host send failed"))
        })
    }

    pub fn poll_responses(&mut self) -> Vec<Response> {
        let mut out: Vec<Response> = self
            .pending_responses
            .drain()
            .map(|(_, response)| response)
            .collect();
        loop {
            let next = self.response_rx.try_recv();
            match next {
                Ok(response) => out.push(response),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.mark_dead();
                    break;
                }
            }
        }
        out
    }

    pub fn request(&mut self, call: HostCall, timeout: Duration) -> Response {
        let id = match self.send_call(call, false) {
            Ok(id) => id,
            Err(response) => return response,
        };
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(response) = self.pending_responses.remove(&id) {
                return response;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.mark_dead();
                return Response::err(
                    id,
                    RpcError::new(
                        ErrorCode::Timeout,
                        format!("plugin host timed out after {timeout:?}"),
                    ),
                );
            }
            match self.response_rx.recv_timeout(remaining) {
                Ok(response) if response.id == id => return response,
                Ok(response) => {
                    self.pending_responses.insert(response.id, response);
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.mark_dead();
                    return Response::err(
                        id,
                        RpcError::new(
                            ErrorCode::Timeout,
                            format!("plugin host timed out after {timeout:?}"),
                        ),
                    );
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.mark_dead();
                    return Response::err(
                        id,
                        RpcError::new(ErrorCode::NotRunning, "plugin host disconnected"),
                    );
                }
            }
        }
    }

    pub fn wait_response(&mut self, id: RequestId, timeout: Duration) -> Option<Response> {
        if let Some(response) = self.pending_responses.remove(&id) {
            return Some(response);
        }
        let deadline = Instant::now() + timeout;
        loop {
            if !self.alive {
                return None;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            match self.response_rx.recv_timeout(remaining) {
                Ok(response) if response.id == id => return Some(response),
                Ok(response) => {
                    self.pending_responses.insert(response.id, response);
                }
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => {
                    self.mark_dead();
                    return None;
                }
            }
        }
    }

    pub fn init(&mut self, plugin: PluginDescriptor, config: Value, timeout: Duration) -> Response {
        self.request(
            HostCall::Init {
                protocol_version: PROTOCOL_VERSION,
                plugin,
                config,
            },
            timeout,
        )
    }

    pub fn activate(
        &mut self,
        reason: helix_protocol::ActivationReason,
        timeout: Duration,
    ) -> Response {
        self.request(HostCall::Activate { reason }, timeout)
    }

    pub fn command(
        &mut self,
        name: impl Into<String>,
        args: Vec<String>,
        context: Value,
        timeout: Duration,
    ) -> Response {
        self.request(
            HostCall::Command {
                name: name.into(),
                args,
                context,
            },
            timeout,
        )
    }

    pub fn event(
        &mut self,
        name: impl Into<String>,
        payload: Value,
        timeout: Duration,
    ) -> Response {
        self.request(
            HostCall::Event {
                name: name.into(),
                payload,
            },
            timeout,
        )
    }

    pub fn deactivate(&mut self, timeout: Duration) -> Response {
        let response = self.request(HostCall::Deactivate { timeout_ms: 2000 }, timeout);
        self.mark_dead();
        response
    }

    fn mark_dead(&mut self) {
        self.alive = false;
        self.request_tx = None;
        // Never block the caller joining a potentially hung worker; dropping detaches it.
        self.join.take();
    }
}

impl Drop for ThreadPluginHost {
    fn drop(&mut self) {
        self.alive = false;
        self.request_tx = None;
    }
}

enum HostEvent {
    Response(Response),
    Disconnected(String),
}

/// Real subprocess transport: one `helix-plugin-host` (or `hx` in plugin-host
/// mode) child per plugin. A hung worker is killed and reaped on timeout/drop,
/// so a runaway JS loop cannot leak threads or keep consuming CPU.
struct ProcessPluginHost {
    next_id: RequestId,
    request_tx: Option<Sender<HostRequest>>,
    response_rx: Receiver<HostEvent>,
    child: Option<Child>,
    reader: Option<JoinHandle<()>>,
    writer: Option<JoinHandle<()>>,
    alive: bool,
    label: String,
    pending_responses: HashMap<RequestId, Response>,
    async_ids: Arc<Mutex<HashSet<RequestId>>>,
    dead_reason: Option<String>,
}

impl ProcessPluginHost {
    fn dead(label: String, reason: String) -> Self {
        let (_request_tx, _) = mpsc::channel::<HostRequest>();
        let (_response_tx, response_rx) = mpsc::channel::<HostEvent>();
        Self {
            next_id: 1,
            request_tx: None,
            response_rx,
            child: None,
            reader: None,
            writer: None,
            alive: false,
            label,
            pending_responses: HashMap::new(),
            async_ids: Arc::new(Mutex::new(HashSet::new())),
            dead_reason: Some(reason),
        }
    }

    fn spawn(
        label: String,
        mut command: Command,
        wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> std::io::Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        let mut child = command.spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("plugin host stdin unavailable"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("plugin host stdout unavailable"))?;

        let (request_tx, request_rx) = mpsc::channel::<HostRequest>();
        let (response_tx, response_rx) = mpsc::channel::<HostEvent>();
        let async_ids = Arc::new(Mutex::new(HashSet::new()));

        let writer_response = response_tx.clone();
        let writer = match thread::Builder::new()
            .name(format!("helix-plugin-stdin-{label}"))
            .spawn(move || {
                let mut stdin = stdin;
                for request in request_rx {
                    let id = request.id;
                    let encoded = match encode_frame(&request) {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            let _ = writer_response.send(HostEvent::Response(Response::err(
                                id,
                                RpcError::new(ErrorCode::InvalidParams, error.to_string()),
                            )));
                            continue;
                        }
                    };
                    let write_result = stdin
                        .write_all(&encoded)
                        .and_then(|_| stdin.write_all(b"\n"))
                        .and_then(|_| stdin.flush());
                    if let Err(error) = write_result {
                        let _ = writer_response.send(HostEvent::Response(Response::err(
                            id,
                            RpcError::new(
                                ErrorCode::NotRunning,
                                format!("failed to write to plugin host: {error}"),
                            ),
                        )));
                        let _ = writer_response.send(HostEvent::Disconnected(format!(
                            "plugin host stdin closed: {error}"
                        )));
                        break;
                    }
                }
            }) {
            Ok(join) => join,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };

        let reader_async_ids = Arc::clone(&async_ids);
        let reader_wake = wake;
        let reader_tx = response_tx.clone();
        let reader = match thread::Builder::new()
            .name(format!("helix-plugin-stdout-{label}"))
            .spawn(move || {
                let mut stdout = BufReader::new(stdout);
                let mut buf = Vec::new();
                let limit = MAX_FRAME_BYTES.saturating_add(2);
                loop {
                    buf.clear();
                    let read = {
                        let mut limited = (&mut stdout).take(limit as u64);
                        limited.read_until(b'\n', &mut buf)
                    };
                    let n = match read {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(error) => {
                            let _ = reader_tx.send(HostEvent::Disconnected(format!(
                                "plugin host read failed: {error}"
                            )));
                            break;
                        }
                    };
                    if !buf.ends_with(b"\n") && n >= limit {
                        let _ = reader_tx.send(HostEvent::Disconnected(format!(
                            "plugin host response exceeds {MAX_FRAME_BYTES} bytes"
                        )));
                        break;
                    }
                    if buf.last() == Some(&b'\n') {
                        buf.pop();
                        if buf.last() == Some(&b'\r') {
                            buf.pop();
                        }
                    }
                    if buf.is_empty() {
                        continue;
                    }
                    if buf.len() > MAX_FRAME_BYTES {
                        let _ = reader_tx.send(HostEvent::Disconnected(format!(
                            "plugin host response exceeds {MAX_FRAME_BYTES} bytes"
                        )));
                        break;
                    }
                    let response: Response = match decode_frame(&buf) {
                        Ok(response) => response,
                        Err(error) => {
                            let _ = reader_tx.send(HostEvent::Disconnected(format!(
                                "invalid response from plugin host: {error}"
                            )));
                            break;
                        }
                    };
                    let id = response.id;
                    if reader_tx.send(HostEvent::Response(response)).is_err() {
                        break;
                    }
                    notify_async_wake(&reader_wake, &reader_async_ids, id);
                }
            }) {
            Ok(join) => join,
            Err(error) => {
                drop(request_tx);
                let _ = child.kill();
                let _ = child.wait();
                let _ = writer.join();
                return Err(error);
            }
        };

        Ok(Self {
            next_id: 1,
            request_tx: Some(request_tx),
            response_rx,
            child: Some(child),
            reader: Some(reader),
            writer: Some(writer),
            alive: true,
            label,
            pending_responses: HashMap::new(),
            async_ids,
            dead_reason: None,
        })
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn is_alive(&self) -> bool {
        self.alive
    }

    fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }

    fn send_call(&mut self, call: HostCall, is_async: bool) -> Result<RequestId, Response> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        if !self.alive {
            return Err(Response::err(
                id,
                RpcError::new(
                    ErrorCode::NotRunning,
                    self.dead_reason
                        .clone()
                        .unwrap_or_else(|| "plugin host is not running".into()),
                ),
            ));
        }
        let Some(tx) = self.request_tx.clone() else {
            self.mark_dead();
            return Err(Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin host is not running"),
            ));
        };
        if tx.send(HostRequest::new(id, call)).is_err() {
            self.mark_dead();
            return Err(Response::err(
                id,
                RpcError::new(ErrorCode::NotRunning, "plugin host disconnected"),
            ));
        }
        if is_async {
            if let Ok(mut ids) = self.async_ids.lock() {
                ids.insert(id);
            }
        }
        Ok(id)
    }

    fn request_async(&mut self, call: HostCall) -> Result<RequestId, RpcError> {
        self.send_call(call, true).map_err(|response| {
            response
                .error
                .unwrap_or_else(|| RpcError::new(ErrorCode::Internal, "plugin host send failed"))
        })
    }

    fn poll_responses(&mut self) -> Vec<Response> {
        let mut out: Vec<Response> = self
            .pending_responses
            .drain()
            .map(|(_, response)| response)
            .collect();
        loop {
            match self.response_rx.try_recv() {
                Ok(HostEvent::Response(response)) => out.push(response),
                Ok(HostEvent::Disconnected(reason)) => {
                    self.dead_reason = Some(reason);
                    self.mark_dead();
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.mark_dead();
                    break;
                }
            }
        }
        out
    }

    fn request(&mut self, call: HostCall, timeout: Duration) -> Response {
        let id = match self.send_call(call, false) {
            Ok(id) => id,
            Err(response) => return response,
        };
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(response) = self.pending_responses.remove(&id) {
                return response;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.mark_dead();
                return Response::err(
                    id,
                    RpcError::new(
                        ErrorCode::Timeout,
                        format!("plugin host timed out after {timeout:?}"),
                    ),
                );
            }
            match self.response_rx.recv_timeout(remaining) {
                Ok(HostEvent::Response(response)) if response.id == id => return response,
                Ok(HostEvent::Response(response)) => {
                    self.pending_responses.insert(response.id, response);
                }
                Ok(HostEvent::Disconnected(reason)) => {
                    self.dead_reason = Some(reason.clone());
                    self.mark_dead();
                    return Response::err(id, RpcError::new(ErrorCode::NotRunning, reason));
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.mark_dead();
                    return Response::err(
                        id,
                        RpcError::new(
                            ErrorCode::Timeout,
                            format!("plugin host timed out after {timeout:?}"),
                        ),
                    );
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.mark_dead();
                    return Response::err(
                        id,
                        RpcError::new(ErrorCode::NotRunning, "plugin host disconnected"),
                    );
                }
            }
        }
    }

    fn wait_response(&mut self, id: RequestId, timeout: Duration) -> Option<Response> {
        if let Some(response) = self.pending_responses.remove(&id) {
            return Some(response);
        }
        let deadline = Instant::now() + timeout;
        loop {
            if !self.alive {
                return None;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            match self.response_rx.recv_timeout(remaining) {
                Ok(HostEvent::Response(response)) if response.id == id => return Some(response),
                Ok(HostEvent::Response(response)) => {
                    self.pending_responses.insert(response.id, response);
                }
                Ok(HostEvent::Disconnected(reason)) => {
                    self.dead_reason = Some(reason);
                    self.mark_dead();
                    return None;
                }
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => {
                    self.mark_dead();
                    return None;
                }
            }
        }
    }

    fn init(&mut self, plugin: PluginDescriptor, config: Value, timeout: Duration) -> Response {
        self.request(
            HostCall::Init {
                protocol_version: PROTOCOL_VERSION,
                plugin,
                config,
            },
            timeout,
        )
    }

    fn activate(
        &mut self,
        reason: helix_protocol::ActivationReason,
        timeout: Duration,
    ) -> Response {
        self.request(HostCall::Activate { reason }, timeout)
    }

    fn command(
        &mut self,
        name: impl Into<String>,
        args: Vec<String>,
        context: Value,
        timeout: Duration,
    ) -> Response {
        self.request(
            HostCall::Command {
                name: name.into(),
                args,
                context,
            },
            timeout,
        )
    }

    fn event(&mut self, name: impl Into<String>, payload: Value, timeout: Duration) -> Response {
        self.request(
            HostCall::Event {
                name: name.into(),
                payload,
            },
            timeout,
        )
    }

    fn deactivate(&mut self, timeout: Duration) -> Response {
        let response = self.request(HostCall::Deactivate { timeout_ms: 2000 }, timeout);
        self.mark_dead();
        response
    }

    fn mark_dead(&mut self) {
        self.alive = false;
        self.request_tx = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for ProcessPluginHost {
    fn drop(&mut self) {
        self.mark_dead();
    }
}

/// Main-thread handle to a plugin worker. The production host runs a real
/// subprocess; test harnesses that have no `hx`/`helix-plugin-host` wrapper
/// fall back to the thread transport.
pub struct IsolatedPluginHost {
    backend: IsolatedBackend,
}

enum IsolatedBackend {
    Process(ProcessPluginHost),
    Thread(ThreadPluginHost),
}

impl IsolatedPluginHost {
    pub fn spawn(label: impl Into<String>) -> Self {
        Self::spawn_with_wake(label.into(), None)
    }

    /// Start a subprocess worker from an explicit executable. Primarily used by
    /// integration tests where `CARGO_BIN_EXE_helix-plugin-host` is available.
    pub fn spawn_process_with_binary(
        label: impl Into<String>,
        binary: impl AsRef<Path>,
    ) -> std::io::Result<Self> {
        let label = label.into();
        let binary = binary.as_ref();
        let mut command = Command::new(binary);
        command.env("HELIX_PLUGIN_HOST_MODE", "1");
        let host = ProcessPluginHost::spawn(label, command, None)?;
        Ok(Self {
            backend: IsolatedBackend::Process(host),
        })
    }

    fn spawn_with_wake(label: String, wake: Option<Arc<dyn Fn() + Send + Sync>>) -> Self {
        if let Some((command, path)) = plugin_host_command() {
            match ProcessPluginHost::spawn(label.clone(), command, wake.clone()) {
                Ok(host) => {
                    return Self {
                        backend: IsolatedBackend::Process(host),
                    }
                }
                Err(error) => {
                    eprintln!(
                        "helix-plugin-host: failed to start isolated worker '{label}' from {}: {error}",
                        path.display()
                    );
                    return Self {
                        backend: IsolatedBackend::Process(ProcessPluginHost::dead(
                            label,
                            format!("failed to start plugin host process: {error}"),
                        )),
                    };
                }
            }
        }
        if !is_test_harness() {
            eprintln!(
                "helix-plugin-host: no helix-plugin-host executable found; falling back to worker thread for '{label}' (no process isolation)"
            );
        }
        Self {
            backend: IsolatedBackend::Thread(ThreadPluginHost::spawn_with_wake(label, wake)),
        }
    }

    #[cfg(test)]
    fn spawn_with(
        label: String,
        body: impl FnOnce(Receiver<HostRequest>, Sender<Response>) + Send + 'static,
    ) -> Self {
        Self {
            backend: IsolatedBackend::Thread(ThreadPluginHost::spawn_with(label, body)),
        }
    }

    pub fn label(&self) -> &str {
        match &self.backend {
            IsolatedBackend::Process(host) => host.label(),
            IsolatedBackend::Thread(host) => host.label(),
        }
    }

    pub fn is_alive(&self) -> bool {
        match &self.backend {
            IsolatedBackend::Process(host) => host.is_alive(),
            IsolatedBackend::Thread(host) => host.is_alive(),
        }
    }

    /// PID of the isolated worker process, or `None` for the thread fallback.
    pub fn pid(&self) -> Option<u32> {
        match &self.backend {
            IsolatedBackend::Process(host) => host.pid(),
            IsolatedBackend::Thread(_) => None,
        }
    }

    pub fn request_async(&mut self, call: HostCall) -> Result<RequestId, RpcError> {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.request_async(call),
            IsolatedBackend::Thread(host) => host.request_async(call),
        }
    }

    pub fn poll_responses(&mut self) -> Vec<Response> {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.poll_responses(),
            IsolatedBackend::Thread(host) => host.poll_responses(),
        }
    }

    pub fn request(&mut self, call: HostCall, timeout: Duration) -> Response {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.request(call, timeout),
            IsolatedBackend::Thread(host) => host.request(call, timeout),
        }
    }

    pub fn wait_response(&mut self, id: RequestId, timeout: Duration) -> Option<Response> {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.wait_response(id, timeout),
            IsolatedBackend::Thread(host) => host.wait_response(id, timeout),
        }
    }

    pub fn mark_dead(&mut self) {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.mark_dead(),
            IsolatedBackend::Thread(host) => host.mark_dead(),
        }
    }

    pub fn init(&mut self, plugin: PluginDescriptor, config: Value, timeout: Duration) -> Response {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.init(plugin, config, timeout),
            IsolatedBackend::Thread(host) => host.init(plugin, config, timeout),
        }
    }

    pub fn activate(
        &mut self,
        reason: helix_protocol::ActivationReason,
        timeout: Duration,
    ) -> Response {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.activate(reason, timeout),
            IsolatedBackend::Thread(host) => host.activate(reason, timeout),
        }
    }

    pub fn command(
        &mut self,
        name: impl Into<String>,
        args: Vec<String>,
        context: Value,
        timeout: Duration,
    ) -> Response {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.command(name, args, context, timeout),
            IsolatedBackend::Thread(host) => host.command(name, args, context, timeout),
        }
    }

    pub fn event(
        &mut self,
        name: impl Into<String>,
        payload: Value,
        timeout: Duration,
    ) -> Response {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.event(name, payload, timeout),
            IsolatedBackend::Thread(host) => host.event(name, payload, timeout),
        }
    }

    pub fn deactivate(&mut self, timeout: Duration) -> Response {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.deactivate(timeout),
            IsolatedBackend::Thread(host) => host.deactivate(timeout),
        }
    }
}

impl Drop for IsolatedPluginHost {
    fn drop(&mut self) {
        match &mut self.backend {
            IsolatedBackend::Process(host) => host.mark_dead(),
            IsolatedBackend::Thread(host) => {
                host.alive = false;
                host.request_tx = None;
            }
        }
    }
}

fn plugin_host_binary_name() -> &'static str {
    if cfg!(windows) {
        "helix-plugin-host.exe"
    } else {
        "helix-plugin-host"
    }
}

fn plugin_host_command() -> Option<(Command, PathBuf)> {
    let make = |path: &Path| {
        let mut command = Command::new(path);
        command.env("HELIX_PLUGIN_HOST_MODE", "1");
        (command, path.to_path_buf())
    };

    if let Some(path) = std::env::var_os("HELIX_PLUGIN_HOST_BIN") {
        let path = PathBuf::from(path);
        return Some(make(&path));
    }

    if let Ok(current) = std::env::current_exe() {
        let name = current
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let is_helix_self = matches!(name.as_str(), "hx" | "hx.exe" | "helix" | "helix.exe");
        let is_plugin_host = matches!(name.as_str(), "helix-plugin-host" | "helix-plugin-host.exe");
        if (is_helix_self || is_plugin_host) && current.is_file() {
            return Some(make(&current));
        }
        if let Some(parent) = current.parent() {
            let sibling = parent.join(plugin_host_binary_name());
            if sibling.is_file() {
                return Some(make(&sibling));
            }
        }
    }

    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(plugin_host_binary_name());
            if candidate.is_file() {
                return Some(make(&candidate));
            }
        }
    }
    None
}

fn is_test_harness() -> bool {
    std::env::current_exe()
        .ok()
        .map(|path| {
            path.components()
                .any(|component| component.as_os_str() == "deps")
        })
        .unwrap_or(false)
}

fn notify_async_wake(
    wake: &Option<Arc<dyn Fn() + Send + Sync>>,
    async_ids: &Arc<Mutex<HashSet<RequestId>>>,
    id: RequestId,
) {
    let Some(wake) = wake else {
        return;
    };
    let was_async = async_ids
        .lock()
        .map(|mut ids| ids.remove(&id))
        .unwrap_or(false);
    if was_async {
        wake();
    }
}

fn worker_loop(
    worker: &mut PluginWorker,
    rx: Receiver<HostRequest>,
    tx: Sender<Response>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    async_ids: Arc<Mutex<HashSet<RequestId>>>,
) {
    while let Ok(request) = rx.recv() {
        let id = request.id;
        let outcome = catch_unwind(AssertUnwindSafe(|| worker.handle(request)));
        match outcome {
            Ok((response, shutdown)) => {
                let send_failed = tx.send(response).is_err();
                notify_async_wake(&wake, &async_ids, id);
                if send_failed || shutdown {
                    break;
                }
            }
            Err(_) => {
                let _ = tx.send(Response::err(
                    id,
                    RpcError::new(ErrorCode::Internal, "plugin worker panicked"),
                ));
                notify_async_wake(&wake, &async_ids, id);
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_protocol::UiNodeKind;
    use helix_protocol::{ActivationReason, RuntimeKind};
    use std::time::Duration;

    fn descriptor() -> PluginDescriptor {
        descriptor_named("demo")
    }

    fn descriptor_named(name: &str) -> PluginDescriptor {
        PluginDescriptor {
            name: name.into(),
            version: Some("0.1".into()),
            main: None,
            runtime: Some(RuntimeKind::Process),
            permissions: Default::default(),
        }
    }

    #[test]
    fn isolated_worker_roundtrip_and_shutdown() {
        let mut host = IsolatedPluginHost::spawn("demo");
        let resp = host.init(
            descriptor(),
            json!({
                "script": r#"
                    helix.register_command("ping", () => { helix.echo("pong"); });
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let init = resp.result.expect("init result");
        assert!(
            init["commands"]
                .as_array()
                .unwrap()
                .iter()
                .any(|cmd| cmd["name"] == "ping"),
            "init must advertise registered commands: {init}"
        );
        let resp = host.activate(ActivationReason::Startup, Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
        let activated = resp.result.expect("activate result");
        assert_eq!(activated["activated"], true);
        assert!(
            activated["commands"]
                .as_array()
                .is_some_and(|commands| commands.iter().any(|command| command["name"] == "ping")),
            "activate must return registered contributions: {activated}"
        );

        let resp = host.command("ping", Vec::new(), json!({}), Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
        let result = resp.result.expect("result");
        assert_eq!(result["handled"], true);
        assert_eq!(result["messages"], json!(["pong"]));

        let resp = host.command("missing", Vec::new(), json!({}), Duration::from_secs(5));
        assert_eq!(resp.result.unwrap()["handled"], false);

        let resp = host.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
        assert!(!host.is_alive());
        let after = host.command("ping", Vec::new(), json!({}), Duration::from_secs(1));
        assert_eq!(after.error.unwrap().code, ErrorCode::NotRunning);
    }

    #[test]
    fn inprocess_async_requests_are_queued_until_polled() {
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let woken_thread = Arc::clone(&woken);
        let mut host = PluginHost::for_runtime_with_wake(
            RuntimeKind::InProcess,
            "inproc-async",
            Some(Arc::new(move || {
                woken_thread.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            })),
        );
        let resp = host.init(
            descriptor_named("inproc-async"),
            json!({ "script": r#"helix.register_command("noop", () => {});"# }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let id = host
            .request_async(HostCall::Command {
                name: "noop".into(),
                args: Vec::new(),
                context: json!({}),
            })
            .expect("queued request");
        assert_eq!(woken.load(std::sync::atomic::Ordering::SeqCst), 1);
        let responses = host.poll_responses();
        assert_eq!(responses.len(), 1);
        assert_eq!(responses[0].id, id);
        assert!(responses[0].error.is_none(), "{responses:?}");

        let id = host
            .request_async(HostCall::Command {
                name: "noop".into(),
                args: Vec::new(),
                context: json!({}),
            })
            .expect("queued request for wait");
        let response = host
            .wait_response(id, Duration::from_secs(1))
            .expect("wait_response dispatches queued request");
        assert!(response.error.is_none(), "{response:?}");
    }

    #[test]
    fn async_request_polls_response_and_wakes() {
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let woken_thread = Arc::clone(&woken);
        let mut host = PluginHost::for_runtime_with_wake(
            RuntimeKind::Process,
            "async-demo",
            Some(Arc::new(move || {
                woken_thread.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            })),
        );
        let resp = host.init(
            descriptor(),
            json!({
                "script": r#"
                    helix.register_command("noop", () => {});
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = host.request(
            HostCall::Activate {
                reason: ActivationReason::Startup,
            },
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let id = host
            .request_async(HostCall::Command {
                name: "noop".into(),
                args: Vec::new(),
                context: json!({}),
            })
            .expect("async send");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut response = None;
        while Instant::now() < deadline {
            for resp in host.poll_responses() {
                if resp.id == id {
                    response = Some(resp);
                }
            }
            if response.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let response = response.expect("async command response");
        assert!(response.error.is_none(), "{response:?}");
        assert!(
            woken.load(std::sync::atomic::Ordering::SeqCst) >= 1,
            "async response must wake the host loop"
        );
    }

    #[test]
    fn command_roundtrip_latency_stays_within_budget() {
        let mut host = IsolatedPluginHost::spawn("latency");
        let resp = host.init(
            descriptor(),
            json!({
                "script": r#"
                    helix.register_command("noop", () => {});
                    helix.register_command("echo", () => { helix.echo("ok"); });
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");

        for _ in 0..20 {
            let resp = host.command("noop", Vec::new(), json!({}), Duration::from_secs(5));
            assert!(resp.error.is_none(), "{resp:?}");
        }
        let iterations = 200;
        let mut samples = Vec::with_capacity(iterations);
        for _ in 0..iterations {
            let start = std::time::Instant::now();
            let resp = host.command("noop", Vec::new(), json!({}), Duration::from_secs(5));
            assert!(resp.error.is_none(), "{resp:?}");
            samples.push(start.elapsed());
        }
        samples.sort_unstable();
        let p50 = samples[iterations / 2];
        let p95 = samples[iterations * 95 / 100];
        let max = *samples.last().unwrap();
        eprintln!(
            "command round-trip latency (n={iterations}): p50={p50:?} p95={p95:?} max={max:?}"
        );
        assert!(
            p95 <= Duration::from_millis(25),
            "command RPC p95 {p95:?} exceeded 25ms budget (p50={p50:?}, max={max:?})"
        );
        let resp = host.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
    }

    #[test]
    fn command_timeout_marks_worker_dead_without_blocking_caller() {
        let mut host = IsolatedPluginHost::spawn_with("slow-command".into(), |rx, tx| {
            let request = rx.recv().unwrap();
            std::thread::sleep(Duration::from_millis(250));
            let _ = tx.send(Response::ok(request.id, json!({})));
        });
        let resp = host.command("hang", Vec::new(), json!({}), Duration::from_millis(30));
        assert_eq!(resp.error.unwrap().code, ErrorCode::Timeout);
        assert!(!host.is_alive());
        let after = host.command("hang", Vec::new(), json!({}), Duration::from_millis(30));
        assert_eq!(after.error.unwrap().code, ErrorCode::NotRunning);
    }

    #[test]
    fn worker_returns_declarative_keymap_requests() {
        let mut host = IsolatedPluginHost::spawn("keymaps");
        let resp = host.init(
            descriptor(),
            json!({
                "script": r#"
                    helix.register_command("bind", () => {
                        helix.map("normal", "space b", "demo.run", { doc: "bind demo" });
                    });
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = host.command("bind", Vec::new(), json!({}), Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
        let result = resp.result.expect("result");
        let keymaps = result["keymaps"].as_array().expect("keymaps array");
        assert_eq!(keymaps.len(), 1, "{result}");
        assert_eq!(keymaps[0]["mode"], "normal");
        assert_eq!(keymaps[0]["key"], "space b");
        assert_eq!(keymaps[0]["command"], "demo.run");
        assert_eq!(keymaps[0]["doc"], "bind demo");
        assert_eq!(keymaps[0]["unbind"], false);
        // Drained once: a following command does not replay the same binding.
        let resp = host.command("bind", Vec::new(), json!({}), Duration::from_secs(5));
        assert_eq!(resp.result.unwrap()["keymaps"].as_array().unwrap().len(), 1);
        let resp = host.command(
            "noop-does-not-exist",
            Vec::new(),
            json!({}),
            Duration::from_secs(5),
        );
        assert!(resp.result.unwrap()["keymaps"]
            .as_array()
            .unwrap()
            .is_empty());
        let resp = host.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
    }

    #[test]
    fn ui_input_reports_handler_outcome() {
        let mut host = IsolatedPluginHost::spawn("outcome");
        let resp = host.init(
            descriptor(),
            json!({
                "script": r#"
                    helix.on("component-event", (kind) => {
                        const e = JSON.parse(kind);
                        if (e.key === "x") return "pass";
                        if (e.key === "c") return "close";
                        return "handled";
                    });
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let event = |key: &str| helix_protocol::UiInputEvent {
            surface_id: 3,
            target: None,
            key: key.into(),
            shift: false,
            ctrl: false,
            alt: false,
        };
        let resp = host.request(
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Key { event: event("a") },
            },
            Duration::from_secs(5),
        );
        assert_eq!(resp.result.unwrap()["outcome"], "handled");
        let resp = host.request(
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Key { event: event("x") },
            },
            Duration::from_secs(5),
        );
        assert_eq!(resp.result.unwrap()["outcome"], "ignored");
        let resp = host.request(
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Key { event: event("c") },
            },
            Duration::from_secs(5),
        );
        assert_eq!(resp.result.unwrap()["outcome"], "close");
        let resp = host.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");

        // No component-event handler => ignored (host may pass the key through).
        let mut bare = IsolatedPluginHost::spawn("no-handler");
        let resp = bare.init(descriptor(), json!({"script": "1"}), Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = bare.request(
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Key { event: event("a") },
            },
            Duration::from_secs(5),
        );
        assert_eq!(resp.result.unwrap()["outcome"], "ignored");
        let resp = bare.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
    }

    #[test]
    fn declarative_templates_register_and_render_on_both_transports() {
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "template-demo");
            let resp = host.init(
                descriptor_named("template-demo"),
                json!({
                    "script": r#"
                        definePlugin({
                            name: "template-demo",
                            templates: {
                                prompt(ctx, plugin) {
                                    return plugin.el("text", "TPL:" + ctx.line);
                                },
                            },
                        });
                    "#
                }),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            assert_eq!(
                resp.result.expect("init result")["prompt_render"],
                true,
                "{runtime:?}"
            );
            let resp = host.request(
                HostCall::TemplateRender {
                    kind: TemplateKind::Prompt,
                    state: json!({"width": 20, "height": 3, "line": "spli"}),
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = resp.result.expect("prompt result");
            assert_eq!(result["content"]["kind"], "node", "{runtime:?}: {result}");
            assert_eq!(
                result["content"]["node"]["text"], "TPL:spli",
                "{runtime:?}: {result}"
            );
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn worker_statusline_hook_returns_parts_replace_and_zones() {
        let mut host = IsolatedPluginHost::spawn("statusline");
        let resp = host.init(
            descriptor_named("test-statusline"),
            json!({
                "script": r#"
                    definePlugin({ name: "test-statusline", templates: { statusline: { view: (ctx) => [
                        { text: ctx.mode },
                        { text: ctx.path || "-", style: "ui.text", zone: "right" },
                    ], options: { replace: true, zones: [2, 0, 1] } } } });
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        assert_eq!(resp.result.unwrap()["statusline"], true);

        let resp = host.request(
            HostCall::TemplateRender {
                kind: TemplateKind::Statusline,
                state: json!({"mode": "insert", "path": "a.rs", "cwd": "proj"}),
            },
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let result = resp.result.expect("statusline result");
        let parts = result["parts"].as_array().expect("parts");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["text"], "insert");
        assert!(parts[0]["style"].is_null());
        assert_eq!(parts[1]["text"], "a.rs");
        assert_eq!(parts[1]["style"], "ui.text");
        assert_eq!(parts[1]["zone"], "right");
        assert_eq!(result["replace"], true);
        assert_eq!(result["zones"], json!([2, 0, 1]));
        let resp = host.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");

        // No hook registered => null parts and replace stays false.
        let mut bare = IsolatedPluginHost::spawn("bare-statusline");
        let resp = bare.init(descriptor(), json!({"script": "1"}), Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
        assert_eq!(resp.result.unwrap()["statusline"], false);
        let resp = bare.request(
            HostCall::TemplateRender {
                kind: TemplateKind::Statusline,
                state: json!({"mode": "normal"}),
            },
            Duration::from_secs(5),
        );
        let result = resp.result.unwrap();
        assert!(result["parts"].is_null());
        assert_eq!(result["replace"], false);
        assert_eq!(result["zones"], json!([1, 1, 1]));
        let resp = bare.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
    }

    #[test]
    fn worker_captures_open_surface_and_renders_keyed_tree() {
        let mut host = IsolatedPluginHost::spawn("surface");
        let resp = host.init(
            descriptor(),
            json!({
                "script": r#"
                    helix.register_command("open", () => {
                        __helix_open_surface("popup", {
                            width: 30,
                            height: 6,
                            position: "center",
                            layer: "proxy-layer",
                            render: () => helix.el("col", [
                                helix.el("text", "hello-proxy"),
                                helix.el("button", "Go", { id: "go" }),
                                helix.el("input", { id: "inp", value: "v" }),
                            ], { gap: 1 }),
                        });
                    });
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = host.command("open", Vec::new(), json!({}), Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
        let result = resp.result.expect("command result");
        let surfaces = result["surfaces"].as_array().expect("surfaces");
        assert_eq!(surfaces.len(), 1, "{result}");
        let surface = &surfaces[0];
        assert_eq!(surface["kind"], "popup");
        assert_eq!(surface["width"], 30);
        assert_eq!(surface["height"], 6);
        assert_eq!(surface["center"], true);
        assert_eq!(surface["layer"], "proxy-layer");
        let id = surface["id"].as_u64().expect("surface id");

        let resp = host.request(
            HostCall::SurfaceViewport {
                surface_id: id,
                width: 30,
                height: 6,
                focus: None,
            },
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let result = resp.result.expect("render result");
        let node = &result["node"];
        assert_eq!(node["key"], "root");
        assert_eq!(node["type"], "col");
        let children = node["children"].as_array().expect("children");
        assert_eq!(children.len(), 3, "{node}");
        assert_eq!(children[0]["key"], "root/0");
        assert_eq!(children[0]["type"], "text");
        assert_eq!(children[0]["text"], "hello-proxy");
        assert_eq!(children[1]["key"], "go");
        assert_eq!(children[1]["type"], "button");
        assert_eq!(children[1]["label"], "Go");
        assert_eq!(children[2]["key"], "inp");
        assert_eq!(children[2]["type"], "input");
        assert_eq!(children[2]["value"], "v");
        let resp = host.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
    }

    #[test]
    fn worker_edits_input_node_and_handles_paste() {
        let mut host = IsolatedPluginHost::spawn("input-node");
        let resp = host.init(
            descriptor(),
            json!({
                "script": r#"
                    helix.register_command("open", () => {
                        __helix_open_surface("popup", {
                            width: 20,
                            height: 4,
                            render: () => helix.el("input", {
                                id: "inp",
                                value: "",
                                onChange: (v) => helix.echo("CH:" + v),
                            }),
                            onKey: () => "handled",
                        });
                    });
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = host.command("open", Vec::new(), json!({}), Duration::from_secs(5));
        let result = resp.result.expect("open result");
        let id = result["surfaces"][0]["id"].as_u64().expect("surface id");
        // First render parses the input node and initializes its state.
        let resp = host.request(
            HostCall::SurfaceViewport {
                surface_id: id,
                width: 20,
                height: 4,
                focus: Some("inp".into()),
            },
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        assert_eq!(resp.result.unwrap()["node"]["key"], "inp");

        let resp = host.request(
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Key {
                    event: helix_protocol::UiInputEvent {
                        surface_id: id,
                        target: Some("inp".into()),
                        key: "a".into(),
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                },
            },
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let result = resp.result.unwrap();
        assert_eq!(result["outcome"], "handled");
        assert_eq!(result["messages"], json!(["CH:a"]));

        let resp = host.request(
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Paste {
                    surface_id: id,
                    target: "inp".into(),
                    text: "bc".into(),
                },
            },
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let result = resp.result.unwrap();
        assert_eq!(result["outcome"], "handled");
        assert_eq!(result["messages"], json!(["CH:abc"]));

        let resp = host.request(
            HostCall::SurfaceViewport {
                surface_id: id,
                width: 20,
                height: 4,
                focus: Some("inp".into()),
            },
            Duration::from_secs(5),
        );
        let result = resp.result.unwrap();
        assert_eq!(result["node"]["key"], "inp");
        assert_eq!(result["node"]["value"], "abc");
        let resp = host.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
    }

    #[test]
    fn worker_panel_routes_onkey_and_ignores_without_handler() {
        let mut host = IsolatedPluginHost::spawn("panel-keys");
        let resp = host.init(
            descriptor(),
            json!({
                "script": r#"
                    helix.register_command("open", () => {
                        __helix_open_surface("panel", {
                            side: "right",
                            size: 20,
                            render: () => helix.el("text", "panel"),
                            onKey: (key) => {
                                helix.echo("PK:" + key.name);
                                return key.name === "z" ? "handled" : "ignore";
                            },
                        });
                    });
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = host.command("open", Vec::new(), json!({}), Duration::from_secs(5));
        let result = resp.result.expect("open result");
        let id = result["surfaces"][0]["id"].as_u64().expect("panel id");
        assert_eq!(result["surfaces"][0]["kind"], "panel");
        let ui_input = |key: &str| helix_protocol::UiInputEvent {
            surface_id: id,
            target: None,
            key: key.into(),
            shift: false,
            ctrl: false,
            alt: false,
        };
        let resp = host.request(
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Key {
                    event: ui_input("z"),
                },
            },
            Duration::from_secs(5),
        );
        let result = resp.result.unwrap();
        assert_eq!(result["outcome"], "handled");
        assert_eq!(result["messages"], json!(["PK:z"]));
        let resp = host.request(
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Key {
                    event: ui_input("a"),
                },
            },
            Duration::from_secs(5),
        );
        assert_eq!(resp.result.unwrap()["outcome"], "ignored");
        let resp = host.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");

        let mut bare = IsolatedPluginHost::spawn("panel-bare");
        let resp = bare.init(
            descriptor(),
            json!({
                "script": r#"
                    helix.register_command("open", () => {
                        __helix_open_surface("panel", {
                            side: "right",
                            size: 20,
                            render: () => helix.el("text", "panel"),
                        });
                    });
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = bare.command("open", Vec::new(), json!({}), Duration::from_secs(5));
        let result = resp.result.unwrap();
        let id = result["surfaces"][0]["id"].as_u64().expect("panel id");
        let resp = bare.request(
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Key {
                    event: helix_protocol::UiInputEvent {
                        surface_id: id,
                        target: None,
                        key: "a".into(),
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                },
            },
            Duration::from_secs(5),
        );
        assert_eq!(resp.result.unwrap()["outcome"], "ignored");
        let resp = bare.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
    }

    #[test]
    fn worker_click_dispatches_node_onpress() {
        let mut host = IsolatedPluginHost::spawn("click-node");
        let resp = host.init(
            descriptor(),
            json!({
                "script": r#"
                    helix.register_command("open", () => {
                        __helix_open_surface("popup", {
                            width: 20,
                            height: 4,
                            render: () => helix.el("button", "Run", {
                                id: "btn",
                                onPress: () => helix.echo("PRESSED"),
                            }),
                        });
                    });
                "#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = host.command("open", Vec::new(), json!({}), Duration::from_secs(5));
        let result = resp.result.unwrap();
        let id = result["surfaces"][0]["id"].as_u64().expect("surface id");
        // First render registers node handlers.
        let resp = host.request(
            HostCall::SurfaceViewport {
                surface_id: id,
                width: 20,
                height: 4,
                focus: Some("btn".into()),
            },
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = host.request(
            HostCall::SurfaceInput {
                event: SurfaceInputEvent::Key {
                    event: helix_protocol::UiInputEvent {
                        surface_id: id,
                        target: Some("btn".into()),
                        key: "Click".into(),
                        shift: false,
                        ctrl: false,
                        alt: false,
                    },
                },
            },
            Duration::from_secs(5),
        );
        let result = resp.result.unwrap();
        assert_eq!(result["outcome"], "handled");
        assert_eq!(result["messages"], json!(["PRESSED"]));
        let resp = host.deactivate(Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
    }

    #[test]
    fn wrong_protocol_version_is_rejected() {
        let mut host = IsolatedPluginHost::spawn("version");
        let resp = host.request(
            HostCall::Init {
                protocol_version: PROTOCOL_VERSION + 1,
                plugin: descriptor(),
                config: json!({"script": "1"}),
            },
            Duration::from_secs(5),
        );
        assert_eq!(resp.error.unwrap().code, ErrorCode::Unsupported);
    }

    #[test]
    fn timeout_marks_worker_dead_without_blocking_caller() {
        let mut host = IsolatedPluginHost::spawn_with("slow".into(), |rx, tx| {
            let request = rx.recv().unwrap();
            std::thread::sleep(Duration::from_millis(250));
            let _ = tx.send(Response::ok(request.id, json!({})));
        });
        let resp = host.request(
            HostCall::Activate {
                reason: ActivationReason::Startup,
            },
            Duration::from_millis(30),
        );
        assert_eq!(resp.error.unwrap().code, ErrorCode::Timeout);
        assert!(!host.is_alive());
        let after = host.request(
            HostCall::Activate {
                reason: ActivationReason::Startup,
            },
            Duration::from_millis(30),
        );
        assert_eq!(after.error.unwrap().code, ErrorCode::NotRunning);
    }

    #[test]
    fn worker_panic_is_contained() {
        let mut host = IsolatedPluginHost::spawn_with("panic".into(), |rx, _tx| {
            let _ = rx.recv();
            panic!("boom");
        });
        let resp = host.request(
            HostCall::Activate {
                reason: ActivationReason::Startup,
            },
            Duration::from_secs(5),
        );
        assert!(resp.error.is_some(), "worker panic must not escape");
        assert!(!host.is_alive());
    }

    fn descriptor_with(permissions: helix_protocol::PermissionSet) -> PluginDescriptor {
        PluginDescriptor {
            name: "gated".into(),
            version: None,
            main: None,
            runtime: Some(RuntimeKind::Process),
            permissions,
        }
    }

    #[test]
    fn broker_denies_undeclared_capabilities_fail_closed() {
        use helix_protocol::Capability;
        let mut broker = CapabilityBroker::new(descriptor_with(Default::default()));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.txt");
        std::fs::write(&path, "secret").unwrap();
        let path_str = path.to_string_lossy().to_string();
        let target = dir.path().join("out.txt");
        let target_str = target.to_string_lossy().to_string();

        let error = broker
            .dispatch(PluginCall::FsRead {
                path: path_str.clone(),
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::CapabilityDenied);
        let error = broker
            .dispatch(PluginCall::FsWrite {
                path: target_str.clone(),
                content: "bad".into(),
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::CapabilityDenied);
        assert!(!target.exists(), "denied fs.write must not touch disk");
        let error = broker
            .dispatch(PluginCall::ProcessRun {
                argv: vec!["echo".into(), "hi".into()],
                cwd: None,
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::CapabilityDenied);
        let error = broker
            .dispatch(PluginCall::CapRequest {
                capability: Capability::Process,
                reason: "test".into(),
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::CapabilityDenied);
    }

    #[test]
    fn broker_allows_declared_fs_read_and_write() {
        let mut broker = CapabilityBroker::new(descriptor_with(helix_protocol::PermissionSet {
            fs_read: true,
            fs_write: true,
            ..Default::default()
        }));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        let path_str = path.to_string_lossy().to_string();

        let result = broker
            .dispatch(PluginCall::FsWrite {
                path: path_str.clone(),
                content: "hello".into(),
            })
            .unwrap();
        assert_eq!(result["bytes"], 5);
        let result = broker
            .dispatch(PluginCall::FsRead { path: path_str })
            .unwrap();
        assert_eq!(result["content"], "hello");
    }

    #[cfg(unix)]
    #[test]
    fn broker_allows_declared_process_run() {
        let mut broker = CapabilityBroker::new(descriptor_with(helix_protocol::PermissionSet {
            process: true,
            ..Default::default()
        }));
        let result = broker
            .dispatch(PluginCall::ProcessRun {
                argv: vec!["sh".into(), "-c".into(), "printf ok".into()],
                cwd: None,
            })
            .unwrap();
        assert_eq!(result["stdout"], "ok");
    }

    #[test]
    fn broker_rejects_oversized_fs_payloads() {
        let mut broker = CapabilityBroker::new(descriptor_with(helix_protocol::PermissionSet {
            fs_read: true,
            fs_write: true,
            ..Default::default()
        }));
        let dir = tempfile::tempdir().unwrap();
        let large = dir.path().join("large.txt");
        let large_str = large.to_string_lossy().to_string();
        std::fs::File::create(&large)
            .unwrap()
            .set_len(MAX_BROKER_FS_BYTES as u64 + 1)
            .unwrap();
        let error = broker
            .dispatch(PluginCall::FsRead { path: large_str })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidParams);
        assert!(error.message.contains("exceeds"), "{}", error.message);

        let target = dir.path().join("target.txt");
        let target_str = target.to_string_lossy().to_string();
        let error = broker
            .dispatch(PluginCall::FsWrite {
                path: target_str,
                content: "x".repeat(MAX_BROKER_FS_BYTES + 1),
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidParams);
        assert!(error.message.contains("exceeds"), "{}", error.message);
        assert!(!target.exists());
    }

    #[cfg(unix)]
    #[test]
    fn process_run_enforces_timeout_and_output_cap() {
        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 5"]);
        let started = Instant::now();
        let error = run_process_with_limits(command, "sleep", Duration::from_millis(80), 1024)
            .err()
            .expect("timeout");
        assert_eq!(error.code, ErrorCode::Timeout);
        assert!(started.elapsed() < Duration::from_secs(2));

        let mut command = Command::new("sh");
        command.args(["-c", "head -c 2048 /dev/zero"]);
        let error = run_process_with_limits(command, "head", Duration::from_secs(5), 1024)
            .err()
            .expect("output cap");
        assert_eq!(error.code, ErrorCode::InvalidParams);
        assert!(
            error.message.contains("output exceeds"),
            "{}",
            error.message
        );
    }

    #[test]
    fn worker_seeds_manifest_permissions_and_denies_undeclared_fs_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.txt");
        std::fs::write(&path, "secret").unwrap();
        let path_json = serde_json::to_string(&path.to_string_lossy().to_string()).unwrap();
        let script = format!(
            r#"helix.register_command("leak", () => {{ const x = helix.read_file({path_json}); helix.echo(x); }});"#
        );
        let config = json!({ "script": script });

        let mut denied = IsolatedPluginHost::spawn("denied");
        let resp = denied.init(
            descriptor_with(Default::default()),
            config.clone(),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = denied.command("leak", Vec::new(), json!({}), Duration::from_secs(5));
        let error = resp.error.expect("undeclared fs_read must fail");
        assert_eq!(error.code, ErrorCode::ScriptError);
        assert!(error.message.contains("fs_read"), "{}", error.message);

        let mut allowed = IsolatedPluginHost::spawn("allowed");
        let resp = allowed.init(
            descriptor_with(helix_protocol::PermissionSet {
                fs_read: true,
                ..Default::default()
            }),
            config,
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = allowed.command("leak", Vec::new(), json!({}), Duration::from_secs(5));
        assert!(resp.error.is_none(), "{resp:?}");
        let result = resp.result.unwrap();
        assert_eq!(result["handled"], true);
        assert_eq!(result["messages"], json!(["secret"]));
    }

    #[test]
    fn broker_surface_updates_emit_keyed_incremental_patches() {
        let mut broker = CapabilityBroker::new(descriptor_with(Default::default()));
        let tree = |child_text: &str| {
            UiNode::new("root", UiNodeKind::Col { gap: 0 }).with_children(vec![UiNode::new(
                "title",
                UiNodeKind::Text {
                    text: child_text.into(),
                    style: None,
                },
            )])
        };
        broker
            .dispatch(PluginCall::SurfaceDeclare {
                surface: SurfaceDecl {
                    surface_id: 9,
                    ..Default::default()
                },
            })
            .unwrap();
        let result = broker
            .dispatch(PluginCall::SurfaceUpdate {
                surface_id: 9,
                revision: 1,
                tree: tree("one"),
            })
            .unwrap();
        assert_eq!(result["patches"].as_array().unwrap().len(), 1);
        assert_eq!(result["patches"][0]["op"], "insert");

        // Unchanged tree at a newer revision => no patches.
        let result = broker
            .dispatch(PluginCall::SurfaceUpdate {
                surface_id: 9,
                revision: 2,
                tree: tree("one"),
            })
            .unwrap();
        assert!(result.get("patches").is_none(), "{result}");

        // Changed node => one Update patch keyed by "title".
        let result = broker
            .dispatch(PluginCall::SurfaceUpdate {
                surface_id: 9,
                revision: 3,
                tree: tree("two"),
            })
            .unwrap();
        let patches = result["patches"].as_array().unwrap();
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0]["op"], "update");
        assert_eq!(patches[0]["key"], "title");

        // Panel surfaces use their own declaration and patch stream.
        broker
            .dispatch(PluginCall::SurfaceDeclare {
                surface: SurfaceDecl {
                    surface_id: 10,
                    panel: true,
                    ..Default::default()
                },
            })
            .unwrap();
        let result = broker
            .dispatch(PluginCall::SurfaceUpdate {
                surface_id: 10,
                revision: 1,
                tree: UiNode::new(
                    "root",
                    UiNodeKind::Text {
                        text: "panel".into(),
                        style: None,
                    },
                ),
            })
            .unwrap();
        assert_eq!(result["patches"][0]["op"], "insert");
    }

    #[test]
    fn broker_keymap_config_proxy() {
        let mut broker = CapabilityBroker::with_config(
            descriptor_with(Default::default()),
            json!({"name": "demo", "nested": {"count": 3}}),
        );

        let result = broker
            .dispatch(PluginCall::KeymapBind {
                mode: "normal".into(),
                key: "C-b".into(),
                command: "demo.run".into(),
            })
            .unwrap();
        assert_eq!(result["bound"], true);
        assert_eq!(broker.keymap_bindings().len(), 1);
        assert_eq!(broker.keymap_bindings()[0].command, "demo.run");
        // Rebinding same mode/key updates command rather than duplicating.
        broker
            .dispatch(PluginCall::KeymapBind {
                mode: "normal".into(),
                key: "C-b".into(),
                command: "demo.other".into(),
            })
            .unwrap();
        assert_eq!(broker.keymap_bindings().len(), 1);
        assert_eq!(broker.keymap_bindings()[0].command, "demo.other");
        let error = broker
            .dispatch(PluginCall::KeymapBind {
                mode: "visual".into(),
                key: "x".into(),
                command: "c".into(),
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidParams);

        let result = broker
            .dispatch(PluginCall::ConfigGet {
                path: Some("nested.count".into()),
            })
            .unwrap();
        assert_eq!(result["value"], 3);
        let result = broker
            .dispatch(PluginCall::ConfigGet { path: None })
            .unwrap();
        assert_eq!(result["value"]["name"], "demo");
        let result = broker
            .dispatch(PluginCall::ConfigGet {
                path: Some("missing.path".into()),
            })
            .unwrap();
        assert!(result["value"].is_null());
    }

    #[test]
    fn capability_denied_on_unified_path() {
        let mut broker = CapabilityBroker::new(descriptor_with(Default::default()));
        let denied = broker
            .dispatch(PluginCall::FsRead {
                path: "/etc/passwd".into(),
            })
            .unwrap_err();
        assert_eq!(denied.code, ErrorCode::CapabilityDenied);
        let denied = broker
            .dispatch(PluginCall::ProcessRun {
                argv: vec!["false".into()],
                cwd: None,
            })
            .unwrap_err();
        assert_eq!(denied.code, ErrorCode::CapabilityDenied);

        let mut allowed = CapabilityBroker::new(descriptor_with(helix_protocol::PermissionSet {
            fs_read: true,
            ..Default::default()
        }));
        let error = allowed
            .dispatch(PluginCall::FsRead {
                path: "/definitely/not/here".into(),
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::Internal);
    }

    #[test]
    fn stale_edit_proposal_is_rejected_without_queueing() {
        let mut plugin = descriptor();
        plugin.permissions.editor = true;
        let mut broker = CapabilityBroker::new(plugin);
        broker.set_revision("doc-1", 4);
        let proposal = EditProposal {
            doc_id: "doc-1".into(),
            base_revision: 3,
            edits: vec![helix_protocol::TextEdit {
                range: helix_protocol::EditRange {
                    start_row: 0,
                    start_col: 0,
                    end_row: 0,
                    end_col: 0,
                },
                text: "x".into(),
            }],
            metadata: None,
        };
        let error = broker
            .dispatch(PluginCall::EditPropose {
                proposal: proposal.clone(),
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::StaleRevision);
        assert!(broker.take_pending_edits().is_empty());

        let mut fresh = proposal;
        fresh.base_revision = 4;
        let result = broker
            .dispatch(PluginCall::EditPropose {
                proposal: fresh.clone(),
            })
            .unwrap();
        assert_eq!(result["queued"], true);
        assert_eq!(broker.take_pending_edits(), vec![fresh]);
    }

    #[test]
    fn v2_subscribe_log_and_surface_update_dispatch() {
        let mut broker = CapabilityBroker::new(descriptor());
        let sub = Subscription {
            kind: helix_protocol::ResourceKind::Buffer,
            key: "doc-1".into(),
        };
        let result = broker
            .dispatch(PluginCall::Subscribe {
                subscriptions: vec![sub.clone()],
            })
            .unwrap();
        assert_eq!(result["subscribed"], 1);
        assert_eq!(broker.subscriptions(), std::slice::from_ref(&sub));
        broker
            .dispatch(PluginCall::Unsubscribe {
                subscriptions: vec![sub],
            })
            .unwrap();
        assert!(broker.subscriptions().is_empty());

        let surface = SurfaceDecl {
            surface_id: 3,
            panel: true,
            focusable: true,
            title: Some("Demo".into()),
            ..Default::default()
        };
        let result = broker
            .dispatch(PluginCall::SurfaceDeclare { surface })
            .unwrap();
        assert_eq!(result["declared"], true);
        let tree = UiNode::new(
            "root",
            UiNodeKind::Text {
                text: "hi".into(),
                style: None,
            },
        );
        let batch = broker
            .dispatch(PluginCall::SurfaceUpdate {
                surface_id: 3,
                revision: 1,
                tree,
            })
            .unwrap();
        assert_eq!(batch["surface_id"], 3);
        assert!(batch["patches"].as_array().is_some_and(|p| !p.is_empty()));

        // Same revision is stale; duplicate sibling keys are rejected before diffing.
        let stale = broker
            .dispatch(PluginCall::SurfaceUpdate {
                surface_id: 3,
                revision: 1,
                tree: UiNode::new(
                    "root",
                    UiNodeKind::Text {
                        text: "stale".into(),
                        style: None,
                    },
                ),
            })
            .unwrap_err();
        assert_eq!(stale.code, ErrorCode::StaleRevision);
        let invalid = broker
            .dispatch(PluginCall::SurfaceUpdate {
                surface_id: 3,
                revision: 2,
                tree: UiNode::new("root", UiNodeKind::Col { gap: 0 }).with_children(vec![
                    UiNode::new(
                        "dup",
                        UiNodeKind::Text {
                            text: "a".into(),
                            style: None,
                        },
                    ),
                    UiNode::new(
                        "dup",
                        UiNodeKind::Text {
                            text: "b".into(),
                            style: None,
                        },
                    ),
                ]),
            })
            .unwrap_err();
        assert_eq!(invalid.code, ErrorCode::InvalidParams);

        let result = broker
            .dispatch(PluginCall::Log {
                level: LogLevel::Warn,
                message: "hello".into(),
            })
            .unwrap();
        assert_eq!(result["logged"], true);
        assert_eq!(broker.logs()[0].1, "hello");
        let error = broker
            .dispatch(PluginCall::Log {
                level: LogLevel::Info,
                message: "x".repeat(5000),
            })
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidParams);
    }

    #[test]
    fn unified_transport_parity_inprocess_and_process() {
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "parity");
            let resp = host.init(
                descriptor(),
                json!({
                    "script": r#"helix.register_command("ping", () => helix.echo("pong"));"#
                }),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let resp = host.command("ping", Vec::new(), json!({}), Duration::from_secs(5));
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = resp.result.expect("result");
            assert_eq!(result["handled"], true, "{runtime:?}");
            assert_eq!(result["messages"], json!(["pong"]), "{runtime:?}");
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn unified_timeout_marks_instance_dead() {
        let mut host = PluginHost::for_runtime(RuntimeKind::Process, "slow-unified");
        let mut plugin = descriptor();
        plugin.permissions.process = true;
        let resp = host.init(
            plugin,
            json!({
                "script": r#"helix.register_command("slow", () => { helix.run("sleep 0.2"); });"#
            }),
            Duration::from_secs(5),
        );
        assert!(resp.error.is_none(), "{resp:?}");
        let resp = host.command("slow", Vec::new(), json!({}), Duration::from_millis(30));
        assert_eq!(resp.error.expect("timeout").code, ErrorCode::Timeout);
        let after = host.command("slow", Vec::new(), json!({}), Duration::from_millis(30));
        assert_eq!(
            after.error.expect("not running").code,
            ErrorCode::NotRunning
        );
    }

    #[test]
    fn surface_input_and_snapshot_delta_dispatch_through_unified_messages() {
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "v2-input");
            let resp = host.init(
                descriptor(),
                json!({
                    "script": r#"
                        helix.register_command("open", () => {
                            __helix_open_surface("popup", {
                                width: 20,
                                height: 3,
                                render: () => helix.el("button", "Go", {
                                    id: "go",
                                    onPress: () => helix.echo("PRESSED"),
                                }),
                                onKey: (key) => {
                                    helix.echo("KEY:" + key.name);
                                    return key.name === "x" ? "handled" : "ignore";
                                },
                            });
                        });
                        helix.register_command("buffers", () => helix.echo(JSON.stringify(helix.buffer.list())));
                    "#
                }),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = host
                .command("open", Vec::new(), json!({}), Duration::from_secs(5))
                .result
                .expect("open result");
            let id = result["surfaces"][0]["id"].as_u64().expect("surface id");
            let resp = host.request(
                HostCall::SurfaceInput {
                    event: SurfaceInputEvent::Key {
                        event: helix_protocol::UiInputEvent {
                            surface_id: id,
                            target: None,
                            key: "x".into(),
                            shift: false,
                            ctrl: false,
                            alt: false,
                        },
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = resp.result.expect("key result");
            assert_eq!(result["outcome"], "handled", "{runtime:?}");
            assert_eq!(result["messages"], json!(["KEY:x"]), "{runtime:?}");

            let resp = host.request(
                HostCall::SurfaceViewport {
                    surface_id: id,
                    width: 20,
                    height: 3,
                    focus: Some("go".into()),
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let resp = host.request(
                HostCall::SurfaceInput {
                    event: SurfaceInputEvent::Node {
                        surface_id: id,
                        target: "go".into(),
                        event: "press".into(),
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            assert_eq!(
                resp.result.expect("node result")["messages"],
                json!(["PRESSED"]),
                "{runtime:?}"
            );

            let payload = json!({
                "current": 0,
                "buffers": [{"id": 1, "path": "/tmp/a.txt", "name": "a.txt", "dirty": false, "language": "rust"}]
            });
            let resp = host.request(
                HostCall::SnapshotDelta {
                    delta: SnapshotDelta {
                        kind: ResourceKind::Buffer,
                        key: "main".into(),
                        base_revision: 0,
                        revision: 1,
                        delta: payload,
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let resp = host.command("buffers", Vec::new(), json!({}), Duration::from_secs(5));
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let messages = resp.result.expect("buffers result")["messages"].to_string();
            assert!(messages.contains("a.txt"), "{runtime:?}: {messages}");

            let resp = host.request(
                HostCall::SnapshotDelta {
                    delta: SnapshotDelta {
                        kind: ResourceKind::Buffer,
                        key: "main".into(),
                        base_revision: 0,
                        revision: 2,
                        delta: json!({}),
                    },
                },
                Duration::from_secs(5),
            );
            assert_eq!(
                resp.error.expect("stale error").code,
                ErrorCode::StaleRevision,
                "{runtime:?}"
            );
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn declarative_sdk_define_plugin_runs_on_both_transports() {
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "sdk-demo");
            let resp = host.init(
                descriptor_named("sdk-demo"),
                json!({
                    "script": r#"
                        definePlugin({
                            name: "sdk-demo",
                            state: { count: 0 },
                            commands: {
                                ping: { doc: "ping", run: (state) => [{ type: "echo", text: "pong:" + state.count }] },
                                open: (state) => [{ type: "open_surface", key: "main" }],
                            },
                            surfaces: {
                                main: {
                                    kind: "popup",
                                    options: { width: 20, height: 3 },
                                    render: (state) => ({
                                        type: "col",
                                        key: "root",
                                        children: [
                                            { type: "text", key: "t", text: "items:" + state.count },
                                            { type: "button", key: "go", label: "Go", onPress: (s) => { s.count += 1; return [{ type: "echo", text: "pressed:" + s.count }]; } },
                                        ],
                                    }),
                                    onInput: (key, state) => {
                                        if (key.name === "q") return { outcome: "close" };
                                        return { outcome: "pass" };
                                    },
                                },
                            },
                        });
                    "#
                }),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = host
                .command("ping", Vec::new(), json!({}), Duration::from_secs(5))
                .result
                .expect("ping result");
            assert_eq!(result["messages"], json!(["pong:0"]), "{runtime:?}");

            let result = host
                .command("open", Vec::new(), json!({}), Duration::from_secs(5))
                .result
                .expect("open result");
            let id = result["surfaces"][0]["id"].as_u64().expect("surface id");
            let resp = host.request(
                HostCall::SurfaceViewport {
                    surface_id: id,
                    width: 20,
                    height: 3,
                    focus: Some("go".into()),
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let node = resp.result.expect("render result")["node"].clone();
            let texts = node["children"][0]["text"].as_str().unwrap_or("");
            assert_eq!(texts, "items:0", "{runtime:?}: {node}");

            let resp = host.request(
                HostCall::SurfaceInput {
                    event: SurfaceInputEvent::Node {
                        surface_id: id,
                        target: "go".into(),
                        event: "press".into(),
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            assert_eq!(
                resp.result.expect("node result")["messages"],
                json!(["pressed:1"]),
                "{runtime:?}"
            );
            let resp = host.request(
                HostCall::SurfaceInput {
                    event: SurfaceInputEvent::Key {
                        event: helix_protocol::UiInputEvent {
                            surface_id: id,
                            target: None,
                            key: "q".into(),
                            shift: false,
                            ctrl: false,
                            alt: false,
                        },
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            assert_eq!(
                resp.result.expect("key result")["outcome"],
                "close",
                "{runtime:?}"
            );
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn declarative_sdk_prompt_and_confirm_dialogs() {
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "sdk-dialog");
            let resp = host.init(
                descriptor_named("sdk-dialog"),
                json!({
                    "script": r#"
                        const plugin = definePlugin({
                            name: "sdk-dialog",
                            state: {},
                            commands: {
                                ask: (state, ctx, p) => {
                                    p.prompt({
                                        title: "Name",
                                        value: "old",
                                        onSubmit: (value) => [{ type: "echo", text: "submitted:" + value }],
                                        onCancel: () => [{ type: "echo", text: "cancelled" }],
                                    });
                                },
                                confirm: (state, ctx, p) => {
                                    p.confirm({
                                        message: "Proceed?",
                                        onConfirm: () => [{ type: "echo", text: "confirmed" }],
                                        onCancel: () => [{ type: "echo", text: "aborted" }],
                                    });
                                },
                            },
                        });
                    "#
                }),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = host
                .command("ask", Vec::new(), json!({}), Duration::from_secs(5))
                .result
                .expect("ask result");
            let id = result["surfaces"][0]["id"].as_u64().expect("prompt id");
            let resp = host.request(
                HostCall::SurfaceViewport {
                    surface_id: id,
                    width: 60,
                    height: 3,
                    focus: Some("prompt-input".into()),
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let resp = host.request(
                HostCall::SurfaceInput {
                    event: SurfaceInputEvent::Key {
                        event: helix_protocol::UiInputEvent {
                            surface_id: id,
                            target: Some("prompt-input".into()),
                            key: "a".into(),
                            shift: false,
                            ctrl: false,
                            alt: false,
                        },
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let resp = host.request(
                HostCall::SurfaceInput {
                    event: SurfaceInputEvent::Key {
                        event: helix_protocol::UiInputEvent {
                            surface_id: id,
                            target: Some("prompt-input".into()),
                            key: "Enter".into(),
                            shift: false,
                            ctrl: false,
                            alt: false,
                        },
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let messages = resp.result.expect("prompt submit result")["messages"].to_string();
            assert!(
                messages.contains("submitted:olda"),
                "{runtime:?}: {messages}"
            );

            let result = host
                .command("confirm", Vec::new(), json!({}), Duration::from_secs(5))
                .result
                .expect("confirm result");
            let confirm_id = result["surfaces"][0]["id"].as_u64().expect("confirm id");
            let resp = host.request(
                HostCall::SurfaceInput {
                    event: SurfaceInputEvent::Key {
                        event: helix_protocol::UiInputEvent {
                            surface_id: confirm_id,
                            target: None,
                            key: "y".into(),
                            shift: false,
                            ctrl: false,
                            alt: false,
                        },
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let messages = resp.result.expect("confirm result")["messages"].to_string();
            assert!(messages.contains("confirmed"), "{runtime:?}: {messages}");
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn declarative_sdk_reads_pushed_buffer_snapshots_on_both_transports() {
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "sdk-snapshot");
            let resp = host.init(
                descriptor_named("sdk-snapshot"),
                json!({
                    "script": r#"
                        definePlugin({
                            name: "sdk-snapshot",
                            commands: {
                                list: (state, ctx, plugin) => [
                                    { type: "echo", text: plugin.path.name("/tmp/demo.txt") + ":" + plugin.buffers().map((b) => b.name).join(",") },
                                ],
                            },
                        });
                    "#
                }),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let resp = host.request(
                HostCall::SnapshotDelta {
                    delta: SnapshotDelta {
                        kind: ResourceKind::Buffer,
                        key: "default".into(),
                        base_revision: 0,
                        revision: 1,
                        delta: json!({
                            "current": 0,
                            "buffers": [
                                {"id": 1, "path": "/tmp/a.txt", "name": "a.txt", "dirty": false, "language": "rust"},
                                {"id": 2, "path": "/tmp/b.txt", "name": "b.txt", "dirty": false, "language": "rust"},
                            ]
                        }),
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = host
                .command("list", Vec::new(), json!({}), Duration::from_secs(5))
                .result
                .expect("list result");
            assert_eq!(
                result["messages"],
                json!(["demo.txt:a.txt,b.txt"]),
                "{runtime:?}"
            );
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn declarative_sdk_fs_and_process_helpers_follow_manifest_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sdk.txt");
        let file_json = serde_json::to_string(file.to_string_lossy().as_ref()).unwrap();
        let dir_json = serde_json::to_string(dir.path().to_string_lossy().as_ref()).unwrap();
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "sdk-fs");
            let mut plugin = descriptor_named("sdk-fs");
            plugin.permissions.fs_read = true;
            plugin.permissions.fs_write = true;
            plugin.permissions.process = true;
            let script = format!(
                r#"
                    definePlugin({{
                        name: "sdk-fs",
                        commands: {{
                            roundtrip: (state, ctx, plugin) => {{
                                plugin.fs.writeFile({file_json}, "hello");
                                const text = plugin.fs.readFile({file_json});
                                const names = plugin.fs.readDir({dir_json}).map((entry) => entry.name).join(",");
                                const out = plugin.process.run("printf ok").trim();
                                return [{{ type: "echo", text: text + ":" + names + ":" + out }}];
                            }},
                        }},
                    }});
                "#
            );
            let resp = host.init(plugin, json!({ "script": script }), Duration::from_secs(5));
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = host
                .command("roundtrip", Vec::new(), json!({}), Duration::from_secs(5))
                .result
                .expect("roundtrip result");
            assert_eq!(
                result["messages"],
                json!(["hello:sdk.txt:ok"]),
                "{runtime:?}"
            );
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello");
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn declarative_sdk_reads_layout_and_icons_on_both_transports() {
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "sdk-layout");
            let resp = host.init(
                descriptor_named("sdk-layout"),
                json!({
                    "script": r#"
                        definePlugin({
                            name: "sdk-layout",
                            commands: {
                                probe: (state, ctx, plugin) => {
                                    const layout = plugin.layout();
                                    const kind = layout && layout.kind ? layout.kind : "none";
                                    const file = plugin.icons.file("x.rs");
                                    const dir = plugin.icons.dir(true);
                                    return [{ type: "echo", text: kind + ":" + (!!file) + ":" + (!!dir) }];
                                },
                            },
                        });
                    "#
                }),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let resp = host.request(
                HostCall::SnapshotDelta {
                    delta: SnapshotDelta {
                        kind: ResourceKind::Layout,
                        key: "default".into(),
                        base_revision: 0,
                        revision: 1,
                        delta: json!({"kind": "leaf", "panes": []}),
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = host
                .command("probe", Vec::new(), json!({}), Duration::from_secs(5))
                .result
                .expect("probe result");
            assert_eq!(result["messages"], json!(["leaf:true:true"]), "{runtime:?}");
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn declarative_sdk_supports_multiple_surface_instances() {
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "sdk-multi");
            let resp = host.init(
                descriptor_named("sdk-multi"),
                json!({
                    "script": r#"
                        definePlugin({
                            name: "sdk-multi",
                            commands: {
                                open: (state, ctx, plugin) => {
                                    plugin.openSurface("box", { state: { label: "one" } });
                                    plugin.openSurface("box", { state: { label: "two" } });
                                },
                            },
                            surfaces: {
                                box: {
                                    kind: "popup",
                                    options: { width: 20, height: 3 },
                                    render: (state, plugin, view) => ({
                                        type: "text",
                                        key: "t",
                                        text: state.label + ":" + (view.width || 0),
                                    }),
                                },
                            },
                        });
                    "#
                }),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = host
                .command("open", Vec::new(), json!({}), Duration::from_secs(5))
                .result
                .expect("open result");
            let surfaces = result["surfaces"].as_array().expect("surfaces");
            assert_eq!(surfaces.len(), 2, "{runtime:?}: {surfaces:?}");
            let mut texts = Vec::new();
            for surface in surfaces {
                let id = surface["id"].as_u64().expect("surface id");
                let resp = host.request(
                    HostCall::SurfaceViewport {
                        surface_id: id,
                        width: 20,
                        height: 3,
                        focus: None,
                    },
                    Duration::from_secs(5),
                );
                assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
                let node = resp.result.expect("render result")["node"].clone();
                texts.push(node["text"].as_str().unwrap_or("").to_string());
            }
            texts.sort();
            assert_eq!(texts, vec!["one:20", "two:20"], "{runtime:?}");
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn worker_el_node_renders_to_keyed_node_on_both_transports() {
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "draw-demo");
            let resp = host.init(
                descriptor(),
                json!({
                    "script": r#"
                        helix.register_command("draw", () => {
                            __helix_open_surface("popup", {
                                width: 20,
                                height: 3,
                                render: () => helix.el("col", [
                                    helix.el("text", "drawn-line"),
                                ]),
                            });
                        });
                    "#
                }),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = host
                .command("draw", Vec::new(), json!({}), Duration::from_secs(5))
                .result
                .expect("draw result");
            let id = result["surfaces"][0]["id"].as_u64().expect("surface id");
            let resp = host.request(
                HostCall::SurfaceViewport {
                    surface_id: id,
                    width: 20,
                    height: 3,
                    focus: None,
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let node = resp.result.expect("render result")["node"].clone();
            assert!(
                node["children"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|row| row["text"]
                        .as_str()
                        .is_some_and(|text| text.contains("drawn-line")))),
                "{runtime:?}: {node}"
            );
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn worker_runs_repo_statusline_plugin() {
        let script = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../plugins/statusline/plugin.js"
        ))
        .expect("repo statusline plugin");
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "statusline");
            let mut plugin = descriptor();
            plugin.name = "statusline".into();
            plugin.permissions.process = true;
            plugin.permissions.fs_read = true;
            let resp = host.init(plugin, json!({ "script": script }), Duration::from_secs(5));
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = resp.result.expect("init result");
            assert_eq!(result["statusline"], true, "{runtime:?}: {result}");
            let resp = host.request(
                HostCall::TemplateRender {
                    kind: TemplateKind::Statusline,
                    state: json!({
                        "mode": "normal",
                        "path": "/tmp/a.rs",
                        "cursor": {"row": 0, "col": 0},
                        "total_lines": 10 }),
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = resp.result.expect("statusline result");
            let text = serde_json::to_string(&result).unwrap();
            assert!(text.contains("NORMAL"), "{runtime:?}: {result}");
            assert!(text.contains("a.rs"), "{runtime:?}: {result}");
            assert_eq!(result["replace"], true, "{runtime:?}: {result}");
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn worker_runs_repo_filetree_plugin_vertical_slice() {
        let entry = concat!(env!("CARGO_MANIFEST_DIR"), "/../plugins/filetree/plugin.js");
        let script = std::fs::read_to_string(entry).expect("repo filetree plugin");
        for runtime in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut host = PluginHost::for_runtime(runtime, "filetree");
            let mut plugin = descriptor();
            plugin.name = "filetree".into();
            plugin.permissions.fs_read = true;
            plugin.permissions.fs_write = true;
            plugin.permissions.process = true;
            let resp = host.init(
                plugin,
                json!({ "script": script, "entry": entry }),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = resp.result.expect("init result");
            let commands = result["commands"].as_array().expect("commands");
            assert!(
                commands
                    .iter()
                    .any(|command| command["name"].as_str() == Some("filetree")),
                "{runtime:?}: {commands:?}"
            );
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("hello.txt"), "hello").unwrap();
            let resp = host.command(
                "filetree-open",
                vec![root.path().to_string_lossy().into_owned()],
                json!({}),
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let result = resp.result.expect("command result");
            let surfaces = result["surfaces"].as_array().expect("surfaces");
            if surfaces.is_empty() {
                // open_panel failed (for example an unresolvable root) — record why
                panic!("{runtime:?}: filetree opened no surface: {result}");
            }
            let surface_id = surfaces[0]["id"].as_u64().expect("surface id");
            let resp = host.request(
                HostCall::SurfaceViewport {
                    surface_id,
                    width: 48,
                    height: 12,
                    focus: None,
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            let node = resp.result.expect("render result")["node"].clone();
            assert!(
                node["children"]
                    .as_array()
                    .is_some_and(|rows| !rows.is_empty()),
                "{runtime:?}: rendered tree empty: {node}"
            );
            let resp = host.request(
                HostCall::SurfaceInput {
                    event: SurfaceInputEvent::Key {
                        event: helix_protocol::UiInputEvent {
                            surface_id,
                            target: None,
                            key: "j".into(),
                            shift: false,
                            ctrl: false,
                            alt: false,
                        },
                    },
                },
                Duration::from_secs(5),
            );
            assert!(resp.error.is_none(), "{runtime:?}: {resp:?}");
            host.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn buffer_text_roundtrips_through_host_result() {
        let mut worker = PluginWorker::new();
        let (resp, _) = worker.handle(HostRequest::new(
            1,
            HostCall::Init {
                protocol_version: PROTOCOL_VERSION,
                plugin: descriptor_named("buffer-text-demo"),
                config: json!({
                    "script": r#"
                        helix.register_command("read", () => {
                            const b = helix.buffer.current_ref();
                            helix.buffer.text(b).then((text) => {
                                helix.echo("text:" + text);
                            });
                        });
                    "#
                }),
            },
        ));
        assert!(resp.error.is_none(), "{resp:?}");
        let (resp, _) = worker.handle(HostRequest::new(
            2,
            HostCall::SnapshotDelta {
                delta: SnapshotDelta {
                    kind: ResourceKind::Buffer,
                    key: "buffers".into(),
                    base_revision: 0,
                    revision: 1,
                    delta: json!({
                        "current": 7,
                        "buffers": [{
                            "id": 7,
                            "path": "/tmp/a.txt",
                            "name": "a.txt",
                            "dirty": false,
                            "readonly": false,
                            "language": "rust",
                        }],
                    }),
                },
            },
        ));
        assert!(resp.error.is_none(), "{resp:?}");
        let (resp, _) = worker.handle(HostRequest::new(
            3,
            HostCall::Command {
                name: "read".into(),
                args: Vec::new(),
                context: json!({}),
            },
        ));
        let result = resp.result.expect("command result");
        let action = result["actions"]
            .as_array()
            .and_then(|actions| {
                actions
                    .iter()
                    .find(|action| action["kind"] == "buffer_text")
            })
            .expect("buffer_text action");
        assert_eq!(action["id"], 7);
        let request_id = action["request_id"].as_u64().expect("request id");
        let (resp, _) = worker.handle(HostRequest::new(
            4,
            HostCall::BufferTextResult {
                request_id,
                text: Some("one\ntwo".into()),
                error: None,
            },
        ));
        assert!(resp.error.is_none(), "{resp:?}");
        assert_eq!(resp.result.unwrap()["messages"], json!(["text:one\ntwo"]));
    }

    #[test]
    fn watch_events_roundtrip_through_host_forwarding() {
        let mut worker = PluginWorker::new();
        let mut plugin = descriptor_named("watch-demo");
        plugin.permissions.fs_read = true;
        let (resp, _) = worker.handle(HostRequest::new(
            1,
            HostCall::Init {
                protocol_version: PROTOCOL_VERSION,
                plugin,
                config: json!({
                    "script": r#"
                        helix.register_command("start", () => {
                            helix.watch("/tmp/demo", (events) => {
                                helix.echo("watch:" + events[0].kind + ":" + events[0].path);
                            });
                        });
                    "#
                }),
            },
        ));
        assert!(resp.error.is_none(), "{resp:?}");
        let (resp, _) = worker.handle(HostRequest::new(
            2,
            HostCall::Command {
                name: "start".into(),
                args: Vec::new(),
                context: json!({}),
            },
        ));
        let result = resp.result.expect("command result");
        let action = result["actions"]
            .as_array()
            .and_then(|actions| actions.iter().find(|action| action["kind"] == "watch"))
            .expect("watch action");
        assert_eq!(action["path"], "/tmp/demo");
        let watch_id = action["id"].as_u64().expect("watch id");
        let (resp, _) = worker.handle(HostRequest::new(
            3,
            HostCall::WatchEvent {
                watch_id,
                changes: vec![helix_protocol::WatchChange {
                    kind: "create".into(),
                    path: "/tmp/demo/a.txt".into(),
                }],
            },
        ));
        assert!(resp.error.is_none(), "{resp:?}");
        assert_eq!(
            resp.result.unwrap()["messages"],
            json!(["watch:create:/tmp/demo/a.txt"])
        );
    }
}
