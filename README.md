[English](README.md) · [中文](README.zh-CN.md)

<div align="center">

<h1>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="logo_dark.svg">
  <source media="(prefers-color-scheme: light)" srcset="logo_light.svg">
  <img alt="Helix" height="128" src="logo_light.svg">
</picture>
</h1>

**Helix + JS plugin system + window mode (zellij-style)**

</div>

## 📌 What is this

A deeply modified fork of [Helix editor](https://github.com/helix-editor/helix) (a Kakoune/Neovim-inspired editor written in Rust). Core changes:

1. **JS plugin system**: embedded boa JavaScript engine — plugins can register commands, render UI components, listen to events, and take over keymap hints
2. **zellij-style flat modes**: `C-g` Locked / `C-w` Pane from any leaf focus, with `r` resize and `y` scroll prefixes inside Pane — the `C-w` prefix now matches upstream; `C-p` remains as a legacy alias, and `space w` still opens the Window menu (now routed through the compositor layout tree)
3. **Terminal enhancements**: native terminal panels (engine is now `alacritty_terminal`: real reflow, mouse reporting, bracketed paste, CJK/combining chars; Esc → scroll mode, scrollback buffer, yank, hook APIs, state persistence)
4. **Pluginized keymap hints**: which-key Chinese hints, configurable position, replacing the built-in Info
5. **Plugin key scopes**: a panel/popup declares its keys as data — remappable from
   `setup.plugins.<name>.keys`, visible in `?` / `:keys` / `:which-key`, and wired into the input
   layer (global prefixes pass through, `Esc` blurs, the statusline `layers` badge names the layer)
6. **Markdown preview**: `:markdown-preview-float` renders the whole document in a scrollable popup
   scrolled to the cursor's block; `:markdown-preview-pane` keeps a live right-side preview that
   follows the cursor

Upstream Helix docs: [Website](https://helix-editor.com) · [Documentation](https://docs.helix-editor.com/) · [Keymap](https://docs.helix-editor.com/keymap.html)

## ✨ New features

### zellij-style flat modes (compositor layer, Rust)

From any focus (editor/terminal/panel) in normal mode, press the prefix of a mode.
**Inside any mode, pressing another prefix switches straight to that mode; pressing the
mode's own prefix returns to Normal.**

| Mode | Prefix | Keys inside |
|---|---|---|
| **Pane** | `C-w` | `h j k l` focus · `H J K L` swap (a floating pane is nudged instead) · `w` rotate · `p`/`P`/`Tab` cycle panes/stack · `s` down split · `v` right split · `S` stack with sibling · `n` new scratch split · `D`/`R` split the whole area (bottom/right) · `q` close pane (buffer view / destroy terminal+panel) · `o` minimize other panes · `t` transpose split · `f`/`F` goto file down/right split · `r` resize prefix · `y` scroll prefix · `=` equalize · `a` jump-label focus · `T` full-width terminal · `b` put current buffer in this pane · `c` hidden-content menu · `x` hide (native terminal only; others refused) · `X` destroy non-buffer content · `m` fullscreen · `z` minimize · `e` float/unfloat · `i` pin |
| **Locked** | `C-g` | every key except `C-g` goes straight to the focused pane |

- `Enter` / `Esc` exits a mode (`C-w` inside Pane is rotate; `C-p` remains a legacy enter/exit alias); the statusline shows `PANE` / `LOCKED` plus a Chinese keymap hint
- Inside Pane, `r` enters the resize sub-prefix (`hjkl` grow, `HJKL` shrink, `=`/`+`/`-` adjust)
  and `y` enters the scroll sub-prefix (`j`/`k` 3 lines, `d`/`u` half page, `f`/`b` page, `PgUp`/`PgDn`).
  The old top-level `C-n` / `C-y` entries are gone; `C-h` only remains as a compatibility enter/exit key.
- Interception rule: prefixes **pass through** in insert mode / terminal passthrough (`C-h` / `C-w` keep their insert-mode editing bindings).
  The one exception is `C-g` — always intercepted, otherwise you could never enter Locked from a terminal passthrough
- Normal-mode `C-w` is the **Pane mode prefix** (aligned with upstream's Window prefix); `C-p` remains
  as a legacy alias. In insert mode `C-w` is still the editor's delete-word, and `space w` still opens
  the upstream keymap Window menu.
- Closing a terminal goes through Pane mode's `x` (Esc switches to normal scroll mode, `i` back to insert)

**Sidebar rail** — `open_panel({ side:"left"|"right", rail:true })` pins a tool panel to the screen edge at full height; window-mode splits/swap/minimize/zoom never touch it (`C-w h/l` focuses it, browsing keys go to the panel, `Esc`/`C-\`/`C-w h/l` return to the editor area). The built-in filetree uses an ordinary split panel instead, because it supports two panels at once.

- **Window = leaf** (LayoutTree): every window is a leaf showing one view of a buffer; terminal/panel/BufferLeaf are all leaves under the same window mode. The leaf that owns the view routes editing to it (`tree.focus` follows leaf focus), so same-doc multi-leaf editing stays in sync.
- `:vsplit`/`:hsplit` (with or without a path), `gf`, `:vsplit-new`/`:hsplit-new` all create **new leaves** (the old helix view-tree splitting is retired; startup leftovers are auto-adopted into leaves).
- `C-w` in insert mode keeps delete-word; terminal Insert passthrough lets prefixes through to the pty (vim/emacs inside terminal)
- Closing a terminal goes through window-mode `x` (Esc switches to normal scroll mode, `i` back to insert)

### JS plugin system

Rust provides low-level services (layout tree, pty, grid, draw primitives, state machines); JS owns views and behavior:

- **Component state**: `helix.get_component_state(id)` → terminal mode/title/minimized, etc.
- **Component view**: `helix.set_component_render(id, fn)` → any component's chrome drawn by JS (title bar / tab bar)
- **Keymap hints**: `helix.set_keymap_hint(fn)` → which-key Chinese hints, return `{text, position}` to pick position
- **Mouse interaction**: `helix.on("component-event", ...)` → clicks delegated to JS
- **Terminal hooks**: term-key/close/open/exit/title/resize/mode-change + `term_state` persistence
- **Native commands & advice**: `helix.command.run` / `helix.cmd` / `helix.key` execute core commands;
  `helix.command.advise` / `override_native` add before/after logic (Emacs-style advice)
- **Scoped keymaps**: `helix.map(..., { filetype: "rust" })` or `{ buffer: "/abs/path" | id }`
- **Live loop**: `:js <expr>` / `:js-advice` / `:plugin-reload <name>`; `get_option` / `set_option`
  change `editor.*` at runtime
- **LSP**: `helix.lsp.request(method, params)` for any request; `register_server` / `unregister_server`
  add a server to an existing language at runtime
- **Mouse & widgets**: id-bearing nodes support click/hover/drag and `onPress`;
  `helix.load("widgets")` returns reusable `list` / `table` / `form` / `tabs` builders

### Plugin key scopes

A panel or popup declares its keys **as data** instead of branching on key names:

```js
helix.keymap.scope("filetree", {
  keys: {
    q:     { action: "close", desc: "close the panel" },
    "C-\\": "leave",                                  // shorthand: value = action name
    j:     { action: "down",  desc: "move down" },
  },
  extends:     "panel",                 // optional preset: q / Esc / ? / / / j k / g
  passthrough: [":", "C-w", "C-w"],     // global prefixes always go back to the editor
  esc:         "blur",                  // plugin ignored Esc ⇒ focus returns, panel stays
});

// in onKey: dispatch on the action name only
const hit = helix.keymap.resolve("filetree", key);   // takes the onKey object *or* a string
if (!hit) return "ignore";                            // unbound ⇒ pass through (non-modal panel)
if (hit.command) { helix.run_command(hit.command); return "handled"; }
switch (hit.action) { case "close": /* … */ }
```

Users remap them from `init.js` — no plugin source edit, no restart:

```js
helix.setup({
  plugins: {
    filetree: {
      show_hidden: false,           // ordinary plugin options live here too
      keys: {                       // main scope: scope name = plugin name
        q: ":filetree",
        "C-s": ":filetree-find",    // resolved after plugins load, so plugin commands work
        help: { esc: ":filetree" }, // extra scope: `filetree.help` (the `?` help popup)
      },
    },
  },
});
```

Legacy `config.toml` (only read when `init.js` does not exist) uses nested tables:
`[plugins.filetree]`, `[plugins.filetree.keys]`, `[plugins.filetree.keys.help]`.

- One source of truth: `?` help, `:keys` (its plugin-scope section), `:which-key` and the config
  table all read the same declaration.
- Pass `scope:` to `open_panel` / `open_popup`, and the statusline `layers` badge shows
  `FILETREE` while that layer owns the keyboard (`helix.keymap.active_scope()` returns the name).
- `passthrough` keys are handed back **before** `onKey`, so `:` / `C-w` keep working inside a modal
  popup — don't route `:` through a text-input popup, that is where `:` is a character.
- Overriding a built-in key with `helix.map` is reported once (status bar + plugin log), and
  `:keys` marks the entry `←plugin <name>`.
- Limits: single keys only (no `"gg"` sequences); key names use core spelling (`esc`, not `<esc>`).

### Terminal enhancements

- `Esc` → normal scroll mode (scrollback, `y` yank, `g`/`G` jump), `i` → insert passthrough
- Terminal title bar / minimized bar drawable via JS view (grid rendering stays in Rust — the hot path)
- OSC title, scroll offset, mode exposed via `get_component_state`

## 🔌 JS API usage

### Commands & events

```js
// Register a command (:my-cmd; 3rd arg is the doc shown in hints)
helix.register_command("my-cmd", (ctx) => { ... }, "My command");

// Listen to events (save / buffer-open / mode-change / doc-change / theme-change ...)
helix.on("save", (doc) => { ... });

// Load / export modules
helix.load("filetree");                           // load another plugin **by name**
helix.plugin("my-plugin", { deps: ["filetree"] }); // deps are plugin names
helix.export({ run: myFn });                      // callable after other plugins load it
```

### Layout & windows

```js
// Creation: use the core unified entry `pane.open({place, content})`;
// `split` remains a flat legacy name.
const id = helix.split("right", { terminal: { cmd: "bash", size: 40 } });

// ── pane.* (16 ops; vocabulary follows zellij: float / embed) ──
helix.pane.list();                    // → [{id, kind, place, focused, fixed, pinned, z?, rect?}]
helix.pane.info(id);                  // one pane (null if absent); same snapshot as list()
helix.pane.focus(id); helix.pane.focus_dir(id, "left"); helix.pane.move(id, "down");
helix.pane.resize(id, 0.3); helix.pane.close(id);
helix.pane.zoom(id); helix.pane.unzoom();
helix.pane.minimize(id, true); helix.pane.equalize(id); helix.pane.fix(id, true);
helix.pane.float(id); helix.pane.embed(id); helix.pane.raise(id); helix.pane.pin(id, true);

// ── stack.* (programmatic side of `C-w S`; groups are always **two** panes) ──
helix.stack.list();                   // → [{anchor, members}]
helix.stack.create(id);               // stack with the **sibling** pane (non-sibling = no-op)
helix.stack.activate(id, member);     // make `member` the shown one
helix.stack.remove(id);

// ── layout.* (serialization + file persistence) ──
helix.layout.get(); helix.layout.restore(dump);
helix.layout.save("dev"); helix.layout.load("dev"); helix.layout.list(); helix.layout.delete("dev");
// Same thing from the command line: :layout save|load|list|delete <name>

// ── buffer.* ──
helix.buffer.list(); helix.buffer.current(); helix.buffer.focus(id);

// ── icons.* (core-owned single source; zero deps, no `deps` needed) ──
helix.icons.file("src/main.rs"); helix.icons.dir(true); helix.icons.mode("normal");
helix.icons.diagnostic("error"); helix.icons.git("M"); helix.icons.completion(3);
helix.icons.enabled(false);  // 一处关掉全部 nerd font 图标(等价 setup.icons.glyph_set = "ascii")
helix.pane_mode.current(); helix.pane_mode.keymap();  // mode + its key table (single source)

// ── keymap.* (panel/popup key scopes — see “Plugin key scopes”) ──
helix.keymap.scope("filetree", { keys: { q: "close" }, passthrough: [":"] });
helix.keymap.resolve("filetree", key);   // → {action} | {command} | null
helix.keymap.hints("filetree");          // the same text `?` and `:keys` show
helix.keymap.active_scope();             // scope that currently owns the keyboard (or null)

// ── self-introspection ──
helix.proc_stats();   // → {cpu_ms, rss_kb} for this process (cross-platform)
```

> **The old flat names are gone** (`focus`, `zoom`, `get_layout`, `buffers`, `buffers`,
> `layout_fix`, `layout_minimize`, …) — use the namespaces above.
> Only `split`, `layout_resize` and `layout_swap` remain flat (no namespaced equivalent yet).

### UI rendering

```js
// Statusline
helix.set_statusline((ctx) => [ { text: " N ", style: "ui.statusline.normal" }, ctx.path, ... ]);

// Popup / panel (component tree: type text/row/col/scroll/button/input)
const popupId = helix.open_popup({
  width: 40, height: 10,
  render: () => helix.el("col", [
    helix.el("text", "Title", { style: "ui.popup" }),
    helix.el("text", "Content"),
  ]),
  onKey: (key) => { ... },
  onClose: () => { ... },
});
```

### Component view layer (JS-rendered component chrome)

```js
// Terminal title bar: JS draws the top row, grid stays in Rust
helix.set_component_render(tid, (ctx) => [
  { type: "text", text: " " + (helix.get_component_state(tid).title || "terminal") },
]);

// Layout tab bar (top slot, helix.TABBAR_ID constant)
helix.set_component_render(TABBAR_ID, () => {
  const layout = helix.layout.get();
  return layout.leafs.map((leaf) => ({
    type: "text", text: " " + leaf.id + " ", style: leaf.id === layout.active ? "ui.selection" : "ui.statusline.inactive",
  }));
});

// Mouse click on a component
helix.on("component-event", (id, { kind, x, y }) => {
  if (kind === "click") { ...; return true; } // return true to consume
});
```

### Keymap hints (which-key)

```js
helix.set_keymap_hint((ctx) => ({
  text: ctx.entries.map((e) => e.keys + "  " + e.doc).join("\n"),
  position: "bottom-right", // bottom-right|bottom-left|top-right|top-left|center
}));
// Return null to hide; no callback registered → built-in Info fallback
```

### Plugin configuration

Every plugin declares its own options; users override them from `init.js` under
`helix.setup({ plugins: { <name>: {...} } })`. Core merges defaults, validates types and
rebuilds the result — plugins never parse config files. Legacy `config.toml`
(`[plugins.<name>]`) is only read when `init.js` does not exist.

```js
// plugin side: declare once, at load time
helix.define_config("filetree", {
  show_hidden: { type: "boolean", default: false, doc: "show dotfiles by default" },
  position:    { type: "enum",    default: "left", options: ["left", "right"], doc: "side" },
});
const cfg = helix.get_config("filetree") || {};   // defaults + user overrides (read-only)
helix.get_config_docs("filetree");                // [{key, type, default, doc}] for settings UIs
```

```js
// user side: init.js
helix.setup({
  plugins: {
    filetree: { show_hidden: true },
    "which-key": { position: "center" },
  },
});
```

- Types: `boolean` / `number` / `string` / `enum` (`options`); no nested objects or arrays.
- Wrong type → that key reports an error and falls back to its default, other keys still apply.
  A **misspelled key is reported too** (`未在 define_config 中声明`), never silently ignored.
- The merged result is rebuilt at startup, on `:config-reload`, and after any plugin load/reload
  (`helix.load` / `:plugin-load` / `:plugin-reload`) — `get_config` is never `null` for a loaded plugin.
- Read it per use (inside render / command callbacks) to pick up `:config-reload` immediately;
  capture it at module level and you need `:plugin-reload` to see new values.
- Details: [`docs/plugin-api.md`](docs/plugin-api.md#46-插件配置) · precedence vs JS keymaps:
  [`docs/config-precedence.md`](docs/config-precedence.md).

### Terminal hooks

```js
helix.on("term-key", (ptyId, { code, shift, ctrl, alt }) => {
  if (code === "esc") return "normal";  // or pass/consume/minimize/close
});
helix.on("term-close", (ptyId, reason) => false);   // return false to block close
helix.on("term-open", (ptyId, cmd) => { ... });
helix.on("term-exit", (ptyId, code) => { ... });    // process exit
helix.on("term-title", (ptyId, title) => { ... });
helix.term_state(ptyId, "cwd", "/path");            // persistent state (cross-session)
helix.term_state(ptyId, "cwd");                     // read
```

### Buffer traversal, diagnostics & filesystem watch

```js
// Open documents snapshot (read-only; id stable within session)
helix.buffer.list();        // → [{id, path, name, dirty, language}]
helix.buffer.current();     // → id
helix.buffer.focus(id);     // switch current view to that document

// LSP diagnostics of the current document (data from Document::diagnostics)
helix.diagnostics();        // → [{line, message, severity, code, source}]
helix.on("lsp-diagnostics", (docId, diags) => { ... });

// Filesystem watcher (notify-backed, 500ms debounce)
const wid = helix.watch("/path/to/dir", (events) => {
  // events: [{kind: "create"|"modify"|"delete"|"rename", path}]
  filetree.refresh();
});
helix.unwatch(wid);

// Cursor / selection events (frame-throttled)
helix.on("cursor-move", (docId, { row, col, mode }) => { ... });
helix.on("selection-change", (docId, { count, primary }) => { ... });
```

### API overview (grouped, with pros & cons)

**Commands & messaging**

| API | What | Pros | Cons |
|---|---|---|---|
| `register_command(name, fn, doc?)` | register `:name` command | one command = one undo; UI requests applied at command boundary | synchronous on main thread; use async for heavy work |
| `run_command(name, ctx?)` | call plugin command programmatically | scripting / lazy-stub base | only registered plugin commands |
| `command.run(name, opts?)` / `cmd` / `key` | run native core commands | compose existing editing/`:` commands | queued; executes at the next command boundary |
| `command.advise` / `override_native` | before/after/override native commands | wrap save/move/open without Rust edits | `runOriginal()` is queued, not synchronous around |
| `echo(text)` | status bar message | simple | no history (overwrite) |

**Document editing & selection**

| API | What | Pros | Cons |
|---|---|---|---|
| `begin_edit()/end_edit()` | batch edit transaction | refactor-style plugins get single undo | must be paired |
| `by_path(path, fn)` | cross-buffer access | edit any doc by path | read-only snapshot + queued edits |
| `set_virtual_text/set_highlight` | decorations/markers | per-doc whole replacement, cleared on reload | render layer, not text ops |
| `set_cursor/set_selection` | cursor/selection | multi-selection array form | — |

**Process execution**

| API | What | Pros | Cons |
|---|---|---|---|
| `run(cmd)` | sync execution | simple, immediate result | **blocks main thread**, short commands only |
| `run_async(cmd)` | async execution | non-blocking; promise resumes on main thread | no streaming output |
| `spawn({cmd, onChunk, onExit})` | streaming process | chunked output, pty support | caller joins chunks |

**Filesystem** (sync pair on the main thread; the `*_async` ones run on a worker)

| API | What | Pros | Cons |
|---|---|---|---|
| `read_file(path)` / `write_file(path, text)` | read/write a file, sync | no promise plumbing | blocks main thread; UTF-8 lossy |
| `read_dir(path)` | list dir (sync) | simple | sync-blocking; not recursive |
| `read_file_async` / `write_file_async` | read/write file | async, non-blocking | UTF-8 lossy |
| `stat_async(path)` | file metadata | `{is_dir, size, mtime}` | — |
| `glob_async(pattern)` | glob match | `*`/`**`/`?` | relative to CWD |
| `read_tree(path, {depth})` | recursive tree | dirs first, sorted; depth limit | one-shot, delay on huge trees |

**Event hooks** `on(event, fn)`: `save` `mode-change` `buffer-open` `buffer-close` `doc-change` (with merged ranges) `theme-change` `lsp-diagnostics` `cursor-move` `selection-change` + terminal family (`term-open/mode-change/exit/close/resize/title/key`) `component-event`. Pros: multiple handlers run in order; a throwing handler doesn't block the flow. Cons: `doc` is a read-only snapshot + edit queue.

**Keybindings (global + local)** `map(mode, key, command|fn, { filetype?, buffer? })`: rebinding
overwrites — reported once, with `:keys` marking the entry `←plugin <name>`; multi-key sequences &
modifiers; callbacks auto-register as hidden commands. `filetype` matches `doc.language_name()`;
`buffer` accepts an absolute path or doc id. Cons: JS bindings are not persisted (plugins re-register
at startup); `:config-reload` rebuilds the table and replays them.

**Key scopes (panels/popups)** `keymap.scope/resolve/hints/unregister/active_scope` — see
[Plugin key scopes](#plugin-key-scopes). Cons: single keys only.

**Popups/Panels/Component tree**: `open_popup` (overlay modal; onKey returns close/handled/ignore) `open_panel` (side panel, layout-tree leaf) `close_panel` `move_panel` `el` (row/col/scroll/box/button/input). Mouse: click/hover/drag on id-bearing nodes (click → focus + `onPress`; `component-event` sees the raw kind/coords). `helix.load("widgets")` provides `list`/`table`/`form`/`tabs`. Pros: render + layout engine separated, dirty-cell diff; input is engine-authoritative (onChange auto callback). Cons: repeated open_popup replaces the previous one; flex/wrapped hit geometry is approximate.

**Icons** `icons.file/dir/mode/diagnostic/git/completion/sys/enabled` — the table lives in core, so
plugins need no `deps`; `setup.icons.glyph_set = "ascii"` (or `enabled(false)`) turns nerd-font
glyphs off in one place and callers fall back to text. Icon themes live in `runtime/icons/*.toml`;
pick one with `helix.setup({ icons: { theme: "..." } })`. `icons.sys("cpu"|"mem")` is what the
statusline uses. Cons: glyph availability depends on the font — `sys` deliberately stays inside the
Font Awesome range.

**Fuzzy matching** `fuzzy.session/run/drop` — in-process nucleo; keep a session when the candidate
set is stable and only the query changes (≈25× faster than re-filtering). Cons: you own the lifecycle.

**Picker** `helix.picker.define/run`: define a data source, open the **native Picker** (nucleo fuzzy match / scroll / preview / keys all core). Pros: native performance; arbitrary sources (files/grep/buffers/symbols); rows as array or `{cells, payload}`. Cons: one-shot candidates (no streaming); no per-row component rendering.

**Terminal**: `open_terminal` `term_write/feed/kill/list/close/resize/clear/save` `set_terminal_mode` `term_state` (session persistence) + terminal hooks (`term-key` returns normal/pass/consume/minimize/close). Pros: native pty panels, four display modes, scrollback. Cons: passthrough key handling is manual.

**Panes & layout**: `pane.list/info/focus/focus_dir/move/resize/close/zoom/unzoom/minimize/equalize/fix/float/embed/raise/pin` · `pane.open` (core unified entry) · `stack.create/activate/remove/list` · `layout.get/restore/save/load/list/delete` · `split` `buffer_open` (the two remaining flat names). Pros: zellij-style window management, any-leaf focus, `fix` immune to swap/close, named layout sessions. Cons: stacking is always a pair; `split` has no namespaced replacement yet.

**Buffers / diagnostics / watch**: `buffer.list/current/focus` · `diagnostics` · `watch/unwatch` (notify-backed, 500 ms debounce). Pros: read-only doc snapshots. Cons: ids are valid within a session only.

**UI customization**: `set_statusline` `set_buffer_icon` `set_completion_render` (JS-rendered candidate rows, falls back to native two columns) `set_completion_icon` (kind → icon char) `set_diagnostic_icons` `set_component_render` (JS-drawn component appearance) `get_component_state` `set_keymap_hint` (which-key). Pros: render layer fully customizable; fallback on unregistered/throw. Cons: completion row hook runs per row per frame — no heavy logic inside.

**Process & logging**: `proc_stats()` → `{cpu_ms, rss_kb}` for **this process** (Linux `/proc`, macOS
`getrusage`+`task_info`, Windows `GetProcessTimes`+`GetProcessMemoryInfo`) · `log(level, msg)` → plugin
log (ring buffer + app log, `:js-log`) · `command_args()` → `:cmd a b` arguments · `viewport()`.
Pros: cheap self-introspection, no capability needed. Cons: `proc_stats` is sampled by the caller (no built-in throttling).

**Server manager (LSP/DAP tools)**: `server.list/search/install/update/remove/status/task/rows`.
Cons: one-way requests — results surface in the status bar, not as return values.

**Draw primitives**: `draw.rect/text/hline/vline/fill/braille/push_clip/push_scroll/pop/done` +
`text.width/pad/truncate`. Pros: popups can paint a whole frame without building the `el` tree;
width helpers keep CJK alignment right. Cons: you own the layout math (no auto-wrap).

**Theme**: `set_theme` (live override, scope-level) `reset_theme` `get_style` `theme_info` `set_theme_name` (async switch). Pros: instant effect, inheritance handled; syntax scopes also overridable. Cons: colors can't reference another scope.

**Plugin management**: `helix.plugin(name, {deps})` declares load deps; `helix.plugin.install(path|git-url)` (manifest tracking + dep resolution + post-install load) `update` (git pull, keeps old on failure) `remove`. Pros: source tracking, uninstall, update, recursive deps, cycle detection; CLI via `:plugin install/update/pin/unpin/remove/status`. Cons: JS API results via status bar (fire-and-forget); pin is git-only.

**LSP**: `helix.lsp.hover/completion/document_symbols/workspace_symbols/format/rename/code_actions/execute_code_action` + `request(method, params)` (any raw request) + `register_server` / `unregister_server` (runtime server for an existing language; see [plugin-api.md LSP](docs/plugin-api.md#414-lsp)). Pros: full query/edit chain, resolves null on failure instead of hanging. Cons: block_on freezes main thread (execute_code_action).
Full API reference (single file: concepts, per-domain signatures/examples/pros & cons, quick index):
[`docs/plugin-api.md`](docs/plugin-api.md). Event list: [`§4.7`](docs/plugin-api.md#47-事件).

## 📦 Bundled plugins & the two-layer model

**Layout convention** (full rules: [`docs/plugin-layout.md`](docs/plugin-layout.md)) — a plugin is
**one directory** with a fixed entry name:

```
<plugin root>/
├── init.js          # optional: this root's entry (user's wins over bundled)
├── <name>/plugin.js # ← a plugin. dir name = plugin name = helix.plugin("<name>")
├── <name>/tests/    # that plugin's node tests (not loaded)
└── examples/        # examples/templates — NOT auto-loaded
```

`init.js` names plugins **by name** (no file paths): `helix.load("filetree")` → `<name>/plugin.js`.
`deps` take plugin names too (rarely needed now — the icon table and most shared utilities moved into
core, so a plugin usually needs no deps at all).

**Two layers, one rule set** (Neovim `runtimepath` semantics — bundled first, user last ⇒ **user overrides bundled**):

| Layer | Location | Role |
|---|---|---|
| **bundled** | `<runtime>/plugins/` (e.g. `~/.config/helix/runtime/plugins`) | ships with the software |
| **user** | `~/.config/helix/plugins/` | yours; a same-named **directory** wholly overrides the bundled one |

```bash
sh contrib/install-plugins.sh          # install the repo's plugins/ into the bundled layer
DRY_RUN=1 sh contrib/install-plugins.sh
```

| Plugin | Description |
|---|---|
| `filetree/` | Side file tree panel: navigate + **`/` find** (name/path, `Tab` for the whole repo) · **`G` content search** · `>` filter expressions (globs / git / diagnostics) · `?` keys · up to two panels |
| `dapui/` | DAP front-end: variables/watches tree (right), REPL/Output/breakpoints tabs (bottom); keys declared as a scope |
| `picker/` | Default JS renderer for built-in pickers + files/grep/buffers/symbols/changes sources |
| `dashboard/` | LazyVim-style start screen (`:dashboard`) |
| `terminal/` | Terminal commands (:term/:vterm/:hterm), panel management |
| `statusline/` | Statusline: three zones with `cpu`/`mem` (this process, cross-platform), diagnostics, git, LSP progress; per-zone segment lists in `[plugins.statusline]` |
| `which-key/` | Key hints (Chinese/English): pane-mode tables, plus the active **plugin scope** (`:which-key`, or appended to any prefix-key hint) |
| `arsenal/` | Overlay marketplace window (`:arsenal`) — replaces the deprecated server-manager |
| `tutor/` | `:tutor` — the tutorial (**the first feature moved out of core into a plugin**; content lives in `runtime/tutor`, the plugin opens it without binding a path) |
| `plugin-manager/` | `:plugin list\|status\|install\|remove\|update\|pin\|unpin\|reload\|doctor` — the plugin manager (**moved out of core**); it also provides the `helix.plugin.*` API |
| `examples/` | `lsp-hover.js`, `tabbar/` (layout tab bar demo); picker sources moved to `plugins/picker/plugin.js` |

Note: a failing plugin no longer takes down the whole entry — `init.js` wraps loads so one bad
plugin reports an error and the rest still load.

## 🛠 Build

```bash
cargo build --release
# a nerd-font terminal is required for icons
```

## 🧩 Key dependencies

- [boa](https://github.com/boa-dev/boa) — embedded JavaScript engine (plugin system)
- [vte](https://github.com/alacritty/vte) — terminal emulator escape-sequence parser (native terminal panels)
- [notify](https://github.com/notify-rs/notify) — filesystem event watching (helix.watch)

## 📄 Docs

- **All docs**: [`docs/README.md`](docs/README.md) (index: usage manual vs. historical archive)
- **Plugin layout & naming**: [`docs/plugin-layout.md`](docs/plugin-layout.md) (folders · entry point · deps · the two-layer override · distribution)
- **Plugin API**: [`docs/plugin-api.md`](docs/plugin-api.md) (single file: overview + per-domain detail + quick index)
- **Type definitions**: [`plugins/helix.d.ts`](plugins/helix.d.ts) (for editor autocomplete)
- JS view-layer design: `docs/superpowers/specs/2026-08-15-js-ui-rendering-design.md`
- Handoff log: [`docs/superpowers/handoff/2026-08-14.md`](docs/superpowers/handoff/2026-08-14.md) (window mode / terminal / plugin evolution)
- Upstream Helix docs: [Website](https://helix-editor.com) · [Documentation](https://docs.helix-editor.com/) · [Keymap](https://docs.helix-editor.com/keymap.html)

## 🙏 Credits

Upstream [Helix editor](https://github.com/helix-editor/helix) (Kakoune/Neovim-inspired, written in Rust) — all base capability comes from it; this fork only adds the JS plugin system, window mode and other features on top.
