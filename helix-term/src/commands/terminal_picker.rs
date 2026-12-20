//! `:terminals` 原生选择器：列出布局树里的终端叶子与面板内嵌终端。

use helix_core::command_line::Args;
use helix_view::Editor;
use tui::widgets::Cell;

use crate::compositor::{self, Compositor};
use crate::job;
use crate::ui::displayable::Displayable;
use crate::ui::overlay::overlaid;
use crate::ui::picker::{Column, Picker};
use crate::ui::plugin_panel::PluginPanel;
use crate::ui::plugin_terminal::PluginTerminal;
use crate::ui::terminal_host::TerminalHost;
use crate::ui::PromptEvent;

#[derive(Debug, Clone)]
struct TerminalEntry {
    view_id: u64,
    title: String,
    state: String,
    owner: String,
    place: &'static str,
    active: bool,
}

fn terminal_entry(terminal: &PluginTerminal, active: bool, place: &'static str) -> TerminalEntry {
    let title = {
        let osc = terminal.title_text();
        let trimmed = osc.trim();
        if !trimmed.is_empty() {
            trimmed.to_string()
        } else if !terminal.cmd().trim().is_empty() {
            terminal.cmd().to_string()
        } else {
            format!("terminal #{}", terminal.view_id())
        }
    };
    let owner = if terminal
        .reuse_key()
        .is_some_and(|key| key.starts_with("dap"))
    {
        "dap".to_string()
    } else {
        Displayable::owner(terminal).unwrap_or_default()
    };
    TerminalEntry {
        view_id: terminal.view_id(),
        title,
        state: terminal.status_text(),
        owner,
        place,
        active,
    }
}

fn collect_entries(compositor: &mut Compositor) -> Vec<TerminalEntry> {
    let tree = compositor.layout_tree();
    let active_leaf = tree.active();
    let leaf_ids = tree.leaf_ids();
    let mut entries = Vec::new();
    for leaf_id in leaf_ids {
        let Some(component) = tree.component(leaf_id) else {
            continue;
        };
        if let Some(terminal) = component.as_any().downcast_ref::<PluginTerminal>() {
            entries.push(terminal_entry(terminal, leaf_id == active_leaf, "pane"));
        } else if let Some(host) = component.as_any().downcast_ref::<TerminalHost>() {
            for terminal in host.terminals() {
                let active =
                    leaf_id == active_leaf && host.terminal_visible_for(terminal.view_id());
                entries.push(terminal_entry(terminal, active, "pane"));
            }
        } else if let Some(panel) = component.as_any().downcast_ref::<PluginPanel>() {
            for terminal in panel.terminals() {
                let active =
                    leaf_id == active_leaf && panel.terminal_visible_for(terminal.view_id());
                entries.push(terminal_entry(terminal, active, "panel"));
            }
        }
    }
    entries.sort_by_key(|entry| (!entry.active, entry.view_id));
    entries
}

fn terminal_cell<'a>(entry: &'a TerminalEntry, _: &'a ()) -> Cell<'a> {
    let marker = if entry.active { "●" } else { " " };
    Cell::from(format!("{marker} #{} {}", entry.view_id, entry.title))
}

fn state_cell<'a>(entry: &'a TerminalEntry, _: &'a ()) -> Cell<'a> {
    Cell::from(entry.state.clone())
}

fn owner_cell<'a>(entry: &'a TerminalEntry, _: &'a ()) -> Cell<'a> {
    Cell::from(entry.owner.clone())
}

fn place_cell<'a>(entry: &'a TerminalEntry, _: &'a ()) -> Cell<'a> {
    Cell::from(entry.place)
}

fn open_terminals_picker(editor: &mut Editor, compositor: &mut Compositor) {
    let entries = collect_entries(compositor);
    if entries.is_empty() {
        editor.set_status("没有打开的终端");
        return;
    }
    let columns = [
        Column::new("terminal", terminal_cell),
        Column::new("state", state_cell),
        Column::new("owner", owner_cell),
        Column::new("where", place_cell),
    ];
    let picker = Picker::new(columns, 0, entries, (), |_cx, entry, _action| {
        let view_id = entry.view_id;
        job::dispatch_blocking(move |editor, compositor, js| {
            if !compositor.focus_terminal_by_view_id(editor, view_id, js) {
                editor.set_error(format!("terminal #{view_id} 已不存在"));
            }
        });
    })
    .with_title("terminals")
    .with_delete_callback(|_cx, entry, _action| {
        let view_id = entry.view_id;
        job::dispatch_blocking(move |editor, compositor, js| {
            if !compositor.close_terminal_by_view_id(view_id, js) {
                editor.set_error(format!("terminal #{view_id} 已不存在"));
            }
        });
    });
    compositor.push(Box::new(overlaid(picker)));
}

pub(crate) fn terminals(
    _cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    job::dispatch_blocking(|editor, compositor, _js| {
        open_terminals_picker(editor, compositor);
    });
    Ok(())
}
