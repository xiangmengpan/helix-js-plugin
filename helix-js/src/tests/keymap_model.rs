//! `helix.keymap.*` 的 Phase 4 测试：快照展平、lookup、layers、owner。

use super::*;

fn ctx() -> CommandContext {
    CommandContext {
        docs: vec![],
        path: None,
        text: String::new(),
        cursor: (0, 0),
        selection: ((0, 0), (0, 0)),
    }
}

fn cache_keymaps() {
    let json = r#"{"entries":[
        {"mode":"normal","keys":"g","kind":"node","label":"goto"},
        {"mode":"normal","keys":"gg","kind":"command","command":"goto_file_start"},
        {"mode":"normal","keys":"x","kind":"command","command":"extend_line_below"},
        {"mode":"normal","keys":"Z","kind":"command","command":"plugin-cmd","owner":"demo"},
        {"mode":"insert","keys":"j","kind":"command","command":"insert_newline"}
    ]}"#;
    crate::host::with_state_or_init(|st| crate::state::cache_keymaps(st, json));
}

#[test]
fn keymap_list_lookup_and_layers() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache_keymaps();
    load_script(
        r#"
    helix.register_command("keymap-check", () => {
        const list = helix.keymap.list("normal");
        const all = helix.keymap.list();
        const x = helix.keymap.lookup("normal", "x");
        const node = helix.keymap.lookup("normal", "g");
        const gg = helix.keymap.lookup("normal", ["g", "g"]);
        const missing = helix.keymap.lookup("normal", "nope");
        const layers = helix.keymap.layers("normal");
        const base = layers.find((layer) => layer.name === "base");
        const demo = layers.find((layer) => layer.name === "plugin:demo");
        helix.echo(
            "normal:" + list.length +
            " all:" + all.length +
            " x:" + x.command +
            " node:" + node.kind + "/" + node.label +
            " gg:" + gg.command +
            " missing:" + missing +
            " base:" + base.entries + "/" + base.source +
            " demo:" + demo.entries + "/" + demo.source + "/" + demo.owner
        );
    });
    "#,
    )
    .unwrap();
    assert!(crate::host::with_state_or_init(|st| run_command(st, "keymap-check", &ctx())).unwrap());
    assert_eq!(
        take_messages()[0],
        "normal:4 all:5 x:extend_line_below node:node/goto gg:goto_file_start missing:null base:2/native demo:1/plugin/demo"
    );
}

#[test]
fn keymap_rejects_bad_mode_and_empty_keys() {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    init();
    cache_keymaps();
    load_script(
        r#"
    let badMode = false;
    try { helix.keymap.list("visual"); } catch { badMode = true; }
    let empty = false;
    try { helix.keymap.lookup("normal", ""); } catch { empty = true; }
    helix.register_command("keymap-check-bad", () => {
        helix.echo("badMode:" + badMode + " empty:" + empty);
    });
    "#,
    )
    .unwrap();
    assert!(
        crate::host::with_state_or_init(|st| run_command(st, "keymap-check-bad", &ctx())).unwrap()
    );
    assert_eq!(take_messages()[0], "badMode:true empty:true");
}
