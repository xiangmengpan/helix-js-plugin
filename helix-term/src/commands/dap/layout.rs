//! `:debug-layout` 预设与固定 `inspect` / `terminal` 槽位管理。
//!
//! 状态只驻留内存（`Editor` 扩展 `DebugPanelSlots`），不写项目或用户配置文件。
//! 所有布局改动都只操作调试自己的固定叶子；用户手动创建的分屏永不删除。

use crate::compositor::Compositor;
use crate::debug_ui;
use crate::ui::layout::SplitDir;
use crate::ui::placeholder::DebugTerminalSlot;
use crate::ui::{self, overlay::overlaid, BufferLeaf, Picker};
use helix_view::editor::DapIntent;
use helix_view::view::View;
use helix_view::{DocumentId, Editor, ViewId};

pub use helix_view::editor::DebugLayoutPreset;

const DAP_TERMINAL_KEY: &str = "dap";

/// 固定调试槽位与会话级自动应用状态（仅内存）。
#[derive(Debug, Clone)]
pub struct DebugPanelSlots {
    /// 固定 `inspect` 叶子上当前 view。
    pub inspect: Option<ViewId>,
    /// 固定 DAP `terminal` 槽位当前终端 view（占位叶子时为 `None`）。
    pub terminal: Option<ViewId>,
    /// 最近一次使用的预设（默认 `full`）。
    pub last_preset: DebugLayoutPreset,
    /// 当前调试会话是否已经自动应用过一次布局。
    pub auto_applied: bool,
    /// 当前调试会话是否执行过 `:debug-layout none`（抑制后续自动弹出）。
    pub suppressed: bool,
    /// 上述会话状态归属的对外会话 id。
    pub session: Option<u64>,
}

impl Default for DebugPanelSlots {
    fn default() -> Self {
        Self {
            inspect: None,
            terminal: None,
            last_preset: DebugLayoutPreset::Full,
            auto_applied: false,
            suppressed: false,
            session: None,
        }
    }
}

/// 读取当前调试面板槽位状态副本（测试 / 诊断用）。
pub fn debug_panel_slots(editor: &Editor) -> DebugPanelSlots {
    editor.with_extension::<DebugPanelSlots, _>(|slots| slots.clone())
}

fn active_debug_session(editor: &Editor) -> Option<u64> {
    editor
        .debug_adapters
        .active_id()
        .and_then(|id| editor.debug_adapters.public_id(id))
}

/// 按预设生成 inspect 槽位要显示的只读 buffer。
fn inspect_buffer_for(
    editor: &mut Editor,
    preset: DebugLayoutPreset,
) -> Option<(&'static str, &'static str, String, bool)> {
    // 返回 (key, title, text, overwrite_existing)
    match preset {
        DebugLayoutPreset::Full | DebugLayoutPreset::Variables => {
            let mut ui = debug_ui::variables_ui(editor);
            let overwrite = !ui.nodes.is_empty();
            let text = if overwrite {
                let text = super::views::render_variables_ui(&mut ui);
                debug_ui::set_variables_ui(editor, ui);
                text
            } else {
                "Debug Variables (read-only)\n\n(no variables)\n".to_string()
            };
            Some((
                debug_ui::VARIABLES_KEY,
                debug_ui::VARIABLES_TITLE,
                text,
                overwrite,
            ))
        }
        DebugLayoutPreset::Output => Some((
            debug_ui::OUTPUT_KEY,
            debug_ui::OUTPUT_TITLE,
            debug_ui::output_buffer_text(editor),
            true,
        )),
        DebugLayoutPreset::Assembly => Some((
            debug_ui::DISASSEMBLY_KEY,
            debug_ui::DISASSEMBLY_TITLE,
            "Disassembly\n\n(no disassembly data)\n".to_string(),
            false,
        )),
        DebugLayoutPreset::Memory => Some((
            debug_ui::MEMORY_KEY,
            debug_ui::MEMORY_TITLE,
            "Memory\n\n(no memory data)\n".to_string(),
            false,
        )),
        DebugLayoutPreset::Exceptions => Some((
            debug_ui::EXCEPTIONS_KEY,
            debug_ui::EXCEPTIONS_TITLE,
            "Exceptions\n\n(no exception info)\n".to_string(),
            false,
        )),
        DebugLayoutPreset::None => None,
    }
}

fn inspect_leaf_for_view(compositor: &mut Compositor, view_id: ViewId) -> Option<u64> {
    compositor
        .layout_tree()
        .find_buffer_leaf_by_view_id(view_id)
}

fn current_inspect_slot(editor: &mut Editor, compositor: &mut Compositor) -> Option<(u64, ViewId)> {
    let slots = debug_panel_slots(editor);
    let view_id = slots.inspect?;
    if !editor.views.contains(view_id) {
        editor.with_extension::<DebugPanelSlots, _>(|s| s.inspect = None);
        return None;
    }
    if let Some(leaf) = inspect_leaf_for_view(compositor, view_id) {
        return Some((leaf, view_id));
    }
    // 用户手动关掉了 inspect 叶子：清掉悬空 view/slot，下次按预设重建。
    // 布局叶已不存在（无 pane 承载该 view），此处强制清理调试 view 及其孤儿文档。
    let _ = editor.remove_view_and_reclaim(view_id, true);
    editor.with_extension::<DebugPanelSlots, _>(|s| s.inspect = None);
    None
}

fn create_inspect_leaf(
    editor: &mut Editor,
    compositor: &mut Compositor,
    mut js: Option<&mut helix_js::host::JsHost>,
    doc_id: DocumentId,
    focus: bool,
) -> Option<(u64, ViewId)> {
    let prev_active = compositor.layout_tree().active();
    let gutters = editor.config().gutters.clone();
    let view_id = editor.views.register_flat(View::new(doc_id, gutters));
    if let Some(doc) = editor.documents.get_mut(&doc_id) {
        doc.ensure_view_init(view_id);
        doc.mark_as_focused();
    }
    // 固定 inspect 贴在整窗右侧（不嵌进某个用户分屏里），宽度稳定且不随用户
    // `:vsplit` 数量变化而变得不可读。
    let leaf = compositor.split_at_group(
        None,
        SplitDir::H,
        false,
        40,
        Box::new(BufferLeaf::new(view_id)),
        js.as_deref_mut(),
    );
    let Some(leaf) = leaf else {
        let _ = editor.remove_view_and_reclaim(view_id, false);
        return None;
    };
    if !focus {
        let tree = compositor.layout_tree();
        if tree.component(prev_active).is_some() {
            tree.focus(prev_active);
        }
    }
    compositor.sync_editor_focus(editor);
    compositor.sync_layout_cache(js);
    Some((leaf, view_id))
}

/// 在固定 `inspect` 叶子内打开/替换只读调试 buffer（不新增叶子）。
pub fn open_in_inspect_slot(
    editor: &mut Editor,
    compositor: &mut Compositor,
    mut js: Option<&mut helix_js::host::JsHost>,
    key: &str,
    title: &str,
    text: &str,
    focus: bool,
) -> Option<DocumentId> {
    let existing_doc = editor
        .debug_views
        .get(key)
        .copied()
        .filter(|id| editor.documents.contains_key(id));
    let doc_id = debug_ui::ensure_debug_document(editor, key, title);
    let (leaf, view_id) = match current_inspect_slot(editor, compositor) {
        Some((leaf, view_id)) => {
            editor.set_view_document(view_id, doc_id);
            if let Some(doc) = editor.documents.get_mut(&doc_id) {
                doc.ensure_view_init(view_id);
                doc.mark_as_focused();
            }
            (leaf, view_id)
        }
        None => create_inspect_leaf(editor, compositor, js.as_deref_mut(), doc_id, focus)?,
    };
    debug_ui::apply_debug_view_text(editor, doc_id, view_id, text, existing_doc.is_none());
    editor.with_extension::<DebugPanelSlots, _>(|slots| {
        slots.inspect = Some(view_id);
    });
    if focus {
        compositor.layout_tree().focus(leaf);
    }
    compositor.sync_editor_focus(editor);
    compositor.sync_layout_cache(js);
    Some(doc_id)
}

fn show_preset_in_inspect(
    editor: &mut Editor,
    compositor: &mut Compositor,
    mut js: Option<&mut helix_js::host::JsHost>,
    preset: DebugLayoutPreset,
) {
    let Some((key, title, text, overwrite)) = inspect_buffer_for(editor, preset) else {
        return;
    };
    let existing_doc = editor
        .debug_views
        .get(key)
        .copied()
        .filter(|id| editor.documents.contains_key(id));
    let doc_id = debug_ui::ensure_debug_document(editor, key, title);
    let prev_active = compositor.layout_tree().active();
    let (_leaf, view_id) = match current_inspect_slot(editor, compositor) {
        Some((leaf, view_id)) => {
            editor.set_view_document(view_id, doc_id);
            if let Some(doc) = editor.documents.get_mut(&doc_id) {
                doc.ensure_view_init(view_id);
                doc.mark_as_focused();
            }
            (leaf, view_id)
        }
        None => match create_inspect_leaf(editor, compositor, js.as_deref_mut(), doc_id, false) {
            Some(v) => v,
            None => return,
        },
    };
    if overwrite || existing_doc.is_none() {
        let reset_cursor = existing_doc.is_none();
        debug_ui::apply_debug_view_text(editor, doc_id, view_id, &text, reset_cursor);
    }
    editor.with_extension::<DebugPanelSlots, _>(|slots| {
        slots.inspect = Some(view_id);
    });
    let tree = compositor.layout_tree();
    if tree.component(prev_active).is_some() {
        tree.focus(prev_active);
    }
    compositor.sync_editor_focus(editor);
    compositor.sync_layout_cache(js);
}

fn close_inspect_slot(
    editor: &mut Editor,
    compositor: &mut Compositor,
    mut js: Option<&mut helix_js::host::JsHost>,
) {
    let slots = debug_panel_slots(editor);
    if let Some(view_id) = slots.inspect {
        if let Some(leaf) = inspect_leaf_for_view(compositor, view_id) {
            // view 必须注销，否则主 EditorView 会把未认领 view 再画一遍；
            // 统一回收 helper 会销毁仅由该固定 view 列表引用的调试孤儿文档。
            if editor.views.contains(view_id) {
                if let Err(orphans) = editor.remove_view_and_reclaim(view_id, false) {
                    let names: Vec<String> = orphans
                        .modified
                        .iter()
                        .map(|(_, name)| name.clone())
                        .collect();
                    editor.set_error(format!(
                        "unsaved buffer(s) would be lost closing inspect view: {}",
                        names.join(", ")
                    ));
                    return;
                }
            }
            compositor.remove_leaf(leaf, js.as_deref_mut());
        } else if editor.views.contains(view_id) {
            if let Err(orphans) = editor.remove_view_and_reclaim(view_id, false) {
                let names: Vec<String> = orphans
                    .modified
                    .iter()
                    .map(|(_, name)| name.clone())
                    .collect();
                editor.set_error(format!(
                    "unsaved buffer(s) would be lost closing inspect view: {}",
                    names.join(", ")
                ));
                return;
            }
        }
    }
    editor.with_extension::<DebugPanelSlots, _>(|slots| slots.inspect = None);
    compositor.sync_editor_focus(editor);
    compositor.sync_layout_cache(js);
}

fn ensure_terminal_slot(
    editor: &mut Editor,
    compositor: &mut Compositor,
    mut js: Option<&mut helix_js::host::JsHost>,
) {
    if compositor
        .layout_tree()
        .find_terminal_leaf_by_reuse_key(DAP_TERMINAL_KEY)
        .is_some()
    {
        return;
    }
    let prev_active = compositor.layout_tree().active();
    let created = compositor.split_at_group(
        None,
        SplitDir::V,
        false,
        12,
        Box::new(DebugTerminalSlot::dap()),
        js.as_deref_mut(),
    );
    if created.is_some() {
        let tree = compositor.layout_tree();
        if tree.component(prev_active).is_some() {
            tree.focus(prev_active);
        }
        compositor.sync_editor_focus(editor);
        compositor.sync_layout_cache(js);
    }
    sync_terminal_slot(editor, compositor);
}

fn close_debug_terminal(
    editor: &mut Editor,
    compositor: &mut Compositor,
    mut js: Option<&mut helix_js::host::JsHost>,
) {
    if let Some(leaf) = compositor
        .layout_tree()
        .find_terminal_leaf_by_reuse_key(DAP_TERMINAL_KEY)
    {
        // 只关闭带 DAP reuse_key 的 terminal 叶子（或占位叶子）；用户自己的终端 key=None 不动。
        // detach 后 reuse_key 已清除，因此 detached 终端会被保留。
        compositor.remove_leaf(leaf, js.as_deref_mut());
    }
    editor.with_extension::<DebugPanelSlots, _>(|slots| slots.terminal = None);
    compositor.sync_editor_focus(editor);
    compositor.sync_layout_cache(js);
}

/// 刷新 `DebugPanelSlots.terminal` 记录（终端可能被 runInTerminal 替换到新 view_id）。
pub fn sync_terminal_slot(editor: &Editor, compositor: &mut Compositor) {
    let view_id = compositor
        .layout_tree()
        .find_terminal_leaf_by_reuse_key(DAP_TERMINAL_KEY)
        .and_then(|leaf| {
            compositor
                .layout_tree()
                .component(leaf)
                .and_then(|c| c.as_any().downcast_ref::<ui::PluginTerminal>())
                .map(|t| ViewId::from_u64(t.view_id()))
        });
    editor.with_extension::<DebugPanelSlots, _>(|slots| slots.terminal = view_id);
}

fn refresh_variables_after_layout(editor: &mut Editor) {
    let Some(client) = editor.debug_adapters.get_active_client() else {
        return;
    };
    let Some(frame_id) = client.current_stack_frame().map(|f| f.id) else {
        return;
    };
    if editor
        .debug_variables_doc
        .is_some_and(|id| editor.documents.contains_key(&id))
    {
        editor.dap_intents.push(DapIntent::Variables {
            frame_id,
            focus: false,
        });
    }
}

/// 按预设打开/复用/关闭固定槽位。
pub fn apply_debug_layout(
    editor: &mut Editor,
    compositor: &mut Compositor,
    mut js: Option<&mut helix_js::host::JsHost>,
    preset: DebugLayoutPreset,
) {
    let prev_active = compositor.layout_tree().active();
    let session = active_debug_session(editor);
    editor.with_extension::<DebugPanelSlots, _>(|slots| {
        slots.last_preset = preset;
        if preset == DebugLayoutPreset::None {
            slots.suppressed = true;
            if let Some(id) = session {
                slots.session = Some(id);
            }
        }
    });
    match preset {
        DebugLayoutPreset::None => {
            close_inspect_slot(editor, compositor, js.as_deref_mut());
            close_debug_terminal(editor, compositor, js.as_deref_mut());
        }
        DebugLayoutPreset::Full => {
            show_preset_in_inspect(editor, compositor, js.as_deref_mut(), preset);
            ensure_terminal_slot(editor, compositor, js.as_deref_mut());
        }
        _ => {
            show_preset_in_inspect(editor, compositor, js.as_deref_mut(), preset);
        }
    }
    // 预设切换 / 自动应用不抢焦点：恢复操作前的活动叶子（若它还在）。
    let tree = compositor.layout_tree();
    if tree.component(prev_active).is_some() {
        tree.focus(prev_active);
    }
    compositor.sync_editor_focus(editor);
    compositor.sync_layout_cache(js);
    sync_terminal_slot(editor, compositor);
    if matches!(
        preset,
        DebugLayoutPreset::Full | DebugLayoutPreset::Variables
    ) {
        refresh_variables_after_layout(editor);
    }
}

/// 消费延迟的 `DapIntent::ApplyLayout`：每个调试会话首次 start/stop 自动应用一次最近预设。
pub fn handle_apply_layout_intent(
    editor: &mut Editor,
    compositor: &mut Compositor,
    js: Option<&mut helix_js::host::JsHost>,
    preset: Option<DebugLayoutPreset>,
    session: u64,
) {
    let (apply, chosen) = editor.with_extension::<DebugPanelSlots, _>(|slots| {
        if slots.session != Some(session) {
            slots.session = Some(session);
            slots.auto_applied = false;
            slots.suppressed = false;
        }
        if slots.suppressed || slots.auto_applied {
            return (false, DebugLayoutPreset::Full);
        }
        let chosen = preset.unwrap_or(slots.last_preset);
        slots.auto_applied = true;
        (true, chosen)
    });
    if apply {
        apply_debug_layout(editor, compositor, js, chosen);
    }
}

/// detach：保留已运行的 terminal 叶子并清除 DAP reuse_key；占位叶子（无进程）直接移除。
pub fn on_detach_debug_session(
    editor: &mut Editor,
    compositor: &mut Compositor,
    mut js: Option<&mut helix_js::host::JsHost>,
) {
    if let Some(leaf) = compositor
        .layout_tree()
        .find_terminal_leaf_by_reuse_key(DAP_TERMINAL_KEY)
    {
        let placeholder = compositor
            .layout_tree()
            .component(leaf)
            .is_some_and(|c| c.as_any().is::<DebugTerminalSlot>());
        if placeholder {
            compositor.remove_leaf(leaf, js.as_deref_mut());
        } else {
            compositor.clear_terminal_reuse_key(DAP_TERMINAL_KEY);
        }
    }
    editor.with_extension::<DebugPanelSlots, _>(|slots| {
        slots.terminal = None;
    });
    compositor.sync_layout_cache(js);
}

/// `:debug-layout` 无参数预设 Picker。
pub fn open_debug_layout_picker(
    _editor: &mut Editor,
    compositor: &mut Compositor,
    _js: Option<&mut helix_js::host::JsHost>,
) {
    let columns = [
        ui::PickerColumn::new("preset", |preset: &DebugLayoutPreset, _: &()| {
            preset.as_str().into()
        }),
        ui::PickerColumn::new("description", |preset: &DebugLayoutPreset, _: &()| {
            preset.description().into()
        }),
    ];
    let picker = Picker::new(
        columns,
        0,
        DebugLayoutPreset::ALL.iter().copied(),
        (),
        move |_cx, preset, _action| {
            let preset = *preset;
            crate::job::dispatch_blocking(move |editor, compositor, js| {
                apply_debug_layout(editor, compositor, js, preset);
                editor.set_status(format!("debug layout: {}", preset.as_str()));
            });
        },
    )
    .with_title("debug layout");
    compositor.push(Box::new(overlaid(picker)));
}

/// `:debug-layout [preset]` typed command 入口。
pub fn debug_layout_command(
    _cx: &mut crate::compositor::Context,
    args: helix_core::command_line::Args,
    event: crate::ui::PromptEvent,
) -> anyhow::Result<()> {
    if event != crate::ui::PromptEvent::Validate {
        return Ok(());
    }
    let raw = args.join(" ");
    if raw.trim().is_empty() {
        crate::job::dispatch_blocking(|editor, compositor, js| {
            open_debug_layout_picker(editor, compositor, js);
        });
        return Ok(());
    }
    let Some(preset) = DebugLayoutPreset::parse(&raw) else {
        anyhow::bail!(
            "debug-layout: unknown preset '{}' (expected full|variables|output|assembly|memory|exceptions|none|default)",
            raw.trim()
        );
    };
    crate::job::dispatch_blocking(move |editor, compositor, js| {
        apply_debug_layout(editor, compositor, js, preset);
        editor.set_status(format!("debug layout: {}", preset.as_str()));
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_layout_preset_parse_and_aliases() {
        assert_eq!(
            DebugLayoutPreset::parse("full"),
            Some(DebugLayoutPreset::Full)
        );
        assert_eq!(
            DebugLayoutPreset::parse(" Variables "),
            Some(DebugLayoutPreset::Variables)
        );
        assert_eq!(
            DebugLayoutPreset::parse("output"),
            Some(DebugLayoutPreset::Output)
        );
        assert_eq!(
            DebugLayoutPreset::parse("assembly"),
            Some(DebugLayoutPreset::Assembly)
        );
        assert_eq!(
            DebugLayoutPreset::parse("memory"),
            Some(DebugLayoutPreset::Memory)
        );
        assert_eq!(
            DebugLayoutPreset::parse("exceptions"),
            Some(DebugLayoutPreset::Exceptions)
        );
        assert_eq!(
            DebugLayoutPreset::parse("none"),
            Some(DebugLayoutPreset::None)
        );
        assert_eq!(
            DebugLayoutPreset::parse("default"),
            Some(DebugLayoutPreset::None)
        );
        assert_eq!(DebugLayoutPreset::parse("bogus"), None);
        assert_eq!(DebugLayoutPreset::ALL.len(), 7);
        assert_eq!(DebugLayoutPreset::default(), DebugLayoutPreset::Full);
        assert_eq!(DebugLayoutPreset::None.as_str(), "none");
    }
}
