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

## What is this

A fork of [Helix editor](https://github.com/helix-editor/helix) with a JavaScript plugin system,
zellij-style pane modes, enhanced terminals, and core DAP debugging UI.

- **JS plugin system**: embedded Boa engine with the contract v2 declarative `definePlugin` SDK,
  `inprocess` built-ins and isolated `process` third-party plugins, capability-checked host APIs,
  native pickers, manifest-declared commands/events/keymaps, and a bundled plugin set.
- **zellij-style flat modes**: `C-w` Pane and `C-g` Locked, with resize/scroll sub-prefixes and a
  compositor layout tree where every window is a leaf.
- **Terminal**: core `:term [cmd...]` opens a native `alacritty_terminal` pane with Helix
  Normal/Insert semantics (`Esc` returns to Normal; `C-w`/`:` stay Helix globals), reflow, mouse
  reporting, bracketed paste, scrollback, and host PTY bridge; layout/hide/close reuse pane commands.
- **DAP debugging**: core owns debug state and `:debug-*` commands; views are native pickers and
  read-only scratch buffers (`*debug-output*`, `*debug-variables*`, `*debug-disassembly*`,
  `*debug-memory*`, `*debug-exceptions*`), with a core `dap` statusline segment.
- **Markdown preview**: `:markdown-preview-float` and `:markdown-preview-pane`.
- **Bundled plugins**: `tutor`, `plugin-manager`, `dashboard`, `picker`, `statusline`,
  `filetree`, `commandline`, `which-key`, `arsenal`, and the `widgets` library.

Upstream Helix docs: [Website](https://helix-editor.com) · [Documentation](https://docs.helix-editor.com/) · [Keymap](https://docs.helix-editor.com/keymap.html)

## Build

```bash
cargo build --release
# a nerd-font terminal is required for icons
```

## Key dependencies

- [boa](https://github.com/boa-dev/boa) — embedded JavaScript engine (plugin system)
- [vte](https://github.com/alacritty/vte) — terminal emulator escape-sequence parser
- [notify](https://github.com/notify-rs/notify) — filesystem event watching

## Docs

- **All docs**: [`docs/README.md`](docs/README.md)
- **Plugin API**: [`docs/plugin-api.md`](docs/plugin-api.md) (contract v2 `definePlugin` SDK)
- **Plugin layout & naming**: [`docs/plugin-layout.md`](docs/plugin-layout.md)
- **Plugin migration**: [`docs/plugin-migration-v2.md`](docs/plugin-migration-v2.md)
- **DAP usage**: [`docs/dap-usage.md`](docs/dap-usage.md)
- **Architecture**: [`docs/architecture.md`](docs/architecture.md)
- **Type definitions**: [`plugins/helix.d.ts`](plugins/helix.d.ts)
- **Design records**: [`docs/design/`](docs/design/)
- **Generated command/language docs**: [`book/src/generated/`](book/src/generated/)

## Credits

Upstream [Helix editor](https://github.com/helix-editor/helix) (Kakoune/Neovim-inspired, written in Rust) — all base capability comes from it; this fork adds the JS plugin system, window mode, terminal and debugging enhancements.
