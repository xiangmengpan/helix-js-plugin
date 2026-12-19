//! 调试工作区：有会话时收拢布局；会话结束后恢复布局与主编辑器文档。
//!
//! 不依赖真实 adapter：用内存 transport 造一个 `Client` 塞进 registry，
//! `has_sessions()` 就会成立，后续完全由 core 的 `pump_term_events` 驱动。

use helix_term::application::Application;

use super::*;

/// 造一个不会产生任何 DAP 事件的假会话（内存 duplex）。
fn insert_fake_session(
    app: &mut Application,
) -> anyhow::Result<helix_dap::registry::DebugAdapterId> {
    let registry = &mut app.session.editor.debug_adapters;
    let id = registry.reserve();

    let (client_io, _adapter_io) = tokio::io::duplex(4096);
    let (read, write) = tokio::io::split(client_io);
    let (client, receiver) = helix_dap::Client::streams(
        Box::new(tokio::io::BufReader::new(read)),
        Box::new(write),
        None,
        id,
        None,
    )?;

    let config = helix_core::syntax::config::DebugAdapterConfig {
        name: "fake".to_string(),
        transport: "stdio".to_string(),
        command: String::new(),
        args: Vec::new(),
        port_arg: None,
        default_console: None,
        templates: Vec::new(),
        quirks: Default::default(),
    };
    registry.insert_client(id, client, receiver, &config, true)?;
    Ok(id)
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_session_enters_workspace_and_restores_view() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "AAA\n")?;
    std::fs::write(&b, "BBB\n")?;

    let mut app = AppBuilder::new().with_file(a.as_path(), None).build()?;
    helpers::run_event_loop_until_idle(&mut app).await;

    let original_doc = app
        .session
        .editor
        .views
        .get(app.session.editor.views.focus)
        .doc;

    // 先造一个分屏：进入调试后它应被暂时隐藏，结束时原样回来。
    helpers::pump(&mut app, ":vsplit<ret>").await?;
    let leaves_before = app.compositor.layout_tree().leaf_ids();
    assert_eq!(leaves_before.len(), 2, "分屏后应有两片");

    let id = insert_fake_session(&mut app)?;
    helpers::pump(&mut app, "<esc>").await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        vec![0],
        "有调试会话 ⇒ 布局收拢成单编辑器"
    );

    // 模拟调试器把主编辑器切到另一个文件。
    let debug_doc = app
        .session
        .editor
        .open(&b, helix_view::editor::Action::Replace)?;
    assert_eq!(
        app.session
            .editor
            .views
            .get(app.session.editor.views.focus)
            .doc,
        debug_doc,
        "调试期间主编辑器显示调试源码"
    );

    // 切回原工作区：原分屏/原文档回来（走命令）。
    helpers::pump(&mut app, ":debug-workspace user<ret>").await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        leaves_before,
        "切回 user ⇒ 原分屏回来"
    );
    assert_eq!(
        canonical_doc(&mut app),
        original_doc,
        "切回 user ⇒ 主编辑器恢复原文档"
    );

    // 再切回调试工作区（走 space G w 菜单）。
    helpers::pump(&mut app, "<space>Gw").await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        vec![0],
        "切回 debug ⇒ 调试布局"
    );
    assert_eq!(
        canonical_doc(&mut app),
        debug_doc,
        "切回 debug ⇒ 停止文件回来"
    );

    app.session.editor.debug_adapters.remove_client(id);
    helpers::pump(&mut app, "<esc>").await?;

    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        leaves_before,
        "会话结束 ⇒ 分屏布局恢复"
    );
    assert_eq!(
        canonical_doc(&mut app),
        original_doc,
        "会话结束 ⇒ 主编辑器恢复原文档"
    );

    Ok(())
}

/// 当前 active 树里未被 BufferLeaf 认领的规范 view 的 doc。
fn canonical_doc(app: &mut Application) -> helix_view::DocumentId {
    let claimed = app.compositor.layout_tree().claimed_view_ids();
    app.session
        .editor
        .views
        .views()
        .find(|(view, _)| !claimed.contains(&view.id))
        .map(|(view, _)| view.doc)
        .expect("主编辑器应有一个未认领 view")
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_workspaces_clears_insert_mode() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;

    let mut app = AppBuilder::new().with_file(a.as_path(), None).build()?;
    helpers::run_event_loop_until_idle(&mut app).await;

    let id = insert_fake_session(&mut app)?;
    helpers::pump(&mut app, "<esc>").await?;
    helpers::pump(&mut app, ":debug-workspace user<ret>").await?;

    helpers::pump(&mut app, "i").await?;
    assert_eq!(
        app.session.editor.mode(),
        helix_view::document::Mode::Insert,
        "先在 user 工作区进入 Insert"
    );

    assert!(app
        .compositor
        .switch_to_debug(&mut app.session.editor, None));
    assert_eq!(
        app.session.editor.mode(),
        helix_view::document::Mode::Normal,
        "切换工作区必须退出 Insert"
    );

    app.session.editor.debug_adapters.remove_client(id);
    helpers::pump(&mut app, "<esc>").await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_back_prunes_stale_debug_buffer_leaf() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "AAA\n")?;
    std::fs::write(&b, "BBB\n")?;

    let mut app = AppBuilder::new().with_file(a.as_path(), None).build()?;
    helpers::run_event_loop_until_idle(&mut app).await;

    let id = insert_fake_session(&mut app)?;
    helpers::pump(&mut app, "<esc>").await?;

    // 在 debug 工作区打开 b，并切出一个分屏（BufferLeaf）。
    app.session
        .editor
        .open(&b, helix_view::editor::Action::Replace)?;
    helpers::pump(&mut app, ":vsplit<ret>").await?;
    let split_vid = {
        let tree = app.compositor.layout_tree();
        tree.leaf_ids()
            .into_iter()
            .filter(|id| *id != 0)
            .find_map(|id| tree.view_id_of(id))
    }
    .expect("debug 分屏应有 view");

    // 切回 user，再把 debug 分屏的 view 关掉：debug tree 里留下 stale BufferLeaf。
    helpers::pump(&mut app, ":debug-workspace user<ret>").await?;
    app.session.editor.close(split_vid);

    // 切回 debug：必须先 prune，否则 focus 会指向已删除的 view。
    assert!(app
        .compositor
        .switch_to_debug(&mut app.session.editor, None));
    assert!(
        app.session
            .editor
            .views
            .contains(app.session.editor.views.focus),
        "focus 不能指向已删除的 view"
    );

    app.session.editor.debug_adapters.remove_client(id);
    helpers::pump(&mut app, "<esc>").await?;
    Ok(())
}
