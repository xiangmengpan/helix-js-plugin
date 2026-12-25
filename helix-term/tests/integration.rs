#[cfg(feature = "integration")]
mod test {
    mod harness_util;
    mod helpers;

    use helix_core::{syntax::config::AutoPairConfig, Selection};
    use helix_term::config::Config;

    use indoc::indoc;

    use self::helpers::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn hello_world() -> anyhow::Result<()> {
        test(("#[\n|]#", "ihello world<esc>", "hello world#[|\n]#")).await?;
        Ok(())
    }

    mod auto_pairs;
    mod buffer_order;
    mod buffer_panes;
    mod buffer_text;
    mod command_line;
    mod commandline_plugin_render;
    mod commands;
    mod content;
    mod debug_launch;
    mod debug_lifecycle;
    mod debug_ui;
    mod filetree;
    mod folding;
    mod ibuffer;
    mod markdown_preview;
    mod mouse_interactions;
    mod movement;
    mod objects;
    mod pane_modes;
    mod picker_plugin_render;
    mod plugin;
    mod plugin_async;
    mod plugin_components;
    mod plugin_contract_slice;
    mod plugin_cross_buffer;
    mod plugin_cwd;
    mod plugin_dap_config;
    mod plugin_decorations;
    mod plugin_doc;
    mod plugin_docchange;
    mod plugin_draw;
    mod plugin_entry;
    mod plugin_fsasync;
    mod plugin_input;
    mod plugin_input_multiline;
    mod plugin_keys_live;
    mod plugin_keys_scope;
    mod plugin_layout;
    mod plugin_layout2;
    mod plugin_lsp;
    mod plugin_lsp_mock;
    mod plugin_manager;
    mod plugin_multipanel;
    mod plugin_palette;
    mod plugin_panel;
    mod plugin_panel_focus;
    mod plugin_parity;
    mod plugin_paste;
    mod plugin_permissions;
    mod plugin_picker;
    mod plugin_popup_edit;
    mod plugin_reload;
    mod plugin_reload_real;
    mod plugin_rendering;
    mod plugin_run;
    mod plugin_selection;
    mod plugin_snapshots;
    mod plugin_statusline;
    mod plugin_terminal_hooks;
    mod plugin_terminal_modes;
    mod startup_view;
    #[cfg(unix)]
    mod terminal_helix;
    // 原生终端视图走 pty（`is_supported()` 在 Windows 为 false）⇒ 整模块 unix-only；
    // ConPTY 落地后去掉这行 gate。
    #[cfg(unix)]
    mod plugin_terminal_view;
    mod plugin_theme;
    mod plugin_unload;
    mod plugin_yank_error;
    mod server_manager;
    mod splits;
    mod which_key_auto;
    mod which_key_popup;
    mod window_mode;
    mod window_rail;
    mod window_split;
}
