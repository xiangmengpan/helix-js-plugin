use super::*;

/// ②-3 前置:把面板当前的**存放位置**与两条**陈旧路径**钉住。
///
/// 现状(2026-09-11 实测):`open_panel` 已经走布局树(rail:true → rail 叶子;
/// 否则 → 普通叶子),`close_panel` 也在树上找。但 `remove_panel` / `set_panel_side`
/// 仍查 `compositor.layers` —— 面板不在那儿,所以**恒失败**(死路径)。
/// 后果:`move_panel` 永遠报 "no panel with id",且无任何测试覆盖。
///
/// 这两个测试就是 ②-3 的验收开关:删掉死路径、修好 move_panel 后,
/// 它们会失败 —— 那时应改成断言新行为,而不是删掉了事。
#[tokio::test(flavor = "multi_thread")]
async fn panel_lives_in_layout_tree_not_layers() -> anyhow::Result<()> {
    let mut app = AppBuilder::new().build()?;
    let side = helix_term::ui::plugin_panel::PanelSide::Left;
    let leaf = app
        .compositor
        .register_panel(
            helix_term::ui::PluginPanel::new(7, side, false),
            side,
            20,
            None,
        )
        .expect("register_panel 应返回叶子 id");

    // 在布局树里(rail 叶子),不在 compositor.layers
    assert!(
        app.compositor
            .layout_tree()
            .find_leaf_id::<helix_term::ui::PluginPanel>(|_| true)
            .is_some(),
        "面板应在布局树里"
    );
    assert!(
        app.compositor.layout_tree().is_rail(leaf),
        "rail:true → rail 叶子"
    );
    Ok(())
}

/// ②-3 收尾:`move_panel` 现在**真的能用**。
/// 旧实现(`set_panel_side` 查 `compositor.layers`)恒失败,`move_panel` 永远报
/// "no panel with id";面板其实住在布局树里。现在改走树:rail 换边 = 取出组件 →
/// 按新边重新注册(并保住宽度比例)。
#[tokio::test(flavor = "multi_thread")]
async fn rail_panel_can_move_to_other_side() -> anyhow::Result<()> {
    use helix_term::ui::plugin_panel::PanelSide;
    let mut app = AppBuilder::new().build()?;
    let leaf = app
        .compositor
        .register_panel(
            helix_term::ui::PluginPanel::new(7, PanelSide::Left, false),
            PanelSide::Left,
            20,
            None,
        )
        .expect("register_panel 应返回叶子 id");
    assert!(app.compositor.layout_tree().is_rail(leaf));
    let ratio_before = app
        .compositor
        .layout_tree()
        .rail_ratio()
        .expect("rail 有比例");

    assert!(
        app.compositor.set_panel_side(7, PanelSide::Right, None),
        "rail 面板换边应成功(旧实现在这里恒 false)"
    );

    let dump = app.compositor.layout_tree().dump();
    assert_eq!(
        dump.leafs.iter().filter(|l| l.rail).count(),
        1,
        "仍恰一条 rail"
    );
    assert_eq!(dump.leafs.len(), 2, "rail + 编辑器");
    // 宽度比例保住(经 1.0-ratio 往返,用容差比 f32 精确相等)
    let ratio_after = app
        .compositor
        .layout_tree()
        .rail_ratio()
        .expect("rail 有比例");
    assert!(
        (ratio_after - ratio_before).abs() < 1e-4,
        "换边保住宽度比例({ratio_before} -> {ratio_after})"
    );

    // 非 rail 面板(普通叶分裂)不支持换边 —— 明确拒绝而不是静默失败
    let plain = app.compositor.split_leaf_with_ratio(
        helix_term::ui::layout::SplitDir::V,
        false,
        10,
        Box::new(helix_term::ui::PluginPanel::new(
            9,
            PanelSide::Bottom,
            false,
        )),
        None,
    );
    if let Some(plain) = plain {
        assert!(
            !app.compositor.set_panel_side(9, PanelSide::Right, None),
            "非 rail 面板不支持换边"
        );
        let _ = plain;
    }
    Ok(())
}

use helix_view::current_ref;

#[tokio::test(flavor = "multi_thread")]
async fn plugin_panel_open_edit_close() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("panel.txt");
    std::fs::write(&file, "hello\n")?;
    let plugin_path = dir.path().join("panel.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("panel-demo", () => {
            __helix_open_surface("panel", { side: "right", size: 20, render: () => ["== panel ==", "content"] });
        });
        "#,
    )?;

    let panel_type = std::any::type_name::<helix_term::ui::PluginPanel>();

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                None,
            ),
            (
                Some(":panel-demo<ret>"),
                Some(&|app| {
                    assert!(app.compositor.has_component(panel_type), "panel open");
                }),
            ),
            // 面板不拦截按键：事件穿透 → i 进 insert、x 插入、esc 回 normal，文档应变化
            (
                Some("ix<esc>"),
                Some(&|app| {
                    let (_, doc) = current_ref!(app.session.editor);
                    assert_eq!(doc.text().to_string(), "xhello\n", "typed while panel open");
                }),
            ),
            (
                Some(":panel-close<ret>"),
                Some(&|app| {
                    assert!(!app.compositor.has_component(panel_type), "panel closed");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

/// §7.1 端到端:`layout-change` 的实参形状**恒定** `(kind|null, doc)`。
/// 面板开合走 `sync_layout_cache` 的**不带种类**路径(40 处调用点里 30 处如此)——
/// 旧实现在这条路径上只传 `[doc]` ⇒ `(kind) => …` 的插件会静默把 doc 当 kind。
///
/// 观察点用**写文件**而不是 `helix.echo`:echo 会在命令边界被 drain 进状态栏,
/// 断言时已取不到(第一版就踩了这个 ⇒ "实得 []")。
#[tokio::test(flavor = "multi_thread")]
async fn layout_change_args_shape_end_to_end() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "one\n")?;
    let marker = dir.path().join("shape.txt");
    let plugin_path = dir.path().join("lc.js");
    std::fs::write(
        &plugin_path,
        format!(
            r#"
        // 测试夹具:fail-closed 之后,脚本必须声明它用的能力(否则被拒)
        helix.plugin("test-fixture", {{ deps: [], permissions: {{ process: true, fs_read: true, fs_write: true }} }});


        helix.on("layout-change", (kind, doc) => {{
            const k = kind === null ? "null" : (typeof kind === "string" ? "str" : "BAD-KIND:" + typeof kind);
            const d = (doc && typeof doc === "object") ? "doc" : "BAD-DOC:" + typeof doc;
            helix.write_file("{}", "lc-shape " + k + " " + d);
        }});
        helix.register_command("lc-open", () => {{
            __helix_open_surface("panel", {{ side: "right", size: 20, render: () => ["== panel =="] }});
        }});
        "#,
            js_path(&marker)
        ),
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                None,
            ),
            (Some(":lc-open<ret>"), None),
            (
                Some("<esc>"),
                Some(&|_app| {
                    let got = std::fs::read_to_string(&marker).unwrap_or_default();
                    assert!(
                        !got.is_empty(),
                        "面板开合应触发 layout-change(观察文件为空 ⇒ 事件没发)"
                    );
                    assert!(
                        got.ends_with(" doc") && !got.contains("BAD"),
                        "形状必须是 (kind|null, doc);实得 {got:?}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// 回归：**非模态面板不得在 insert 模式下抢键**（filetree 打开时按 `i` 光标"漂移"）。
///
/// 实测症状：面板是活动叶子时 `i` 进 insert 正常，但 `Esc` 被面板的 `esc: "blur"`
/// 兜底吃掉 ⇒ 编辑器**卡在 insert**；用户再按 `i` 就把 "i" 真插进文档（看起来像光标漂移）。
/// 同理，树上的 `j`/`k` 也会吃掉本该输入的字符。
///
/// 修法两处：`PluginPanel::handle_event` 在 insert 且无节点持焦点时整体让路；
/// `Compositor` 的 Esc-blur 兜底在 insert 模式下不生效（insert 的 Esc 属于编辑器）。
#[tokio::test(flavor = "multi_thread")]
async fn panel_yields_to_insert_mode() -> anyhow::Result<()> {
    use helix_view::{current_ref, document::Mode};

    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("readme.md"), "abc\ndef\n")?;
    let src = std::fs::read_to_string(repo_plugin("filetree/plugin.js"))?;
    let plugin = dir.path().join("filetree.js");
    std::fs::write(&plugin, src)?;
    copy_repo_plugin_lib(dir.path(), "filetree")?;
    let mut app = AppBuilder::new()
        .with_file(dir.path().join("readme.md"), None)
        .build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;
    pump(&mut app, ":filetree<ret>").await?;
    assert_ne!(
        app.compositor.layout_tree().active(),
        0,
        "`:filetree` 应把焦点交给面板（本用例的前提）"
    );

    // ① `i` 进 insert；`Esc` 必须回 normal（不能被面板的 blur 兜底吃掉）
    pump(&mut app, "i").await?;
    assert_eq!(app.session.editor.mode(), Mode::Insert, "`i` 进 insert");
    pump(&mut app, "<esc>").await?;
    assert_eq!(
        app.session.editor.mode(),
        Mode::Normal,
        "Esc 必须离开 insert（早先被面板吃掉 ⇒ 卡在 insert）"
    );

    // ② insert 里打 `jk` 是正文，不是树上/下移
    pump(&mut app, "ijk").await?;
    let text = {
        let (_v, doc) = current_ref!(app.session.editor);
        doc.text().to_string()
    };
    assert_eq!(text, "jkabc\ndef\n", "insert 模式下面板不该消费 j/k");
    Ok(())
}

/// 回归：面板聚焦 + insert 模式时，**终端光标必须仍然画在编辑器里**。
///
/// `[editor.cursor-shape] insert = "bar"` 的 bar 光标**只能**由终端光标画（block 光标才在
/// 缓冲区内手绘）。`LayoutTree::cursor` 早先只问**活动叶子**——面板聚焦 ⇒ `PluginPanel`
/// 没有光标 ⇒ `(None, Hidden)` ⇒ 打字时屏幕上根本没有光标（用户视角："光标漂移/不跟手"）。
/// 现在活动叶子没光标时按"主编辑器优先"退到第一个有光标的叶子。
#[tokio::test(flavor = "multi_thread")]
async fn bar_cursor_stays_in_editor_when_panel_is_focused() -> anyhow::Result<()> {
    use helix_view::graphics::{CursorKind, Rect};

    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("readme.md"), "abc\ndef\n")?;
    let src = std::fs::read_to_string(repo_plugin("filetree/plugin.js"))?;
    let plugin = dir.path().join("filetree.js");
    std::fs::write(&plugin, src)?;
    copy_repo_plugin_lib(dir.path(), "filetree")?;

    let mut config = test_config();
    // 用户配置就是 insert = "bar"（`CursorShapeConfig` 只有 Deserialize ⇒ 从 JSON 构造）
    config.editor.cursor_shape = serde_json::from_str(r#"{"insert":"bar"}"#)?;
    let mut app = AppBuilder::new()
        .with_file(dir.path().join("readme.md"), None)
        .with_config(config)
        .build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;
    pump(&mut app, ":filetree<ret>").await?;
    assert_ne!(
        app.compositor.layout_tree().active(),
        0,
        "面板应是活动叶子（本用例的前提）"
    );

    pump(&mut app, "i").await?;
    let (pos, kind) = app
        .compositor
        .cursor(Rect::new(0, 0, 120, 30), &app.session.editor);
    assert!(
        pos.is_some(),
        "insert 模式下光标必须落在编辑器里（面板聚焦也不例外）"
    );
    assert_eq!(kind, CursorKind::Bar, "insert 模式应是 bar 光标");
    Ok(())
}
