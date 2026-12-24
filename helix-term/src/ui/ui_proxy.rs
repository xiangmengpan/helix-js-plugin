//! Term-side consumer for `helix-protocol` keyed UI patch frames (Phase 5D).
//!
//! `PatchSurface` owns the last keyed tree, applies host-emitted incremental
//! patches, and renders through `comp_layout` without consulting a JS host on
//! the paint path.

use helix_js::{CompNode, Content, StyledLine, TextSpan};
use helix_protocol::{UiInputEvent, UiNode, UiNodeKind, UiPatch, UiPatchBatch};
use helix_view::graphics::Rect;
use helix_view::input::{KeyCode, KeyEvent, KeyModifiers};
use helix_view::Theme;
use tui::buffer::Buffer as Surface;

use crate::compositor::{Context, EventResult};
use crate::ui::comp_layout::{self, DiffRenderer};

pub struct PatchSurface {
    surface_id: u64,
    revision: u64,
    root: Option<UiNode>,
    focus: Option<String>,
    lines: Vec<StyledLine>,
    viewport: (u16, u16),
    /// `(revision, width, height)` of the cached `lines`; paints with the same
    /// tree revision and viewport reuse the layout instead of re-running it.
    rendered: Option<(u64, u16, u16)>,
    diff: DiffRenderer,
}

impl PatchSurface {
    pub fn new(surface_id: u64) -> Self {
        Self {
            surface_id,
            revision: 0,
            root: None,
            focus: None,
            lines: Vec::new(),
            viewport: (0, 0),
            rendered: None,
            diff: DiffRenderer,
        }
    }

    pub fn surface_id(&self) -> u64 {
        self.surface_id
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn root(&self) -> Option<&UiNode> {
        self.root.as_ref()
    }

    pub fn focused_key(&self) -> Option<&str> {
        self.focus.as_deref()
    }

    pub fn set_focus(&mut self, key: Option<String>) {
        self.focus = key.filter(|key| self.focusable_keys().iter().any(|k| k == key));
    }

    /// Cycle focus across focusable buttons/inputs; returns the new focus key.
    pub fn focus_next(&mut self, back: bool) -> Option<String> {
        let keys = self.focusable_keys();
        if keys.is_empty() {
            self.focus = None;
            return None;
        }
        let idx = self
            .focus
            .as_ref()
            .and_then(|focus| keys.iter().position(|key| key == focus));
        let next = match (idx, back) {
            (Some(i), false) => (i + 1) % keys.len(),
            (Some(i), true) => (i + keys.len() - 1) % keys.len(),
            (None, false) => 0,
            (None, true) => keys.len() - 1,
        };
        self.focus = Some(keys[next].clone());
        self.focus.clone()
    }

    pub fn lines(&self) -> &[StyledLine] {
        &self.lines
    }

    pub fn reset_render_state(&mut self) {
        self.diff = Default::default();
    }

    /// Apply a host patch batch atomically. On error the previous tree is restored.
    pub fn apply_batch(&mut self, batch: UiPatchBatch) -> Result<(), String> {
        if batch.surface_id != self.surface_id {
            return Err(format!(
                "patch batch surface {} does not match surface {}",
                batch.surface_id, self.surface_id
            ));
        }
        if batch.revision < self.revision {
            return Err(format!(
                "stale patch revision {} (current {})",
                batch.revision, self.revision
            ));
        }
        let backup = self.root.clone();
        for patch in batch.patches {
            if let Err(error) = self.apply_patch(patch) {
                self.root = backup;
                return Err(error);
            }
        }
        self.revision = batch.revision;
        self.rendered = None;
        if let Some(focus) = &self.focus {
            if !self.focusable_keys().iter().any(|key| key == focus) {
                self.focus = None;
            }
        }
        Ok(())
    }

    fn apply_patch(&mut self, patch: UiPatch) -> Result<(), String> {
        match patch {
            UiPatch::Clear => {
                self.root = None;
                Ok(())
            }
            UiPatch::Insert {
                parent: None,
                index,
                node,
            } => {
                if index != 0 || self.root.is_some() {
                    return Err("root insert requires empty tree at index 0".into());
                }
                self.root = Some(node);
                Ok(())
            }
            UiPatch::Insert {
                parent: Some(parent_key),
                index,
                node,
            } => {
                let Some(root) = self.root.as_mut() else {
                    return Err("insert into missing root".into());
                };
                let parent = find_node_mut(root, &parent_key)
                    .ok_or_else(|| format!("insert parent '{parent_key}' not found"))?;
                if index > parent.children.len() {
                    return Err(format!(
                        "insert index {index} out of bounds for '{parent_key}' (len {})",
                        parent.children.len()
                    ));
                }
                parent.children.insert(index, node);
                Ok(())
            }
            UiPatch::Remove { key } => {
                let Some(root) = self.root.as_mut() else {
                    return Err("remove from empty tree".into());
                };
                if root.key == key {
                    self.root = None;
                    return Ok(());
                }
                if remove_child(root, &key) {
                    Ok(())
                } else {
                    Err(format!("remove key '{key}' not found"))
                }
            }
            UiPatch::Update { key, props, layout } => {
                let Some(root) = self.root.as_mut() else {
                    return Err("update in empty tree".into());
                };
                let node = find_node_mut(root, &key)
                    .ok_or_else(|| format!("update key '{key}' not found"))?;
                node.kind = props;
                node.layout = layout;
                Ok(())
            }
            UiPatch::Move { parent, from, to } => {
                let Some(root) = self.root.as_mut() else {
                    return Err("move in empty tree".into());
                };
                let parent = find_node_mut(root, &parent)
                    .ok_or_else(|| format!("move parent '{parent}' not found"))?;
                let len = parent.children.len();
                if from >= len || to >= len {
                    return Err(format!(
                        "move indices out of bounds for '{}' (from {from}, to {to}, len {len})",
                        parent.key
                    ));
                }
                let node = parent.children.remove(from);
                parent.children.insert(to, node);
                Ok(())
            }
        }
    }

    /// Re-layout the cached keyed tree for `viewport` and return styled lines.
    /// Repeated paints with the same tree revision and viewport reuse the cache.
    pub fn refresh(&mut self, viewport: (u16, u16)) -> &[StyledLine] {
        self.viewport = viewport;
        let key = (self.revision, viewport.0, viewport.1);
        if self.rendered == Some(key) {
            return &self.lines;
        }
        self.lines = match &self.root {
            Some(root) => comp_layout::render(Content::Tree(to_comp_node(root)), viewport),
            None => Vec::new(),
        };
        self.rendered = Some(key);
        &self.lines
    }

    /// Paint cached/derived lines; does not call into any JS host.
    pub fn render(&mut self, area: Rect, surface: &mut Surface, theme: &Theme) {
        self.refresh((area.width, area.height));
        self.diff.render(&self.lines, area, surface, theme);
    }

    /// Hit-test map for the current keyed tree at `viewport`.
    pub fn hit_map(&self, viewport: (u16, u16)) -> Vec<(String, Rect)> {
        self.root
            .as_ref()
            .map(|root| comp_layout::hit_map(&to_comp_node(root), viewport))
            .unwrap_or_default()
    }

    /// Focusable node keys (buttons/inputs) in tree order for input routing.
    pub fn focusable_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        if let Some(root) = &self.root {
            collect_focusables(root, &mut keys);
        }
        keys
    }

    /// Route a key: Tab/Shift-Tab cycles focus when focusables exist; other keys
    /// target the focused node key (or the surface when nothing is focused).
    pub fn route_key(&mut self, key: &KeyEvent) -> PatchInputRoute {
        let name = match key.code {
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Esc => "Esc".into(),
            KeyCode::Enter => "Enter".into(),
            KeyCode::Tab => "Tab".into(),
            KeyCode::Backspace => "Backspace".into(),
            KeyCode::Delete => "Delete".into(),
            KeyCode::Up => "Up".into(),
            KeyCode::Down => "Down".into(),
            KeyCode::Left => "Left".into(),
            KeyCode::Right => "Right".into(),
            KeyCode::Home => "Home".into(),
            KeyCode::End => "End".into(),
            KeyCode::PageUp => "PageUp".into(),
            KeyCode::PageDown => "PageDown".into(),
            KeyCode::Insert => "Insert".into(),
            KeyCode::F(n) => format!("F{n}"),
            _ => return PatchInputRoute::Ignored,
        };
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if key.code == KeyCode::Tab && !self.focusable_keys().is_empty() {
            let key = self.focus_next(shift);
            return PatchInputRoute::FocusChanged { key };
        }
        PatchInputRoute::Input(UiInputEvent {
            surface_id: self.surface_id,
            target: self.focus.clone(),
            key: name,
            shift,
            ctrl,
            alt,
        })
    }
}

/// Declarative key routing result for a patch surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatchInputRoute {
    FocusChanged { key: Option<String> },
    Input(UiInputEvent),
    Ignored,
}

/// Turn a proxy key route into an editor event result: focus moves stay local;
/// input events go to the owning isolated runtime and never call the in-process JS host.
pub(crate) fn proxy_key_event_result(route: PatchInputRoute, cx: &mut Context) -> EventResult {
    match route {
        PatchInputRoute::FocusChanged { .. } => {
            helix_event::request_redraw();
            EventResult::Consumed(None)
        }
        PatchInputRoute::Input(event) => {
            let surface_id = event.surface_id;
            let outcome = crate::plugin_protocol::with_protocol_plugins(cx.editor, |plugins| {
                plugins.dispatch_surface_input(event, std::time::Duration::from_secs(5))
            });
            match outcome {
                Some(Ok(result)) => {
                    let messages = result
                        .get("messages")
                        .and_then(serde_json::Value::as_array)
                        .map(|messages| {
                            messages
                                .iter()
                                .filter_map(serde_json::Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();
                    if !messages.is_empty() {
                        cx.editor.set_status(messages);
                    }
                    match outcome_from_value(&result) {
                        ProxyKeyOutcome::Ignored => return EventResult::Ignored(None),
                        ProxyKeyOutcome::Close => {
                            return EventResult::Consumed(Some(Box::new(
                                move |compositor: &mut crate::compositor::Compositor,
                                      cx: &mut Context| {
                                    let closed = crate::plugin_protocol::with_protocol_plugins(
                                        cx.editor,
                                        |plugins| {
                                            plugins.close_surface(
                                                surface_id,
                                                std::time::Duration::from_millis(500),
                                            )
                                        },
                                    );
                                    if let Some(Err(error)) = closed {
                                        log::warn!(
                                            "protocol close surface failed: {:?}: {}",
                                            error.code,
                                            error.message
                                        );
                                    }
                                    if !compositor.close_popup_by_id(surface_id) {
                                        compositor
                                            .close_panel_by_id(surface_id, cx.js.as_deref_mut());
                                    }
                                },
                            )));
                        }
                        ProxyKeyOutcome::Handled => {}
                    }
                    helix_event::request_redraw();
                    EventResult::Consumed(None)
                }
                Some(Err(error)) => {
                    cx.editor.set_error(format!(
                        "protocol plugin input failed: {:?}: {}",
                        error.code, error.message
                    ));
                    EventResult::Consumed(None)
                }
                None => EventResult::Consumed(None),
            }
        }
        PatchInputRoute::Ignored => EventResult::Ignored(None),
    }
}

/// Route a paste into a proxy input node to its owning isolated runtime.
pub(crate) fn proxy_paste_event_result(
    surface_id: u64,
    target: String,
    text: &str,
    cx: &mut Context,
) -> EventResult {
    let outcome = crate::plugin_protocol::with_protocol_plugins(cx.editor, |plugins| {
        plugins.dispatch_surface_paste(
            surface_id,
            target,
            text.to_string(),
            std::time::Duration::from_secs(5),
        )
    });
    match outcome {
        Some(Ok(result)) => {
            let messages = result
                .get("messages")
                .and_then(serde_json::Value::as_array)
                .map(|messages| {
                    messages
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            if !messages.is_empty() {
                cx.editor.set_status(messages);
            }
            if outcome_from_value(&result) == ProxyKeyOutcome::Ignored {
                return EventResult::Ignored(None);
            }
            helix_event::request_redraw();
            EventResult::Consumed(None)
        }
        Some(Err(error)) => {
            cx.editor.set_error(format!(
                "protocol plugin paste failed: {:?}: {}",
                error.code, error.message
            ));
            EventResult::Consumed(None)
        }
        None => EventResult::Ignored(None),
    }
}

/// Host-side interpretation of a worker input response's outcome string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProxyKeyOutcome {
    Handled,
    Ignored,
    Close,
}

/// Parse a worker input response's declarative outcome (missing = handled).
pub(crate) fn outcome_from_value(result: &serde_json::Value) -> ProxyKeyOutcome {
    match result.get("outcome").and_then(serde_json::Value::as_str) {
        Some("close") => ProxyKeyOutcome::Close,
        Some("ignored") => ProxyKeyOutcome::Ignored,
        _ => ProxyKeyOutcome::Handled,
    }
}

fn find_node_mut<'a>(node: &'a mut UiNode, key: &str) -> Option<&'a mut UiNode> {
    if node.key == key {
        return Some(node);
    }
    for child in &mut node.children {
        if let Some(found) = find_node_mut(child, key) {
            return Some(found);
        }
    }
    None
}

fn remove_child(parent: &mut UiNode, key: &str) -> bool {
    if let Some(pos) = parent.children.iter().position(|child| child.key == key) {
        parent.children.remove(pos);
        return true;
    }
    parent
        .children
        .iter_mut()
        .any(|child| remove_child(child, key))
}

fn collect_focusables(node: &UiNode, out: &mut Vec<String>) {
    if matches!(
        node.kind,
        UiNodeKind::Button { .. } | UiNodeKind::Input { .. }
    ) {
        out.push(node.key.clone());
    }
    for child in &node.children {
        collect_focusables(child, out);
    }
}

pub(crate) fn to_comp_node(node: &UiNode) -> CompNode {
    let children = || node.children.iter().map(to_comp_node).collect::<Vec<_>>();
    let layout = &node.layout;
    match &node.kind {
        UiNodeKind::Text { text, style } => CompNode::Text {
            spans: vec![TextSpan {
                text: text.clone(),
                style: style.clone(),
            }],
            width: layout.width,
            id: Some(node.key.clone()),
            flex: layout.flex,
            wrap: layout.wrap,
        },
        UiNodeKind::RichText { spans } => CompNode::Text {
            spans: spans
                .iter()
                .map(|span| TextSpan {
                    text: span.text.clone(),
                    style: span.style.clone(),
                })
                .collect(),
            width: layout.width,
            id: Some(node.key.clone()),
            flex: layout.flex,
            wrap: layout.wrap,
        },
        UiNodeKind::Box {
            border,
            title,
            style,
            width,
            height,
        } => CompNode::Box {
            children: children(),
            border: border
                .as_deref()
                .and_then(helix_js::draw::BorderKind::parse)
                .unwrap_or(helix_js::draw::BorderKind::Plain),
            title: title
                .iter()
                .map(|span| TextSpan {
                    text: span.text.clone(),
                    style: span.style.clone(),
                })
                .collect(),
            style: style.clone(),
            width: layout.width.or(*width),
            height: *height,
            flex: layout.flex,
        },
        UiNodeKind::Row { gap } => CompNode::Row {
            children: children(),
            gap: *gap,
            flex: layout.flex,
        },
        UiNodeKind::Col { gap } => CompNode::Col {
            children: children(),
            gap: *gap,
            flex: layout.flex,
        },
        UiNodeKind::Scroll { height, offset } => CompNode::Scroll {
            children: children(),
            height: *height,
            offset: Some(*offset),
        },
        UiNodeKind::Button {
            label,
            disabled,
            style,
        } => CompNode::Button {
            label: vec![TextSpan {
                text: if *disabled {
                    format!("{label} (disabled)")
                } else {
                    label.clone()
                },
                style: None,
            }],
            width: layout.width,
            id: node.key.clone(),
            flex: layout.flex,
            style: style.clone(),
        },
        UiNodeKind::Input {
            value,
            cursor,
            style,
            ..
        } => CompNode::Input {
            value: value.clone(),
            cursor: *cursor,
            width: layout.width,
            id: node.key.clone(),
            flex: layout.flex,
            multiline: layout.multiline,
            style: style.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_protocol::diff_frame;

    fn text(key: &str, value: &str) -> UiNode {
        UiNode::new(
            key,
            UiNodeKind::Text {
                text: value.into(),
                style: Some("ui.text".into()),
            },
        )
    }

    fn root(children: Vec<UiNode>) -> UiNode {
        UiNode::new("root", UiNodeKind::Col { gap: 0 }).with_children(children)
    }

    fn rendered_text(surface: &mut PatchSurface) -> String {
        surface
            .refresh((40, 10))
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.text.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn patch_surface_renders_keyed_tree_without_js() {
        let first = root(vec![text("a", "hello"), text("b", "world")]);
        let mut surface = PatchSurface::new(1);
        surface
            .apply_batch(diff_frame(1, 1, None, Some(&first)))
            .unwrap();
        let out = rendered_text(&mut surface);
        assert!(out.contains("hello") && out.contains("world"), "{out:?}");

        let second = root(vec![text("a", "hello"), text("b", "WORLD")]);
        let batch = diff_frame(1, 2, Some(&first), Some(&second));
        assert_eq!(batch.patches.len(), 1, "only changed key gets patched");
        surface.apply_batch(batch).unwrap();
        let out = rendered_text(&mut surface);
        assert!(out.contains("WORLD") && !out.contains("world"), "{out:?}");
        assert_eq!(surface.revision(), 2);
    }

    #[test]
    fn patch_surface_rejects_wrong_surface_stale_revision_and_rolls_back() {
        let initial = root(vec![text("a", "one")]);
        let mut surface = PatchSurface::new(7);
        let wrong = diff_frame(8, 1, None, Some(&initial));
        assert!(surface.apply_batch(wrong).unwrap_err().contains("surface"));

        surface
            .apply_batch(diff_frame(7, 2, None, Some(&initial)))
            .unwrap();
        let stale = diff_frame(7, 1, Some(&initial), None);
        assert!(surface.apply_batch(stale).unwrap_err().contains("stale"));

        // Valid update followed by an invalid insert must roll back atomically.
        let bad = UiPatchBatch {
            surface_id: 7,
            revision: 3,
            patches: vec![
                UiPatch::Update {
                    key: "a".into(),
                    props: UiNodeKind::Text {
                        text: "TWO".into(),
                        style: None,
                    },
                    layout: helix_protocol::UiNodeLayout::default(),
                },
                UiPatch::Insert {
                    parent: Some("missing".into()),
                    index: 0,
                    node: text("x", "x"),
                },
            ],
        };
        assert!(surface.apply_batch(bad).unwrap_err().contains("missing"));
        assert_eq!(surface.root().unwrap().children[0].key, "a");
        assert!(rendered_text(&mut surface).contains("one"));
    }

    #[test]
    fn patch_surface_moves_and_clears_children() {
        let first = root(vec![text("a", "A"), text("b", "B"), text("c", "C")]);
        let second = root(vec![text("c", "C"), text("a", "A"), text("b", "B")]);
        let mut surface = PatchSurface::new(3);
        surface
            .apply_batch(diff_frame(3, 1, None, Some(&first)))
            .unwrap();
        surface
            .apply_batch(diff_frame(3, 2, Some(&first), Some(&second)))
            .unwrap();
        let keys: Vec<_> = surface
            .root()
            .unwrap()
            .children
            .iter()
            .map(|n| n.key.as_str())
            .collect();
        assert_eq!(keys, ["c", "a", "b"]);

        surface
            .apply_batch(diff_frame(3, 3, Some(&second), None))
            .unwrap();
        assert!(surface.root().is_none());
        assert!(surface.refresh((20, 5)).is_empty());
    }

    #[test]
    fn patch_surface_collects_focusable_keys_in_tree_order() {
        let tree = root(vec![
            UiNode::new(
                "btn",
                UiNodeKind::Button {
                    label: "ok".into(),
                    disabled: false,
                    style: None,
                },
            ),
            UiNode::new("row", UiNodeKind::Row { gap: 0 }).with_children(vec![UiNode::new(
                "input",
                UiNodeKind::Input {
                    value: "v".into(),
                    cursor: 1,
                    focused: false,
                    style: None,
                },
            )]),
        ]);
        let mut surface = PatchSurface::new(4);
        surface
            .apply_batch(diff_frame(4, 1, None, Some(&tree)))
            .unwrap();
        assert_eq!(surface.focusable_keys(), vec!["btn", "input"]);
    }

    #[test]
    fn patch_surface_focus_cycles_focusables_and_drops_removed_focus() {
        let tree = root(vec![
            UiNode::new(
                "btn1",
                UiNodeKind::Button {
                    label: "one".into(),
                    disabled: false,
                    style: None,
                },
            ),
            UiNode::new(
                "btn2",
                UiNodeKind::Button {
                    label: "two".into(),
                    disabled: false,
                    style: None,
                },
            ),
        ]);
        let mut surface = PatchSurface::new(6);
        surface
            .apply_batch(diff_frame(6, 1, None, Some(&tree)))
            .unwrap();
        assert_eq!(surface.focus_next(false).as_deref(), Some("btn1"));
        assert_eq!(surface.focus_next(false).as_deref(), Some("btn2"));
        assert_eq!(surface.focus_next(true).as_deref(), Some("btn1"));
        assert_eq!(surface.focused_key(), Some("btn1"));

        let next = root(vec![UiNode::new(
            "btn2",
            UiNodeKind::Button {
                label: "two".into(),
                disabled: false,
                style: None,
            },
        )]);
        surface
            .apply_batch(diff_frame(6, 2, Some(&tree), Some(&next)))
            .unwrap();
        assert!(
            surface.focused_key().is_none(),
            "removed focused node clears focus"
        );
    }

    #[test]
    fn patch_surface_routes_tab_focus_and_node_keys() {
        let tree = root(vec![
            UiNode::new(
                "btn",
                UiNodeKind::Button {
                    label: "one".into(),
                    disabled: false,
                    style: None,
                },
            ),
            UiNode::new(
                "inp",
                UiNodeKind::Input {
                    value: "v".into(),
                    cursor: 1,
                    focused: false,
                    style: None,
                },
            ),
        ]);
        let mut surface = PatchSurface::new(8);
        surface
            .apply_batch(diff_frame(8, 1, None, Some(&tree)))
            .unwrap();

        let tab = KeyEvent {
            code: KeyCode::Tab,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(
            surface.route_key(&tab),
            PatchInputRoute::FocusChanged {
                key: Some("btn".into())
            }
        );
        let shift_tab = KeyEvent {
            code: KeyCode::Tab,
            modifiers: KeyModifiers::SHIFT,
        };
        assert_eq!(
            surface.route_key(&shift_tab),
            PatchInputRoute::FocusChanged {
                key: Some("inp".into())
            }
        );
        let enter = KeyEvent {
            code: KeyCode::Enter,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(
            surface.route_key(&enter),
            PatchInputRoute::Input(UiInputEvent {
                surface_id: 8,
                target: Some("inp".into()),
                key: "Enter".into(),
                shift: false,
                ctrl: false,
                alt: false,
            })
        );
        assert_eq!(
            surface.route_key(&KeyEvent {
                code: KeyCode::Char('x'),
                modifiers: KeyModifiers::CONTROL,
            }),
            PatchInputRoute::Input(UiInputEvent {
                surface_id: 8,
                target: Some("inp".into()),
                key: "x".into(),
                shift: false,
                ctrl: true,
                alt: false,
            })
        );
    }

    #[test]
    fn box_and_richtext_render_box_chrome_and_spans() {
        let tree = UiNode::new(
            "root",
            UiNodeKind::Box {
                border: Some("round".into()),
                title: vec![helix_protocol::UiTextSpan {
                    text: " title ".into(),
                    style: Some("ui.text".into()),
                }],
                style: Some("ui.virtual".into()),
                width: Some(20),
                height: Some(4),
            },
        )
        .with_children(vec![UiNode::new(
            "line",
            UiNodeKind::RichText {
                spans: vec![
                    helix_protocol::UiTextSpan {
                        text: "ab".into(),
                        style: Some("ui.virtual".into()),
                    },
                    helix_protocol::UiTextSpan {
                        text: "cd".into(),
                        style: Some("ui.selection".into()),
                    },
                ],
            },
        )]);
        let mut surface = PatchSurface::new(11);
        surface
            .apply_batch(diff_frame(11, 1, None, Some(&tree)))
            .unwrap();
        let lines = surface.refresh((20, 4));
        let flat: String = lines
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.text.as_str()))
            .collect::<Vec<_>>()
            .join("|");
        assert!(flat.contains('╭'), "{flat}");
        assert!(flat.contains("title"), "{flat}");
        assert!(flat.contains("ab") && flat.contains("cd"), "{flat}");
        let styled = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .any(|span| span.text == "cd" && span.style.as_deref() == Some("ui.selection"));
        assert!(styled, "rich text spans must keep their styles");
    }

    #[test]
    fn patch_surface_routes_keys_to_surface_when_no_focusable() {
        let tree = root(vec![text("t", "plain")]);
        let mut surface = PatchSurface::new(9);
        surface
            .apply_batch(diff_frame(9, 1, None, Some(&tree)))
            .unwrap();
        let route = surface.route_key(&KeyEvent {
            code: KeyCode::Tab,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(
            route,
            PatchInputRoute::Input(UiInputEvent {
                surface_id: 9,
                target: None,
                key: "Tab".into(),
                shift: false,
                ctrl: false,
                alt: false,
            })
        );
    }
}
