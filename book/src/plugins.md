# JavaScript plugins

This fork embeds a JavaScript engine (boa). Plugins are plain `.js` files loaded from the
configuration directory or a plugin root; `init.js` is the only startup entry point.

The full API reference lives in the repository at `docs/plugin-api.md`. This page is a map of
what plugins can do and where to start.

## Loading

```js
// ~/.config/helix/init.js
helix.load("filetree");             // <plugin-root>/filetree/plugin.js
helix.lazy("git.js", "git-status"); // load on first :git-status
helix.plugin("my-plugin", { deps: ["icons"] });
```

- Plugin roots are searched in order; a user directory can shadow a bundled plugin.
- `:plugin-load <path>` loads an ad-hoc file; `:plugin-reload [name]` reloads one plugin or all.
- `:plugin-unload <name>` reclaims the plugin's commands, events, keys, advice and runtime
  LSP servers before running its `onUnload`.

## Commands

```js
helix.register_command("my-cmd", (ctx) => {
  ctx.doc.replace(0, 0, 0, 0, "// header\n");
}, "Insert a header");

// Call core commands (native): queued, executed at the next command boundary
helix.command.run("write");
helix.cmd("open", "src/main.rs");
helix.key("normal_mode");

// Emacs-style advice around any command
helix.command.advise("write", {
  before: (ctx) => helix.log("writing " + ctx.path),
  after: (ctx, { ok }) => helix.log("ok=" + ok),
});

helix.command.override_native("write", (ctx, runOriginal) => {
  if (ctx.text.trim() === "") return; // refuse
  runOriginal();                      // re-queued as a raw command
});
```

`run` is asynchronous in the sense that native commands execute at the next command boundary.
`runOriginal()` is not a synchronous `around`; use `after` if the logic must run after the
original command.

## Keymaps

```js
helix.map("normal", "K", "my-command");                 // global
helix.map("normal", "gd", "my-goto", { filetype: "rust" });
helix.map("normal", "gd", "my-goto", { buffer: "/abs/path/main.rs" });
```

Resolution order is buffer > filetype > global. Local layers only override the keys they
declare; other prefixes still fall back to the global map. `filetype` matches the document's
language name (`rust`, `toml`, ...), not its extension.

Panels and popups can declare their own single-key scopes with `helix.keymap.scope(...)`;
see the “Plugin key scopes” section in the repository README.

## Events

`helix.on(event, fn)` covers document (`save`, `doc-change`, `buffer-open`), editor
(`mode-change`, `cwd-change`, `layout-change`), diagnostics, selection, terminal and
`component-event`. `component-event` receives `click`, `hover` and `drag` with surface-local
coordinates.

## Runtime options

```js
helix.get_option("line-number");             // "absolute"
helix.set_option("line-number", "relative"); // global, applied on the next frame
helix.set_option("soft-wrap.enable", true);
```

Only `editor.*` is supported. `set_option` is queued and validated against the config schema;
unknown keys or wrong types report an error. There are no buffer-local options.

## LSP

```js
await helix.lsp.request("textDocument/inlayHint", { textDocument, range });

helix.lsp.register_server({
  name: "my-ls",
  command: "my-ls",
  args: ["--stdio"],
  filetypes: ["foo"],        // or language: "foo"
  root_markers: [".foo-root"],
});
helix.lsp.unregister_server("my-ls");
```

The language (and its tree-sitter grammar) must already exist. Registering starts the server for
open documents of that language; unregistering removes it and stops the client. Runtime
registrations are re-applied after `:config-reload`.

Tools installed with `:server install` are attached the same way: server-manager no longer
generates `languages.toml`, it overlays the installed recipes onto the language config at
startup and after every install/remove. User-written configuration always wins.

## UI

`helix.el(type, ...)` builds a component tree (`text` / `row` / `col` / `scroll` / `box` /
`button` / `input`). Nodes with an `id` support focus and mouse interaction; clicking a
`button` triggers `onPress`, and the surface also emits `component-event` first (returning
`true` from a handler intercepts the click).

Reusable builders are bundled as a library plugin:

```js
const w = helix.load("widgets");
w.list(items, { label: (it) => it.name, onSelect: (it) => open(it) });
w.table(rows, ["name", "status"], { onSelect: (row) => open(row) });
w.form(fields, { onSubmit: (values) => save(values) });
w.tabs(pages, active, { onSelect: (page, i) => setActive(i) });
```

## Development loop

```text
:js helix.get_option("line-number")   evaluate an expression in the plugin host
:js-advice                            list native advice / overrides
:plugin-reload <name>                 reload one plugin (deps are not reloaded)
:js-log [level]                       inspect plugin errors
```

`:js` runs with user (trusted) permissions. Native command execution, advice, runtime options
and runtime LSP server registration require the `editor` capability; third-party plugins are
asked once and can be granted with `:js-permission allow <plugin> editor`.
