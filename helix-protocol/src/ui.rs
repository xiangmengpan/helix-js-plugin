//! Declarative keyed UI tree + per-frame incremental patch protocol (Phase 5D).
//!
//! Plugins describe UI as keyed nodes; the host diffs frames by key and sends
//! patches instead of re-rendering or invoking JS during paint.

use std::collections::HashSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 节点通用布局属性（与节点类型正交：文本、容器、按钮、输入都可带宽度/弹性/换行语义）。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct UiNodeLayout {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flex: Option<u16>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub wrap: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub multiline: bool,
}

impl UiNodeLayout {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// 契约 v3 UI IR 的硬上限：防止畸形/失控插件把渲染拖入无界内存或栈溢出。
pub const MAX_UI_NODES: usize = 4096;
pub const MAX_UI_DEPTH: usize = 64;
pub const MAX_UI_KEY_BYTES: usize = 256;
pub const MAX_UI_TEXT_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UiNode {
    /// Stable node identity used for diffing across frames.
    pub key: String,
    #[serde(flatten)]
    pub kind: UiNodeKind,
    #[serde(default, skip_serializing_if = "UiNodeLayout::is_default")]
    pub layout: UiNodeLayout,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<UiNode>,
}

/// 一段带主题 scope 的富文本（与 `helix_js::TextSpan` 同形；协议层镜像）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UiTextSpan {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiNodeKind {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<String>,
    },
    /// 多段富文本：保留每段主题 scope（`Text` 只携带首段样式，兼容旧帧）。
    RichText { spans: Vec<UiTextSpan> },
    /// 带边框/标题/表面样式的容器（与 `plugin.ui.box` / `CompNode::Box` 同形）。
    Box {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        border: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        title: Vec<UiTextSpan>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        style: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<u16>,
    },
    Row {
        #[serde(default)]
        gap: u16,
    },
    Col {
        #[serde(default)]
        gap: u16,
    },
    Scroll {
        #[serde(default)]
        height: u16,
        #[serde(default)]
        offset: u16,
    },
    Button {
        label: String,
        #[serde(default)]
        disabled: bool,
    },
    Input {
        value: String,
        #[serde(default)]
        cursor: usize,
        #[serde(default)]
        focused: bool,
    },
}

impl UiNode {
    pub fn new(key: impl Into<String>, kind: UiNodeKind) -> Self {
        Self {
            key: key.into(),
            kind,
            layout: UiNodeLayout::default(),
            children: Vec::new(),
        }
    }

    pub fn with_layout(mut self, layout: UiNodeLayout) -> Self {
        self.layout = layout;
        self
    }

    pub fn with_children(mut self, children: Vec<UiNode>) -> Self {
        self.children = children;
        self
    }
}

/// 校验一棵表面树：key 非空且同级唯一、节点总数/深度/文本字节在上限内。
pub fn validate_ui_tree(root: &UiNode) -> Result<(), String> {
    let mut count = 0usize;
    let mut text_bytes = 0usize;
    fn text_len(kind: &UiNodeKind) -> usize {
        match kind {
            UiNodeKind::Text { text, .. } => text.len(),
            UiNodeKind::RichText { spans } => spans.iter().map(|span| span.text.len()).sum(),
            UiNodeKind::Box { title, .. } => title.iter().map(|span| span.text.len()).sum(),
            UiNodeKind::Button { label, .. } => label.len(),
            UiNodeKind::Input { value, .. } => value.len(),
            UiNodeKind::Row { .. } | UiNodeKind::Col { .. } | UiNodeKind::Scroll { .. } => 0,
        }
    }
    fn walk(
        node: &UiNode,
        depth: usize,
        count: &mut usize,
        text_bytes: &mut usize,
    ) -> Result<(), String> {
        if depth > MAX_UI_DEPTH {
            return Err(format!("ui tree exceeds max depth {MAX_UI_DEPTH}"));
        }
        *count += 1;
        if *count > MAX_UI_NODES {
            return Err(format!("ui tree exceeds max nodes {MAX_UI_NODES}"));
        }
        if node.key.is_empty() || node.key.len() > MAX_UI_KEY_BYTES {
            return Err(format!(
                "ui node key must be 1..={MAX_UI_KEY_BYTES} bytes (got {})",
                node.key.len()
            ));
        }
        *text_bytes += text_len(&node.kind);
        if *text_bytes > MAX_UI_TEXT_BYTES {
            return Err(format!(
                "ui tree exceeds max text bytes {MAX_UI_TEXT_BYTES}"
            ));
        }
        let mut keys = HashSet::new();
        for child in &node.children {
            if !keys.insert(child.key.as_str()) {
                return Err(format!(
                    "duplicate sibling key '{}' under '{}'",
                    child.key, node.key
                ));
            }
            walk(child, depth + 1, count, text_bytes)?;
        }
        Ok(())
    }
    walk(root, 0, &mut count, &mut text_bytes)
}

/// Input event routed to a declarative surface (optionally a focused node key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UiInputEvent {
    pub surface_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub key: String,
    #[serde(default)]
    pub shift: bool,
    #[serde(default)]
    pub ctrl: bool,
    #[serde(default)]
    pub alt: bool,
}

/// Result of routing a key inside a declarative surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum UiKeyOutcome {
    Handled,
    Ignored,
    Close,
    FocusChanged { key: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum UiPatch {
    Clear,
    Insert {
        /// `None` = root node; `Some(key)` = child of that container key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<String>,
        index: usize,
        node: UiNode,
    },
    Remove {
        key: String,
    },
    Update {
        key: String,
        props: UiNodeKind,
        #[serde(default, skip_serializing_if = "UiNodeLayout::is_default")]
        layout: UiNodeLayout,
    },
    Move {
        parent: String,
        from: usize,
        to: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UiPatchBatch {
    pub surface_id: u64,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<UiPatch>,
}

impl UiPatchBatch {
    pub fn is_empty(&self) -> bool {
        self.patches.is_empty()
    }
}

/// Diff one keyed frame into an incremental patch batch.
/// An unchanged frame yields an empty patch list.
pub fn diff_frame(
    surface_id: u64,
    revision: u64,
    previous: Option<&UiNode>,
    next: Option<&UiNode>,
) -> UiPatchBatch {
    let patches = diff_ui(previous, next);
    UiPatchBatch {
        surface_id,
        revision,
        patches,
    }
}

/// Diff two keyed roots into patches. Keys must be unique among siblings.
pub fn diff_ui(old: Option<&UiNode>, new: Option<&UiNode>) -> Vec<UiPatch> {
    let mut patches = Vec::new();
    match (old, new) {
        (None, None) => {}
        (Some(_), None) => patches.push(UiPatch::Clear),
        (None, Some(root)) => patches.push(UiPatch::Insert {
            parent: None,
            index: 0,
            node: root.clone(),
        }),
        (Some(old_root), Some(new_root)) if old_root.key != new_root.key => {
            patches.push(UiPatch::Clear);
            patches.push(UiPatch::Insert {
                parent: None,
                index: 0,
                node: new_root.clone(),
            });
        }
        (Some(old_root), Some(new_root)) => diff_node(old_root, new_root, &mut patches),
    }
    patches
}

fn diff_node(old: &UiNode, new: &UiNode, patches: &mut Vec<UiPatch>) {
    if old.kind != new.kind || old.layout != new.layout {
        patches.push(UiPatch::Update {
            key: new.key.clone(),
            props: new.kind.clone(),
            layout: new.layout.clone(),
        });
    }
    let new_keys: HashSet<&str> = new.children.iter().map(|c| c.key.as_str()).collect();
    let mut order: Vec<String> = old
        .children
        .iter()
        .map(|c| c.key.clone())
        .filter(|key| new_keys.contains(key.as_str()))
        .collect();

    for old_child in &old.children {
        if !new_keys.contains(old_child.key.as_str()) {
            patches.push(UiPatch::Remove {
                key: old_child.key.clone(),
            });
        }
    }

    for (index, new_child) in new.children.iter().enumerate() {
        if let Some(old_child) = old.children.iter().find(|c| c.key == new_child.key) {
            diff_node(old_child, new_child, patches);
            let current = order
                .iter()
                .position(|key| key == &new_child.key)
                .expect("new key present in old order");
            if current != index {
                patches.push(UiPatch::Move {
                    parent: new.key.clone(),
                    from: current,
                    to: index,
                });
                let key = order.remove(current);
                order.insert(index, key);
            }
        } else {
            patches.push(UiPatch::Insert {
                parent: Some(new.key.clone()),
                index,
                node: new_child.clone(),
            });
            order.insert(index, new_child.key.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(key: &str, value: &str) -> UiNode {
        UiNode::new(
            key,
            UiNodeKind::Text {
                text: value.into(),
                style: None,
            },
        )
    }

    fn col(children: Vec<UiNode>) -> UiNode {
        UiNode::new("root", UiNodeKind::Col { gap: 0 }).with_children(children)
    }

    #[test]
    fn first_frame_inserts_root_and_unchanged_frame_is_empty() {
        let root = col(vec![text("a", "hello"), text("b", "world")]);
        let batch = diff_frame(7, 1, None, Some(&root));
        assert_eq!(batch.surface_id, 7);
        assert_eq!(batch.revision, 1);
        assert!(matches!(
            batch.patches.as_slice(),
            [UiPatch::Insert { parent: None, index: 0, node }] if node == &root
        ));
        let batch = diff_frame(7, 2, Some(&root), Some(&root));
        assert!(batch.is_empty(), "unchanged frame must emit no patches");
    }

    #[test]
    fn diff_updates_changed_text_by_key_without_touching_siblings() {
        let old = col(vec![text("a", "one"), text("b", "two")]);
        let new = col(vec![text("a", "one"), text("b", "TWO")]);
        let patches = diff_ui(Some(&old), Some(&new));
        assert_eq!(
            patches,
            vec![UiPatch::Update {
                key: "b".into(),
                props: UiNodeKind::Text {
                    text: "TWO".into(),
                    style: None
                },
                layout: UiNodeLayout::default()
            }]
        );
    }

    #[test]
    fn diff_insert_remove_and_move_use_keyed_identity() {
        let old = col(vec![text("a", "1"), text("b", "2"), text("c", "3")]);
        let new = col(vec![text("c", "3"), text("a", "1"), text("d", "4")]);
        let patches = diff_ui(Some(&old), Some(&new));
        assert!(patches
            .iter()
            .any(|p| matches!(p, UiPatch::Remove { key } if key == "b")));
        assert!(patches.iter().any(|p| matches!(
            p,
            UiPatch::Insert { parent: Some(parent), index: 2, node } if parent == "root" && node.key == "d"
        )));
        assert!(patches.iter().any(|p| matches!(
            p,
            UiPatch::Move { parent, .. } if parent == "root"
        )));
        // Sibling "a" is unchanged, so no Update for it.
        assert!(!patches.iter().any(|p| matches!(
            p,
            UiPatch::Update { key, .. } if key == "a" || key == "c"
        )));
    }

    #[test]
    fn nested_child_patch_targets_nested_parent() {
        let old = col(vec![UiNode::new("row", UiNodeKind::Row { gap: 0 })
            .with_children(vec![text("x", "1"), text("y", "2")])]);
        let new = col(vec![UiNode::new("row", UiNodeKind::Row { gap: 0 })
            .with_children(vec![text("x", "1"), text("y", "changed")])]);
        let patches = diff_ui(Some(&old), Some(&new));
        assert_eq!(
            patches,
            vec![UiPatch::Update {
                key: "y".into(),
                props: UiNodeKind::Text {
                    text: "changed".into(),
                    style: None
                },
                layout: UiNodeLayout::default()
            }]
        );
    }

    #[test]
    fn root_key_change_clears_then_inserts() {
        let old = text("old", "a");
        let new = text("new", "b");
        let patches = diff_ui(Some(&old), Some(&new));
        assert!(matches!(
            patches.as_slice(),
            [UiPatch::Clear, UiPatch::Insert { parent: None, .. }]
        ));
    }

    #[test]
    fn keyed_tree_and_patches_roundtrip_json() {
        let root = UiNode::new("root", UiNodeKind::Col { gap: 1 }).with_children(vec![
            text("title", "hi"),
            UiNode::new(
                "btn",
                UiNodeKind::Button {
                    label: "Run".into(),
                    disabled: false,
                },
            ),
            UiNode::new(
                "input",
                UiNodeKind::Input {
                    value: "abc".into(),
                    cursor: 3,
                    focused: true,
                },
            ),
            UiNode::new(
                "scroll",
                UiNodeKind::Scroll {
                    height: 3,
                    offset: 1,
                },
            ),
        ]);
        let json = serde_json::to_string(&root).unwrap();
        assert!(json.contains("\"key\":\"btn\""));
        assert!(json.contains("\"type\":\"button\""));
        let decoded: UiNode = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, root);

        let patch = UiPatch::Insert {
            parent: Some("root".into()),
            index: 1,
            node: text("new", "x"),
        };
        let decoded: UiPatch =
            serde_json::from_str(&serde_json::to_string(&patch).unwrap()).unwrap();
        assert_eq!(decoded, patch);
    }

    #[test]
    fn box_and_richtext_roundtrip_json() {
        let node = UiNode::new(
            "box",
            UiNodeKind::Box {
                border: Some("round".into()),
                title: vec![UiTextSpan {
                    text: " picker · files ".into(),
                    style: Some("ui.text".into()),
                }],
                style: Some("ui.virtual".into()),
                width: Some(40),
                height: Some(10),
            },
        )
        .with_children(vec![UiNode::new(
            "line",
            UiNodeKind::RichText {
                spans: vec![
                    UiTextSpan {
                        text: "> ".into(),
                        style: Some("ui.virtual".into()),
                    },
                    UiTextSpan {
                        text: "q".into(),
                        style: Some("ui.text".into()),
                    },
                    UiTextSpan {
                        text: "▏".into(),
                        style: Some("ui.selection".into()),
                    },
                ],
            },
        )]);
        let json = serde_json::to_string(&node).unwrap();
        assert!(json.contains("\"type\":\"box\""), "{json}");
        assert!(json.contains("\"border\":\"round\""), "{json}");
        assert!(json.contains("\"type\":\"rich_text\""), "{json}");
        let decoded: UiNode = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, node);
    }

    #[test]
    fn layout_props_roundtrip_and_diff_updates_layout() {
        let old = UiNode::new(
            "a",
            UiNodeKind::Text {
                text: "hi".into(),
                style: None,
            },
        );
        let new = UiNode::new(
            "a",
            UiNodeKind::Text {
                text: "hi".into(),
                style: None,
            },
        )
        .with_layout(UiNodeLayout {
            width: Some(20),
            flex: Some(2),
            wrap: true,
            multiline: false,
        });
        let patches = diff_ui(Some(&old), Some(&new));
        assert_eq!(
            patches,
            vec![UiPatch::Update {
                key: "a".into(),
                props: UiNodeKind::Text {
                    text: "hi".into(),
                    style: None,
                },
                layout: new.layout.clone(),
            }]
        );
        let json = serde_json::to_string(&new).unwrap();
        assert!(json.contains("\"layout\""), "{json}");
        let decoded: UiNode = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, new);
    }

    #[test]
    fn validate_ui_tree_rejects_duplicate_keys_and_limits() {
        let duplicate = col(vec![text("a", "1"), text("a", "2")]);
        assert!(validate_ui_tree(&duplicate)
            .unwrap_err()
            .contains("duplicate sibling key"));

        let empty_key = UiNode::new(
            "",
            UiNodeKind::Text {
                text: "x".into(),
                style: None,
            },
        );
        assert!(validate_ui_tree(&empty_key).unwrap_err().contains("key"));

        let mut deep = text("leaf", "x");
        for index in 0..=MAX_UI_DEPTH {
            deep = UiNode::new(format!("n{index}"), UiNodeKind::Col { gap: 0 })
                .with_children(vec![deep]);
        }
        assert!(validate_ui_tree(&deep).unwrap_err().contains("depth"));

        let wide = col((0..=MAX_UI_NODES)
            .map(|i| text(&format!("k{i}"), "x"))
            .collect());
        assert!(validate_ui_tree(&wide).unwrap_err().contains("nodes"));

        let huge = text("big", &"x".repeat(MAX_UI_TEXT_BYTES + 1));
        assert!(validate_ui_tree(&huge).unwrap_err().contains("text bytes"));
        assert!(validate_ui_tree(&text("ok", "hello")).is_ok());
    }

    #[test]
    #[test]
    fn input_event_and_outcome_roundtrip_json() {
        let event = UiInputEvent {
            surface_id: 4,
            target: Some("input".into()),
            key: "Tab".into(),
            shift: true,
            ctrl: false,
            alt: false,
        };
        let text = serde_json::to_string(&event).unwrap();
        assert!(text.contains("\"key\":\"Tab\""));
        let decoded: UiInputEvent = serde_json::from_str(&text).unwrap();
        assert_eq!(decoded, event);

        for outcome in [
            UiKeyOutcome::Handled,
            UiKeyOutcome::Ignored,
            UiKeyOutcome::Close,
            UiKeyOutcome::FocusChanged {
                key: Some("btn".into()),
            },
        ] {
            let text = serde_json::to_string(&outcome).unwrap();
            let decoded: UiKeyOutcome = serde_json::from_str(&text).unwrap();
            assert_eq!(decoded, outcome);
        }
    }
}

/// server-manager 工具行快照（宿主 → 插件契约类型；`arsenal` 等前端消费）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HelixServersSnapshot {
    pub name: String,
    /// "lsp" | "dap" | "linter" | "formatter"
    pub kind: String,
    pub languages: Vec<String>,
    pub availability: ServerAvailability,
    pub installed: bool,
    pub local: bool,
    pub version: Option<String>,
    pub description: String,
    pub homepage: Option<String>,
    pub installable: bool,
    pub upgradable: bool,
    pub needs_version: bool,
    pub bin: Option<String>,
    pub source: Option<String>,
    pub requires: Vec<String>,
    pub missing_requires: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ServerAvailability {
    Managed,
    Local,
    Missing,
    Blocked { reason: String },
}

#[cfg(test)]
mod servers_snapshot_tests {
    use super::*;

    #[test]
    fn snapshot_roundtrips_with_availability_state() {
        let row = HelixServersSnapshot {
            name: "rust-analyzer".into(),
            kind: "lsp".into(),
            languages: vec!["rust".into()],
            availability: ServerAvailability::Blocked {
                reason: "unverified".into(),
            },
            installed: false,
            local: false,
            version: None,
            description: "Rust language server".into(),
            homepage: Some("https://example.invalid".into()),
            installable: true,
            upgradable: false,
            needs_version: true,
            bin: None,
            source: Some("https://example/{version}/ra.gz".into()),
            requires: vec![],
            missing_requires: vec![],
        };
        let json = serde_json::to_string(&row).unwrap();
        assert!(json.contains("\"state\":\"blocked\""), "{json}");
        let back: HelixServersSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, row);
    }
}

/// 后台 server-manager 任务事件（宿主 → 插件；与 `helix.js` 行协议同形）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HelixServerTaskEvent {
    pub task_id: u64,
    pub seq: u32,
    pub name: String,
    /// "phase" | "progress" | "done" | "error"
    pub kind: String,
    pub msg: Option<String>,
    pub bytes: Option<u64>,
    pub total: Option<u64>,
}
