//! 核心调试视图的只读 scratch buffer 与行节点映射。
//!
//! 设计：调试状态全部在 `Editor`；这里只负责把状态渲染成普通文本 buffer。
//! 变量/监视 buffer 的每一行可以映射到一个 `VarNode`，命令按当前行解析节点；
//! 不再有 dapui 自绘面板或专属按键模式。

use helix_core::{Selection, Transaction};
use helix_view::{editor::Action, DocumentId, Editor};
use std::collections::HashSet;

pub const OUTPUT_KEY: &str = "output";
pub const VARIABLES_KEY: &str = "variables";
pub const DISASSEMBLY_KEY: &str = "disassembly";
pub const MEMORY_KEY: &str = "memory";
pub const EXCEPTIONS_KEY: &str = "exceptions";

pub const OUTPUT_TITLE: &str = "*debug-output*";
pub const VARIABLES_TITLE: &str = "*debug-variables*";
pub const DISASSEMBLY_TITLE: &str = "*debug-disassembly*";
pub const MEMORY_TITLE: &str = "*debug-memory*";
pub const EXCEPTIONS_TITLE: &str = "*debug-exceptions*";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VarKind {
    Scope,
    Variable,
    Watch,
}

#[derive(Debug, Clone)]
pub struct VarNode {
    pub name: String,
    pub value: String,
    pub ty: String,
    pub variables_reference: usize,
    /// `setVariable` 需要的父 variablesReference 与变量名。
    pub parent_ref: Option<usize>,
    pub parent_name: Option<String>,
    /// 展开状态键（scope/变量路径）。
    pub path: String,
    pub depth: usize,
    pub kind: VarKind,
    pub has_children: bool,
    pub expanded: bool,
}

#[derive(Debug, Default)]
pub struct DebugVariablesUi {
    pub nodes: Vec<VarNode>,
    /// buffer 行 -> nodes 下标（标题/空行/分区行为 None）。
    pub line_nodes: Vec<Option<usize>>,
    /// 用户展开的节点路径。
    pub expanded: HashSet<String>,
    pub frame_id: Option<usize>,
}

pub fn variables_ui(editor: &Editor) -> DebugVariablesUi {
    editor.with_extension::<DebugVariablesUi, _>(|ui| DebugVariablesUi {
        nodes: ui.nodes.clone(),
        line_nodes: ui.line_nodes.clone(),
        expanded: ui.expanded.clone(),
        frame_id: ui.frame_id,
    })
}

pub fn set_variables_ui(editor: &Editor, ui: DebugVariablesUi) {
    editor.with_extension::<DebugVariablesUi, _>(|slot| *slot = ui);
}

fn view_for_doc(editor: &mut Editor, doc_id: DocumentId) -> Option<helix_view::ViewId> {
    editor
        .tree
        .views()
        .find(|(view, _)| view.doc == doc_id)
        .map(|(view, _)| view.id)
}

fn replace_buffer_text(editor: &mut Editor, doc_id: DocumentId, text: &str, reset_cursor: bool) {
    let Some(view_id) = view_for_doc(editor, doc_id) else {
        return;
    };
    let Some(doc) = editor.documents.get_mut(&doc_id) else {
        return;
    };
    doc.ensure_view_init(view_id);
    let was_readonly = doc.readonly_forced;
    doc.readonly_forced = false;
    let len = doc.text().len_chars();
    let tx = Transaction::change(doc.text(), std::iter::once((0, len, Some(text.into()))));
    doc.apply(&tx, view_id);
    doc.mark_saved_now();
    doc.readonly_forced = true;
    if reset_cursor || !was_readonly {
        let end = doc.text().len_chars().saturating_sub(1);
        doc.set_selection(view_id, Selection::point(end));
    } else {
        let len = doc.text().len_chars().saturating_sub(1);
        let cur = doc
            .selection(view_id)
            .primary()
            .cursor(doc.text().slice(..))
            .min(len);
        doc.set_selection(view_id, Selection::point(cur));
    }
    doc.readonly_forced = true;
}

/// 打开或刷新一个核心调试只读 buffer。`focus=false` 只在它已打开时刷新。
pub fn open_debug_view(
    editor: &mut Editor,
    key: &str,
    title: &str,
    text: &str,
    focus: bool,
) -> Option<DocumentId> {
    let existing = editor
        .debug_views
        .get(key)
        .copied()
        .filter(|id| editor.documents.contains_key(id));
    let doc_id = match existing {
        Some(id) => {
            if focus {
                editor.switch(id, Action::Replace);
            }
            id
        }
        None => {
            if !focus {
                return None;
            }
            editor.new_file(Action::Replace);
            let (_, doc) = helix_view::current!(editor);
            doc.set_scratch_name(title);
            let id = doc.id();
            editor.debug_views.insert(key.to_string(), id);
            if key == VARIABLES_KEY {
                editor.debug_variables_doc = Some(id);
            }
            id
        }
    };
    let new_but_same = existing.is_none();
    replace_buffer_text(editor, doc_id, text, new_but_same);
    Some(doc_id)
}

/// 当前焦点行的 0 基行号。
pub fn current_line(editor: &Editor) -> usize {
    let view = editor.tree.get(editor.tree.focus);
    let doc = &editor.documents[&view.doc];
    let pos = doc
        .selection(view.id)
        .primary()
        .cursor(doc.text().slice(..));
    doc.text().char_to_line(pos)
}

/// 当前缓冲区里的变量节点（光标所在行）。
pub fn node_at_cursor(editor: &Editor) -> Option<VarNode> {
    let line = current_line(editor);
    let ui = variables_ui(editor);
    let idx = *ui.line_nodes.get(line)?.as_ref()?;
    ui.nodes.get(idx).cloned()
}

pub fn output_text(editor: &Editor) -> String {
    let mut out = String::new();
    for entry in &editor.debug_output {
        let tag = if entry.session > 0 {
            format!("#{} {}", entry.session, entry.category)
        } else {
            entry.category.clone()
        };
        if entry.text.is_empty() {
            continue;
        }
        let body = entry.text.trim_end_matches('\n');
        for line in body.split('\n') {
            out.push_str(&format!("[{tag}] {line}\n"));
        }
    }
    out
}

pub fn refresh_output(editor: &mut Editor, focus: bool) -> Option<DocumentId> {
    let text = output_text(editor);
    let text = if text.is_empty() {
        "(no debug output)\n".to_string()
    } else {
        text
    };
    open_debug_view(editor, OUTPUT_KEY, OUTPUT_TITLE, &text, focus)
}

pub fn render_variables_title() -> &'static str {
    VARIABLES_TITLE
}
