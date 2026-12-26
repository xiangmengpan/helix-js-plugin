//! Session bridge for isolated protocol plugin workers (Phase 5D).
//!
//! Owns an `IsolatedPluginHost` worker + `CapabilityBroker`, turns command results
//! containing declarative `ui` frames into incremental `UiPatchBatch`es, and lets
//! `Application` pump patches/snapshots into the compositor and broker.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use helix_plugin_host::{CapabilityBroker, PluginHost};
use helix_protocol::{
    ErrorCode, PluginCall, PluginDescriptor, ResourceKind, RpcError, RuntimeKind, SnapshotDelta,
    SnapshotKind, SurfaceDecl, SurfaceInputEvent, TemplateKind, UiNode, UiPatchBatch,
};
use serde_json::{json, Value};

#[derive(Default)]
pub struct ProtocolPlugins {
    pub runtimes: Vec<ProtocolPluginRuntime>,
    /// Patch batches waiting for their target proxy surface to be pushed.
    pub(crate) retry_patches: Vec<UiPatchBatch>,
    /// Event receivers for `helix.server.task` batches submitted by workers.
    pub(crate) server_task_receivers: Vec<(
        String,
        u64,
        std::sync::mpsc::Receiver<helix_js::ServerTaskEvent>,
    )>,
    /// Host-side filesystem watchers owned by protocol workers.
    protocol_watches: Vec<ProtocolWatch>,
    /// Latest template input waiting to be evaluated per core UI slot.
    pending_templates: std::collections::HashMap<TemplateSlot, PendingTemplate>,
    /// In-flight asynchronous template requests sent to process workers.
    inflight_templates: Vec<InflightTemplate>,
    /// Monotonic revision for pending template requests.
    template_revision: u64,
    /// In-flight asynchronous surface input requests.
    inflight_inputs: Vec<InflightInput>,
    /// Surfaces whose plugin input response asked the host to close them.
    pending_surface_closes: Vec<u64>,
}

/// Protocol workers allocate terminal view/pty ids starting at 1 in their own
/// Boa realm. Remap them into a host-wide namespace so terminals opened by
/// different workers (or the session host) can never alias each other.
static NEXT_PROTOCOL_TERMINAL_ID: AtomicU64 = AtomicU64::new(1u64 << 48);

fn next_protocol_terminal_id() -> u64 {
    NEXT_PROTOCOL_TERMINAL_ID.fetch_add(1, Ordering::Relaxed)
}

/// Bound on unresolved async surface input requests kept per session.
/// A hung worker must not let the queue grow without bound.
const MAX_INFLIGHT_INPUTS: usize = 32;
const SURFACE_OPEN_WAIT_BUDGET: Duration = Duration::from_millis(15);

struct ProtocolWatch {
    plugin: String,
    watch_id: u64,
    _path: std::path::PathBuf,
    _watcher: notify::RecommendedWatcher,
    rx: std::sync::mpsc::Receiver<helix_js::WatchEvent>,
}

struct InflightInput {
    runtime: usize,
    request_id: u64,
    surface_id: u64,
    deadline: Instant,
}

struct RuntimeInflightViewport {
    request_id: u64,
    surface_id: u64,
    deadline: Instant,
}

/// Result of routing a key into a proxy surface's owning worker.
pub(crate) enum SurfaceInputDispatch {
    Immediate(Result<Value, RpcError>),
    Queued,
}

/// Core UI surfaces that accept plugin declarative templates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TemplateSlot {
    Prompt,
    Picker,
    Statusline,
    KeymapHint,
}

impl TemplateSlot {
    fn kind(self) -> TemplateKind {
        match self {
            Self::Prompt => TemplateKind::Prompt,
            Self::Picker => TemplateKind::Picker,
            Self::Statusline => TemplateKind::Statusline,
            Self::KeymapHint => TemplateKind::KeymapHint,
        }
    }
}

#[derive(Clone)]
enum TemplateInput {
    Prompt {
        state: helix_js::prompt_template::PromptTemplateState,
        width: u16,
        height: u16,
    },
    Picker {
        state: helix_js::picker_template::PickerTemplateState,
        width: u16,
        height: u16,
    },
    Statusline {
        ctx: Box<helix_js::StatuslineCtx>,
    },
    KeymapHint {
        title: String,
        mode: Option<String>,
        prefix: Option<String>,
        entries: Vec<helix_js::KeymapHintEntry>,
    },
}

struct PendingTemplate {
    revision: u64,
    signature: u64,
    input: TemplateInput,
}

struct InflightTemplate {
    slot: TemplateSlot,
    runtime: usize,
    request_id: u64,
    revision: u64,
    signature: u64,
    deadline: Instant,
}

/// Outcome of looking up the statusline template (in-process or protocol).
pub struct StatuslineTemplateOutcome {
    pub parts: Option<Vec<helix_js::StatuslinePart>>,
    pub replace: bool,
    pub zones: Option<[u16; 3]>,
}

fn template_timeout(slot: TemplateSlot) -> Duration {
    match slot {
        TemplateSlot::Prompt | TemplateSlot::Picker => Duration::from_millis(500),
        TemplateSlot::Statusline => Duration::from_millis(250),
        TemplateSlot::KeymapHint => Duration::from_millis(250),
    }
}

fn slot_has_inprocess(st: &helix_js::host::HostState, slot: TemplateSlot) -> bool {
    match slot {
        TemplateSlot::Prompt => helix_js::prompt_template::has_prompt_render_in(st),
        TemplateSlot::Picker => helix_js::picker_template::has_picker_render_in(st),
        TemplateSlot::Statusline => helix_js::statusline_hook_registered_in(st),
        TemplateSlot::KeymapHint => helix_js::keymap_hint_registered_in(st),
    }
}

fn evaluate_inprocess(st: &helix_js::host::HostState, input: &TemplateInput) {
    match input {
        TemplateInput::Prompt {
            state,
            width,
            height,
        } => {
            helix_js::prompt_template::evaluate_prompt_render_in(st, state, *width, *height);
        }
        TemplateInput::Picker {
            state,
            width,
            height,
        } => {
            helix_js::picker_template::evaluate_picker_render_in(st, state, *width, *height);
        }
        TemplateInput::Statusline { ctx } => {
            helix_js::evaluate_statusline_parts_in(st, ctx);
        }
        TemplateInput::KeymapHint {
            title,
            mode,
            prefix,
            entries,
        } => {
            helix_js::evaluate_keymap_hint_ctx_in(
                st,
                title,
                mode.as_deref(),
                prefix.as_deref(),
                entries,
            );
        }
    }
}

fn template_state_json(input: &TemplateInput) -> Value {
    match input {
        TemplateInput::Prompt {
            state,
            width,
            height,
        } => json!({
            "prefix": state.prefix,
            "line": state.line,
            "cursor": state.cursor,
            "suggestion": state.suggestion,
            "doc": state.doc,
            "width": width,
            "height": height,
            "selected": state.selected,
            "completions": state.completions.iter().map(|completion| json!({
                "text": completion.text,
                "style": completion.style,
                "doc": completion.doc,
            })).collect::<Vec<_>>(),
        }),
        TemplateInput::Picker {
            state,
            width,
            height,
        } => json!({
            "kind": state.kind.as_str(),
            "title": state.title,
            "query": state.query,
            "prompt_cursor": state.prompt_cursor,
            "matched": state.matched,
            "total": state.total,
            "cursor": state.cursor,
            "offset": state.offset,
            "running": state.running,
            "preview": state.preview,
            "width": width,
            "height": height,
            "rows": state.rows,
            "columns": state.columns,
            "rows_meta": state.rows_meta.iter().map(|meta| json!({
                "kind": meta.kind.as_str(),
                "group": meta.group,
                "selected": meta.selected,
                "marked": meta.marked,
                "current": meta.current,
                "visible": meta.visible,
                "modified": meta.modified,
                "collapsed": meta.collapsed,
            })).collect::<Vec<_>>(),
            "footer_left": state.footer_left,
            "hints": state.hints.iter().map(|hint| json!({
                "keys": hint.keys,
                "label": hint.label,
            })).collect::<Vec<_>>(),
        }),
        TemplateInput::Statusline { ctx } => serde_json::json!({
            "path": ctx.path,
            "mode": ctx.mode,
            "cursor": [ctx.cursor.0, ctx.cursor.1],
            "total_lines": ctx.total_lines,
            "diagnostics_error": ctx.diagnostics_error,
            "diagnostics_warning": ctx.diagnostics_warning,
            "window_mode": ctx.window_mode,
            "active_leaf_type": ctx.active_leaf_type,
            "active_leaf_path": ctx.active_leaf_path,
            "modified": ctx.modified,
            "selections": ctx.selections,
            "selections_primary": ctx.selections_primary,
            "read_only": ctx.read_only,
            "encoding": ctx.encoding,
            "line_ending": ctx.line_ending,
            "register": ctx.register,
            "primary_selection_length": ctx.primary_selection_length,
            "indent_style": ctx.indent_style,
            "file_type": ctx.file_type,
            "cwd": ctx.cwd,
            "code_action_hint": ctx.code_action_hint,
            "workspace_diagnostics_error": ctx.workspace_diagnostics_error,
            "workspace_diagnostics_warning": ctx.workspace_diagnostics_warning,
            "workspace_diagnostics_info": ctx.workspace_diagnostics_info,
            "workspace_diagnostics_hint": ctx.workspace_diagnostics_hint,
            "spinner": ctx.spinner,
            "debug": ctx.debug,
            "git_branch": ctx.git_branch,
            "input_badges": ctx.input_badges,
            "proc_stats": ctx.proc_stats.map(|p| serde_json::json!({
                "cpu_ms": p.cpu_ms.unwrap_or(0),
                "rss_kb": p.rss_kb.unwrap_or(0),
            })),
            "config_revision": ctx.config_revision,
            "theme_revision": ctx.theme_revision,
        }),
        TemplateInput::KeymapHint {
            title,
            mode,
            prefix,
            entries,
        } => {
            let entries_json: Vec<Value> = entries
                .iter()
                .map(|entry| {
                    json!({
                        "keys": entry.keys,
                        "doc": entry.doc,
                        "command": entry.command,
                        "owner": entry.owner,
                        "kind": entry.kind,
                    })
                })
                .collect();
            json!({
                "title": title,
                "mode": mode,
                "prefix": prefix,
                "entries": entries_json,
            })
        }
    }
}

impl ProtocolPlugins {
    fn clear_hook_caches(&mut self) {
        for runtime in &mut self.runtimes {
            runtime.clear_hook_caches();
        }
    }

    fn queue_template(&mut self, slot: TemplateSlot, signature: u64, input: TemplateInput) {
        if self
            .pending_templates
            .get(&slot)
            .is_some_and(|pending| pending.signature == signature)
        {
            return;
        }
        if self
            .inflight_templates
            .iter()
            .any(|inflight| inflight.slot == slot && inflight.signature == signature)
        {
            return;
        }
        self.template_revision = self.template_revision.saturating_add(1);
        let revision = self.template_revision;
        self.pending_templates.insert(
            slot,
            PendingTemplate {
                revision,
                signature,
                input,
            },
        );
        helix_event::request_redraw();
    }

    /// Look up the prompt template result, queueing evaluation when stale.
    pub fn prompt_template(
        &mut self,
        st: Option<&helix_js::host::HostState>,
        state: &helix_js::prompt_template::PromptTemplateState,
        width: u16,
        height: u16,
    ) -> Option<helix_protocol::UiNode> {
        if let Some(st) = st {
            if helix_js::prompt_template::has_prompt_render_in(st) {
                let lookup =
                    helix_js::prompt_template::cached_prompt_render_in(st, state, width, height);
                if !lookup.fresh {
                    let signature =
                        helix_js::prompt_template::signature(Some(st), state, width, height);
                    self.queue_template(
                        TemplateSlot::Prompt,
                        signature,
                        TemplateInput::Prompt {
                            state: state.clone(),
                            width,
                            height,
                        },
                    );
                }
                return lookup.value;
            }
        }
        let signature = helix_js::prompt_template::signature(st, state, width, height);
        let mut value = None;
        let mut all_fresh = true;
        let mut any_runtime = false;
        for runtime in &self.runtimes {
            if !runtime.has_prompt_render() {
                continue;
            }
            any_runtime = true;
            let lookup = runtime.prompt_render_lookup(signature);
            if !lookup.fresh {
                all_fresh = false;
            }
            if value.is_none() {
                value = lookup.value;
            }
        }
        if any_runtime && !all_fresh {
            self.queue_template(
                TemplateSlot::Prompt,
                signature,
                TemplateInput::Prompt {
                    state: state.clone(),
                    width,
                    height,
                },
            );
        }
        value
    }

    /// Look up the picker template result, queueing evaluation when stale.
    pub fn picker_template(
        &mut self,
        st: Option<&helix_js::host::HostState>,
        state: &helix_js::picker_template::PickerTemplateState,
        width: u16,
        height: u16,
    ) -> Option<helix_protocol::UiNode> {
        if let Some(st) = st {
            if helix_js::picker_template::has_picker_render_in(st) {
                let lookup =
                    helix_js::picker_template::cached_picker_render_in(st, state, width, height);
                if !lookup.fresh {
                    let signature =
                        helix_js::picker_template::signature(Some(st), state, width, height);
                    self.queue_template(
                        TemplateSlot::Picker,
                        signature,
                        TemplateInput::Picker {
                            state: state.clone(),
                            width,
                            height,
                        },
                    );
                }
                return lookup.value;
            }
        }
        let signature = helix_js::picker_template::signature(st, state, width, height);
        let mut value = None;
        let mut all_fresh = true;
        let mut any_runtime = false;
        for runtime in &self.runtimes {
            if !runtime.has_picker_render() {
                continue;
            }
            any_runtime = true;
            let lookup = runtime.picker_render_lookup(signature);
            if !lookup.fresh {
                all_fresh = false;
            }
            if value.is_none() {
                value = lookup.value;
            }
        }
        if any_runtime && !all_fresh {
            self.queue_template(
                TemplateSlot::Picker,
                signature,
                TemplateInput::Picker {
                    state: state.clone(),
                    width,
                    height,
                },
            );
        }
        value
    }

    /// Look up the statusline template result, queueing evaluation when stale.
    pub fn statusline_template(
        &mut self,
        st: Option<&helix_js::host::HostState>,
        ctx: &helix_js::StatuslineCtx,
    ) -> StatuslineTemplateOutcome {
        if let Some(st) = st {
            if helix_js::statusline_hook_registered_in(st) {
                let lookup = helix_js::cached_statusline_parts_in(st, ctx);
                if !lookup.fresh {
                    self.queue_template(
                        TemplateSlot::Statusline,
                        ctx.signature(),
                        TemplateInput::Statusline {
                            ctx: Box::new(ctx.clone()),
                        },
                    );
                }
                return StatuslineTemplateOutcome {
                    parts: lookup.value,
                    replace: helix_js::statusline_replaces(st),
                    zones: Some(helix_js::statusline_zones(st)),
                };
            }
        }
        let signature = ctx.signature();
        let mut parts = Vec::new();
        let mut replace = false;
        let mut zones = [1u16, 1, 1];
        let mut any = false;
        let mut all_fresh = true;
        let mut any_runtime = false;
        for runtime in &self.runtimes {
            if !runtime.has_statusline() {
                continue;
            }
            any_runtime = true;
            let lookup = runtime.statusline_lookup(signature);
            if !lookup.fresh {
                all_fresh = false;
            }
            let Some(value) = lookup.value else {
                continue;
            };
            if value.get("parts").is_some_and(|parts| !parts.is_null()) {
                any = true;
                if let Some(entries) = value.get("parts").and_then(Value::as_array) {
                    for entry in entries {
                        let Some(text) = entry.get("text").and_then(Value::as_str) else {
                            continue;
                        };
                        parts.push(helix_js::StatuslinePart {
                            text: text.to_string(),
                            style: entry
                                .get("style")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            zone: entry
                                .get("zone")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        });
                    }
                }
            }
            if value.get("replace").and_then(Value::as_bool) == Some(true) {
                replace = true;
            }
            if let Some(entries) = value.get("zones").and_then(Value::as_array) {
                if entries.len() == 3 {
                    if let (Some(l), Some(c), Some(r)) = (
                        entries[0].as_u64(),
                        entries[1].as_u64(),
                        entries[2].as_u64(),
                    ) {
                        zones = [l as u16, c as u16, r as u16];
                    }
                }
            }
        }
        if any_runtime && !all_fresh {
            self.queue_template(
                TemplateSlot::Statusline,
                signature,
                TemplateInput::Statusline {
                    ctx: Box::new(ctx.clone()),
                },
            );
        }
        StatuslineTemplateOutcome {
            parts: any.then_some(parts),
            replace: any && replace,
            zones: any.then_some(zones),
        }
    }

    /// Look up the keymap hint template result, queueing evaluation when stale.
    pub fn keymap_hint_template(
        &mut self,
        st: Option<&helix_js::host::HostState>,
        title: &str,
        mode: Option<&str>,
        prefix: Option<&str>,
        entries: &[helix_js::KeymapHintEntry],
    ) -> Option<helix_js::KeymapHint> {
        let signature = helix_js::keymap_hint_signature(st, title, mode, prefix, entries);
        if let Some(st) = st {
            if helix_js::keymap_hint_registered_in(st) {
                let lookup = helix_js::cached_keymap_hint_ctx_in(st, title, mode, prefix, entries);
                if !lookup.fresh {
                    self.queue_template(
                        TemplateSlot::KeymapHint,
                        signature,
                        TemplateInput::KeymapHint {
                            title: title.to_string(),
                            mode: mode.map(str::to_string),
                            prefix: prefix.map(str::to_string),
                            entries: entries.to_vec(),
                        },
                    );
                }
                return lookup.value;
            }
        }
        let mut value = None;
        let mut all_fresh = true;
        let mut any_runtime = false;
        for runtime in &self.runtimes {
            if !runtime.has_keymap_hint() {
                continue;
            }
            any_runtime = true;
            let lookup = runtime.keymap_hint_lookup(signature);
            if !lookup.fresh {
                all_fresh = false;
            }
            if value.is_none() {
                value = lookup.value;
            }
        }
        if any_runtime && !all_fresh {
            self.queue_template(
                TemplateSlot::KeymapHint,
                signature,
                TemplateInput::KeymapHint {
                    title: title.to_string(),
                    mode: mode.map(str::to_string),
                    prefix: prefix.map(str::to_string),
                    entries: entries.to_vec(),
                },
            );
        }
        value
    }

    pub fn has_template_work(&self) -> bool {
        !self.pending_templates.is_empty()
            || !self.inflight_templates.is_empty()
            || self
                .runtimes
                .iter()
                .any(ProtocolPluginRuntime::has_pending_viewports)
    }

    /// Evaluate queued template inputs and poll asynchronous worker responses.
    /// Called outside the paint stack (before `compositor.render`).
    pub fn pump_templates(&mut self, st: Option<&helix_js::host::HostState>) -> bool {
        let mut evaluated = false;
        for idx in 0..self.runtimes.len() {
            let (responses, viewport_applied) = self.runtimes[idx].poll_template_responses();
            if viewport_applied {
                evaluated = true;
            }
            for response in responses {
                if let Some(pos) = self.inflight_templates.iter().position(|inflight| {
                    inflight.runtime == idx && inflight.request_id == response.id
                }) {
                    let inflight = self.inflight_templates.remove(pos);
                    let messages = self.runtimes[idx].apply_template_response(
                        inflight.slot,
                        inflight.signature,
                        response,
                    );
                    evaluated = true;
                    if let Some(st) = st {
                        for message in messages {
                            helix_js::host::push_message_in(st, message);
                        }
                    }
                    continue;
                }
                if let Some(pos) = self.inflight_inputs.iter().position(|inflight| {
                    inflight.runtime == idx && inflight.request_id == response.id
                }) {
                    let inflight = self.inflight_inputs.remove(pos);
                    match self.runtimes[idx].apply_async_input_response(response) {
                        Ok(result) => {
                            if let Some(st) = st {
                                if let Some(messages) =
                                    result.get("messages").and_then(Value::as_array)
                                {
                                    for message in messages.iter().filter_map(Value::as_str) {
                                        helix_js::host::push_message_in(st, message);
                                    }
                                }
                            }
                            if result.get("outcome").and_then(Value::as_str) == Some("close") {
                                self.pending_surface_closes.push(inflight.surface_id);
                            }
                            evaluated = true;
                        }
                        Err(error) => {
                            log::warn!(
                                "protocol surface input failed for '{}': {:?}: {}",
                                self.runtimes[idx].name(),
                                error.code,
                                error.message
                            );
                        }
                    }
                }
            }
        }

        let now = Instant::now();
        let expired: Vec<usize> = self
            .inflight_templates
            .iter()
            .enumerate()
            .filter_map(|(pos, inflight)| (inflight.deadline <= now).then_some(pos))
            .collect();
        for pos in expired.into_iter().rev() {
            let inflight = self.inflight_templates.remove(pos);
            log::warn!(
                "protocol template {:?} timed out for '{}'",
                inflight.slot,
                self.runtimes[inflight.runtime].name()
            );
            self.runtimes[inflight.runtime].mark_dead();
            self.runtimes[inflight.runtime].fail_template(inflight.slot, inflight.signature);
            evaluated = true;
        }

        let expired_inputs: Vec<usize> = self
            .inflight_inputs
            .iter()
            .enumerate()
            .filter_map(|(pos, inflight)| (inflight.deadline <= now).then_some(pos))
            .collect();
        for pos in expired_inputs.into_iter().rev() {
            let inflight = self.inflight_inputs.remove(pos);
            log::warn!(
                "protocol surface input timed out for '{}'",
                self.runtimes[inflight.runtime].name()
            );
            self.runtimes[inflight.runtime].mark_dead();
        }

        let pending = std::mem::take(&mut self.pending_templates);
        for (slot, entry) in pending {
            if let Some(st) = st {
                if slot_has_inprocess(st, slot) {
                    evaluate_inprocess(st, &entry.input);
                    evaluated = true;
                    continue;
                }
            }
            let targets: Vec<usize> = self
                .runtimes
                .iter()
                .enumerate()
                .filter_map(|(idx, runtime)| {
                    let matches_slot = match slot {
                        TemplateSlot::Prompt => runtime.has_prompt_render(),
                        TemplateSlot::Picker => runtime.has_picker_render(),
                        TemplateSlot::Statusline => runtime.has_statusline(),
                        TemplateSlot::KeymapHint => runtime.has_keymap_hint(),
                    };
                    matches_slot.then_some(idx)
                })
                .collect();
            if targets.is_empty() {
                continue;
            }
            let state_json = template_state_json(&entry.input);
            let mut retry = false;
            for idx in targets {
                if self.runtimes[idx].template_is_fresh(slot, entry.signature) {
                    continue;
                }
                let inflight_revision = self
                    .inflight_templates
                    .iter()
                    .find(|inflight| inflight.slot == slot && inflight.runtime == idx)
                    .map(|inflight| inflight.revision);
                if let Some(inflight_revision) = inflight_revision {
                    if inflight_revision < entry.revision {
                        retry = true;
                    }
                    continue;
                }
                if self.runtimes[idx].transport == RuntimeKind::InProcess {
                    let messages = self.runtimes[idx].evaluate_template_now(
                        slot,
                        entry.signature,
                        state_json.clone(),
                        template_timeout(slot),
                    );
                    evaluated = true;
                    if let Some(st) = st {
                        for message in messages {
                            helix_js::host::push_message_in(st, message);
                        }
                    }
                } else {
                    match self.runtimes[idx].request_template_async(slot, state_json.clone()) {
                        Ok(request_id) => {
                            self.inflight_templates.push(InflightTemplate {
                                slot,
                                runtime: idx,
                                request_id,
                                revision: entry.revision,
                                signature: entry.signature,
                                deadline: Instant::now() + template_timeout(slot),
                            });
                        }
                        Err(error) => {
                            log::warn!(
                                "protocol template {:?} request failed for '{}': {:?}: {}",
                                slot,
                                self.runtimes[idx].name(),
                                error.code,
                                error.message
                            );
                            self.runtimes[idx].fail_template(slot, entry.signature);
                            evaluated = true;
                        }
                    }
                }
            }
            if retry {
                self.pending_templates.entry(slot).or_insert(entry);
            }
        }
        evaluated
    }

    /// Whether any isolated runtime registered a statusline hook.
    pub fn has_statusline(&self) -> bool {
        self.runtimes.iter().any(|runtime| runtime.has_statusline())
    }

    /// Evaluate statusline hooks in isolated runtimes and merge their parts.
    pub fn query_statusline(
        &mut self,
        context: &Value,
        signature: u64,
        timeout: Duration,
    ) -> Option<ProtocolStatusline> {
        let mut parts = Vec::new();
        let mut replace = false;
        let mut zones = [1u16, 1, 1];
        let mut any = false;
        for runtime in &mut self.runtimes {
            if !runtime.has_statusline() {
                continue;
            }
            let Ok(value) = runtime.statusline_cached(context.clone(), signature, timeout) else {
                continue;
            };
            if value.get("parts").is_some_and(|parts| !parts.is_null()) {
                any = true;
                if let Some(entries) = value.get("parts").and_then(Value::as_array) {
                    for entry in entries {
                        let Some(text) = entry.get("text").and_then(Value::as_str) else {
                            continue;
                        };
                        parts.push(helix_js::StatuslinePart {
                            text: text.to_string(),
                            style: entry
                                .get("style")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                            zone: entry
                                .get("zone")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        });
                    }
                }
            }
            if value.get("replace").and_then(Value::as_bool) == Some(true) {
                replace = true;
            }
            if let Some(entries) = value.get("zones").and_then(Value::as_array) {
                if entries.len() == 3 {
                    if let (Some(l), Some(c), Some(r)) = (
                        entries[0].as_u64(),
                        entries[1].as_u64(),
                        entries[2].as_u64(),
                    ) {
                        zones = [l as u16, c as u16, r as u16];
                    }
                }
            }
        }
        any.then_some(ProtocolStatusline {
            parts,
            replace,
            zones,
        })
    }

    /// Command names/docs advertised by all isolated runtimes (for palette/completion).
    pub fn command_entries(&self) -> Vec<(String, String)> {
        self.runtimes
            .iter()
            .flat_map(|runtime| runtime.commands().iter().cloned())
            .collect()
    }

    /// Invoke a picker selection callback in the owning protocol runtime and
    /// return the resulting host UI requests.
    pub fn picker_action(
        &mut self,
        plugin: &str,
        source: &str,
        payload: &[String],
        timeout: Duration,
    ) -> Result<Vec<helix_js::UiRequest>, RpcError> {
        self.clear_hook_caches();
        let Some(runtime) = self.runtimes.iter_mut().find(|r| r.name() == plugin) else {
            return Err(RpcError::new(
                ErrorCode::NotRunning,
                format!("protocol plugin '{plugin}' is not running"),
            ));
        };
        runtime.picker_action(source, payload, timeout)
    }

    /// Ask the owning protocol runtime for picker preview metadata.
    pub fn picker_preview(
        &mut self,
        plugin: &str,
        source: &str,
        payload: &[String],
        timeout: Duration,
    ) -> Option<(String, usize)> {
        self.clear_hook_caches();
        self.runtimes
            .iter_mut()
            .find(|r| r.name() == plugin)
            .and_then(|runtime| runtime.picker_preview(source, payload, timeout))
    }

    /// Whether any protocol runtime registered a keymap hint hook.
    pub fn has_keymap_hint(&self) -> bool {
        self.runtimes
            .iter()
            .any(|runtime| runtime.has_keymap_hint())
    }

    /// Evaluate registered keymap hint hooks in isolated runtimes.
    pub fn query_keymap_hint(
        &mut self,
        title: &str,
        mode: Option<&str>,
        prefix: Option<&str>,
        entries: &[helix_js::KeymapHintEntry],
        host_state: Option<&helix_js::host::HostState>,
        timeout: Duration,
    ) -> Option<helix_js::KeymapHint> {
        for runtime in &mut self.runtimes {
            if !runtime.has_keymap_hint() {
                continue;
            }
            let (hint, messages) = runtime.keymap_hint(title, mode, prefix, entries, timeout);
            if let Some(host_state) = host_state {
                for message in messages {
                    helix_js::host::push_message_in(host_state, message);
                }
            }
            if hint.is_some() {
                return hint;
            }
        }
        None
    }

    /// Notify the runtime owning a surface that the host closed it.
    pub fn close_surface(
        &mut self,
        surface_id: u64,
        timeout: Duration,
    ) -> Option<Result<Value, RpcError>> {
        let runtime = self
            .runtimes
            .iter_mut()
            .find(|runtime| runtime.handles_surface(surface_id))?;
        Some(runtime.close_surface(surface_id, timeout))
    }

    /// Publish the current pane-mode snapshot to all protocol runtimes.
    pub fn publish_pane_mode(&mut self, snapshot: Value, timeout: Duration) {
        for runtime in &mut self.runtimes {
            runtime.set_pane_mode(snapshot.clone(), timeout);
        }
    }

    /// Whether any protocol runtime registered a command-line render hook.
    pub fn has_prompt_render(&self) -> bool {
        self.runtimes
            .iter()
            .any(|runtime| runtime.has_prompt_render())
    }

    /// Render one command-line frame through the first protocol runtime that
    /// registered a prompt render hook.
    pub fn query_prompt_render(
        &mut self,
        state: &helix_js::prompt_template::PromptTemplateState,
        width: u16,
        height: u16,
        timeout: Duration,
    ) -> Option<helix_protocol::UiNode> {
        let state = json!({
            "prefix": state.prefix,
            "line": state.line,
            "cursor": state.cursor,
            "suggestion": state.suggestion,
            "doc": state.doc,
            "width": width,
            "height": height,
            "selected": state.selected,
            "completions": state.completions.iter().map(|completion| json!({
                "text": completion.text,
                "style": completion.style,
                "doc": completion.doc,
            })).collect::<Vec<_>>(),
        });
        let signature = hash_json(&state);
        for runtime in &mut self.runtimes {
            if !runtime.has_prompt_render() {
                continue;
            }
            if let Some(content) = runtime.prompt_render_cached(state.clone(), signature, timeout) {
                return Some(content);
            }
        }
        None
    }

    /// Whether any protocol runtime registered a picker render hook.
    pub fn has_picker_render(&self) -> bool {
        self.runtimes
            .iter()
            .any(|runtime| runtime.has_picker_render())
    }

    /// Render one picker frame through the first protocol runtime with a hook.
    pub fn query_picker_render(
        &mut self,
        state: &helix_js::picker_template::PickerTemplateState,
        width: u16,
        height: u16,
        timeout: Duration,
    ) -> Option<helix_protocol::UiNode> {
        let state = json!({
            "title": state.title,
            "query": state.query,
            "prompt_cursor": state.prompt_cursor,
            "matched": state.matched,
            "total": state.total,
            "cursor": state.cursor,
            "offset": state.offset,
            "running": state.running,
            "preview": state.preview,
            "width": width,
            "height": height,
            "rows": state.rows,
        });
        let signature = hash_json(&state);
        for runtime in &mut self.runtimes {
            if !runtime.has_picker_render() {
                continue;
            }
            if let Some(content) = runtime.picker_render_cached(state.clone(), signature, timeout) {
                return Some(content);
            }
        }
        None
    }

    pub fn take_pending_server_rows(&mut self) -> Vec<(String, u64)> {
        let mut out = Vec::new();
        for runtime in &mut self.runtimes {
            let name = runtime.name().to_string();
            out.extend(
                runtime
                    .take_pending_server_rows()
                    .into_iter()
                    .map(|id| (name.clone(), id)),
            );
        }
        out
    }

    pub fn take_pending_buffer_text(&mut self) -> Vec<(String, PendingBufferText)> {
        let mut out = Vec::new();
        for runtime in &mut self.runtimes {
            let name = runtime.name().to_string();
            out.extend(
                runtime
                    .take_pending_buffer_text()
                    .into_iter()
                    .map(|request| (name.clone(), request)),
            );
        }
        out
    }

    pub fn has_pending_buffer_text(&self) -> bool {
        self.runtimes
            .iter()
            .any(|runtime| !runtime.pending_buffer_text.is_empty())
    }

    pub fn take_pending_watch_requests(&mut self) -> Vec<(String, PendingWatch)> {
        let mut out = Vec::new();
        for runtime in &mut self.runtimes {
            let name = runtime.name().to_string();
            out.extend(
                runtime
                    .take_pending_watches()
                    .into_iter()
                    .map(|request| (name.clone(), request)),
            );
        }
        out
    }

    fn remove_protocol_watches(&mut self, plugin: &str, watch_id: Option<u64>) {
        self.protocol_watches.retain(|watch| {
            watch.plugin != plugin || watch_id.is_some_and(|id| watch.watch_id != id)
        });
    }

    pub fn has_pending_watch_requests(&self) -> bool {
        self.runtimes
            .iter()
            .any(|runtime| !runtime.pending_watches.is_empty())
    }

    pub fn apply_pending_watch_request(&mut self, plugin: &str, request: PendingWatch) {
        match request {
            PendingWatch::Watch { watch_id, path } => {
                self.remove_protocol_watches(plugin, Some(watch_id));
                let (tx, rx) = std::sync::mpsc::channel();
                match crate::plugins_watch::watch_with_sender(&path, watch_id, tx) {
                    Ok(watcher) => self.protocol_watches.push(ProtocolWatch {
                        plugin: plugin.to_string(),
                        watch_id,
                        _path: std::path::PathBuf::from(path),
                        _watcher: watcher,
                        rx,
                    }),
                    Err(error) => {
                        log::warn!("protocol watch '{path}' for '{plugin}' failed: {error}");
                    }
                }
            }
            PendingWatch::Unwatch { watch_id } => {
                self.remove_protocol_watches(plugin, Some(watch_id));
            }
        }
    }

    pub fn drain_protocol_watch_events(
        &mut self,
    ) -> Vec<(String, u64, Vec<helix_js::WatchChange>)> {
        let mut out = Vec::new();
        self.protocol_watches.retain_mut(|watch| loop {
            match watch.rx.try_recv() {
                Ok(helix_js::WatchEvent::Changed(id, changes)) => {
                    out.push((watch.plugin.clone(), id, changes));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return true,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return false,
            }
        });
        out
    }

    pub fn deliver_protocol_watch_event(
        &mut self,
        plugin: &str,
        watch_id: u64,
        changes: Vec<helix_js::WatchChange>,
        timeout: Duration,
    ) -> Option<Result<Vec<String>, RpcError>> {
        self.clear_hook_caches();
        let runtime = self.runtimes.iter_mut().find(|r| r.name() == plugin)?;
        Some(runtime.deliver_watch_event(watch_id, changes, timeout))
    }

    pub fn take_pending_server_tasks(&mut self) -> Vec<(String, PendingServerTask)> {
        let mut out = Vec::new();
        for runtime in &mut self.runtimes {
            let name = runtime.name().to_string();
            out.extend(
                runtime
                    .take_pending_server_tasks()
                    .into_iter()
                    .map(|task| (name.clone(), task)),
            );
        }
        out
    }

    pub fn register_server_task_receiver(
        &mut self,
        plugin: String,
        task_id: u64,
        receiver: std::sync::mpsc::Receiver<helix_js::ServerTaskEvent>,
    ) {
        self.server_task_receivers.push((plugin, task_id, receiver));
    }

    pub fn deliver_server_rows(
        &mut self,
        plugin: &str,
        request_id: u64,
        rows: Vec<helix_js::HelixServersSnapshot>,
        timeout: Duration,
    ) -> Option<Result<(), RpcError>> {
        self.clear_hook_caches();
        let runtime = self.runtimes.iter_mut().find(|r| r.name() == plugin)?;
        Some(runtime.deliver_server_rows(request_id, rows, timeout))
    }

    pub fn deliver_buffer_text(
        &mut self,
        plugin: &str,
        request_id: u64,
        result: Result<String, String>,
        timeout: Duration,
    ) -> Option<Result<Vec<String>, RpcError>> {
        self.clear_hook_caches();
        let runtime = self.runtimes.iter_mut().find(|r| r.name() == plugin)?;
        Some(runtime.deliver_buffer_text(request_id, result, timeout))
    }

    pub fn drain_server_task_events(&mut self, timeout: Duration) {
        use std::sync::mpsc::TryRecvError;
        let mut events = Vec::new();
        let mut keep = Vec::new();
        for (plugin, task_id, receiver) in self.server_task_receivers.drain(..) {
            loop {
                match receiver.try_recv() {
                    Ok(event) => events.push((plugin.clone(), event)),
                    Err(TryRecvError::Empty) => {
                        keep.push((plugin, task_id, receiver));
                        break;
                    }
                    Err(TryRecvError::Disconnected) => break,
                }
            }
        }
        self.server_task_receivers = keep;
        for (plugin, event) in events {
            if let Some(runtime) = self.runtimes.iter_mut().find(|r| r.name() == plugin) {
                if let Err(error) = runtime.deliver_server_task_event(event, timeout) {
                    log::warn!("protocol server task event for '{plugin}' failed: {error:?}");
                }
            }
        }
    }

    /// Route a declarative UI input event to the runtime owning its surface.
    pub fn dispatch_surface_input(
        &mut self,
        event: helix_protocol::UiInputEvent,
        timeout: Duration,
    ) -> Option<Result<Value, RpcError>> {
        let runtime = self
            .runtimes
            .iter_mut()
            .find(|runtime| runtime.handles_surface(event.surface_id))?;
        Some(runtime.input_event(event, timeout))
    }

    /// Route a key without blocking the UI thread on a slow/hung worker.
    /// Fast workers answer within `wait_budget` and keep exact outcome semantics;
    /// slower workers continue asynchronously and their result is applied by the pump.
    pub(crate) fn dispatch_surface_input_async(
        &mut self,
        event: helix_protocol::UiInputEvent,
        wait_budget: Duration,
    ) -> Option<SurfaceInputDispatch> {
        let surface_id = event.surface_id;
        self.dispatch_surface_event_async(surface_id, SurfaceInputEvent::Key { event }, wait_budget)
    }

    pub(crate) fn dispatch_surface_paste_async(
        &mut self,
        surface_id: u64,
        target: String,
        text: String,
        wait_budget: Duration,
    ) -> Option<SurfaceInputDispatch> {
        self.dispatch_surface_event_async(
            surface_id,
            SurfaceInputEvent::Paste {
                surface_id,
                target,
                text,
            },
            wait_budget,
        )
    }

    fn dispatch_surface_event_async(
        &mut self,
        surface_id: u64,
        event: SurfaceInputEvent,
        wait_budget: Duration,
    ) -> Option<SurfaceInputDispatch> {
        let idx = self
            .runtimes
            .iter()
            .position(|runtime| runtime.handles_surface(surface_id))?;
        let request_id = match self.runtimes[idx].surface_input_async(event) {
            Ok(id) => id,
            Err(error) => return Some(SurfaceInputDispatch::Immediate(Err(error))),
        };
        if let Some(response) = self.runtimes[idx].wait_async_response(request_id, wait_budget) {
            let result = self.runtimes[idx].apply_async_input_response(response);
            return Some(SurfaceInputDispatch::Immediate(result));
        }
        if self.inflight_inputs.len() >= MAX_INFLIGHT_INPUTS {
            let dropped = self.inflight_inputs.remove(0);
            log::warn!(
                "protocol surface input queue full for '{}'; dropped request {} on surface {}",
                self.runtimes[dropped.runtime].name(),
                dropped.request_id,
                dropped.surface_id
            );
        }
        self.inflight_inputs.push(InflightInput {
            runtime: idx,
            request_id,
            surface_id,
            deadline: Instant::now() + Duration::from_secs(5),
        });
        Some(SurfaceInputDispatch::Queued)
    }

    pub(crate) fn take_pending_surface_closes(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.pending_surface_closes)
    }

    /// Deactivate and remove every protocol runtime (used by reload-all before
    /// re-running init.js, which re-queues manifest-backed protocol plugins).
    pub fn unload_all_runtimes(&mut self) -> Vec<(u64, bool)> {
        let mut surfaces = Vec::new();
        for mut runtime in self.runtimes.drain(..) {
            surfaces.extend(runtime.take_surface_ids());
            runtime.deactivate(Duration::from_millis(2000));
        }
        self.protocol_watches.clear();
        self.retry_patches.clear();
        self.inflight_templates.clear();
        self.inflight_inputs.clear();
        surfaces
    }

    fn purge_inflight_for_runtime(&mut self, index: usize, removed: bool) {
        self.inflight_templates.retain_mut(|inflight| {
            if inflight.runtime == index {
                return false;
            }
            if removed && inflight.runtime > index {
                inflight.runtime -= 1;
            }
            true
        });
        self.inflight_inputs.retain_mut(|inflight| {
            if inflight.runtime == index {
                return false;
            }
            if removed && inflight.runtime > index {
                inflight.runtime -= 1;
            }
            true
        });
    }

    /// Deactivate and remove a protocol runtime, returning its open surfaces
    /// `(surface_id, is_panel)` so the caller can close proxy windows.
    pub fn unload_runtime(&mut self, name: &str) -> Option<Vec<(u64, bool)>> {
        let index = self
            .runtimes
            .iter()
            .position(|runtime| runtime.name() == name)?;
        let mut runtime = self.runtimes.remove(index);
        self.remove_protocol_watches(name, None);
        self.purge_inflight_for_runtime(index, true);
        let surfaces = runtime.take_surface_ids();
        runtime.deactivate(Duration::from_millis(2000));
        let ids: Vec<u64> = surfaces.iter().map(|(id, _)| *id).collect();
        self.retry_patches
            .retain(|batch| !ids.contains(&batch.surface_id));
        Some(surfaces)
    }

    /// Reload one protocol runtime in place from its manifest entry: builds a
    /// replacement runtime first (old stays alive on failure), then swaps it in.
    pub fn reload_runtime(
        &mut self,
        name: &str,
        timeout: Duration,
    ) -> Result<Option<RuntimeReload>, RpcError> {
        let Some(index) = self
            .runtimes
            .iter()
            .position(|runtime| runtime.name() == name)
        else {
            return Ok(None);
        };
        let old = &self.runtimes[index];
        let mut config = old.config.clone();
        if let Some(entry) = config.get("entry").and_then(Value::as_str) {
            let script = std::fs::read_to_string(entry).map_err(|error| {
                RpcError::new(
                    ErrorCode::InvalidParams,
                    format!("plugin-reload: failed to read '{entry}': {error}"),
                )
            })?;
            if let Some(object) = config.as_object_mut() {
                object.insert("script".into(), Value::String(script));
            }
        }
        let descriptor = old.descriptor.clone();
        let transport = old.transport;
        let manifest_keymaps = old.manifest_keymaps.clone();
        let mut replacement =
            ProtocolPluginRuntime::start_with_runtime(descriptor, config, transport, timeout)?;
        replacement.manifest_keymaps = manifest_keymaps;
        let mut keymaps = manifest_keymap_requests(
            &replacement.name,
            &replacement.manifest_keymaps,
            replacement.commands(),
        );
        keymaps.extend(replacement.take_pending_keymaps());
        let old = &mut self.runtimes[index];
        let surfaces = old.take_surface_ids();
        old.deactivate(Duration::from_millis(2000));
        self.remove_protocol_watches(name, None);
        let old_ids: Vec<u64> = surfaces.iter().map(|(id, _)| *id).collect();
        self.retry_patches
            .retain(|batch| !old_ids.contains(&batch.surface_id));
        self.runtimes[index] = replacement;
        self.purge_inflight_for_runtime(index, false);
        Ok(Some(RuntimeReload { surfaces, keymaps }))
    }

    /// Whether any protocol runtime subscribed to `name` via its event list.
    pub fn has_event_handlers(&self, name: &str) -> bool {
        self.runtimes
            .iter()
            .any(|runtime| runtime.handles_event(name))
    }

    /// Deliver a host event to every subscribed protocol runtime.
    pub fn dispatch_event(
        &mut self,
        name: &str,
        payload: String,
        timeout: Duration,
    ) -> Vec<(String, Result<Value, RpcError>)> {
        let mut outcomes = Vec::new();
        for runtime in &mut self.runtimes {
            if !runtime.handles_event(name) {
                continue;
            }
            let plugin = runtime.name().to_string();
            let outcome = runtime.event(name, payload.clone(), timeout);
            outcomes.push((plugin, outcome));
        }
        outcomes
    }
}

/// Result of reloading one protocol runtime: old surfaces to close and new
/// keymap requests to bind.
pub struct RuntimeReload {
    pub surfaces: Vec<(u64, bool)>,
    pub keymaps: Vec<helix_js::UiRequest>,
}

pub fn with_protocol_plugins<R>(
    editor: &helix_view::Editor,
    f: impl FnOnce(&mut ProtocolPlugins) -> R,
) -> R {
    editor.with_extension::<ProtocolPlugins, _>(f)
}

/// Seed a protocol worker's init config with the session host's environment
/// (plugin roots, runtime dirs, config dir, viewport, and `[plugins]` overrides).
pub(crate) fn init_config_with_host_env(
    mut config: Value,
    st: Option<&helix_js::host::HostState>,
) -> Value {
    let Some(st) = st else {
        return config;
    };
    let Some(object) = config.as_object_mut() else {
        return config;
    };
    object.insert(
        "plugin_overrides".into(),
        Value::String(helix_js::plugin_overrides_json(st)),
    );
    object.insert(
        "plugin_roots".into(),
        json!(helix_js::plugin_roots_snapshot_in(st)),
    );
    object.insert(
        "runtime_dirs".into(),
        json!(helix_js::runtime_dirs_snapshot_in(st)),
    );
    if let Some(dir) = helix_js::config_dir_snapshot_in(st) {
        object.insert("config_dir".into(), json!(dir.to_string_lossy()));
    }
    let (width, height) = helix_js::viewport_snapshot_in(st);
    object.insert("viewport".into(), json!([width, height]));
    config
}

pub(crate) struct ManifestLoad {
    pub descriptor: PluginDescriptor,
    pub config: Value,
    pub runtime: helix_protocol::RuntimeKind,
    pub library: bool,
    pub entry_path: String,
    pub keymaps: Vec<helix_js::KeymapContribution>,
}

/// Parse a `plugin.json` path and resolve effective runtime (third-party default:
/// process; explicit `runtime: "inprocess"` overrides).
pub(crate) fn manifest_load_info(path: &str) -> anyhow::Result<Option<ManifestLoad>> {
    let file = std::path::Path::new(path);
    if file.file_name().and_then(|n| n.to_str()) != Some("plugin.json") {
        return Ok(None);
    }
    let text = std::fs::read_to_string(file)
        .map_err(|e| anyhow::anyhow!("failed to read '{path}': {e}"))?;
    let manifest: helix_js::PluginStaticManifest = serde_json::from_str(&text)
        .map_err(|e| anyhow::anyhow!("invalid plugin.json '{path}': {e}"))?;
    let runtime = manifest.effective_runtime(false);
    let dir = file.parent().unwrap_or_else(|| std::path::Path::new("."));
    let main = manifest.main.as_deref().unwrap_or("plugin.js");
    let entry = dir.join(main);
    let script = std::fs::read_to_string(&entry)
        .map_err(|e| anyhow::anyhow!("failed to read plugin entry '{}': {e}", entry.display()))?;
    let keymaps = manifest.contributes.keymaps.clone();
    let settings_schema = manifest
        .contributes
        .settings
        .as_object()
        .filter(|settings| !settings.is_empty())
        .map(|_| manifest.contributes.settings.to_string());
    let permissions = manifest.permissions.unwrap_or_default();
    let descriptor = PluginDescriptor {
        name: manifest.name.clone(),
        version: manifest.version,
        main: manifest.main,
        runtime: Some(runtime),
        permissions: helix_protocol::PermissionSet {
            process: permissions.process,
            fs_read: permissions.fs_read,
            fs_write: permissions.fs_write,
            editor: permissions.editor,
        },
    };
    Ok(Some(ManifestLoad {
        descriptor,
        config: json!({
            "script": script,
            "entry": entry.to_string_lossy(),
            "settings_schema": settings_schema,
        }),
        runtime,
        library: manifest.library,
        entry_path: entry.to_string_lossy().into_owned(),
        keymaps,
    }))
}

/// Manifest keymaps whose command is advertised by an isolated plugin become
/// host-side `MapKey` requests (same path as in-process manifest keymaps).
pub(crate) fn manifest_keymap_requests(
    plugin_name: &str,
    keymaps: &[helix_js::KeymapContribution],
    commands: &[(String, String)],
) -> Vec<helix_js::UiRequest> {
    keymaps
        .iter()
        .filter_map(|km| {
            let (_, doc) = commands.iter().find(|(name, _)| name == &km.command)?;
            Some(helix_js::UiRequest::MapKey(helix_js::MapKeyReq {
                mode: km.mode.clone(),
                key: km.key.clone(),
                command: km.command.clone(),
                unbind: false,
                owner: Some(plugin_name.to_string()),
                doc: (!doc.is_empty()).then(|| doc.clone()),
                scope: None,
            }))
        })
        .collect()
}

fn hash_json(value: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.to_string().hash(&mut h);
    h.finish()
}

pub struct ProtocolStatusline {
    pub parts: Vec<helix_js::StatuslinePart>,
    pub replace: bool,
    pub zones: [u16; 3],
}

pub struct ProtocolPluginRuntime {
    name: String,
    descriptor: PluginDescriptor,
    config: Value,
    transport: RuntimeKind,
    manifest_keymaps: Vec<helix_js::KeymapContribution>,
    worker: PluginHost,
    broker: CapabilityBroker,
    pending_patches: Vec<UiPatchBatch>,
    /// Latest unflushed surface tree per surface (single-flight coalescing by revision).
    pending_surface_updates: std::collections::HashMap<u64, (u64, UiNode)>,
    inflight_viewports: Vec<RuntimeInflightViewport>,
    pending_keymaps: Vec<helix_js::UiRequest>,
    pending_requests: Vec<helix_js::UiRequest>,
    /// Worker-local terminal view_id → host-assigned view_id.
    terminal_views: std::collections::HashMap<u64, u64>,
    pending_native_commands: Vec<helix_js::NativeCommandReq>,
    pending_server_rows: Vec<u64>,
    pending_buffer_text: Vec<PendingBufferText>,
    pending_watches: Vec<PendingWatch>,
    pending_server_tasks: Vec<PendingServerTask>,
    pending_providers: Vec<helix_js::content_api::ContentProviderInfo>,
    known_providers: std::collections::HashSet<String>,
    pending_keymap_scopes: Vec<(String, Value)>,
    known_keymap_scopes: std::collections::HashSet<String>,
    pending_surfaces: Vec<Value>,
    commands: Vec<(String, String)>,
    events: std::collections::HashSet<String>,
    surfaces: std::collections::HashSet<u64>,
    surface_panels: std::collections::HashMap<u64, bool>,
    surface_viewports: std::collections::HashMap<u64, (u16, u16)>,
    snapshot_revs: std::collections::HashMap<ResourceKind, u64>,
    snapshot_cache: std::collections::HashMap<ResourceKind, Value>,
    snapshot_subscriptions: std::collections::HashSet<ResourceKind>,
    has_statusline: bool,
    has_keymap_hint: bool,
    has_prompt_render: bool,
    has_picker_render: bool,
    statusline_cache: Option<(u64, Value)>,
    prompt_render_cache: Option<(u64, Option<helix_protocol::UiNode>)>,
    picker_render_cache: Option<(u64, Option<helix_protocol::UiNode>)>,
    keymap_hint_cache: Option<(u64, Option<helix_js::KeymapHint>, Vec<String>)>,
}

fn parse_surfaces(result: &Value) -> Vec<Value> {
    result
        .get("surfaces")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn parse_surface_open(value: &Value) -> Option<(helix_js::UiRequest, u64, (u16, u16))> {
    let kind = value.get("kind")?.as_str()?;
    let id = value.get("id")?.as_u64()?;
    let text = |key: &str| value.get(key).and_then(Value::as_str);
    let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    let number = |key: &str| value.get(key).and_then(Value::as_u64).map(|n| n as u16);
    let pair = |key: &str| {
        let entries = value.get(key)?.as_array()?;
        Some((
            entries.first()?.as_u64()? as u16,
            entries.get(1)?.as_u64()? as u16,
        ))
    };
    match kind {
        "popup" => {
            let width = number("width");
            let height = number("height");
            let request = helix_js::OpenPopupReq {
                id,
                width,
                height,
                position: pair("position"),
                layer: text("layer").unwrap_or("plugin-popup").to_string(),
                center: flag("center"),
                bottom: flag("bottom"),
                keep_pane_mode: flag("keep_pane_mode"),
                delegate_unhandled: value.get("delegate_unhandled").and_then(Value::as_bool),
                size_pct: pair("size_pct"),
                native: flag("native"),
                scope: text("scope").map(str::to_string),
                esc_blur: flag("esc_blur"),
            };
            let (mut view_w, mut view_h) = (width.unwrap_or(80), height.unwrap_or(24));
            if flag("native") {
                // The popup component supplies the border around the proxy
                // surface; worker render callbacks expect the inner content box
                // (matching the host native dialog render area).
                view_w = view_w.saturating_sub(2).max(1);
                view_h = view_h.saturating_sub(2).max(1);
            }
            Some((
                helix_js::UiRequest::OpenPopup(request),
                id,
                (view_w, view_h),
            ))
        }
        "panel" => {
            let request = helix_js::OpenPanelReq {
                id,
                side: text("side").unwrap_or("right").to_string(),
                size: number("size").unwrap_or(30),
                focusable: flag("focusable"),
                rail: flag("rail"),
                at: text("at").map(str::to_string),
                scope: text("scope").map(str::to_string),
                owner: text("owner").map(str::to_string),
            };
            Some((helix_js::UiRequest::OpenPanel(request), id, (80, 24)))
        }
        _ => None,
    }
}

fn surface_decl_from_open(value: &Value, surface_id: u64, panel: bool) -> SurfaceDecl {
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
    let number = |key: &str| value.get(key).and_then(Value::as_u64).map(|n| n as u16);
    let flag = |key: &str| value.get(key).and_then(Value::as_bool);
    let pair = |key: &str| {
        let entries = value.get(key)?.as_array()?;
        Some([
            entries.first()?.as_u64()? as u16,
            entries.get(1)?.as_u64()? as u16,
        ])
    };
    SurfaceDecl {
        surface_id,
        panel,
        focusable: flag("focusable").unwrap_or(false),
        title: text("title"),
        width: number("width"),
        height: number("height"),
        position: pair("position"),
        layer: text("layer"),
        center: flag("center"),
        bottom: flag("bottom"),
        keep_pane_mode: flag("keep_pane_mode"),
        delegate_unhandled: flag("delegate_unhandled"),
        size_pct: pair("size_pct"),
        native: flag("native"),
        esc_blur: flag("esc_blur"),
        side: text("side"),
        size: number("size"),
        rail: flag("rail"),
        at: text("at"),
        scope: text("scope"),
        owner: text("owner"),
    }
}

fn parse_commands(result: &Value) -> Vec<(String, String)> {
    result
        .get("commands")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let name = entry.get("name")?.as_str()?.to_string();
                    let doc = entry
                        .get("doc")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    Some((name, doc))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_events(result: &Value) -> Vec<String> {
    result
        .get("events")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn parse_actions(result: &Value) -> Vec<helix_js::UiRequest> {
    result
        .get("actions")
        .and_then(Value::as_array)
        .map(|actions| {
            actions
                .iter()
                .filter_map(|action| match action.get("kind").and_then(Value::as_str)? {
                    "open_file" => Some(helix_js::UiRequest::OpenFile(helix_js::OpenFileReq {
                        path: action.get("path")?.as_str()?.to_string(),
                        row: action.get("row").and_then(Value::as_u64).map(|n| n as u16),
                        col: action.get("col").and_then(Value::as_u64).map(|n| n as u16),
                    })),
                    "focus_buffer" => {
                        Some(helix_js::UiRequest::FocusBuffer(helix_js::FocusBufferReq {
                            id: action.get("id")?.as_u64()?,
                        }))
                    }
                    "move_buffer" => {
                        Some(helix_js::UiRequest::MoveBuffer(helix_js::MoveBufferReq {
                            id: action.get("id")?.as_u64()?,
                            to: action.get("to")?.as_u64()? as usize,
                        }))
                    }
                    "fold_open" | "fold_close" | "fold_toggle" => {
                        let req = helix_js::FoldLineReq {
                            line: action.get("line")?.as_u64()? as usize,
                        };
                        Some(match action.get("kind")?.as_str()? {
                            "fold_open" => helix_js::UiRequest::FoldOpen(req),
                            "fold_close" => helix_js::UiRequest::FoldClose(req),
                            _ => helix_js::UiRequest::FoldToggle(req),
                        })
                    }
                    "fold_open_all" => Some(helix_js::UiRequest::FoldOpenAll),
                    "fold_close_all" => Some(helix_js::UiRequest::FoldCloseAll),
                    "set_theme" => Some(helix_js::UiRequest::SetTheme(helix_js::SetThemeReq {
                        name: action.get("name")?.as_str()?.to_string(),
                    })),
                    "set_readonly" => {
                        Some(helix_js::UiRequest::SetReadonly(helix_js::SetReadonlyReq {
                            on: action.get("on")?.as_bool()?,
                            all: action.get("all")?.as_bool()?,
                        }))
                    }
                    "focus_panel" => {
                        Some(helix_js::UiRequest::FocusPanel(helix_js::FocusPanelReq {
                            id: action.get("id")?.as_u64()?,
                        }))
                    }
                    "move_panel" => Some(helix_js::UiRequest::MovePanel(helix_js::MovePanelReq {
                        id: action.get("id")?.as_u64()?,
                        side: action.get("side")?.as_str()?.to_string(),
                    })),
                    "set_pane_buffer" => Some(helix_js::UiRequest::SetPaneBuffer(
                        helix_js::SetPaneBufferReq {
                            pane: action.get("pane")?.as_u64()?,
                            buffer: action.get("buffer")?.as_u64()?,
                        },
                    )),
                    "content_op" => {
                        let op = match action.get("op")?.as_str()? {
                            "set_pane_content" => helix_js::ContentOp::SetPaneContent {
                                pane: action.get("pane")?.as_u64()?,
                                content: action.get("content")?.as_u64()?,
                            },
                            "close_content" => helix_js::ContentOp::CloseContent {
                                content: action.get("content")?.as_u64()?,
                            },
                            _ => return None,
                        };
                        Some(helix_js::UiRequest::ContentOp(helix_js::ContentOpReq {
                            op,
                        }))
                    }
                    "open_buffer_leaf" => Some(helix_js::UiRequest::OpenBufferLeaf(
                        helix_js::OpenBufferLeafReq {
                            path: action.get("path")?.as_str()?.to_string(),
                            split: action
                                .get("split")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        },
                    )),
                    "object_op" => {
                        let selections = || -> Option<Vec<helix_js::BufferSelection>> {
                            action
                                .get("selections")?
                                .as_array()?
                                .iter()
                                .map(|sel| {
                                    let pair = |key: &str| -> Option<(usize, usize)> {
                                        let pair = sel.get(key)?.as_array()?;
                                        Some((
                                            pair.first()?.as_u64()? as usize,
                                            pair.get(1)?.as_u64()? as usize,
                                        ))
                                    };
                                    Some(helix_js::BufferSelection {
                                        anchor: pair("anchor")?,
                                        head: pair("head")?,
                                    })
                                })
                                .collect()
                        };
                        let op = match action.get("op")?.as_str()? {
                            "buffer_set_selection" => helix_js::ObjectOp::BufferSetSelection {
                                id: action.get("id")?.as_u64()?,
                                selections: selections()?,
                            },
                            "buffer_save" => helix_js::ObjectOp::BufferSave {
                                id: action.get("id")?.as_u64()?,
                            },
                            "buffer_set_readonly" => helix_js::ObjectOp::BufferSetReadonly {
                                id: action.get("id")?.as_u64()?,
                                on: action.get("on")?.as_bool()?,
                            },
                            "window_focus" => helix_js::ObjectOp::WindowFocus {
                                id: action.get("id")?.as_u64()?,
                            },
                            "window_set_buffer" => helix_js::ObjectOp::WindowSetBuffer {
                                id: action.get("id")?.as_u64()?,
                                buffer_id: action.get("buffer_id")?.as_u64()?,
                            },
                            "window_set_selection" => helix_js::ObjectOp::WindowSetSelection {
                                id: action.get("id")?.as_u64()?,
                                selections: selections()?,
                            },
                            _ => return None,
                        };
                        Some(helix_js::UiRequest::ObjectOp(helix_js::ObjectOpReq { op }))
                    }
                    "open_scratch_file" => Some(helix_js::UiRequest::OpenScratchFile(
                        helix_js::OpenScratchFileReq {
                            path: action.get("path")?.as_str()?.to_string(),
                        },
                    )),
                    "focus_leaf" => Some(helix_js::UiRequest::FocusLeaf(helix_js::FocusLeafReq {
                        id: action.get("id")?.as_u64()?,
                    })),
                    "open_picker" => {
                        let source = action.get("source")?.as_str()?.to_string();
                        let columns = action
                            .get("columns")?
                            .as_array()?
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect::<Vec<_>>();
                        let rows = serde_json::from_value(action.get("rows")?.clone()).ok()?;
                        Some(helix_js::UiRequest::OpenPicker(helix_js::OpenPickerReq {
                            source,
                            columns,
                            rows,
                        }))
                    }
                    "close_popup" => {
                        Some(helix_js::UiRequest::ClosePopup(helix_js::ClosePopupReq {
                            id: action.get("id")?.as_u64()?,
                        }))
                    }
                    "close_panel" => {
                        Some(helix_js::UiRequest::ClosePanel(helix_js::ClosePanelReq {
                            id: action.get("id")?.as_u64()?,
                        }))
                    }
                    "open_terminal" => {
                        let argv = action.get("argv").and_then(Value::as_array).map(|values| {
                            values
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect::<Vec<_>>()
                        });
                        let env = action
                            .get("env")
                            .and_then(Value::as_array)
                            .map(|values| {
                                values
                                    .iter()
                                    .filter_map(|pair| {
                                        let pair = pair.as_array()?;
                                        Some((
                                            pair.first()?.as_str()?.to_string(),
                                            pair.get(1).and_then(Value::as_str).map(str::to_string),
                                        ))
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        Some(helix_js::UiRequest::OpenTerminal(
                            helix_js::OpenTerminalReq {
                                view_id: action.get("view_id")?.as_u64()?,
                                pty_id: action.get("pty_id")?.as_u64()?,
                                cmd: action.get("cmd")?.as_str()?.to_string(),
                                argv,
                                cwd: action
                                    .get("cwd")
                                    .and_then(Value::as_str)
                                    .map(str::to_string),
                                env,
                                side: action.get("side")?.as_str()?.to_string(),
                                size: action.get("size")?.as_u64()? as u16,
                                at: action.get("at").and_then(Value::as_str).map(str::to_string),
                                owner: action
                                    .get("owner")
                                    .and_then(Value::as_str)
                                    .map(str::to_string),
                                embed: action.get("embed").and_then(Value::as_u64),
                                reuse_key: None,
                            },
                        ))
                    }
                    "term_show" => Some(helix_js::UiRequest::TermShow(helix_js::TermShowReq {
                        view_id: action.get("view_id")?.as_u64()?,
                        visible: action.get("visible")?.as_bool()?,
                    })),
                    "term_clear" => Some(helix_js::UiRequest::TermClear(helix_js::TermClearReq {
                        view_id: action.get("view_id")?.as_u64()?,
                    })),
                    "term_save" => Some(helix_js::UiRequest::TermSave(helix_js::TermSaveReq {
                        view_id: action.get("view_id")?.as_u64()?,
                        path: action
                            .get("path")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    })),
                    "term_resize" => {
                        Some(helix_js::UiRequest::TermResize(helix_js::TermResizeReq {
                            view_id: action.get("view_id")?.as_u64()?,
                            size: action.get("size")?.as_u64()? as u16,
                        }))
                    }
                    "term_close" => Some(helix_js::UiRequest::TermClose(helix_js::TermCloseReq {
                        view_id: action.get("view_id")?.as_u64()?,
                    })),
                    "term_feed" => Some(helix_js::UiRequest::TermFeed(helix_js::TermFeedReq {
                        view_id: action.get("view_id")?.as_u64()?,
                        chunk: action.get("chunk")?.as_str()?.to_string(),
                    })),
                    "server_op" => Some(helix_js::UiRequest::ServerOp(helix_js::ServerOpReq {
                        op: action.get("op")?.as_str()?.to_string(),
                        arg: action
                            .get("arg")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    })),
                    "set_register" => {
                        Some(helix_js::UiRequest::SetRegister(helix_js::SetRegisterReq {
                            text: action.get("text")?.as_str()?.to_string(),
                            register: action
                                .get("register")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        }))
                    }
                    "quit" => Some(helix_js::UiRequest::Quit),
                    "reload_plugins" => Some(helix_js::UiRequest::ReloadPlugins),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A worker-originated `helix.watch` / `helix.unwatch` request.
#[derive(Debug, Clone)]
pub enum PendingWatch {
    Watch { watch_id: u64, path: String },
    Unwatch { watch_id: u64 },
}

fn parse_watch_requests(result: &Value) -> Vec<PendingWatch> {
    result
        .get("actions")
        .and_then(Value::as_array)
        .map(|actions| {
            actions
                .iter()
                .filter_map(|action| match action.get("kind")?.as_str()? {
                    "watch" => Some(PendingWatch::Watch {
                        watch_id: action.get("id")?.as_u64()?,
                        path: action.get("path")?.as_str()?.to_string(),
                    }),
                    "unwatch" => Some(PendingWatch::Unwatch {
                        watch_id: action.get("id")?.as_u64()?,
                    }),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A worker-originated `helix.buffer.text` request awaiting a host snapshot.
#[derive(Debug, Clone)]
pub struct PendingBufferText {
    pub request_id: u64,
    pub buffer_id: u64,
    pub start: Option<(usize, usize)>,
    pub end: Option<(usize, usize)>,
}

fn parse_text_pos(value: Option<&Value>) -> Option<(usize, usize)> {
    let pair = value?.as_array()?;
    Some((
        pair.first()?.as_u64()? as usize,
        pair.get(1)?.as_u64()? as usize,
    ))
}

fn parse_buffer_text_requests(result: &Value) -> Vec<PendingBufferText> {
    result
        .get("actions")
        .and_then(Value::as_array)
        .map(|actions| {
            actions
                .iter()
                .filter_map(|action| {
                    if action.get("kind").and_then(Value::as_str) != Some("buffer_text") {
                        return None;
                    }
                    Some(PendingBufferText {
                        request_id: action.get("request_id")?.as_u64()?,
                        buffer_id: action.get("id")?.as_u64()?,
                        start: parse_text_pos(action.get("start")),
                        end: parse_text_pos(action.get("end")),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A worker-originated `helix.server.task` submission awaiting host dispatch.
#[derive(Debug, Clone)]
pub struct PendingServerTask {
    pub task_id: u64,
    pub items: Vec<helix_js::ServerTaskItem>,
}

fn parse_server_requests(result: &Value) -> (Vec<u64>, Vec<PendingServerTask>) {
    let mut rows = Vec::new();
    let mut tasks = Vec::new();
    let Some(actions) = result.get("actions").and_then(Value::as_array) else {
        return (rows, tasks);
    };
    for action in actions {
        match action.get("kind").and_then(Value::as_str) {
            Some("server_rows") => {
                if let Some(id) = action.get("id").and_then(Value::as_u64) {
                    rows.push(id);
                }
            }
            Some("server_task") => {
                let Some(task_id) = action.get("task_id").and_then(Value::as_u64) else {
                    continue;
                };
                let items = action
                    .get("items")
                    .cloned()
                    .and_then(|items| {
                        serde_json::from_value::<Vec<helix_js::ServerTaskItem>>(items).ok()
                    })
                    .unwrap_or_default();
                if !items.is_empty() {
                    tasks.push(PendingServerTask { task_id, items });
                }
            }
            _ => {}
        }
    }
    (rows, tasks)
}

fn parse_providers(
    result: &Value,
    plugin_name: &str,
) -> Vec<helix_js::content_api::ContentProviderInfo> {
    result
        .get("providers")
        .and_then(Value::as_array)
        .map(|providers| {
            providers
                .iter()
                .filter_map(|provider| {
                    let id = provider.get("id")?.as_str()?.to_string();
                    let title = provider
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    let command = provider.get("command")?.as_str()?.to_string();
                    let kind = provider
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("panel")
                        .to_string();
                    let default_key = provider
                        .get("default_key")
                        .and_then(Value::as_str)
                        .and_then(|s| s.chars().next());
                    let owner = provider
                        .get("owner")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| Some(plugin_name.to_string()));
                    Some(helix_js::content_api::ContentProviderInfo {
                        id,
                        title,
                        kind,
                        default_key,
                        command,
                        owner,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_keymap_scopes(result: &Value) -> Vec<(String, Value)> {
    result
        .get("keymap_scopes")
        .and_then(Value::as_array)
        .map(|scopes| {
            scopes
                .iter()
                .filter_map(|scope| {
                    let name = scope.get("name")?.as_str()?.to_string();
                    Some((name, scope.clone()))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_native_commands(result: &Value) -> Vec<helix_js::NativeCommandReq> {
    result
        .get("actions")
        .and_then(Value::as_array)
        .map(|actions| {
            actions
                .iter()
                .filter_map(|action| {
                    if action.get("kind").and_then(Value::as_str)? != "native_command" {
                        return None;
                    }
                    let name = action.get("name")?.as_str()?.to_string();
                    let args = action
                        .get("args")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    let kind = match action.get("command_kind").and_then(Value::as_str) {
                        Some("static") => helix_js::NativeCommandKind::Static,
                        Some("typed") => helix_js::NativeCommandKind::Typed,
                        _ => helix_js::NativeCommandKind::Auto,
                    };
                    let raw = action.get("raw").and_then(Value::as_bool).unwrap_or(false);
                    Some(helix_js::NativeCommandReq {
                        name,
                        args,
                        kind,
                        raw,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_render_content(content: &Value) -> Option<UiNode> {
    if content.is_null() {
        return None;
    }
    match content.get("kind").and_then(Value::as_str)? {
        "node" => serde_json::from_value(content.get("node")?.clone()).ok(),
        _ => None,
    }
}

fn parse_keymaps(plugin_name: &str, result: &Value) -> Vec<helix_js::UiRequest> {
    result
        .get("keymaps")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let mode = entry.get("mode")?.as_str()?.to_string();
                    let key = entry.get("key")?.as_str()?.to_string();
                    let command = entry.get("command")?.as_str()?.to_string();
                    Some(helix_js::UiRequest::MapKey(helix_js::MapKeyReq {
                        mode,
                        key,
                        command,
                        unbind: entry
                            .get("unbind")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        owner: Some(plugin_name.to_string()),
                        doc: entry.get("doc").and_then(Value::as_str).map(str::to_string),
                        scope: entry
                            .get("scope")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    }))
                })
                .collect()
        })
        .unwrap_or_default()
}

impl ProtocolPluginRuntime {
    pub fn start(
        descriptor: PluginDescriptor,
        config: Value,
        timeout: Duration,
    ) -> Result<Self, RpcError> {
        Self::start_with_runtime(descriptor, config, RuntimeKind::Process, timeout)
    }

    /// Start the runtime on an explicit transport. Both transports carry the same
    /// contract messages; in-process is the fast path for built-in plugins.
    pub fn start_with_runtime(
        descriptor: PluginDescriptor,
        config: Value,
        runtime: RuntimeKind,
        timeout: Duration,
    ) -> Result<Self, RpcError> {
        let name = descriptor.name.clone();
        let stored_descriptor = descriptor.clone();
        let stored_config = config.clone();
        let mut worker = PluginHost::for_runtime_with_wake(
            runtime,
            name.clone(),
            Some(std::sync::Arc::new(helix_event::request_redraw)),
        );
        let response = worker.init(descriptor.clone(), config, timeout);
        if let Some(error) = response.error {
            let _ = worker.deactivate(timeout);
            return Err(error);
        }
        let commands = response
            .result
            .as_ref()
            .map(parse_commands)
            .unwrap_or_default();
        let pending_keymaps = response
            .result
            .as_ref()
            .map(|result| parse_keymaps(&name, result))
            .unwrap_or_default();
        let pending_surfaces = response
            .result
            .as_ref()
            .map(parse_surfaces)
            .unwrap_or_default();
        let events: std::collections::HashSet<String> = response
            .result
            .as_ref()
            .map(parse_events)
            .unwrap_or_default()
            .into_iter()
            .collect();
        let initial_providers = response
            .result
            .as_ref()
            .map(|result| parse_providers(result, &name))
            .unwrap_or_default();
        let known_providers: std::collections::HashSet<String> = initial_providers
            .iter()
            .map(|provider| provider.id.clone())
            .collect();
        let initial_scopes = response
            .result
            .as_ref()
            .map(parse_keymap_scopes)
            .unwrap_or_default();
        let known_keymap_scopes: std::collections::HashSet<String> = initial_scopes
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        let has_statusline = response
            .result
            .as_ref()
            .and_then(|result| result.get("statusline"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_keymap_hint = response
            .result
            .as_ref()
            .and_then(|result| result.get("keymap_hint"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_prompt_render = response
            .result
            .as_ref()
            .and_then(|result| result.get("prompt_render"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_picker_render = response
            .result
            .as_ref()
            .and_then(|result| result.get("picker_render"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        Ok(Self {
            name,
            descriptor: stored_descriptor,
            config: stored_config,
            transport: runtime,
            manifest_keymaps: Vec::new(),
            worker,
            broker: CapabilityBroker::new(descriptor),
            pending_patches: Vec::new(),
            pending_surface_updates: std::collections::HashMap::new(),
            inflight_viewports: Vec::new(),
            pending_keymaps,
            pending_requests: Vec::new(),
            terminal_views: std::collections::HashMap::new(),
            pending_native_commands: Vec::new(),
            pending_server_rows: Vec::new(),
            pending_buffer_text: Vec::new(),
            pending_watches: Vec::new(),
            pending_server_tasks: Vec::new(),
            pending_providers: initial_providers,
            known_providers,
            pending_keymap_scopes: initial_scopes,
            known_keymap_scopes,
            pending_surfaces,
            commands,
            events,
            surfaces: std::collections::HashSet::new(),
            surface_panels: std::collections::HashMap::new(),
            surface_viewports: std::collections::HashMap::new(),
            snapshot_revs: std::collections::HashMap::new(),
            snapshot_cache: std::collections::HashMap::new(),
            snapshot_subscriptions: [
                ResourceKind::Buffer,
                ResourceKind::Layout,
                ResourceKind::Config,
                ResourceKind::Diagnostics,
            ]
            .into_iter()
            .collect(),
            has_statusline,
            has_keymap_hint,
            has_prompt_render,
            has_picker_render,
            statusline_cache: None,
            prompt_render_cache: None,
            picker_render_cache: None,
            keymap_hint_cache: None,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn commands(&self) -> &[(String, String)] {
        &self.commands
    }

    pub fn handles_command(&self, name: &str) -> bool {
        self.commands.iter().any(|(command, _)| command == name)
    }

    pub fn handles_event(&self, name: &str) -> bool {
        self.events.contains(name)
    }

    pub fn handles_surface(&self, surface_id: u64) -> bool {
        self.surfaces.contains(&surface_id)
    }

    pub fn has_statusline(&self) -> bool {
        self.has_statusline
    }

    pub fn has_keymap_hint(&self) -> bool {
        self.has_keymap_hint
    }

    pub fn has_prompt_render(&self) -> bool {
        self.has_prompt_render
    }

    pub fn has_picker_render(&self) -> bool {
        self.has_picker_render
    }

    /// Remember the manifest keymaps so `:plugin-reload <name>` can rebind them.
    pub fn set_manifest_keymaps(&mut self, keymaps: Vec<helix_js::KeymapContribution>) {
        self.manifest_keymaps = keymaps;
    }

    /// Convert pending surface metadata into UI open requests and render their
    /// first keyed frame (queued as incremental patches).
    pub(crate) fn take_pending_surface_opens(
        &mut self,
        timeout: Duration,
    ) -> Vec<helix_js::UiRequest> {
        let pending = std::mem::take(&mut self.pending_surfaces);
        let mut requests = Vec::new();
        for value in pending {
            let Some((request, id, viewport)) = parse_surface_open(&value) else {
                continue;
            };
            let panel = value.get("kind").and_then(Value::as_str) == Some("panel");
            self.surfaces.insert(id);
            self.surface_panels.insert(id, panel);
            self.surface_viewports.insert(id, viewport);
            let decl = surface_decl_from_open(&value, id, panel);
            let _ = self
                .broker
                .dispatch(PluginCall::SurfaceDeclare { surface: decl });
            self.request_surface_viewport(id);
            requests.push(request);
        }
        let _ = timeout;
        requests
    }

    fn request_surface_viewport(&mut self, surface_id: u64) {
        let Some((width, height)) = self.surface_viewports.get(&surface_id).copied() else {
            return;
        };
        let request_id = match self.surface_viewport_async(surface_id, width, height, None) {
            Ok(id) => id,
            Err(error) => {
                log::warn!(
                    "protocol surface viewport for '{surface_id}' request failed: {:?}: {}",
                    error.code,
                    error.message
                );
                return;
            }
        };
        if let Some(response) = self
            .worker
            .wait_response(request_id, SURFACE_OPEN_WAIT_BUDGET)
        {
            match self.apply_viewport_response(response) {
                Ok(result) => self.apply_surface_updates(&result),
                Err(error) => {
                    log::warn!(
                        "protocol surface viewport for '{surface_id}' failed: {:?}: {}",
                        error.code,
                        error.message
                    );
                }
            }
            return;
        }
        if self.inflight_viewports.len() >= MAX_INFLIGHT_INPUTS {
            let dropped = self.inflight_viewports.remove(0);
            log::warn!(
                "protocol surface viewport queue full for '{}'; dropped request {}",
                self.name,
                dropped.request_id
            );
        }
        self.inflight_viewports.push(RuntimeInflightViewport {
            request_id,
            surface_id,
            deadline: Instant::now() + Duration::from_secs(5),
        });
    }

    /// Consume worker-pushed `surface.update` trees. Validation happens here;
    /// only the latest revision per surface is kept until the pump flushes it.
    fn apply_surface_updates(&mut self, result: &Value) {
        let Some(updates) = result.get("updates").and_then(Value::as_array) else {
            return;
        };
        for update in updates {
            let Some(surface_id) = update.get("surface_id").and_then(Value::as_u64) else {
                continue;
            };
            let Some(tree) = update.get("tree") else {
                continue;
            };
            let node: UiNode = match serde_json::from_value(tree.clone()) {
                Ok(node) => node,
                Err(error) => {
                    log::warn!("protocol surface.update invalid tree for {surface_id}: {error}");
                    continue;
                }
            };
            if let Err(message) = helix_protocol::ui::validate_ui_tree(&node) {
                log::warn!("protocol surface.update rejected for {surface_id}: {message}");
                continue;
            }
            let revision = update.get("revision").and_then(Value::as_u64).unwrap_or(0);
            match self.pending_surface_updates.get(&surface_id) {
                Some((pending_revision, _)) if *pending_revision > revision => continue,
                _ => {}
            }
            self.pending_surface_updates
                .insert(surface_id, (revision, node));
        }
    }

    /// Flush coalesced surface updates into the broker's incremental patch stream.
    fn flush_surface_updates(&mut self) {
        let pending = std::mem::take(&mut self.pending_surface_updates);
        for (surface_id, (revision, node)) in pending {
            let batch = self.broker.dispatch(PluginCall::SurfaceUpdate {
                surface_id,
                revision,
                tree: node,
            });
            let Ok(value) = batch else {
                continue;
            };
            let Ok(batch) = serde_json::from_value::<UiPatchBatch>(value) else {
                continue;
            };
            if !batch.is_empty() {
                self.surfaces.insert(surface_id);
                self.pending_patches.push(batch);
            }
        }
    }

    fn clear_hook_caches(&mut self) {
        self.statusline_cache = None;
        self.prompt_render_cache = None;
        self.picker_render_cache = None;
        self.keymap_hint_cache = None;
    }

    fn template_is_fresh(&self, slot: TemplateSlot, signature: u64) -> bool {
        match slot {
            TemplateSlot::Prompt => self
                .prompt_render_cache
                .as_ref()
                .is_some_and(|(cached, _)| *cached == signature),
            TemplateSlot::Picker => self
                .picker_render_cache
                .as_ref()
                .is_some_and(|(cached, _)| *cached == signature),
            TemplateSlot::Statusline => self
                .statusline_cache
                .as_ref()
                .is_some_and(|(cached, _)| *cached == signature),
            TemplateSlot::KeymapHint => self
                .keymap_hint_cache
                .as_ref()
                .is_some_and(|(cached, _, _)| *cached == signature),
        }
    }

    pub fn prompt_render_lookup(
        &self,
        signature: u64,
    ) -> helix_js::TemplateLookup<helix_protocol::UiNode> {
        match &self.prompt_render_cache {
            Some((cached, value)) => helix_js::TemplateLookup {
                value: value.clone(),
                fresh: *cached == signature,
            },
            None => helix_js::TemplateLookup {
                value: None,
                fresh: false,
            },
        }
    }

    pub fn picker_render_lookup(
        &self,
        signature: u64,
    ) -> helix_js::TemplateLookup<helix_protocol::UiNode> {
        match &self.picker_render_cache {
            Some((cached, value)) => helix_js::TemplateLookup {
                value: value.clone(),
                fresh: *cached == signature,
            },
            None => helix_js::TemplateLookup {
                value: None,
                fresh: false,
            },
        }
    }

    pub fn statusline_lookup(&self, signature: u64) -> helix_js::TemplateLookup<Value> {
        match &self.statusline_cache {
            Some((cached, value)) => helix_js::TemplateLookup {
                value: Some(value.clone()),
                fresh: *cached == signature,
            },
            None => helix_js::TemplateLookup {
                value: None,
                fresh: false,
            },
        }
    }

    pub fn keymap_hint_lookup(
        &self,
        signature: u64,
    ) -> helix_js::TemplateLookup<helix_js::KeymapHint> {
        match &self.keymap_hint_cache {
            Some((cached, hint, _)) => helix_js::TemplateLookup {
                value: hint.clone(),
                fresh: *cached == signature,
            },
            None => helix_js::TemplateLookup {
                value: None,
                fresh: false,
            },
        }
    }

    pub fn has_pending_viewports(&self) -> bool {
        !self.inflight_viewports.is_empty()
    }

    pub fn poll_template_responses(&mut self) -> (Vec<helix_protocol::Response>, bool) {
        let responses = self.worker.poll_responses();
        let mut remaining = Vec::new();
        let mut viewport_applied = false;
        for response in responses {
            if let Some(pos) = self
                .inflight_viewports
                .iter()
                .position(|inflight| inflight.request_id == response.id)
            {
                let inflight = self.inflight_viewports.remove(pos);
                match self.apply_viewport_response(response) {
                    Ok(result) => {
                        self.apply_surface_updates(&result);
                        viewport_applied = true;
                    }
                    Err(error) => log::warn!(
                        "protocol surface viewport for '{}' failed: {:?}: {}",
                        self.name,
                        error.code,
                        error.message
                    ),
                }
                let _ = inflight;
                continue;
            }
            remaining.push(response);
        }
        let now = Instant::now();
        let expired: Vec<usize> = self
            .inflight_viewports
            .iter()
            .enumerate()
            .filter_map(|(pos, inflight)| (inflight.deadline <= now).then_some(pos))
            .collect();
        for pos in expired.into_iter().rev() {
            let inflight = self.inflight_viewports.remove(pos);
            log::warn!(
                "protocol surface viewport timed out for '{}' (surface {})",
                self.name,
                inflight.surface_id
            );
            self.worker.mark_dead();
        }
        (remaining, viewport_applied)
    }

    pub fn mark_dead(&mut self) {
        self.worker.mark_dead();
    }

    pub fn request_template_async(
        &mut self,
        slot: TemplateSlot,
        state: Value,
    ) -> Result<u64, RpcError> {
        self.worker
            .request_async(helix_protocol::HostCall::TemplateRender {
                kind: slot.kind(),
                state,
            })
    }

    pub fn surface_viewport_async(
        &mut self,
        surface_id: u64,
        width: u16,
        height: u16,
        focus: Option<String>,
    ) -> Result<u64, RpcError> {
        self.worker
            .request_async(helix_protocol::HostCall::SurfaceViewport {
                surface_id,
                width,
                height,
                focus,
            })
    }

    pub fn apply_viewport_response(
        &mut self,
        response: helix_protocol::Response,
    ) -> Result<Value, RpcError> {
        if let Some(error) = response.error {
            return Err(error);
        }
        Ok(response.result.unwrap_or(Value::Null))
    }

    pub fn fail_template(&mut self, slot: TemplateSlot, signature: u64) {
        match slot {
            TemplateSlot::Prompt => {
                let previous = self.prompt_render_cache.take().and_then(|(_, value)| value);
                self.prompt_render_cache = Some((signature, previous));
            }
            TemplateSlot::Picker => {
                let previous = self.picker_render_cache.take().and_then(|(_, value)| value);
                self.picker_render_cache = Some((signature, previous));
            }
            TemplateSlot::Statusline => {
                let previous = self
                    .statusline_cache
                    .take()
                    .map(|(_, value)| value)
                    .unwrap_or(Value::Null);
                self.statusline_cache = Some((signature, previous));
            }
            TemplateSlot::KeymapHint => {
                let (hint, messages) = self
                    .keymap_hint_cache
                    .take()
                    .map(|(_, hint, messages)| (hint, messages))
                    .unwrap_or((None, Vec::new()));
                self.keymap_hint_cache = Some((signature, hint, messages));
            }
        }
    }

    pub fn evaluate_template_now(
        &mut self,
        slot: TemplateSlot,
        signature: u64,
        state: Value,
        timeout: Duration,
    ) -> Vec<String> {
        let response = self.worker.request(
            helix_protocol::HostCall::TemplateRender {
                kind: slot.kind(),
                state,
            },
            timeout,
        );
        self.apply_template_response(slot, signature, response)
    }

    pub fn apply_template_response(
        &mut self,
        slot: TemplateSlot,
        signature: u64,
        response: helix_protocol::Response,
    ) -> Vec<String> {
        if let Some(error) = response.error {
            log::warn!(
                "protocol template {:?} failed for '{}': {:?}: {}",
                slot,
                self.name,
                error.code,
                error.message
            );
            self.fail_template(slot, signature);
            if matches!(slot, TemplateSlot::KeymapHint) {
                return vec![format!(
                    "keymap hint failed: {:?}: {}",
                    error.code, error.message
                )];
            }
            return Vec::new();
        }
        let result = response.result.unwrap_or(Value::Null);
        match slot {
            TemplateSlot::Prompt => {
                let content = result.get("content").and_then(parse_render_content);
                self.prompt_render_cache = Some((signature, content));
                Vec::new()
            }
            TemplateSlot::Picker => {
                let content = result.get("content").and_then(parse_render_content);
                self.picker_render_cache = Some((signature, content));
                Vec::new()
            }
            TemplateSlot::Statusline => {
                self.statusline_cache = Some((signature, result));
                Vec::new()
            }
            TemplateSlot::KeymapHint => {
                if result.get("commands").is_some() {
                    self.commands = parse_commands(&result);
                }
                self.events = parse_events(&result).into_iter().collect();
                self.update_statusline_flag(&result);
                if let Some(flag) = result.get("keymap_hint").and_then(Value::as_bool) {
                    self.has_keymap_hint = flag;
                }
                self.pending_keymaps
                    .extend(parse_keymaps(&self.name, &result));
                self.pending_surfaces.extend(parse_surfaces(&result));
                self.push_actions(&result);
                self.record_server_requests(&result);
                self.pending_native_commands
                    .extend(parse_native_commands(&result));
                self.record_providers(&result);
                self.record_keymap_scopes(&result);
                let messages: Vec<String> = result
                    .get("messages")
                    .and_then(Value::as_array)
                    .map(|messages| {
                        messages
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let hint = match result.get("hint") {
                    None | Some(Value::Null) => None,
                    Some(hint) => match hint.get("kind").and_then(Value::as_str) {
                        Some("hide") => Some(helix_js::KeymapHint::Hide),
                        Some("text") => hint.get("text").and_then(Value::as_str).map(|text| {
                            let position = hint
                                .get("position")
                                .and_then(Value::as_str)
                                .unwrap_or("bottom-right")
                                .to_string();
                            helix_js::KeymapHint::Text {
                                text: text.to_string(),
                                position,
                            }
                        }),
                        _ => None,
                    },
                };
                self.keymap_hint_cache = Some((signature, hint, messages.clone()));
                messages
            }
        }
    }

    /// Evaluate the worker's statusline hook against the host-provided context.
    /// `signature` is a cheap fingerprint of `context`; repeated calls with the
    /// same signature reuse the last result instead of round-tripping to the worker.
    pub fn statusline_cached(
        &mut self,
        context: Value,
        signature: u64,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        if let Some((cached_signature, cached)) = &self.statusline_cache {
            if *cached_signature == signature {
                return Ok(cached.clone());
            }
        }
        let response = self.worker.request(
            helix_protocol::HostCall::TemplateRender {
                kind: TemplateKind::Statusline,
                state: context,
            },
            timeout,
        );
        if let Some(error) = response.error {
            return Err(error);
        }
        let value = response.result.unwrap_or(Value::Null);
        self.statusline_cache = Some((signature, value.clone()));
        Ok(value)
    }

    #[cfg(test)]
    pub fn statusline(&mut self, context: Value, timeout: Duration) -> Result<Value, RpcError> {
        self.statusline_cached(context, 0, timeout)
    }

    pub fn picker_action(
        &mut self,
        source: &str,
        payload: &[String],
        timeout: Duration,
    ) -> Result<Vec<helix_js::UiRequest>, RpcError> {
        let response = self.worker.request(
            helix_protocol::HostCall::PickerAction {
                source: source.to_string(),
                payload: payload.to_vec(),
            },
            timeout,
        );
        if let Some(error) = response.error {
            return Err(error);
        }
        let result = response.result.unwrap_or(Value::Null);
        if result.get("commands").is_some() {
            self.commands = parse_commands(&result);
        }
        self.events = parse_events(&result).into_iter().collect();
        self.update_statusline_flag(&result);
        self.pending_keymaps
            .extend(parse_keymaps(&self.name, &result));
        self.pending_surfaces.extend(parse_surfaces(&result));
        self.pending_native_commands
            .extend(parse_native_commands(&result));
        self.record_providers(&result);
        self.record_keymap_scopes(&result);
        self.record_server_requests(&result);
        Ok(self.remap_actions(parse_actions(&result)))
    }

    pub fn picker_preview(
        &mut self,
        source: &str,
        payload: &[String],
        timeout: Duration,
    ) -> Option<(String, usize)> {
        let response = self.worker.request(
            helix_protocol::HostCall::PickerPreview {
                source: source.to_string(),
                payload: payload.to_vec(),
            },
            timeout,
        );
        let result = response.result?;
        let preview = result.get("preview")?;
        let path = preview.get("path")?.as_str()?.to_string();
        let line = preview.get("line").and_then(Value::as_u64).unwrap_or(0) as usize;
        Some((path, line))
    }

    pub fn prompt_render(
        &mut self,
        state: Value,
        timeout: Duration,
    ) -> Option<helix_protocol::UiNode> {
        self.prompt_render_cached(state, u64::MAX, timeout)
    }

    fn prompt_render_cached(
        &mut self,
        state: Value,
        signature: u64,
        timeout: Duration,
    ) -> Option<helix_protocol::UiNode> {
        if let Some((cached_signature, cached)) = &self.prompt_render_cache {
            if *cached_signature == signature {
                return cached.clone();
            }
        }
        let response = self.worker.request(
            helix_protocol::HostCall::TemplateRender {
                kind: TemplateKind::Prompt,
                state,
            },
            timeout,
        );
        let content = response
            .result
            .as_ref()
            .and_then(|result| result.get("content"))
            .and_then(parse_render_content);
        self.prompt_render_cache = Some((signature, content.clone()));
        content
    }

    pub fn picker_render(
        &mut self,
        state: Value,
        timeout: Duration,
    ) -> Option<helix_protocol::UiNode> {
        self.picker_render_cached(state, u64::MAX, timeout)
    }

    fn picker_render_cached(
        &mut self,
        state: Value,
        signature: u64,
        timeout: Duration,
    ) -> Option<helix_protocol::UiNode> {
        if let Some((cached_signature, cached)) = &self.picker_render_cache {
            if *cached_signature == signature {
                return cached.clone();
            }
        }
        let response = self.worker.request(
            helix_protocol::HostCall::TemplateRender {
                kind: TemplateKind::Picker,
                state,
            },
            timeout,
        );
        let content = response
            .result
            .as_ref()
            .and_then(|result| result.get("content"))
            .and_then(parse_render_content);
        self.picker_render_cache = Some((signature, content.clone()));
        content
    }

    pub fn keymap_hint(
        &mut self,
        title: &str,
        mode: Option<&str>,
        prefix: Option<&str>,
        entries: &[helix_js::KeymapHintEntry],
        timeout: Duration,
    ) -> (Option<helix_js::KeymapHint>, Vec<String>) {
        let signature = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            title.hash(&mut h);
            mode.hash(&mut h);
            prefix.hash(&mut h);
            for entry in entries {
                entry.keys.hash(&mut h);
                entry.doc.hash(&mut h);
                entry.command.hash(&mut h);
                entry.owner.hash(&mut h);
                entry.kind.hash(&mut h);
            }
            h.finish()
        };
        if let Some((cached_signature, hint, messages)) = &self.keymap_hint_cache {
            if *cached_signature == signature {
                return (hint.clone(), messages.clone());
            }
        }
        let entries_json: Vec<Value> = entries
            .iter()
            .map(|entry| {
                json!({
                    "keys": entry.keys,
                    "doc": entry.doc,
                    "command": entry.command,
                    "owner": entry.owner,
                    "kind": entry.kind,
                })
            })
            .collect();
        let response = self.worker.request(
            helix_protocol::HostCall::TemplateRender {
                kind: TemplateKind::KeymapHint,
                state: json!({
                    "title": title,
                    "mode": mode,
                    "prefix": prefix,
                    "entries": entries_json,
                }),
            },
            timeout,
        );
        if let Some(error) = response.error {
            return (
                None,
                vec![format!(
                    "keymap hint failed: {:?}: {}",
                    error.code, error.message
                )],
            );
        }
        let result = response.result.unwrap_or(Value::Null);
        if result.get("commands").is_some() {
            self.commands = parse_commands(&result);
        }
        self.events = parse_events(&result).into_iter().collect();
        self.update_statusline_flag(&result);
        if let Some(flag) = result.get("keymap_hint").and_then(Value::as_bool) {
            self.has_keymap_hint = flag;
        }
        self.pending_keymaps
            .extend(parse_keymaps(&self.name, &result));
        self.pending_surfaces.extend(parse_surfaces(&result));
        self.push_actions(&result);
        self.record_server_requests(&result);
        self.pending_native_commands
            .extend(parse_native_commands(&result));
        self.record_providers(&result);
        self.record_keymap_scopes(&result);
        let messages: Vec<String> = result
            .get("messages")
            .and_then(Value::as_array)
            .map(|messages| {
                messages
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let hint = match result.get("hint") {
            None | Some(Value::Null) => None,
            Some(hint) => match hint.get("kind").and_then(Value::as_str) {
                Some("hide") => Some(helix_js::KeymapHint::Hide),
                Some("text") => hint.get("text").and_then(Value::as_str).map(|text| {
                    let position = hint
                        .get("position")
                        .and_then(Value::as_str)
                        .unwrap_or("bottom-right")
                        .to_string();
                    helix_js::KeymapHint::Text {
                        text: text.to_string(),
                        position,
                    }
                }),
                _ => None,
            },
        };
        self.keymap_hint_cache = Some((signature, hint.clone(), messages.clone()));
        (hint, messages)
    }

    pub fn close_surface(&mut self, surface_id: u64, timeout: Duration) -> Result<Value, RpcError> {
        let response = self.worker.request(
            helix_protocol::HostCall::CloseSurface { surface_id },
            timeout,
        );
        self.surfaces.remove(&surface_id);
        self.surface_panels.remove(&surface_id);
        self.surface_viewports.remove(&surface_id);
        self.pending_surface_updates.remove(&surface_id);
        if let Some(error) = response.error {
            return Err(error);
        }
        let result = response.result.unwrap_or(Value::Null);
        if result.get("commands").is_some() {
            self.commands = parse_commands(&result);
        }
        self.events = parse_events(&result).into_iter().collect();
        self.update_statusline_flag(&result);
        self.pending_keymaps
            .extend(parse_keymaps(&self.name, &result));
        self.pending_surfaces.extend(parse_surfaces(&result));
        self.push_actions(&result);
        self.record_server_requests(&result);
        self.pending_native_commands
            .extend(parse_native_commands(&result));
        self.record_providers(&result);
        self.record_keymap_scopes(&result);
        Ok(result)
    }

    pub fn set_pane_mode(&mut self, snapshot: Value, timeout: Duration) {
        let _ = self
            .worker
            .request(helix_protocol::HostCall::PaneMode { snapshot }, timeout);
    }

    fn update_statusline_flag(&mut self, result: &Value) {
        if let Some(registered) = result.get("statusline").and_then(Value::as_bool) {
            self.has_statusline = registered;
        }
    }

    /// Associate a UI surface id with this runtime for declarative input routing.
    pub(crate) fn claim_surface(&mut self, surface_id: u64) {
        self.surfaces.insert(surface_id);
    }

    /// Drain owned surface ids together with their panel flag for unload cleanup.
    pub fn take_surface_ids(&mut self) -> Vec<(u64, bool)> {
        let ids: Vec<u64> = self.surfaces.drain().collect();
        ids.into_iter()
            .map(|id| {
                let panel = self.surface_panels.remove(&id).unwrap_or(false);
                (id, panel)
            })
            .collect()
    }

    pub fn broker(&self) -> &CapabilityBroker {
        &self.broker
    }

    pub fn broker_mut(&mut self) -> &mut CapabilityBroker {
        &mut self.broker
    }

    pub fn set_snapshots(&mut self, snapshots: &[(SnapshotKind, Value)]) {
        for (kind, value) in snapshots {
            self.broker.set_snapshot(*kind, value.clone());
        }
    }

    fn resource_for_snapshot(kind: SnapshotKind) -> Option<ResourceKind> {
        match kind {
            SnapshotKind::Buffers => Some(ResourceKind::Buffer),
            SnapshotKind::Layout => Some(ResourceKind::Layout),
            SnapshotKind::Config => Some(ResourceKind::Config),
            SnapshotKind::Diagnostics => Some(ResourceKind::Diagnostics),
            _ => None,
        }
    }

    /// Push changed subscribed snapshots to the worker as `snapshot_delta`
    /// messages. Unchanged payloads are skipped; revisions are per resource.
    pub fn push_snapshot_deltas(
        &mut self,
        snapshots: &[(SnapshotKind, Value)],
        timeout: Duration,
    ) -> Vec<(ResourceKind, RpcError)> {
        let mut errors = Vec::new();
        for (kind, value) in snapshots {
            let Some(resource) = Self::resource_for_snapshot(*kind) else {
                continue;
            };
            if !self.snapshot_subscriptions.contains(&resource) {
                continue;
            }
            if self.snapshot_cache.get(&resource) == Some(value) {
                continue;
            }
            let base_revision = self.snapshot_revs.get(&resource).copied().unwrap_or(0);
            let revision = base_revision.saturating_add(1);
            let delta = SnapshotDelta {
                kind: resource,
                key: "default".into(),
                base_revision,
                revision,
                delta: value.clone(),
            };
            let response = self
                .worker
                .request(helix_protocol::HostCall::SnapshotDelta { delta }, timeout);
            if let Some(error) = response.error {
                errors.push((resource, error));
            } else {
                self.snapshot_revs.insert(resource, revision);
                self.snapshot_cache.insert(resource, value.clone());
            }
        }
        errors
    }

    pub fn snapshot_revision(&self, kind: ResourceKind) -> Option<u64> {
        self.snapshot_revs.get(&kind).copied()
    }

    /// Run a plugin command; if its result contains a declarative `ui` frame,
    /// diff it through the broker and queue the resulting patch batch.
    pub fn command(
        &mut self,
        name: impl Into<String>,
        args: Vec<String>,
        context: Value,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        self.clear_hook_caches();
        let response = self.worker.command(name, args, context, timeout);
        if let Some(error) = response.error {
            return Err(error);
        }
        let result = response.result.unwrap_or(Value::Null);
        self.record_common_result(&result);
        Ok(result)
    }

    /// Route a declarative UI input event to the worker; any resulting UI frame
    /// patches are queued for the next pump.
    pub fn input_event(
        &mut self,
        event: helix_protocol::UiInputEvent,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        self.clear_hook_caches();
        let result =
            self.surface_input(helix_protocol::SurfaceInputEvent::Key { event }, timeout)?;
        self.record_common_result(&result);
        Ok(result)
    }

    pub fn input_event_async(
        &mut self,
        event: helix_protocol::UiInputEvent,
    ) -> Result<u64, RpcError> {
        self.clear_hook_caches();
        self.surface_input_async(helix_protocol::SurfaceInputEvent::Key { event })
    }

    pub fn surface_input_async(&mut self, event: SurfaceInputEvent) -> Result<u64, RpcError> {
        self.worker
            .request_async(helix_protocol::HostCall::SurfaceInput { event })
    }

    pub fn paste_async(
        &mut self,
        surface_id: u64,
        target: String,
        text: String,
    ) -> Result<u64, RpcError> {
        self.clear_hook_caches();
        self.surface_input_async(SurfaceInputEvent::Paste {
            surface_id,
            target,
            text,
        })
    }

    pub fn wait_async_response(
        &mut self,
        id: u64,
        timeout: Duration,
    ) -> Option<helix_protocol::Response> {
        self.worker.wait_response(id, timeout)
    }

    pub fn apply_async_input_response(
        &mut self,
        response: helix_protocol::Response,
    ) -> Result<Value, RpcError> {
        if let Some(error) = response.error {
            return Err(error);
        }
        let result = response.result.unwrap_or(Value::Null);
        self.record_common_result(&result);
        Ok(result)
    }

    /// Deliver a revisioned snapshot update to the connected transport.
    pub fn snapshot_delta(
        &mut self,
        delta: SnapshotDelta,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        self.clear_hook_caches();
        let response = self
            .worker
            .request(helix_protocol::HostCall::SnapshotDelta { delta }, timeout);
        if let Some(error) = response.error {
            return Err(error);
        }
        let result = response.result.unwrap_or(Value::Null);
        self.record_common_result(&result);
        Ok(result)
    }

    /// Deliver a frame-batched surface input event to the connected transport.
    pub fn surface_input(
        &mut self,
        event: SurfaceInputEvent,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let response = self
            .worker
            .request(helix_protocol::HostCall::SurfaceInput { event }, timeout);
        if let Some(error) = response.error {
            return Err(error);
        }
        Ok(response.result.unwrap_or(Value::Null))
    }

    /// Deliver one host event to the worker; refresh advertised events/commands.
    pub fn event(
        &mut self,
        name: &str,
        payload: String,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        self.clear_hook_caches();
        let response = self.worker.event(name, Value::String(payload), timeout);
        if let Some(error) = response.error {
            return Err(error);
        }
        let result = response.result.unwrap_or(Value::Null);
        self.record_common_result(&result);
        Ok(result)
    }

    fn record_server_requests(&mut self, result: &Value) {
        let (rows, tasks) = parse_server_requests(result);
        self.pending_server_rows.extend(rows);
        self.pending_server_tasks.extend(tasks);
    }

    pub fn take_pending_server_rows(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.pending_server_rows)
    }

    pub fn take_pending_buffer_text(&mut self) -> Vec<PendingBufferText> {
        std::mem::take(&mut self.pending_buffer_text)
    }

    pub fn take_pending_watches(&mut self) -> Vec<PendingWatch> {
        std::mem::take(&mut self.pending_watches)
    }

    pub fn take_pending_server_tasks(&mut self) -> Vec<PendingServerTask> {
        std::mem::take(&mut self.pending_server_tasks)
    }

    fn push_actions(&mut self, result: &Value) {
        let actions = parse_actions(result);
        let actions = self.remap_actions(actions);
        self.pending_requests.extend(actions);
    }

    /// Remap worker-local terminal ids into host-wide ids and reject terminal
    /// operations on terminals this worker does not own.
    fn remap_actions(&mut self, actions: Vec<helix_js::UiRequest>) -> Vec<helix_js::UiRequest> {
        use helix_js::UiRequest;
        actions
            .into_iter()
            .filter_map(|action| match action {
                UiRequest::OpenTerminal(mut req) => {
                    let host_view_id = next_protocol_terminal_id();
                    let host_pty_id = next_protocol_terminal_id();
                    self.terminal_views.insert(req.view_id, host_view_id);
                    req.view_id = host_view_id;
                    req.pty_id = host_pty_id;
                    Some(UiRequest::OpenTerminal(req))
                }
                UiRequest::TermFeed(mut req) => {
                    req.view_id = *self.terminal_views.get(&req.view_id)?;
                    Some(UiRequest::TermFeed(req))
                }
                UiRequest::TermShow(mut req) => {
                    req.view_id = *self.terminal_views.get(&req.view_id)?;
                    Some(UiRequest::TermShow(req))
                }
                UiRequest::TermClear(mut req) => {
                    req.view_id = *self.terminal_views.get(&req.view_id)?;
                    Some(UiRequest::TermClear(req))
                }
                UiRequest::TermSave(mut req) => {
                    req.view_id = *self.terminal_views.get(&req.view_id)?;
                    Some(UiRequest::TermSave(req))
                }
                UiRequest::TermResize(mut req) => {
                    req.view_id = *self.terminal_views.get(&req.view_id)?;
                    Some(UiRequest::TermResize(req))
                }
                UiRequest::TermClose(mut req) => {
                    req.view_id = self.terminal_views.remove(&req.view_id)?;
                    Some(UiRequest::TermClose(req))
                }
                other => Some(other),
            })
            .collect()
    }

    fn record_common_result(&mut self, result: &Value) {
        if result.get("commands").is_some() {
            self.commands = parse_commands(result);
        }
        self.events = parse_events(result).into_iter().collect();
        self.update_statusline_flag(result);
        self.pending_keymaps
            .extend(parse_keymaps(&self.name, result));
        self.pending_surfaces.extend(parse_surfaces(result));
        self.push_actions(result);
        self.record_server_requests(result);
        self.pending_buffer_text
            .extend(parse_buffer_text_requests(result));
        self.pending_watches.extend(parse_watch_requests(result));
        self.pending_native_commands
            .extend(parse_native_commands(result));
        self.record_providers(result);
        self.record_keymap_scopes(result);
        self.apply_surface_updates(result);
    }

    /// Deliver host-computed rows to a pending `helix.server.rows` callback.
    pub fn deliver_server_rows(
        &mut self,
        request_id: u64,
        rows: Vec<helix_js::HelixServersSnapshot>,
        timeout: Duration,
    ) -> Result<(), RpcError> {
        let response = self.worker.request(
            helix_protocol::HostCall::ServerRowsResult { request_id, rows },
            timeout,
        );
        if let Some(error) = response.error {
            return Err(error);
        }
        let result = response.result.unwrap_or(Value::Null);
        self.record_common_result(&result);
        Ok(())
    }

    /// Deliver a host-side buffer snapshot for a pending `helix.buffer.text`.
    pub fn deliver_buffer_text(
        &mut self,
        request_id: u64,
        result: Result<String, String>,
        timeout: Duration,
    ) -> Result<Vec<String>, RpcError> {
        let (text, error) = match result {
            Ok(text) => (Some(text), None),
            Err(error) => (None, Some(error)),
        };
        let response = self.worker.request(
            helix_protocol::HostCall::BufferTextResult {
                request_id,
                text,
                error,
            },
            timeout,
        );
        if let Some(error) = response.error {
            return Err(error);
        }
        let result = response.result.unwrap_or(Value::Null);
        self.record_common_result(&result);
        Ok(result
            .get("messages")
            .and_then(Value::as_array)
            .map(|messages| {
                messages
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Deliver one debounced filesystem change batch to a worker watcher.
    pub fn deliver_watch_event(
        &mut self,
        watch_id: u64,
        changes: Vec<helix_js::WatchChange>,
        timeout: Duration,
    ) -> Result<Vec<String>, RpcError> {
        let changes = changes
            .into_iter()
            .map(|change| helix_protocol::WatchChange {
                kind: change.kind,
                path: change.path,
            })
            .collect();
        let response = self.worker.request(
            helix_protocol::HostCall::WatchEvent { watch_id, changes },
            timeout,
        );
        if let Some(error) = response.error {
            return Err(error);
        }
        let result = response.result.unwrap_or(Value::Null);
        self.record_common_result(&result);
        Ok(result
            .get("messages")
            .and_then(Value::as_array)
            .map(|messages| {
                messages
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default())
    }

    /// Forward one server task event to the worker's task callback.
    pub fn deliver_server_task_event(
        &mut self,
        event: helix_js::ServerTaskEvent,
        timeout: Duration,
    ) -> Result<(), RpcError> {
        self.clear_hook_caches();
        let event: helix_protocol::ui::HelixServerTaskEvent = event;
        let response = self
            .worker
            .request(helix_protocol::HostCall::ServerTaskEvent { event }, timeout);
        if let Some(error) = response.error {
            return Err(error);
        }
        let result = response.result.unwrap_or(Value::Null);
        self.record_common_result(&result);
        Ok(())
    }

    pub fn take_pending_requests(&mut self) -> Vec<helix_js::UiRequest> {
        std::mem::take(&mut self.pending_requests)
    }

    pub fn take_pending_native_commands(&mut self) -> Vec<helix_js::NativeCommandReq> {
        std::mem::take(&mut self.pending_native_commands)
    }

    fn record_keymap_scopes(&mut self, result: &Value) {
        for (name, scope) in parse_keymap_scopes(result) {
            if self.known_keymap_scopes.insert(name.clone()) {
                self.pending_keymap_scopes.push((name, scope));
            }
        }
    }

    fn record_providers(&mut self, result: &Value) {
        for provider in parse_providers(result, &self.name) {
            if self.known_providers.insert(provider.id.clone()) {
                self.pending_providers.push(provider);
            }
        }
    }

    pub fn take_pending_providers(&mut self) -> Vec<helix_js::content_api::ContentProviderInfo> {
        std::mem::take(&mut self.pending_providers)
    }

    pub fn take_pending_keymap_scopes(&mut self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.pending_keymap_scopes)
    }

    pub fn take_pending_surfaces(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.pending_surfaces)
    }

    pub fn take_pending_keymaps(&mut self) -> Vec<helix_js::UiRequest> {
        std::mem::take(&mut self.pending_keymaps)
    }

    pub fn take_pending_patches(&mut self) -> Vec<UiPatchBatch> {
        self.flush_surface_updates();
        std::mem::take(&mut self.pending_patches)
    }

    pub fn deactivate(&mut self, timeout: Duration) {
        let _ = self.worker.deactivate(timeout);
    }
}

/// Extract an optional `ui: { surface_id, panel?, node? }` frame from a command
/// result and dispatch it through the broker. Empty batches are dropped.
#[cfg(test)]
mod tests {
    use super::*;
    use helix_protocol::{PermissionSet, RuntimeKind};

    fn descriptor(name: &str) -> PluginDescriptor {
        PluginDescriptor {
            name: name.into(),
            version: None,
            main: None,
            runtime: Some(RuntimeKind::Process),
            permissions: PermissionSet::default(),
        }
    }

    #[test]
    fn runtime_starts_isolated_worker_and_runs_command() {
        let mut runtime = ProtocolPluginRuntime::start(
            descriptor("demo"),
            json!({
                "script": r#"helix.register_command("ping", () => { helix.echo("pong"); });"#
            }),
            Duration::from_secs(5),
        )
        .unwrap();
        let result = runtime
            .command("ping", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        assert_eq!(result["handled"], true);
        assert_eq!(result["messages"], json!(["pong"]));
        assert!(runtime.handles_command("ping"));
        assert!(!runtime.handles_command("missing"));
        assert_eq!(runtime.commands().len(), 1);
        assert!(runtime.take_pending_patches().is_empty());
        runtime.deactivate(Duration::from_secs(5));
    }

    #[test]
    fn protocol_runtime_remaps_terminal_ids_and_rejects_foreign_views() {
        let mut runtime = ProtocolPluginRuntime::start_with_runtime(
            descriptor("term-ids-a"),
            json!({"script": r#"helix.register_command("noop", () => {});"#}),
            RuntimeKind::InProcess,
            Duration::from_secs(5),
        )
        .unwrap();
        let mut other = ProtocolPluginRuntime::start_with_runtime(
            descriptor("term-ids-b"),
            json!({"script": r#"helix.register_command("noop", () => {});"#}),
            RuntimeKind::InProcess,
            Duration::from_secs(5),
        )
        .unwrap();

        let open = |cmd: &str| {
            helix_js::UiRequest::OpenTerminal(helix_js::OpenTerminalReq {
                view_id: 1,
                pty_id: 1,
                cmd: cmd.into(),
                argv: None,
                cwd: None,
                env: Vec::new(),
                side: "right".into(),
                size: 40,
                at: None,
                owner: None,
                embed: None,
                reuse_key: None,
            })
        };
        let actions = runtime.remap_actions(vec![
            open("bash"),
            helix_js::UiRequest::TermFeed(helix_js::TermFeedReq {
                view_id: 1,
                chunk: "hi".into(),
            }),
            helix_js::UiRequest::TermResize(helix_js::TermResizeReq {
                view_id: 1,
                size: 50,
            }),
            helix_js::UiRequest::TermClose(helix_js::TermCloseReq { view_id: 1 }),
        ]);
        assert_eq!(actions.len(), 4);
        let (host_view, host_pty) = match &actions[0] {
            helix_js::UiRequest::OpenTerminal(req) => (req.view_id, req.pty_id),
            other => panic!("expected OpenTerminal, got {other:?}"),
        };
        assert!(host_view >= (1u64 << 48));
        assert!(host_pty >= (1u64 << 48));
        assert_ne!(host_view, host_pty);
        assert_ne!(host_view, 1);
        assert_ne!(host_pty, 1);
        match &actions[1] {
            helix_js::UiRequest::TermFeed(req) => assert_eq!(req.view_id, host_view),
            other => panic!("expected TermFeed, got {other:?}"),
        }
        match &actions[2] {
            helix_js::UiRequest::TermResize(req) => assert_eq!(req.view_id, host_view),
            other => panic!("expected TermResize, got {other:?}"),
        }
        match &actions[3] {
            helix_js::UiRequest::TermClose(req) => assert_eq!(req.view_id, host_view),
            other => panic!("expected TermClose, got {other:?}"),
        }

        let other_actions = other.remap_actions(vec![open("fish")]);
        let other_host_view = match &other_actions[0] {
            helix_js::UiRequest::OpenTerminal(req) => req.view_id,
            other => panic!("expected OpenTerminal, got {other:?}"),
        };
        assert_ne!(other_host_view, host_view);

        assert!(runtime
            .remap_actions(vec![helix_js::UiRequest::TermFeed(helix_js::TermFeedReq {
                view_id: 99,
                chunk: "foreign".into(),
            })])
            .is_empty());
        assert!(runtime
            .remap_actions(vec![helix_js::UiRequest::TermClose(
                helix_js::TermCloseReq { view_id: 1 }
            )])
            .is_empty());

        runtime.deactivate(Duration::from_secs(5));
        other.deactivate(Duration::from_secs(5));
    }

    #[test]
    fn runtime_collects_worker_keymap_requests_under_plugin_owner() {
        let mut runtime = ProtocolPluginRuntime::start(
            descriptor("map-demo"),
            json!({
                "script": r#"
                    helix.register_command("bind", () => {
                        helix.map("insert", "C-x", "demo.other", { doc: "mapped" });
                    });
                "#
            }),
            Duration::from_secs(5),
        )
        .unwrap();
        let result = runtime
            .command("bind", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        assert_eq!(result["handled"], true);
        let requests = runtime.take_pending_keymaps();
        assert_eq!(requests.len(), 1);
        match &requests[0] {
            helix_js::UiRequest::MapKey(req) => {
                assert_eq!(req.mode, "insert");
                assert_eq!(req.key, "C-x");
                assert_eq!(req.command, "demo.other");
                assert_eq!(req.owner.as_deref(), Some("map-demo"));
                assert_eq!(req.doc.as_deref(), Some("mapped"));
            }
            other => panic!("expected MapKey request, got {other:?}"),
        }
        assert!(runtime.take_pending_keymaps().is_empty());
        runtime.deactivate(Duration::from_secs(5));
    }

    #[test]
    fn runtime_queries_statusline_hook_and_advertises_flag() {
        let mut runtime = ProtocolPluginRuntime::start(
            descriptor("statusline-demo"),
            json!({
                "script": r#"
                    definePlugin({ name: "statusline-demo", templates: { statusline: { view: (ctx) => "mode:" + ctx.mode, options: { replace: true } } } });
                "#
            }),
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(runtime.has_statusline());
        let result = runtime
            .statusline(json!({"mode": "select"}), Duration::from_secs(5))
            .unwrap();
        assert_eq!(result["parts"][0]["text"], "mode:select");
        assert_eq!(result["replace"], true);
        runtime.deactivate(Duration::from_secs(5));

        let mut bare = ProtocolPluginRuntime::start(
            descriptor("bare-demo"),
            json!({"script": "1"}),
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(!bare.has_statusline());
        bare.deactivate(Duration::from_secs(5));
    }

    #[test]
    fn runtime_captures_surface_metadata_and_renders_surface_tree() {
        let mut runtime = ProtocolPluginRuntime::start(
            descriptor("surface-demo"),
            json!({
                "script": r#"
                    helix.register_command("open", () => {
                        __helix_open_surface("popup", {
                            width: 20,
                            height: 4,
                            render: () => ["line-one", "line-two"],
                        });
                    });
                "#
            }),
            Duration::from_secs(5),
        )
        .unwrap();
        let result = runtime
            .command("open", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        assert_eq!(result["handled"], true);
        let requests = runtime.take_pending_surface_opens(Duration::from_secs(5));
        assert_eq!(requests.len(), 1);
        assert!(matches!(&requests[0], helix_js::UiRequest::OpenPopup(_)));
        let batches = runtime.take_pending_patches();
        let node = batches
            .iter()
            .flat_map(|batch| batch.patches.iter())
            .find_map(|patch| match patch {
                helix_protocol::UiPatch::Insert { node, .. } => Some(node.clone()),
                _ => None,
            })
            .expect("pushed initial surface tree");
        assert_eq!(node.key, "root");
        match &node.kind {
            helix_protocol::UiNodeKind::Col { gap } => assert_eq!(*gap, 0),
            other => panic!("expected col root, got {other:?}"),
        }
        let texts: Vec<String> = node
            .children
            .iter()
            .filter_map(|child| match &child.kind {
                helix_protocol::UiNodeKind::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["line-one", "line-two"]);
        runtime.deactivate(Duration::from_secs(5));
    }

    #[test]
    fn runtime_runs_command_on_both_transports() {
        for transport in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut runtime = ProtocolPluginRuntime::start_with_runtime(
                descriptor("parity"),
                json!({
                    "script": r#"helix.register_command("ping", () => helix.echo("pong"));"#
                }),
                transport,
                Duration::from_secs(5),
            )
            .unwrap();
            let result = runtime
                .command("ping", Vec::new(), json!({}), Duration::from_secs(5))
                .unwrap();
            assert_eq!(result["handled"], true, "{transport:?}");
            assert_eq!(result["messages"], json!(["pong"]), "{transport:?}");
            runtime.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn runtime_routes_surface_input_and_snapshot_delta_on_both_transports() {
        for transport in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let mut runtime = ProtocolPluginRuntime::start_with_runtime(
                descriptor("v2-runtime"),
                json!({
                    "script": r#"
                        helix.register_command("open", () => {
                            __helix_open_surface("popup", {
                                width: 20,
                                height: 3,
                                render: () => helix.el("text", "hi"),
                                onKey: (key) => {
                                    helix.echo("KEY:" + key.name);
                                    return "handled";
                                },
                            });
                        });
                    "#
                }),
                transport,
                Duration::from_secs(5),
            )
            .unwrap();
            let result = runtime
                .command("open", Vec::new(), json!({}), Duration::from_secs(5))
                .unwrap();
            let id = result["surfaces"][0]["id"].as_u64().expect("surface id");
            let out = runtime
                .surface_input(
                    SurfaceInputEvent::Key {
                        event: helix_protocol::UiInputEvent {
                            surface_id: id,
                            target: None,
                            key: "x".into(),
                            shift: false,
                            ctrl: false,
                            alt: false,
                        },
                    },
                    Duration::from_secs(5),
                )
                .unwrap();
            assert_eq!(out["outcome"], "handled", "{transport:?}");
            assert_eq!(out["messages"], json!(["KEY:x"]), "{transport:?}");

            let out = runtime
                .snapshot_delta(
                    SnapshotDelta {
                        kind: helix_protocol::ResourceKind::Buffer,
                        key: "main".into(),
                        base_revision: 0,
                        revision: 1,
                        delta: json!({"current": 0, "buffers": []}),
                    },
                    Duration::from_secs(5),
                )
                .unwrap();
            assert_eq!(out["applied"], true, "{transport:?}");
            runtime.deactivate(Duration::from_secs(5));
        }
    }

    #[test]
    fn plugin_contract_unload_clears_owned_registrations() {
        let mut runtime = ProtocolPluginRuntime::start_with_runtime(
            descriptor("unload-demo"),
            json!({
                "script": r#"
                    helix.register_command("open", () => {
                        __helix_open_surface("popup", {
                            width: 20,
                            height: 3,
                            render: () => helix.el("text", "hi"),
                        });
                    });
                "#
            }),
            RuntimeKind::InProcess,
            Duration::from_secs(5),
        )
        .unwrap();
        runtime
            .command("open", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        let opens = runtime.take_pending_surface_opens(Duration::from_secs(5));
        assert_eq!(opens.len(), 1);
        let mut plugins = ProtocolPlugins::default();
        plugins.runtimes.push(runtime);
        assert_eq!(plugins.command_entries().len(), 1);
        let surfaces = plugins
            .unload_runtime("unload-demo")
            .expect("runtime unloaded");
        assert_eq!(surfaces.len(), 1);
        assert!(!surfaces[0].1, "popup surface flagged as popup");
        assert!(plugins.runtimes.is_empty());
        assert!(plugins.command_entries().is_empty());
        assert!(plugins.unload_runtime("unload-demo").is_none());
    }

    #[test]
    fn unload_all_runtimes_clears_runtimes_and_returns_surfaces() {
        let mut plugins = ProtocolPlugins::default();
        let popup_script = json!({
            "script": r#"helix.register_command("open", () => { __helix_open_surface("popup", { width: 20, height: 3, render: () => helix.el("text", "hi") }); });"#
        });
        let panel_script = json!({
            "script": r#"helix.register_command("open", () => { __helix_open_surface("panel", { side: "right", size: 20, render: () => helix.el("text", "hi") }); });"#
        });
        for (name, config) in [("reload-a", popup_script), ("reload-b", panel_script)] {
            let mut runtime = ProtocolPluginRuntime::start_with_runtime(
                descriptor(name),
                config,
                RuntimeKind::InProcess,
                Duration::from_secs(5),
            )
            .unwrap();
            runtime
                .command("open", Vec::new(), json!({}), Duration::from_secs(5))
                .unwrap();
            let opens = runtime.take_pending_surface_opens(Duration::from_secs(5));
            assert_eq!(opens.len(), 1, "{name}");
            plugins.runtimes.push(runtime);
        }
        assert_eq!(plugins.runtimes.len(), 2);
        let surfaces = plugins.unload_all_runtimes();
        assert_eq!(surfaces.len(), 2);
        assert!(surfaces.iter().any(|(_, panel)| !panel));
        assert!(surfaces.iter().any(|(_, panel)| *panel));
        assert!(plugins.runtimes.is_empty());
        assert!(plugins.command_entries().is_empty());
    }

    #[test]
    fn runtime_pushes_snapshot_deltas_only_on_change_and_tracks_revision() {
        let mut runtime = ProtocolPluginRuntime::start_with_runtime(
            descriptor("snapshot-delta"),
            json!({
                "script": r#"helix.register_command("buffers", () => helix.echo(JSON.stringify(helix.buffer.list())));"#
            }),
            RuntimeKind::InProcess,
            Duration::from_secs(5),
        )
        .unwrap();
        let first = json!({
            "current": 0,
            "buffers": [{"id": 1, "path": "/tmp/a.txt", "name": "a.txt", "dirty": false, "language": "rust"}]
        });
        assert!(runtime
            .push_snapshot_deltas(
                &[(SnapshotKind::Buffers, first.clone())],
                Duration::from_secs(5)
            )
            .is_empty());
        assert_eq!(runtime.snapshot_revision(ResourceKind::Buffer), Some(1));
        let out = runtime
            .command("buffers", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        assert!(out["messages"].to_string().contains("a.txt"), "{out}");

        assert!(runtime
            .push_snapshot_deltas(&[(SnapshotKind::Buffers, first)], Duration::from_secs(5))
            .is_empty());
        assert_eq!(runtime.snapshot_revision(ResourceKind::Buffer), Some(1));

        let second = json!({
            "current": 0,
            "buffers": [{"id": 1, "path": "/tmp/a.txt", "name": "a.txt", "dirty": false, "language": "rust"},
                        {"id": 2, "path": "/tmp/b.txt", "name": "b.txt", "dirty": false, "language": "rust"}]
        });
        assert!(runtime
            .push_snapshot_deltas(&[(SnapshotKind::Buffers, second)], Duration::from_secs(5))
            .is_empty());
        assert_eq!(runtime.snapshot_revision(ResourceKind::Buffer), Some(2));
        let out = runtime
            .command("buffers", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        assert!(out["messages"].to_string().contains("b.txt"), "{out}");
        runtime.deactivate(Duration::from_secs(5));
    }

    #[test]
    fn protocol_runtime_reports_event_subscriptions_and_handles_dispatch() {
        let runtime = ProtocolPluginRuntime::start_with_runtime(
            descriptor("event-demo"),
            json!({
                "script": r#"
                    definePlugin({
                        name: "event-demo",
                        state: { count: 0 },
                        events: {
                            save: (state) => { state.count += 1; return [{ type: "echo", text: "saved:" + state.count }]; },
                        },
                    });
                "#
            }),
            RuntimeKind::InProcess,
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(runtime.handles_event("save"));
        assert!(!runtime.handles_event("other"));
        let mut plugins = ProtocolPlugins::default();
        plugins.runtimes.push(runtime);
        assert!(plugins.has_event_handlers("save"));
        let outcomes = plugins.dispatch_event(
            "save",
            json!({"type": "save"}).to_string(),
            Duration::from_secs(5),
        );
        assert_eq!(outcomes.len(), 1);
        let (name, result) = &outcomes[0];
        assert_eq!(name, "event-demo");
        let result = result.as_ref().unwrap();
        assert_eq!(result["messages"], json!(["saved:1"]));
        assert!(plugins
            .dispatch_event("other", String::new(), Duration::from_secs(5))
            .is_empty());
    }

    #[test]
    fn protocol_runtime_captures_sdk_open_file_action() {
        let mut runtime = ProtocolPluginRuntime::start_with_runtime(
            descriptor("action-demo"),
            json!({
                "script": r#"
                    definePlugin({
                        name: "action-demo",
                        commands: {
                            open: { doc: "open", run: () => [{ type: "open_file", path: "/tmp/demo.txt", row: 2, col: 3 }] },
                        },
                    });
                "#
            }),
            RuntimeKind::InProcess,
            Duration::from_secs(5),
        )
        .unwrap();
        runtime
            .command("open", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        let requests = runtime.take_pending_requests();
        assert_eq!(requests.len(), 1);
        match &requests[0] {
            helix_js::UiRequest::OpenFile(req) => {
                assert_eq!(req.path, "/tmp/demo.txt");
                assert_eq!(req.row, Some(2));
                assert_eq!(req.col, Some(3));
            }
            other => panic!("expected OpenFile request, got {other:?}"),
        }
        assert!(runtime.take_pending_requests().is_empty());
        runtime.deactivate(Duration::from_secs(5));
    }

    #[test]
    fn protocol_runtime_captures_sdk_native_command_action() {
        let mut descriptor = descriptor("cmd-demo");
        descriptor.permissions.editor = true;
        let mut runtime = ProtocolPluginRuntime::start_with_runtime(
            descriptor,
            json!({
                "script": r#"
                    definePlugin({
                        name: "cmd-demo",
                        commands: {
                            save: { doc: "save", run: () => [{ type: "run_command", name: "write", native: true, args: "" }] },
                        },
                    });
                "#
            }),
            RuntimeKind::InProcess,
            Duration::from_secs(5),
        )
        .unwrap();
        runtime
            .command("save", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        let commands = runtime.take_pending_native_commands();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "write");
        assert_eq!(commands[0].args.as_deref(), Some(""));
        assert_eq!(commands[0].kind, helix_js::NativeCommandKind::Auto);
        assert!(!commands[0].raw);
        assert!(runtime.take_pending_native_commands().is_empty());
        runtime.deactivate(Duration::from_secs(5));
    }

    #[test]
    fn protocol_runtime_registers_sdk_content_provider() {
        let runtime = ProtocolPluginRuntime::start_with_runtime(
            descriptor("provider-demo"),
            json!({
                "script": r#"
                    definePlugin({
                        name: "provider-demo",
                        contentProviders: [
                            { id: "demo-panel", title: "Demo", kind: "panel", default_key: "g", command: "demo-panel" },
                        ],
                        commands: {
                            "demo-panel": () => [],
                        },
                    });
                "#
            }),
            RuntimeKind::InProcess,
            Duration::from_secs(5),
        )
        .unwrap();
        let mut plugins = ProtocolPlugins::default();
        plugins.runtimes.push(runtime);
        let providers = plugins
            .runtimes
            .iter_mut()
            .flat_map(|runtime| runtime.take_pending_providers())
            .collect::<Vec<_>>();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].id, "demo-panel");
        assert_eq!(providers[0].default_key, Some('g'));

        let host = helix_js::host::JsHost::new();
        helix_js::content_api::register_provider_in(host.state(), providers[0].clone()).unwrap();
        assert_eq!(helix_js::content_api::providers(host.state()).len(), 1);
        helix_js::unload_plugin(host.state(), "provider-demo");
        assert!(helix_js::content_api::providers(host.state()).is_empty());
    }

    #[test]
    fn protocol_runtime_reload_rereads_entry_and_rebinds_manifest_keymaps() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("main.js");
        std::fs::write(
            &entry,
            r#"helix.register_command("ping", () => helix.echo("v1"));"#,
        )
        .unwrap();
        let mut runtime = ProtocolPluginRuntime::start_with_runtime(
            descriptor("reload-demo"),
            json!({
                "script": r#"helix.register_command("ping", () => helix.echo("v1"));"#,
                "entry": entry.to_string_lossy(),
            }),
            RuntimeKind::InProcess,
            Duration::from_secs(5),
        )
        .unwrap();
        runtime.set_manifest_keymaps(vec![helix_js::KeymapContribution {
            mode: "normal".into(),
            key: "space r".into(),
            command: "ping".into(),
        }]);
        let mut plugins = ProtocolPlugins::default();
        plugins.runtimes.push(runtime);
        let first = plugins.runtimes[0]
            .command("ping", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        assert_eq!(first["messages"], json!(["v1"]));

        std::fs::write(
            &entry,
            r#"helix.register_command("ping", () => helix.echo("v2"));"#,
        )
        .unwrap();
        let reload = plugins
            .reload_runtime("reload-demo", Duration::from_secs(5))
            .unwrap()
            .expect("runtime existed");
        assert!(reload.surfaces.is_empty());
        assert!(reload.keymaps.iter().any(|request| matches!(
            request,
            helix_js::UiRequest::MapKey(map)
                if map.mode == "normal" && map.key == "space r" && map.command == "ping"
        )));
        let second = plugins.runtimes[0]
            .command("ping", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        assert_eq!(second["messages"], json!(["v2"]));
        assert!(plugins
            .reload_runtime("missing", Duration::from_secs(5))
            .unwrap()
            .is_none());
    }

    #[test]
    fn protocol_runtime_registers_sdk_keymap_scope() {
        let runtime = ProtocolPluginRuntime::start_with_runtime(
            descriptor("scope-demo"),
            json!({
                "script": r#"
                    definePlugin({
                        name: "scope-demo",
                        keymapScopes: {
                            "scope-demo": {
                                keys: {
                                    q: { action: "close", desc: "close panel" },
                                    "<esc>": "blur",
                                },
                                passthrough: [":"],
                            },
                        },
                        commands: { ping: () => [] },
                    });
                "#
            }),
            RuntimeKind::InProcess,
            Duration::from_secs(5),
        )
        .unwrap();
        let mut plugins = ProtocolPlugins::default();
        plugins.runtimes.push(runtime);
        let scopes = plugins
            .runtimes
            .iter_mut()
            .flat_map(|runtime| runtime.take_pending_keymap_scopes())
            .collect::<Vec<_>>();
        assert_eq!(scopes.len(), 1);
        assert_eq!(scopes[0].0, "scope-demo");
        let host = helix_js::host::JsHost::new();
        helix_js::keymap_scope::register_scope_json_in(
            host.state(),
            &scopes[0].0,
            &scopes[0].1,
            "scope-demo",
        )
        .unwrap();
        let entries = helix_js::keymap_scope::entries(host.state(), "scope-demo");
        assert!(entries.iter().any(|entry| entry.keys == "q"));
        helix_js::unload_plugin(host.state(), "scope-demo");
        assert!(helix_js::keymap_scope::scope_names(host.state()).is_empty());
    }

    #[test]
    fn manifest_keymaps_bind_only_advertised_plugin_commands() {
        let commands = vec![("demo.run".to_string(), "run it".to_string())];
        let keymaps = vec![
            helix_js::KeymapContribution {
                mode: "normal".into(),
                key: "space r".into(),
                command: "demo.run".into(),
            },
            helix_js::KeymapContribution {
                mode: "normal".into(),
                key: "space x".into(),
                command: "demo.missing".into(),
            },
        ];
        let requests = manifest_keymap_requests("demo", &keymaps, &commands);
        assert_eq!(requests.len(), 1);
        match &requests[0] {
            helix_js::UiRequest::MapKey(req) => {
                assert_eq!(req.key, "space r");
                assert_eq!(req.command, "demo.run");
                assert_eq!(req.owner.as_deref(), Some("demo"));
                assert_eq!(req.doc.as_deref(), Some("run it"));
            }
            other => panic!("expected MapKey request, got {other:?}"),
        }
    }

    #[test]
    fn pending_surface_updates_coalesce_to_latest_revision() {
        let mut runtime = ProtocolPluginRuntime::start(
            descriptor("coalesce-demo"),
            json!({
                "script": r#"
                    helix.register_command("open", () => {
                        let count = 0;
                        __helix_open_surface("popup", {
                            width: 20,
                            height: 4,
                            render: () => helix.el("text", "COUNT:" + count),
                            onKey: (key) => {
                                if (key.name === "b") count += 1;
                                return "handled";
                            },
                        });
                    });
                "#
            }),
            Duration::from_secs(5),
        )
        .unwrap();
        runtime
            .command("open", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        let requests = runtime.take_pending_surface_opens(Duration::from_secs(5));
        let id = match &requests[0] {
            helix_js::UiRequest::OpenPopup(request) => request.id,
            other => panic!("expected open popup, got {other:?}"),
        };
        // Viewport produced revision 1 (COUNT:0), then input produces revision 2
        // before the host pump flushes. Only the latest tree may reach the broker.
        runtime
            .input_event(
                helix_protocol::UiInputEvent {
                    surface_id: id,
                    target: None,
                    key: "b".into(),
                    shift: false,
                    ctrl: false,
                    alt: false,
                },
                Duration::from_secs(5),
            )
            .unwrap();
        let batches = runtime.take_pending_patches();
        assert_eq!(batches.len(), 1, "coalesced into one batch: {batches:?}");
        let node = batches[0]
            .patches
            .iter()
            .find_map(|patch| match patch {
                helix_protocol::UiPatch::Insert { node, .. } => Some(node.clone()),
                _ => None,
            })
            .expect("root insert");
        let text = match &node.kind {
            helix_protocol::UiNodeKind::Text { text, .. } => text.clone(),
            _ => node
                .children
                .iter()
                .find_map(|child| match &child.kind {
                    helix_protocol::UiNodeKind::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .unwrap_or_default(),
        };
        assert_eq!(text, "COUNT:1", "latest revision wins: {node:?}");
        runtime.deactivate(Duration::from_secs(5));
    }

    #[test]
    fn runtime_routes_ui_input_to_worker_component_event() {
        let mut runtime = ProtocolPluginRuntime::start(
            descriptor("input-demo"),
            json!({
                "script": r#"
                    helix.on("component-event", (kind) => {
                        const e = JSON.parse(kind);
                        helix.echo("key:" + e.key + ":" + (e.target || "surface"));
                    });
                "#
            }),
            Duration::from_secs(5),
        )
        .unwrap();
        let event = helix_protocol::UiInputEvent {
            surface_id: 4,
            target: Some("btn".into()),
            key: "Enter".into(),
            shift: false,
            ctrl: false,
            alt: false,
        };
        let result = runtime.input_event(event, Duration::from_secs(5)).unwrap();
        assert_eq!(result["messages"], json!(["key:Enter:btn"]));
        assert_eq!(result["outcome"], "handled");
        runtime.deactivate(Duration::from_secs(5));
    }

    #[test]
    fn process_manifest_load_reads_process_manifest_only() {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("main.js");
        std::fs::write(
            &entry,
            r#"helix.register_command("ping", () => helix.echo("pong"));"#,
        )
        .unwrap();
        let manifest_path = dir.path().join("plugin.json");
        std::fs::write(
            &manifest_path,
            r#"{"name":"demo","main":"main.js","runtime":"process","permissions":{"fs_read":true}}"#,
        )
        .unwrap();
        let load = manifest_load_info(manifest_path.to_str().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(load.descriptor.name, "demo");
        assert_eq!(load.runtime, RuntimeKind::Process);
        assert!(load.descriptor.permissions.fs_read);
        assert!(load.entry_path.ends_with("main.js"));
        let mut runtime =
            ProtocolPluginRuntime::start(load.descriptor, load.config, Duration::from_secs(5))
                .unwrap();
        let result = runtime
            .command("ping", Vec::new(), json!({}), Duration::from_secs(5))
            .unwrap();
        assert_eq!(result["messages"], json!(["pong"]));
        runtime.deactivate(Duration::from_secs(5));

        // Missing runtime defaults to isolated process for third-party manifests.
        std::fs::write(&manifest_path, r#"{"name":"demo","main":"main.js"}"#).unwrap();
        assert_eq!(
            manifest_load_info(manifest_path.to_str().unwrap())
                .unwrap()
                .unwrap()
                .runtime,
            RuntimeKind::Process
        );
        // Explicit in-process override is honored.
        std::fs::write(
            &manifest_path,
            r#"{"name":"demo","main":"main.js","runtime":"inprocess"}"#,
        )
        .unwrap();
        assert_eq!(
            manifest_load_info(manifest_path.to_str().unwrap())
                .unwrap()
                .unwrap()
                .runtime,
            RuntimeKind::InProcess
        );
        assert!(manifest_load_info(entry.to_str().unwrap())
            .unwrap()
            .is_none());
    }

    #[test]
    fn builtin_manifests_convert_to_inprocess_protocol_descriptors() {
        let repo_plugins = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("plugins");
        for name in [
            "arsenal",
            "commandline",
            "dashboard",
            "filetree",
            "picker",
            "plugin-manager",
            "statusline",
            "tutor",
            "which-key",
        ] {
            let manifest = repo_plugins.join(name).join("plugin.json");
            let load = manifest_load_info(manifest.to_str().unwrap())
                .unwrap()
                .unwrap_or_else(|| panic!("{name}: no manifest load"));
            assert_eq!(load.runtime, RuntimeKind::InProcess, "{name}");
            assert_eq!(
                load.descriptor.runtime,
                Some(RuntimeKind::InProcess),
                "{name}"
            );
            assert_eq!(load.descriptor.name, name);
            assert_eq!(
                std::path::Path::new(&load.entry_path),
                repo_plugins.join(name).join("plugin.js"),
                "{name}: default entry"
            );
        }
    }

    #[test]
    fn protocol_runtime_buffer_text_roundtrips_for_both_transports() {
        for transport in [RuntimeKind::InProcess, RuntimeKind::Process] {
            let timeout = Duration::from_secs(5);
            let mut runtime = ProtocolPluginRuntime::start_with_runtime(
                descriptor("buffer-text-demo"),
                json!({
                    "script": r#"
                        helix.register_command("read", () => {
                            const b = helix.buffer.current_ref();
                            helix.buffer.text(b).then((text) => {
                                helix.echo("text:" + text);
                            });
                        });
                    "#
                }),
                transport,
                timeout,
            )
            .unwrap();
            let snapshots = [(
                SnapshotKind::Buffers,
                json!({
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
            )];
            let errors = runtime.push_snapshot_deltas(&snapshots, timeout);
            assert!(errors.is_empty(), "{transport:?}: {errors:?}");
            runtime
                .command("read", Vec::new(), json!({}), timeout)
                .unwrap();
            let pending = runtime.take_pending_buffer_text();
            assert_eq!(pending.len(), 1, "{transport:?}: {pending:?}");
            assert_eq!(pending[0].buffer_id, 7);
            let messages = runtime
                .deliver_buffer_text(pending[0].request_id, Ok("one\ntwo".into()), timeout)
                .unwrap();
            assert_eq!(messages, vec!["text:one\ntwo".to_string()], "{transport:?}");
            runtime.deactivate(timeout);
        }
    }
}
