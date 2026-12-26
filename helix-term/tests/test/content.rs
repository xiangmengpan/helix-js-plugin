//! Phase B 内容协议集成测试：pane 关闭 / buffer 保留 / provider 动态键与菜单。

use helix_view::input::parse_macro;
use tokio_stream::wrappers::UnboundedReceiverStream;

#[cfg(windows)]
use crossterm::event::{Event, KeyEvent};
#[cfg(not(windows))]
use termina::event::{Event, KeyEvent};

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn pane_close_keeps_buffer_document_and_x_refuses_buffer() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("content.txt");
    std::fs::write(&file, "hello\nworld\n")?;
    let path = file.clone();
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    pump(&mut app, ":vsplit<ret>").await?;
    assert_ne!(
        app.compositor.layout_tree().active(),
        0,
        "新 BufferLeaf 应聚焦"
    );
    assert_eq!(
        app.compositor.layout_tree().content_kind_of(1),
        Some(helix_term::ui::displayable::ContentKind::Buffer)
    );

    // C-p X：buffer 内容拒绝单独销毁，并提示 :bc。
    pump(&mut app, "<C-p>X").await?;
    let status = app
        .session
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains(":bc"),
        "buffer X 应指向 :bc，实际状态: {status:?}"
    );
    assert!(app
        .session
        .editor
        .documents
        .values()
        .any(|d| d.path() == Some(path.as_path())));

    // C-p x：buffer 不支持隐藏，不应偷偷关掉。
    pump(&mut app, "<esc>").await?;
    pump(&mut app, "<C-p>x").await?;
    assert_eq!(
        app.compositor.layout_tree().active(),
        1,
        "x 不应关闭 buffer 叶"
    );
    let status = status_text(&app);
    assert!(
        status.contains("不支持隐藏"),
        "buffer x 应明确拒绝，实际: {status:?}"
    );

    // C-p q：右 pane 与 leaf 0 共享同一 doc，关闭右 pane 只解除其引用，Document 仍打开。
    pump(&mut app, "q").await?;
    assert_eq!(
        app.compositor.layout_tree().active(),
        0,
        "活动叶回到主编辑器"
    );
    assert!(
        app.session
            .editor
            .documents
            .values()
            .any(|d| d.path() == Some(path.as_path())),
        "共享 doc 关闭 pane 后仍应打开"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn buffer_close_prunes_all_views_and_keeps_layout_valid() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("close.txt");
    std::fs::write(&file, "close me\n")?;
    let path = file.clone();
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    pump(&mut app, ":vsplit<ret>").await?;
    assert_ne!(app.compositor.layout_tree().active(), 0);

    // `:bc` 只关当前 pane 的引用：右 pane 列表清空被回收，左 pane 仍持有同一 doc。
    pump(&mut app, ":bc<ret>").await?;
    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        vec![0],
        ":bc 清空右 pane 后不能留下指向已删除 view 的 BufferLeaf"
    );
    assert_eq!(app.compositor.layout_tree().active(), 0);
    assert!(
        app.session
            .editor
            .documents
            .values()
            .any(|d| d.path() == Some(path.as_path())),
        "左 pane 仍引用 doc，Document 必须保留"
    );

    // 再从左 pane 关闭最后一个引用：Document 才真正移除，leaf 0 得到 scratch。
    pump(&mut app, ":bc<ret>").await?;
    assert!(
        !app.session
            .editor
            .documents
            .values()
            .any(|d| d.path() == Some(path.as_path())),
        ":bc 最后引用移除后 Document 必须从 bufferline 移除"
    );
    assert_eq!(
        app.compositor.layout_tree().leaf_ids(),
        vec![0],
        ":bc 后不能留下指向已删除 view 的 BufferLeaf"
    );
    assert_eq!(app.compositor.layout_tree().active(), 0);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn terminal_pane_x_hides_and_menu_restores() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("term.txt");
    std::fs::write(&file, "term\n")?;
    let term_plugin = repo_plugin("terminal/plugin.js").display().to_string();
    if !std::path::Path::new(&term_plugin).exists() {
        return Ok(());
    }

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>:term<ret>", term_plugin))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    for _ in 0..20 {
        if app.compositor.floating().is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(app.compositor.floating().is_some(), ":term 应打开浮窗");

    let term_type = std::any::type_name::<helix_term::ui::native_terminal::NativeTerminal>();
    // 离开终端输入态，进入 Pane 模式，小写 x 隐藏持久内容（不是销毁）。
    for key_event in parse_macro("<esc><C-p>x")? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    assert!(app.compositor.floating().is_none(), "x 应从布局隐藏浮窗");
    assert!(
        app.compositor.has_component(term_type),
        "持久终端应留在隐藏内容表里"
    );

    // 回到 Normal，打开 ibuffer，过滤到 terminal 行后 Enter 恢复。
    pump(&mut app, "<esc>").await?;
    pump(&mut app, "<space>B").await?;
    pump(&mut app, "/terminal<ret>").await?;
    pump(&mut app, "<ret>").await?;
    let active = app.compositor.layout_tree().active();
    assert_ne!(active, 0, "从主编辑器恢复内容时应新开 pane");
    assert_eq!(
        app.compositor.layout_tree().content_kind_of(active),
        Some(helix_term::ui::displayable::ContentKind::Terminal),
        "ibuffer 应把隐藏终端挂回活动 pane"
    );
    assert!(
        app.compositor.layout_tree().hidden_content_ids().is_empty(),
        "恢复后不应残留 ContentPlaceholder 等隐藏内容"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn hidden_panel_restores_original_side_and_ratio() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("slot.txt");
    std::fs::write(&file, "slot\n")?;
    let plugin_path = dir.path().join("panel-left.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("panel-left", () => {
            __helix_open_surface("panel", { side: "left", size: 20, render: () => ["left panel"] });
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;
    pump(&mut app, ":panel-left<ret>").await?;

    let panel = app.compositor.layout_tree().active();
    assert_ne!(panel, 0, "面板应成为活动 pane");
    let before = app.compositor.layout_tree().dump().tree;
    assert_eq!(before["type"], "split");
    assert_eq!(before["dir"], "h");
    assert_eq!(before["first"]["id"].as_u64(), Some(panel), "面板在左侧");

    // 隐藏后焦点回主编辑器，再恢复必须回到左侧的原比例槽位。
    pump(&mut app, "<C-p>x").await?;
    let hidden = app.compositor.layout_tree().hidden_content_ids();
    assert_eq!(hidden.len(), 1, "面板应进入隐藏内容表");
    app.compositor
        .restore_hidden_content(hidden[0], &mut app.session.editor, None);

    let active = app.compositor.layout_tree().active();
    let after = app.compositor.layout_tree().dump().tree;
    assert_eq!(after["type"], "split", "恢复后应重新形成左右布局");
    assert_eq!(after["dir"], "h");
    assert_eq!(
        after["first"]["id"].as_u64(),
        Some(active),
        "恢复的面板应回到左侧，而不是主编辑器右边"
    );
    let before_ratio = before["ratio"].as_f64().unwrap_or_default();
    let after_ratio = after["ratio"].as_f64().unwrap_or_default();
    assert!(
        (before_ratio - after_ratio).abs() < 0.01,
        "恢复后应保留原比例: before={before_ratio}, after={after_ratio}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn hidden_bottom_panel_restores_as_dock() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("dock.txt");
    std::fs::write(&file, "dock\n")?;
    let plugin_path = dir.path().join("panel-bottom.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("panel-bottom", () => {
            __helix_open_surface("panel", { side: "bottom", rail: true, size: 10, render: () => ["bottom panel"] });
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;
    pump(&mut app, ":panel-bottom<ret>").await?;

    let panel = app.compositor.layout_tree().active();
    assert_ne!(panel, 0, "底部面板应成为活动 pane");
    assert!(app.compositor.layout_tree().is_dock(panel));
    let before = app.compositor.layout_tree().dump().tree;
    assert_eq!(before["type"], "split");
    assert_eq!(before["dir"], "v");
    assert_eq!(before["second"]["id"].as_u64(), Some(panel), "面板在下半");

    pump(&mut app, "<C-p>x").await?;
    let hidden = app.compositor.layout_tree().hidden_content_ids();
    assert_eq!(hidden.len(), 1);
    app.compositor
        .restore_hidden_content(hidden[0], &mut app.session.editor, None);

    let active = app.compositor.layout_tree().active();
    let after = app.compositor.layout_tree().dump().tree;
    assert_eq!(after["type"], "split", "恢复后应重新形成上下布局");
    assert_eq!(after["dir"], "v");
    assert_eq!(
        after["second"]["id"].as_u64(),
        Some(active),
        "恢复的面板应回到下半，而不是主编辑器右边"
    );
    assert!(
        app.compositor.layout_tree().is_dock(active),
        "恢复后应重新标记为 dock"
    );
    let before_ratio = before["ratio"].as_f64().unwrap_or_default();
    let after_ratio = after["ratio"].as_f64().unwrap_or_default();
    assert!(
        (before_ratio - after_ratio).abs() < 0.01,
        "恢复后应保留原比例: before={before_ratio}, after={after_ratio}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_key_and_menu_are_dynamic() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("provider.txt");
    std::fs::write(&file, "provider\n")?;
    let plugin_path = dir.path().join("provider.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("demo-provider", () => helix.echo("provider-ran"));
        helix.register_command("providers", () => helix.echo("p:" + helix.content.providers().length));
        helix.content.register_provider({
            id: "demo",
            title: "演示内容",
            kind: "panel",
            default_key: "g",
            command: "demo-provider",
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    // provider 未加载：C-p g 不应产生任何命令/状态。
    pump(&mut app, "<C-p>g").await?;
    pump(&mut app, "<esc>").await?;
    let area = app.compositor.area();
    let before = render_rows(&mut app, area).pop().unwrap_or_default();
    assert!(!before.contains("provider-ran"));

    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;
    pump(&mut app, ":providers<ret>").await?;
    let status = app
        .session
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("p:1"),
        "provider 应已注册，实际: {status:?}"
    );
    pump(&mut app, ":demo-provider<ret>").await?;
    let status = app
        .session
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("provider-ran"),
        "命令应可运行，实际: {status:?}"
    );

    pump(&mut app, "<C-p>g").await?;
    let status = app
        .session
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("provider-ran"),
        "provider 的 default_key 应运行命令，实际状态: {status:?}"
    );
    pump(&mut app, "<esc>").await?;

    // `space p` provider 菜单也能列出并运行 provider。
    pump(&mut app, "<space>p").await?;
    pump(&mut app, "<ret>").await?;
    let status = app
        .session
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("provider-ran"),
        "provider 菜单选择后应运行命令，实际状态: {status:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn no_filetree_plugin_means_no_core_g_key() -> anyhow::Result<()> {
    let mut app = AppBuilder::new().build()?;
    // 未加载 filetree 时核心不得硬编码 C-p g；不应打开面板。
    pump(&mut app, "<C-p>g").await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids(), vec![0]);
    assert_eq!(
        app.compositor.pane_mode(),
        helix_term::compositor::PaneMode::Pane
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn js_content_snapshot_and_guarded_writes() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("js-content.txt");
    std::fs::write(&file, "js content\n")?;
    let plugin_path = dir.path().join("content-check.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("content-read", () => {
            const focused = helix.pane.list().find((p) => p.focused);
            const pane = helix.pane.content(focused.id);
            const editor = helix.pane.content(0);
            const all = helix.content.list({ includeBuffers: true });
            const desc = helix.content.describe(pane.content_id);
            const buf = helix.content.buffer(pane.content_id);
            const current = helix.buffer.current_ref();
            helix.echo(
                "pc:" + pane.content_kind +
                " ec:" + editor.content_kind +
                " n:" + all.length +
                " same:" + (desc.id === pane.content_id) +
                " sb:" + (buf && current && buf.id === current.id)
            );
        });
        helix.register_command("content-close-editor", () => {
            const editor = helix.pane.content(0);
            helix.content.close(editor.content_id);
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, ":vsplit<ret>").await?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;
    pump(&mut app, ":content-read<ret>").await?;
    let status = app
        .session
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("pc:buffer")
            && status.contains("ec:editor")
            && status.contains("n:2")
            && status.contains("sb:true"),
        "pane/content 快照字段不对，实际: {status:?}"
    );

    pump(&mut app, ":content-close-editor<ret>").await?;
    let status = app
        .session
        .editor
        .status_msg
        .as_ref()
        .map(|(text, _)| text.to_string())
        .unwrap_or_default();
    assert!(
        status.contains("主编辑器内容不能销毁"),
        "content.close(editor) 应被拒绝，实际: {status:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn editor_content_resolves_current_buffer() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("editor-buffer.txt");
    std::fs::write(&file, "editor buffer\n")?;
    let plugin_path = dir.path().join("editor-buffer.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("editor-buffer-check", () => {
            const editor = helix.pane.content(0);
            const desc = helix.content.describe(editor.content_id);
            const buf = helix.content.buffer(editor.content_id);
            const current = helix.buffer.current_ref();
            helix.echo(
                "kind:" + editor.content_kind +
                " vid:" + (desc.view_id !== null) +
                " buf:" + (buf !== null) +
                " eq:" + (!!buf && !!current && buf.id === current.id)
            );
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;
    pump(&mut app, ":editor-buffer-check<ret>").await?;

    let status = status_text(&app);
    assert!(
        status.contains("kind:editor")
            && status.contains("vid:true")
            && status.contains("buf:true")
            && status.contains("eq:true"),
        "主编辑器内容应暴露当前文本视图并可解析到当前 buffer，实际: {status:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn js_pane_set_content_restores_hidden_terminal() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("set-content.txt");
    std::fs::write(&file, "set content\n")?;
    let term_plugin = repo_plugin("terminal/plugin.js").display().to_string();
    if !std::path::Path::new(&term_plugin).exists() {
        return Ok(());
    }
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>:term<ret>", term_plugin),
    )
    .await?;
    for _ in 0..20 {
        if app.compositor.floating().is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(app.compositor.floating().is_some(), ":term 应打开浮窗");

    pump(&mut app, "<esc><C-p>x").await?;
    assert!(app.compositor.floating().is_none());
    let hidden = app
        .compositor
        .layout_tree()
        .hidden_content_ids()
        .into_iter()
        .find(|id| {
            app.compositor
                .layout_tree()
                .contents()
                .get(*id)
                .is_some_and(|entry| {
                    entry.kind == helix_term::ui::displayable::ContentKind::Terminal
                })
        })
        .expect("终端应留在隐藏内容表");

    pump(&mut app, "<esc>:vsplit<ret>").await?;
    let pane = app.compositor.layout_tree().active();
    assert_ne!(pane, 0);

    let plugin_path = dir.path().join("restore-term.js");
    std::fs::write(
        &plugin_path,
        format!(
            r#"
            helix.register_command("restore-term", () => {{
                helix.pane.set_content({pane}, {{ id: {} }});
            }});
            "#,
            hidden.as_u64()
        ),
    )?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", plugin_path.display()),
    )
    .await?;
    pump(&mut app, ":restore-term<ret>").await?;
    pump(&mut app, "<esc>").await?;
    assert_eq!(
        app.compositor.layout_tree().content_kind_of(pane),
        Some(helix_term::ui::displayable::ContentKind::Terminal),
        "pane.set_content 应把隐藏终端挂回 pane"
    );
    Ok(())
}

/// `pane.set_buffer`：把 leaf0 的 buffer A 放回第二个 pane（原本显示 B）。
///
/// 断言同一 `DocumentId` 由两个不同 View / BufferLeaf 显示（不是共享 ContentId），
/// 重复调用是同 buffer 的 no-op，关闭 pane 后不留下悬空 View。
#[tokio::test(flavor = "multi_thread")]
async fn pane_set_buffer_shows_same_document_in_two_views() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file_a = dir.path().join("shared-a.txt");
    std::fs::write(&file_a, "AAA\n")?;
    let file_b = dir.path().join("shared-b.txt");
    std::fs::write(&file_b, "BBB\n")?;
    let mut app = AppBuilder::new().with_file(file_a.clone(), None).build()?;

    let plugin = dir.path().join("shared-buffer.js");
    std::fs::write(
        &plugin,
        r#"
        globalThis.aRef = null;
        helix.register_command("grab-a", () => {
            globalThis.aRef = helix.buffer.current_ref();
        });
        helix.register_command("show-a", () => {
            const target = helix.pane.list().find((p) => p.focused)?.id;
            const ok = helix.pane.set_buffer(target, globalThis.aRef);
            helix.echo("set:" + ok + " pane:" + target);
        });
        "#,
    )?;
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;

    // 记录 A 的稳定引用；再切出两个 BufferLeaf：pane1=A，pane2 稍后切到 B。
    pump(&mut app, ":grab-a<ret>").await?;
    pump(&mut app, ":vsplit<ret>").await?;
    let first_leaf = app.compositor.layout_tree().active();
    assert_ne!(first_leaf, 0, "第一次 vsplit 后活动叶应为 BufferLeaf");
    pump(&mut app, ":vsplit<ret>").await?;
    let pane = app.compositor.layout_tree().active();
    assert_ne!(pane, first_leaf, "第二次 vsplit 应得到另一个 BufferLeaf");
    pump(&mut app, &format!(":open {}<ret>", file_b.display())).await?;

    let doc_a = app
        .session
        .editor
        .documents
        .iter()
        .find(|(_, doc)| doc.path() == Some(file_a.as_path()))
        .map(|(id, _)| *id)
        .expect("A 应仍打开");
    let first_view = app
        .compositor
        .layout_tree()
        .view_id_of(first_leaf)
        .expect("pane1 应为 BufferLeaf");
    let view_b = app
        .compositor
        .layout_tree()
        .view_id_of(pane)
        .expect("pane2 应为 BufferLeaf");
    assert_eq!(app.session.editor.views.get(first_view).doc, doc_a);
    assert_ne!(
        app.session.editor.views.get(view_b).doc,
        doc_a,
        "目标 pane 应已切到 B"
    );

    // 把 A 放回目标 pane：应新建 View，但复用同一个 Document。
    pump(&mut app, ":show-a<ret>").await?;
    let status = status_text(&app);
    assert!(status.contains("set:true"), "set_buffer 未成功: {status:?}");

    let first_view_after = app
        .compositor
        .layout_tree()
        .view_id_of(first_leaf)
        .expect("pane1 仍应为 BufferLeaf");
    let view_a2 = app
        .compositor
        .layout_tree()
        .view_id_of(pane)
        .expect("目标 pane 应换成 BufferLeaf");
    assert_eq!(first_view_after, first_view, "另一个 pane 的 View 不应变化");
    assert_ne!(first_view_after, view_a2, "两个 pane 必须是独立 View");
    assert_eq!(
        app.session.editor.views.get(first_view_after).doc,
        app.session.editor.views.get(view_a2).doc,
        "两个 BufferLeaf 的 View 应指向同一个 Document"
    );
    assert_eq!(
        app.session.editor.views.get(view_a2).doc,
        doc_a,
        "目标 pane 应显示 A 的同一 Document"
    );
    assert_ne!(
        app.compositor
            .layout_tree()
            .content_id_of(first_leaf)
            .expect("pane1 content"),
        app.compositor
            .layout_tree()
            .content_id_of(pane)
            .expect("pane2 content"),
        "不共享 ContentId：每个 pane 自己的 BufferLeaf"
    );
    assert!(
        !app.session
            .editor
            .documents
            .values()
            .any(|doc| doc.path() == Some(file_b.as_path())),
        "未被其他 pane 引用的未修改 B 应随旧 view 回收销毁"
    );

    // 再次调用：同 buffer 已在目标 pane ⇒ no-op，不新增 View。
    pump(&mut app, ":show-a<ret>").await?;
    assert_eq!(
        app.compositor.layout_tree().view_id_of(pane),
        Some(view_a2),
        "重复 set_buffer 不应重建 View"
    );
    assert_eq!(
        app.session.editor.views.views().count(),
        3,
        "主编辑器 + 两个 BufferLeaf，各一个 View（无悬空/重复 view）"
    );

    // 清理：关闭目标 pane，A 仍由 pane1 显示；B 已在替换旧 view 时回收。
    pump(&mut app, "<esc><C-p>q").await?;
    assert_eq!(app.compositor.layout_tree().leaf_ids(), vec![0, first_leaf]);
    assert_eq!(
        app.session.editor.views.views().count(),
        2,
        "关闭 pane 后不能留下悬空 View"
    );
    assert!(
        app.session
            .editor
            .documents
            .values()
            .any(|doc| doc.path() == Some(file_a.as_path())),
        "A 应仍在 bufferline"
    );
    assert!(
        !app.session
            .editor
            .documents
            .values()
            .any(|doc| doc.path() == Some(file_b.as_path())),
        "B 已在替换旧 view 时回收"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn binary_file_open_is_rejected_without_corrupting_other_pane() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let text = dir.path().join("safe.txt");
    std::fs::write(&text, "safe text line\n")?;
    let binary = dir.path().join("blob.bin");
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"\x7fELF\x00\x1b[31mBAD\x1b[2J\x1b[H");
    bytes.extend_from_slice(&[0u8; 32]);
    bytes.extend_from_slice(&[0x01, 0x02, 0x03, 0x1b, 0x00, 0xff, 0xfe]);
    std::fs::write(&binary, bytes)?;

    let mut app = AppBuilder::new().with_file(&text, None).build()?;
    pump(&mut app, ":vsplit<ret>").await?;
    pump(&mut app, &format!(":open {}<ret>", binary.display())).await?;

    let status = status_text(&app).to_lowercase();
    assert!(
        status.contains("binary"),
        "打开二进制文件应给出明确提示，实际: {status:?}"
    );
    assert!(
        !app.session
            .editor
            .documents
            .values()
            .any(|doc| doc.path() == Some(binary.as_path())),
        "二进制文件不应被加载成文本 buffer"
    );
    let rows = render_rows(&mut app, helix_view::graphics::Rect::new(0, 0, 100, 24));
    let rendered = rows.join("\n");
    assert!(
        rendered.contains("safe text line"),
        "另一个 pane 的文本内容应保持可见: {rendered:?}"
    );
    assert!(
        !rendered.contains('\u{1b}'),
        "渲染结果不应包含原始 ESC 控制字符: {rendered:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn control_chars_in_text_are_rendered_safely() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("esc.txt");
    std::fs::write(&file, "hello world padding \x1b[31mRED\x1b[0m\n")?;
    let mut app = AppBuilder::new().with_file(&file, None).build()?;
    pump(&mut app, ":vsplit<ret>").await?;
    let rows = render_rows(&mut app, helix_view::graphics::Rect::new(0, 0, 100, 24));
    let rendered = rows.join("\n");
    assert!(
        !rendered.contains('\u{1b}'),
        "ESC 不应原样进入终端屏幕缓冲: {rendered:?}"
    );
    assert!(
        rendered.contains('\u{241b}'),
        "ESC 应显示为可见控制字符占位: {rendered:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn content_focus_and_blur_fire_once_per_switch() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("focus.txt");
    std::fs::write(&file, "focus\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;

    let plugin = dir.path().join("focus-events.js");
    std::fs::write(
        &plugin,
        r#"
        globalThis.focusLog = [];
        helix.on("content-focus", (_doc, ev) => {
            globalThis.focusLog.push("f:" + ev.kind);
        });
        helix.on("content-blur", (_doc, ev) => {
            globalThis.focusLog.push("b:" + ev.kind);
        });
        helix.register_command("focus-log", () => {
            helix.echo(globalThis.focusLog.join(","));
        });
        "#,
    )?;
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;

    pump(&mut app, ":vsplit<ret>").await?;
    assert_ne!(app.compositor.layout_tree().active(), 0);
    pump(&mut app, "<C-p>h").await?;
    assert_eq!(app.compositor.layout_tree().active(), 0);
    pump(&mut app, "<C-p>").await?;
    pump(&mut app, ":focus-log<ret>").await?;

    let status = status_text(&app);
    assert!(
        status.contains("b:editor,f:buffer,b:buffer,f:editor"),
        "焦点切换应各触发一次 blur/focus，实际: {status:?}"
    );
    Ok(())
}
