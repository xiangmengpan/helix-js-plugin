| Name | Description |
| --- | --- |
| `:exit`, `:x`, `:xit` | Write changes to disk if the buffer is modified and then quit. Accepts an optional path (:exit some/path.txt). |
| `:exit!`, `:x!`, `:xit!` | Force write changes to disk, creating necessary subdirectories, if the buffer is modified and then quit. Accepts an optional path (:exit! some/path.txt). |
| `:quit`, `:q` | Close the current view. |
| `:quit!`, `:q!` | Force close the current view, ignoring unsaved changes. |
| `:open`, `:o`, `:edit`, `:e` | Open a file from disk into the current view. |
| `:buffer-close`, `:bc`, `:bclose` | Close the current buffer. |
| `:pane-close` | Close the active pane (buffer view closes, terminal/panel is destroyed). Use :content-hide to keep a terminal. |
| `:content-hide` | Hide the active non-buffer content (terminal/panel); buffers are refused. |
| `:content-close` | Destroy the active non-buffer content; buffers must use :buffer-close. |
| `:buffer-close!`, `:bc!`, `:bclose!` | Close the current buffer forcefully, ignoring unsaved changes. |
| `:buffer-close-others`, `:bco`, `:bcloseother` | Close all buffers but the currently focused one. |
| `:buffer-close-others!`, `:bco!`, `:bcloseother!` | Force close all buffers but the currently focused one. |
| `:buffer-close-all`, `:bca`, `:bcloseall` | Close all buffers without quitting. |
| `:buffer-close-all!`, `:bca!`, `:bcloseall!` | Force close all buffers ignoring unsaved changes without quitting. |
| `:buffer-close-left`, `:bcl`, `:bcloseleft` | Close buffers to the left of the current one. No argument (or `0`) closes all of them, `N` closes the N nearest. |
| `:buffer-close-left!`, `:bcl!`, `:bcloseleft!` | Force close buffers to the left of the current one, ignoring unsaved changes. |
| `:buffer-close-right`, `:bcr`, `:bcloseright` | Close buffers to the right of the current one. No argument (or `0`) closes all of them, `N` closes the N nearest. |
| `:buffer-close-right!`, `:bcr!`, `:bcloseright!` | Force close buffers to the right of the current one, ignoring unsaved changes. |
| `:buffer-move-left`, `:bml`, `:bmoveleft` | Move the current buffer left in the bufferline. No argument (or `0`) moves it to the far left, `N` moves it N slots left. |
| `:buffer-move-right`, `:bmr`, `:bmoveright` | Move the current buffer right in the bufferline. No argument (or `0`) moves it to the far right, `N` moves it N slots right. |
| `:buffer-next`, `:bn`, `:bnext` | Goto next buffer. |
| `:buffer-previous`, `:bp`, `:bprev` | Goto previous buffer. |
| `:fold-open` | Open the fold at the cursor (same as `z o`). |
| `:fold-close` | Fold the block at the cursor (same as `z f`). |
| `:fold-toggle` | Toggle the fold at the cursor (same as `z a`). |
| `:fold-open-all` | Open all folds (same as `z R`). |
| `:fold-close-all` | Fold every block `fold-method` finds (same as `z M`). |
| `:read-only`, `:readonly` | Toggle forced read-only (edits are blocked) for the current buffer, or `all` open buffers. |
| `:write`, `:w` | Write changes to disk. Accepts an optional path (:write some/path.txt) |
| `:write!`, `:w!` | Force write changes to disk creating necessary subdirectories. Accepts an optional path (:write! some/path.txt) |
| `:write-buffer-close`, `:wbc` | Write changes to disk and closes the buffer. Accepts an optional path (:write-buffer-close some/path.txt) |
| `:write-buffer-close!`, `:wbc!` | Force write changes to disk creating necessary subdirectories and closes the buffer. Accepts an optional path (:write-buffer-close! some/path.txt) |
| `:new`, `:n` | Create a new scratch buffer. |
| `:format`, `:fmt` | Format the file using an external formatter or language server. |
| `:indent-style` | Set the indentation style for editing. ('t' for tabs or 1-16 for number of spaces.) |
| `:line-ending` | Set the document's default line ending. Options: crlf, lf. |
| `:earlier`, `:ear` | Jump back to an earlier point in edit history. Accepts a number of steps or a time span. |
| `:later`, `:lat` | Jump to a later point in edit history. Accepts a number of steps or a time span. |
| `:write-quit`, `:wq` | Write changes to disk and close the current view. Accepts an optional path (:wq some/path.txt) |
| `:write-quit!`, `:wq!` | Write changes to disk and close the current view forcefully. Accepts an optional path (:wq! some/path.txt) |
| `:write-all`, `:wa` | Write changes from all buffers to disk. |
| `:write-all!`, `:wa!` | Forcefully write changes from all buffers to disk creating necessary subdirectories. |
| `:write-quit-all`, `:wqa`, `:xa` | Write changes from all buffers to disk and close all views. |
| `:write-quit-all!`, `:wqa!`, `:xa!` | Forcefully write changes from all buffers to disk, creating necessary subdirectories, and close all views (ignoring unsaved changes). |
| `:quit-all`, `:qa` | Close all views. |
| `:quit-all!`, `:qa!` | Force close all views ignoring unsaved changes. |
| `:cquit`, `:cq` | Quit with exit code (default 1). Accepts an optional integer exit code (:cq 2). |
| `:cquit!`, `:cq!` | Force quit with exit code (default 1) ignoring unsaved changes. Accepts an optional integer exit code (:cq! 2). |
| `:theme` | Change the editor theme (show current theme if no name specified). |
| `:yank-join` | Yank joined selections. A separator can be provided as first argument. Default value is newline. |
| `:clipboard-yank` | Yank main selection into system clipboard. |
| `:clipboard-yank-join` | Yank joined selections into system clipboard. A separator can be provided as first argument. Default value is newline. |
| `:primary-clipboard-yank` | Yank main selection into system primary clipboard. |
| `:primary-clipboard-yank-join` | Yank joined selections into system primary clipboard. A separator can be provided as first argument. Default value is newline. |
| `:clipboard-paste-after` | Paste system clipboard after selections. |
| `:clipboard-paste-before` | Paste system clipboard before selections. |
| `:clipboard-paste-replace` | Replace selections with content of system clipboard. |
| `:primary-clipboard-paste-after` | Paste primary clipboard after selections. |
| `:primary-clipboard-paste-before` | Paste primary clipboard before selections. |
| `:primary-clipboard-paste-replace` | Replace selections with content of system primary clipboard. |
| `:show-clipboard-provider` | Show clipboard provider name in status bar. |
| `:change-current-directory`, `:cd` | Change the current working directory. |
| `:show-directory-stack` | Show the directory stack as a <space> delimited string. |
| `:push-directory`, `:pushd` | Save and then change the current directory. |
| `:pop-directory`, `:popd` | Remove the top entry from the directory stack, and cd to the new top directory.. |
| `:show-directory`, `:pwd` | Show the current working directory. |
| `:encoding` | Set encoding. Based on `https://encoding.spec.whatwg.org`. |
| `:character-info`, `:char` | Get info about the character under the primary cursor. |
| `:reload`, `:rl` | Discard changes and reload from the source file. |
| `:reload-all`, `:rla` | Discard changes and reload all documents from the source files. |
| `:update`, `:u` | Write changes only if the file has been modified. |
| `:lsp-workspace-command` | Open workspace command picker |
| `:lsp-restart` | Restarts the given language servers, or all language servers that are used by the current file if no arguments are supplied |
| `:lsp-stop` | Stops the given language servers, or all language servers that are used by the current file if no arguments are supplied |
| `:tree-sitter-scopes` | Display tree sitter scopes, primarily for theming and development. |
| `:tree-sitter-highlight-name` | Display name of tree-sitter highlight scope under the cursor. |
| `:tree-sitter-layers` | Display language names of tree-sitter injection layers under the cursor. |
| `:debug-toggle-breakpoint`, `:dbgb` | Toggle a breakpoint on the current line. |
| `:debug-continue`, `:dbgc` | Continue the debuggee (resume execution). |
| `:debug-next`, `:dbgn` | Step over (next). |
| `:debug-step-in`, `:dbgi` | Step in. |
| `:debug-step-out`, `:dbgo` | Step out. |
| `:debug-terminate`, `:dbgq` | Terminate the debug session. |
| `:debug-detach`, `:dbgd` | Detach the debugger but keep the debuggee running. |
| `:debug-restart` | Restart the debug session. |
| `:debug-variables`, `:dbgv` | Show variables of the current stack frame. |
| `:debug-sessions` | Switch the active debug session. |
| `:lint` | Run installed linter recipes for the current file and show their diagnostics (`lint <name>` for one). |
| `:keys`, `:keymap` | Open the full keymap of the current layer as a picker (same source as which-key hints; Enter copies a key sequence). |
| `:keys-buffer`, `:keymap-buffer` | Open the full keymap of the current layer as a searchable buffer. |
| `:debug-log` | Open the recent DAP protocol transcript in a scratch buffer (`debug-log 50`, `debug-log clear`). |
| `:debug-run-to-cursor` | Continue until the line under the cursor (temporary breakpoint, auto-removed on hit). |
| `:debug-eval-under-cursor` | Evaluate the identifier under the cursor and show the result in the status line. |
| `:debug-build`, `:dbgb` | Build the debug target (auto-detected: cargo/cmake/make/cc/go); no session is started. |
| `:debug-start`, `:dbg` | Start a debug session from a given template with given parameters. |
| `:debug-remote`, `:dbg-tcp` | Connect to a debug adapter by TCP address and start a debugging session from a given template with given parameters. |
| `:debug-eval` | Evaluate expression in current debug context; with no argument opens a prompt prefilled from the selection/word. |
| `:debug-step-granularity`, `:debug-granularity` | Set debug stepping granularity (line|statement|instruction|default). |
| `:debug-step-in-targets` | Pick a step-in target (adapter must support stepInTargets). |
| `:debug-goto-targets` | Pick a goto target for the current frame (adapter must support gotoTargets). |
| `:debug-breakpoint-locations` | List breakpoint locations on the current line (adapter must support breakpointLocations). |
| `:debug-source` | Open the adapter-provided source for the current frame (DAP `source`). |
| `:debug-output` | Open the read-only debug output buffer. |
| `:debug-layout` | Apply a debug layout preset (full/variables/output/assembly/memory/exceptions/none, alias default), or pick one when omitted. |
| `:debug-output-clear` | Clear the debug output log. |
| `:debug-breakpoints` | List breakpoints in a picker; Enter jumps to the location. |
| `:debug-exception-filters` | Toggle exception filters in a picker. |
| `:debug-add-watch` | Add a watch expression (defaults to selection or word under cursor). |
| `:debug-clear-watches` | Clear all watch expressions. |
| `:debug-copy-value` | Copy the value on the current variable/watch line or selection. |
| `:debug-set-value` | Set the variable or watch on the current line to a new value. |
| `:debug-expand` | Expand the variable on the current line. |
| `:debug-collapse` | Collapse the variable on the current line. |
| `:debug-disassemble` | Disassemble at address (or current frame instruction pointer) into a read-only buffer. |
| `:debug-memory` | Read memory at address (or current frame instruction pointer) into a hex buffer. |
| `:debug-modules` | List debug modules in a picker. |
| `:debug-loaded-sources` | List loaded sources in a picker. |
| `:debug-exception-info` | Show current exception details in a read-only buffer. |
| `:debug-function-breakpoint` | Set a breakpoint on a function name. |
| `:debug-pause` | Pause the debuggee. |
| `:debug-step-back` | Step back (adapter support required). |
| `:debug-reverse-continue` | Reverse continue (adapter support required). |
| `:debug-switch-thread` | Pick a thread to switch to. |
| `:debug-switch-stack-frame` | Pick a stack frame to switch to. |
| `:debug-edit-condition` | Edit the condition of the breakpoint on the current line. |
| `:debug-edit-log` | Edit the log message of the breakpoint on the current line. |
| `:debug-terminate-thread` | Terminate the current debug thread (adapter support required). |
| `:debug-restart-frame` | Restart the current stack frame (adapter support required). |
| `:debug-enable-exceptions` | Enable all exception breakpoint filters. |
| `:debug-disable-exceptions` | Disable exception breakpoints. |
| `:vsplit`, `:vs` | Open the file in a vertical split. |
| `:vsplit-new`, `:vnew` | Open a scratch buffer in a vertical split. |
| `:hsplit`, `:hs`, `:sp` | Open the file in a horizontal split. |
| `:hsplit-new`, `:hnew` | Open a scratch buffer in a horizontal split. |
| `:goto`, `:g` | Goto line number. |
| `:set-language`, `:lang` | Set the language of current buffer (show current language if no value specified). |
| `:set-option`, `:set` | Set a config option at runtime.<br>For example to disable smart case search, use `:set search.smart-case false`. |
| `:toggle-option`, `:toggle` | Toggle a config option at runtime.<br>For example to toggle smart case search, use `:toggle search.smart-case`. |
| `:plugin-set` | Set a plugin config option at runtime.<br>For example `:plugin-set demo.inline_values true`. |
| `:plugin-toggle` | Toggle a boolean plugin config option at runtime.<br>For example `:plugin-toggle demo.inline_values`. |
| `:get-option`, `:get` | Get the current value of a config option. |
| `:sort` | Sort ranges in selection. |
| `:reflow` | Hard-wrap the current selection of lines to a given width. |
| `:tree-sitter-subtree`, `:ts-subtree` | Display the smallest tree-sitter subtree that spans the primary selection, primarily for debugging queries. |
| `:config-reload` | Refresh user config (setup only). `:config-reload all` also reloads init.js and plugins. |
| `:config-open` | Open the user init.js (or config.toml if init.js is absent). |
| `:config-open-workspace` | Open the workspace config.toml file. |
| `:config-check` | Validate config.toml, init.js setup, and the language loader without applying changes. |
| `:config-explain` | Explain the final value and source of a config path, e.g. :config-explain editor.scrolloff. |
| `:config-migrate` | Preview helix.setup({...}) for the current config, or write it to init.js with `write`. |
| `:log-open` | Open the helix log file. |
| `:js` | Evaluate a JavaScript expression in the plugin host and echo the result. Runs with user (trusted) permissions. |
| `:js-advice` | List native command advice/overrides (command, phase, owner). |
| `:js-log` | Open the plugin log in a scratch buffer. Optional level (error|warn|info|debug) = at least that severe. |
| `:js-log-clear` | Clear the plugin log buffer. |
| `:insert-output` | Run shell command, inserting output before each selection. |
| `:append-output` | Run shell command, appending output after each selection. |
| `:pipe`, `:\|` | Pipe each selection to the shell command. |
| `:pipe-to` | Pipe each selection to the shell command, ignoring output. |
| `:run-shell-command`, `:sh`, `:!` | Run a shell command |
| `:term` | Open a native terminal. Flags: --side left/right/bottom (default: bottom), --size N (default: 15), --at root/active/<group-id>. Everything after the command word is passed to the shell. Default shell: $SHELL. |
| `:terminals`, `:term-list`, `:term-picker` | Pick an open terminal and focus it (Delete/C-x closes). |
| `:term-scroll-up` | Scroll the active terminal scrollback up (default 1 line). |
| `:term-scroll-down` | Scroll the active terminal scrollback down (default 1 line). |
| `:term-scroll-page-up` | Scroll the active terminal scrollback up by one page. |
| `:term-scroll-page-down` | Scroll the active terminal scrollback down by one page. |
| `:term-scroll-top` | Scroll the active terminal to the top of scrollback. |
| `:term-scroll-bottom` | Scroll the active terminal to the bottom. |
| `:term-yank` | Yank the active terminal visible text into registers. |
| `:reset-diff-change`, `:diffget`, `:diffg` | Reset the diff change at the cursor position. |
| `:clear-register` | Clear given register. If no argument is provided, clear all registers. |
| `:set-register` | Set contents of the given register. |
| `:redraw` | Clear and re-render the whole UI |
| `:move`, `:mv` | Move the current buffer and its corresponding file to a different path |
| `:move!`, `:mv!` | Move the current buffer and its corresponding file to a different path creating necessary subdirectories |
| `:yank-diagnostic` | Yank diagnostic(s) under primary cursor to register, or clipboard by default |
| `:yank-error` | Copy the most recent error message to a register, or clipboard by default |
| `:read`, `:r` | Load a file into buffer |
| `:echo` | Prints the given arguments to the statusline. |
| `:noop` | Does nothing. |
| `:workspace-trust` | Allow language servers and local config for the current workspace. |
| `:workspace-untrust` | Revoke the current workspace's trust grant or exclusion. |
| `:workspace-exclude` | Mark the current workspace as never-prompt. Never prompts for trust again. |
| `:layout` | Save/load named layouts (save <name>|load <name>|list|delete <name>). |
| `:plugin-reload` | Reload JavaScript plugins. With <name>: only that plugin (deps are not reloaded). |
| `:plugin-unload` | Unload a single JavaScript plugin (its commands/keymaps/hooks/theme overrides go away). |
| `:plugin-load` | Load a JavaScript plugin file. |
| `:server` | Manage LSP/DAP/linter/formatter servers (list|search|install|update|remove|status|registry); sources from server-manager-recipes.toml. |
| `:js-permission` | Plugin capabilities (C-2): list | allow <plugin> <cap> | deny <plugin> <cap>. Caps: process, fs_read, fs_write. |
| `:panel-close` | Close the most recently opened plugin side panel. |
| `:markdown-preview-float` | Open a rendered Markdown preview popup, initially scrolled to the cursor's block. |
| `:markdown-preview-pane` | Toggle a right-side live Markdown preview pane. |
