use super::*;

use helix_core::diagnostic::Severity;
use helix_term::application::Application;
use helix_term::ui;
use helix_view::current_ref;

#[tokio::test(flavor = "multi_thread")]
async fn plugin_load_and_run_command() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test_plugin.js");
    std::fs::write(
        &path,
        r#"
        helix.register_command("hello", (ctx) => {
            helix.echo("cursor: " + ctx.cursor.row + "," + ctx.cursor.col);
        });
        "#,
    )?;

    test_key_sequences(
        &mut AppBuilder::new().build()?,
        vec![
            (Some(&format!(":plugin-load {}<ret>", path.display())), None),
            (
                Some(":hello<ret>"),
                Some(&|app| {
                    let (status, severity) = app.session.editor.get_status().unwrap();
                    assert_eq!(*severity, Severity::Info, "status: {status}");
                    assert_eq!(status.as_ref(), "cursor: 0,0");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_popup_open_and_close() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("popup_plugin.js");
    std::fs::write(
        &path,
        r#"
        helix.register_command("showbox", () => {
            __helix_open_surface("popup", {
                render: () => ["╔═ box ═╗", "║  hi   ║", "╚═══════╝"],
                onKey: (key) => key.name === "Esc" ? "close" : "handled",
                onClose: () => helix.echo("box closed"),
            });
        });
        "#,
    )?;

    // 弹窗图层实际类型是 Popup<PluginPopup>，且测试断言回调只能拿到 &Application，
    // 故用 has_component(type_name) 断言存在/消失（find 需要 &mut 且无法降级到内容类型）。
    let popup_type = std::any::type_name::<ui::Popup<ui::PluginPopup>>();

    test_key_sequences(
        &mut AppBuilder::new().build()?,
        vec![
            (Some(&format!(":plugin-load {}<ret>", path.display())), None),
            (
                Some(":showbox<ret>"),
                Some(&|app| {
                    assert!(
                        app.compositor.has_component(popup_type),
                        "popup layer should be open after :showbox"
                    );
                }),
            ),
            (
                Some("<esc>"),
                Some(&|app| {
                    assert!(
                        !app.compositor.has_component(popup_type),
                        "popup layer should close on Esc"
                    );
                    let (status, severity) = app.session.editor.get_status().unwrap();
                    assert_eq!(*severity, Severity::Info, "status: {status}");
                    assert_eq!(status.as_ref(), "box closed");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

/// `helix.close_popup(id)`:**主动关闭**与 onKey 返回 "close" 等价(B2 后半)。
///
/// 断言点:①打开后层存在;②JS 命令关它 → 层消失且 `onClose` 被调用;
/// ③**重复关闭幂等**(不 panic、不误关别的层)。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_close_popup_by_id() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("closepopup.js");
    std::fs::write(
        &path,
        r#"
        let box_id = null;
        helix.register_command("show-box2", () => {
            box_id = __helix_open_surface("popup", {
                render: () => ["box2"],
                onClose: () => helix.echo("box2 closed"),
            });
        });
        helix.register_command("close-box2", () => helix.close_popup(box_id));
        helix.register_command("close-box2-again", () => helix.close_popup(box_id));
        "#,
    )?;

    let popup_type = std::any::type_name::<ui::Popup<ui::PluginPopup>>();
    test_key_sequences(
        &mut AppBuilder::new().build()?,
        vec![
            (Some(&format!(":plugin-load {}<ret>", path.display())), None),
            (
                Some(":show-box2<ret>"),
                Some(&|app| {
                    assert!(app.compositor.has_component(popup_type), "层应已打开");
                }),
            ),
            (
                Some(":close-box2<ret>"),
                Some(&|app| {
                    assert!(
                        !app.compositor.has_component(popup_type),
                        "helix.close_popup 必须移除层"
                    );
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "box2 closed", "onClose 必须被调用");
                }),
            ),
            (
                Some(":close-box2-again<ret>"),
                Some(&|app| {
                    assert!(!app.compositor.has_component(popup_type), "重复关闭应幂等");
                    assert!(!app.session.editor.is_err(), "重复关闭不应报错");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_popup_size_smoke() -> anyhow::Result<()> {
    // 冒烟：open_popup 的 width/height/position 选项不能使弹窗打开失败
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("sz.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("sizepopup.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("size-popup", () => {
            __helix_open_surface("popup", { render: () => ["line1", "line2", "line3"], width: 20, height: 4, position: { row: 2, col: 3 } });
        });
        "#,
    )?;

    let popup_type = std::any::type_name::<ui::Popup<ui::PluginPopup>>();

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                None,
            ),
            (
                Some(":size-popup<ret>"),
                Some(&|app| {
                    assert!(
                        app.compositor.has_component(popup_type),
                        "popup open with size/position options"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

/// 任务 9 remove(layer) 修复的针对性守卫（M4 叠层弹窗落地前固化）：
/// 两层不同 layer 的 plugin popup 叠开，上层对某键返回 "ignore"（事件冒泡到下层），
/// 下层 onKey 对该键返回 "close" → 断言只移除下层自身（按 layer 名），上层保留且继续响应。
/// 回归前的 pop() 实现会把栈顶（上层）误弹掉。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_popup_layer_close_removes_only_own() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("layers.js");
    std::fs::write(
        &path,
        r#"
        helix.register_command("layers", () => {
            // 下层 layer-a：x/Esc → close
            __helix_open_surface("popup", {
                layer: "layer-a", width: 30, height: 8, position: { row: 2, col: 2 },
                render: () => ["LOWER"],
                onKey: (key) => (key.name === "x" || key.name === "Esc") ? "close" : "handled",
                onClose: () => helix.echo("lower-closed"),
            });
            // 上层 layer-b：y → echo（证明活着且在最上）；Esc → close；其余 ignore（放行冒泡到下层）
            __helix_open_surface("popup", {
                layer: "layer-b", width: 30, height: 8, position: { row: 4, col: 4 },
                render: () => ["UPPER"],
                onKey: (key) => {
                    if (key.name === "y") { helix.echo("upper-alive"); return "handled"; }
                    if (key.name === "Esc") return "close";
                    return "ignore";
                },
                onClose: () => helix.echo("upper-closed"),
            });
        });
        "#,
    )?;

    let popup_type = std::any::type_name::<ui::Popup<ui::PluginPopup>>();
    let assert_status = |app: &Application, want: &str| {
        let (status, severity) = app.session.editor.get_status().unwrap();
        assert_eq!(*severity, Severity::Info, "status: {status}");
        assert_eq!(status.as_ref(), want, "status 应为 {want}");
    };

    test_key_sequences(
        &mut AppBuilder::new().build()?,
        vec![
            (Some(&format!(":plugin-load {}<ret>", path.display())), None),
            (
                Some(":layers<ret>"),
                Some(&|app| {
                    assert!(
                        app.compositor.has_component(popup_type),
                        "两层弹窗打开后应有 Popup 层"
                    );
                }),
            ),
            // x：上层 ignore → 冒泡到下层 → 下层按 layer 名移除自身
            (
                Some("x"),
                Some(&|app| {
                    assert_status(app, "lower-closed");
                    assert!(
                        app.compositor.has_component(popup_type),
                        "下层关闭后上层仍在"
                    );
                }),
            ),
            // y：若上层被误弹（旧 pop() 行为）此键会落到下层且不 echo → 断言失败
            (
                Some("y"),
                Some(&|app| {
                    assert_status(app, "upper-alive");
                    assert!(
                        app.compositor.has_component(popup_type),
                        "上层弹窗应保留并响应"
                    );
                }),
            ),
            // Esc：上层自己关，全部清空
            (
                Some("<esc>"),
                Some(&|app| {
                    assert_status(app, "upper-closed");
                    assert!(
                        !app.compositor.has_component(popup_type),
                        "上层 Esc 关闭后应无弹窗残留"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_bufferline_icons() -> anyhow::Result<()> {
    // 验证 bufferline 图标钩子真的渲染进标签栏
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.rs");
    let b = dir.path().join("b.py");
    std::fs::write(&a, "fn main() {}\n")?;
    std::fs::write(&b, "print(1)\n")?;
    let plugin_path = dir.path().join("buf_icons.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.set_buffer_icon((path) => {
            if (!path) return null;
            if (path.endsWith(".rs")) return "🦀";
            if (path.endsWith(".py")) return "🐍";
            return null;
        });
        "#,
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(a, None).build()?,
        vec![
            // 注意：不能单独发 (None, ...) 迭代——无按键时 event_loop_until_idle 会挂起
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                Some(&|app| {
                    let area = helix_view::graphics::Rect::new(0, 0, 120, 1);
                    let mut buf = tui::buffer::Buffer::empty(area);
                    // 测试里没有 compositor::Context ⇒ 传 None(legacy 回落:走 ACTIVE 宿主)
                    helix_term::ui::EditorView::render_bufferline(
                        None,
                        &app.session.editor,
                        area,
                        &mut buf,
                    );
                    let rendered: String = buf
                        .content
                        .iter()
                        .map(|cell| cell.symbol.as_str())
                        .collect();
                    assert!(
                        rendered.contains("🦀") && rendered.contains("a.rs"),
                        "bufferline missing rs icon: {rendered:?}"
                    );
                    // 当前 pane 列表只含 a.rs：b.py 在别的 pane，不应出现在本条 bufferline。
                    assert!(
                        !rendered.contains("b.py"),
                        "bufferline must only show the active pane's list: {rendered:?}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_edit_document() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("t.txt");
    std::fs::write(&file, "world\n")?;
    let plugin_path = dir.path().join("edit_plugin.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("inshello", (ctx) => {
            ctx.doc.insert(ctx.cursor.row, ctx.cursor.col, "hello ");
        });
        helix.register_command("delfirst", (ctx) => {
            ctx.doc.delete(0, 0, 0, 5);
        });
        "#,
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                None,
            ),
            (
                Some(":inshello<ret>"),
                Some(&|app| {
                    let (view, doc) = current_ref!(app.session.editor);
                    assert_eq!(doc.text().to_string(), "hello world\n");
                    let sel = doc.selection(view.id).primary();
                    let pos = sel.cursor(doc.text().slice(..));
                    assert_eq!(pos, 6, "cursor after insert");
                }),
            ),
            // 整个命令 = 一次撤销
            (
                Some("u"),
                Some(&|app| {
                    let (_, doc) = current_ref!(app.session.editor);
                    assert_eq!(doc.text().to_string(), "world\n");
                }),
            ),
            (
                Some(":delfirst<ret>"),
                Some(&|app| {
                    let (_, doc) = current_ref!(app.session.editor);
                    // delete(0,0,0,5) 删 [0,5)="world"（5 字符）→ 余 "\n"
                    assert_eq!(doc.text().to_string(), "\n");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_events() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("ev.txt");
    std::fs::write(&file, "data\n")?;
    let file2 = dir.path().join("ev2.txt");
    std::fs::write(&file2, "two\n")?;
    let plugin_path = dir.path().join("events.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.on("save", (doc) => { doc.insert(0, 0, "pre-"); });
        helix.on("mode-change", (mode) => { helix.echo("mode:" + mode); });
        "#,
    )?;
    // buffer-open 处理器放第二个脚本：避开启动时序，用 :open 显式触发
    let open_plugin_path = dir.path().join("open_events.js");
    std::fs::write(
        &open_plugin_path,
        r#"
        helix.on("buffer-open", (doc) => { helix.echo("opened:" + doc.path); });
        "#,
    )?;
    // 抛错的 save 处理器：验证钩子失败不阻断保存
    let bad_plugin_path = dir.path().join("bad_events.js");
    std::fs::write(
        &bad_plugin_path,
        r#"
        helix.on("save", () => { throw new Error("boom"); });
        "#,
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file.clone(), None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                None,
            ),
            // save 钩子：编辑先应用再保存 → 磁盘与缓冲区都是 "pre-data\n"
            (
                Some(":w<ret>"),
                Some(&|app| {
                    let (_, doc) = current_ref!(app.session.editor);
                    assert_eq!(doc.text().to_string(), "pre-data\n");
                    let on_disk = std::fs::read_to_string(&file).unwrap();
                    assert_eq!(on_disk, "pre-data\n");
                }),
            ),
            // mode-change 钩子：进入 insert 模式 → 状态栏 "mode:insert"
            (
                Some("i"),
                Some(&|app| {
                    let (status, severity) = app.session.editor.get_status().unwrap();
                    assert_eq!(*severity, Severity::Info, "status: {status}");
                    assert_eq!(status.as_ref(), "mode:insert");
                }),
            ),
            // buffer-open 钩子：第二个脚本注册处理器，:open 触发。
            // 注意先 <esc> 退出 insert 模式，否则后续命令会被输入进缓冲区。
            (Some("<esc>"), None),
            (
                Some(&format!(":plugin-load {}<ret>", open_plugin_path.display())),
                None,
            ),
            (
                Some(&format!(":open {}<ret>", file2.display())),
                Some(&|app| {
                    let (status, severity) = app.session.editor.get_status().unwrap();
                    assert_eq!(*severity, Severity::Info, "status: {status}");
                    assert_eq!(status.as_ref(), format!("opened:{}", file2.display()));
                }),
            ),
            // 钩子抛错不阻断保存：save 事件 Err → 编辑队列被丢弃、保存照常完成。
            // （保存成功会覆盖状态栏，故不查 severity；查 doc 无 pre- 插入即可证明
            // emit_event 走了 Err 早退路径，磁盘内容证明保存未被阻断）
            (
                Some(&format!(":plugin-load {}<ret>", bad_plugin_path.display())),
                None,
            ),
            (
                Some(":w<ret>"),
                Some(&|app| {
                    let (_, doc) = current_ref!(app.session.editor);
                    assert_eq!(
                        doc.text().to_string(),
                        "two\n",
                        "throw handler should abort edit application"
                    );
                    let on_disk = std::fs::read_to_string(&file2).unwrap();
                    assert_eq!(on_disk, "two\n", "save must not be blocked by hook error");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn plugin_keymap() -> anyhow::Result<()> {
    // 插件键位注入：helix.map 注册的键在 :plugin-load 后立即可用；
    // 字符串命令走 MappableCommand 回退（execute → run_plugin_command），
    // 回调注册为 __mapped_N 隐藏命令，同一机制。
    // 两行文件 + 光标断言：j 覆盖内置 move_line_down，未覆盖时光标会下移——
    // 单行文件下 move_line_down 是无操作，状态栏又残留上一次的 "hello"，无法区分。
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("km.txt");
    std::fs::write(&file, "hello\nworld\n")?;
    let plugin_path = dir.path().join("keys.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.register_command("echo-hello", () => { helix.echo("hello"); });
        helix.map("normal", "X", "echo-hello");
        helix.map("normal", "j", "echo-hello");   // 覆盖内置 j（下移）
        helix.map("normal", "Y", () => { helix.echo("cb"); });
        "#,
    )?;

    test_key_sequences(
        &mut AppBuilder::new().with_file(file, None).build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                None,
            ),
            (
                Some("X"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "hello");
                }),
            ),
            (
                Some("j"),
                Some(&|app| {
                    let (view, doc) = current_ref!(app.session.editor);
                    assert_eq!(doc.text().to_string(), "hello\nworld\n");
                    let sel = doc.selection(view.id).primary();
                    let pos = sel.cursor(doc.text().slice(..));
                    assert_eq!(pos, 0, "j must be overridden, cursor should not move");
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "hello");
                }),
            ),
            (
                Some("Y"),
                Some(&|app| {
                    let (status, _) = app.session.editor.get_status().unwrap();
                    assert_eq!(status.as_ref(), "cb");
                }),
            ),
        ],
        false,
    )
    .await?;

    Ok(())
}

/// 插件日志（`:js-log`）：`helix.log()` 记的条目 + 插件**抛异常**都必须留下来。
///
/// 回归点：插件失败以前只走状态栏，而状态栏是**单槽**（`editor.status_msg = Some(..)`，
/// 下一条消息直接盖掉）⇒ 事后完全查不到。现在进环形缓冲（最近 500 条）并可写盘（helix.log）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_log_visible_via_js_log_command() -> anyhow::Result<()> {
    // 日志缓冲是进程级的 ⇒ 与同文件的其它日志用例串行（清空/断言会互相打架）
    let _log = plugin_log_lock().await;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let path = dir.path().join("logger.js");
    std::fs::write(
        &path,
        r#"
        helix.register_command("log-both", () => {
            helix.log("error", "boom from plugin");
            throw new Error("kaboom");
        });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", path.display())).await?;
    // 命令自己记一条，然后抛异常（异常那条由核心记）
    pump(&mut app, ":log-both<ret>").await?;
    // 失败信息的常规出口仍是状态栏（不回归）
    assert!(
        status_text(&app).contains("kaboom"),
        "状态栏仍应有失败信息: {:?}",
        status_text(&app)
    );

    pump(&mut app, ":js-log<ret>").await?;
    let (_, doc) = current_ref!(app.session.editor);
    let text = doc.text().to_string();
    assert!(
        text.contains("boom from plugin"),
        "helix.log() 的条目应在 :js-log 里: {text}"
    );
    assert!(
        text.contains("kaboom"),
        "命令抛的异常应在 :js-log 里: {text}"
    );
    assert!(text.contains("ERROR"), "级别要看得出是 error: {text}");
    Ok(())
}

/// `:plugin-reload` 的失败也必须进 `:js-log`，不能只闪一下状态栏。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_reload_error_visible_in_js_log() -> anyhow::Result<()> {
    let _log = plugin_log_lock().await;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let path = dir.path().join("reload-log.js");
    std::fs::write(
        &path,
        r#"
        helix.plugin("reload-log", { deps: [], permissions: {} });
        helix.register_command("reload-log-ok", () => {});
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", path.display())).await?;
    // 改坏磁盘版本：reload_one 会直接 eval 这份源码（不经过 init.js 的 safe_load）。
    std::fs::write(&path, r#"throw new Error("reload kaboom 7f3a");"#)?;
    pump(&mut app, ":plugin-reload reload-log<ret>").await?;

    assert!(
        status_text(&app).contains("reload kaboom 7f3a"),
        "状态栏应显示 reload 失败: {:?}",
        status_text(&app)
    );
    pump(&mut app, ":js-log<ret>").await?;
    let (_, doc) = current_ref!(app.session.editor);
    let text = doc.text().to_string();
    assert!(
        text.contains("reload kaboom 7f3a"),
        "reload 失败应进 :js-log: {text}"
    );
    assert!(
        text.contains("plugin-reload"),
        ":js-log 应能看出是 plugin-reload 路径: {text}"
    );
    Ok(())
}

/// `:plugin-load` 的失败同样要进 `:js-log`（与 reload 共用插件错误出口）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_load_error_visible_in_js_log() -> anyhow::Result<()> {
    let _log = plugin_log_lock().await;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let path = dir.path().join("bad-load.js");
    std::fs::write(&path, r#"throw new Error("load kaboom 7f3a");"#)?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", path.display())).await?;

    assert!(
        status_text(&app).contains("load kaboom 7f3a"),
        "状态栏应显示 load 失败: {:?}",
        status_text(&app)
    );
    pump(&mut app, ":js-log<ret>").await?;
    let (_, doc) = current_ref!(app.session.editor);
    let text = doc.text().to_string();
    assert!(
        text.contains("load kaboom 7f3a"),
        "load 失败应进 :js-log: {text}"
    );
    assert!(
        text.contains("plugin-load"),
        ":js-log 应能看出是 plugin-load 路径: {text}"
    );
    Ok(())
}

/// `:js-log-clear` 清空缓冲；空缓冲要有明确说明（"什么都没有"和"功能坏了"要能区分）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_log_clear_and_empty_notice() -> anyhow::Result<()> {
    // 日志缓冲是进程级的 ⇒ 与同文件的其它日志用例串行（清空/断言会互相打架）
    let _log = plugin_log_lock().await;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let path = dir.path().join("logger2.js");
    std::fs::write(
        &path,
        r#"helix.register_command("log-one", () => helix.log("only one"));"#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", path.display())).await?;
    pump(&mut app, ":log-one<ret>").await?;
    pump(&mut app, ":js-log-clear<ret>").await?;
    assert!(
        status_text(&app).contains("已清空"),
        "清空要有反馈: {:?}",
        status_text(&app)
    );
    pump(&mut app, ":js-log<ret>").await?;
    let (_, doc) = current_ref!(app.session.editor);
    let text = doc.text().to_string();
    assert!(!text.contains("only one"), "清空后不该还有旧条目: {text}");
    // 不断言"日志为空"：缓冲是**进程级**的，别的用例（并行跑）可能在这两步之间写进条目。
    // 空态文案由 `helix-js` 的单测 `format_all_empty_is_explicit` 负责钉死。
    assert!(
        text.contains("日志为空") || text.contains("插件日志 ——"),
        ":js-log 必须给出可读状态（空态提示或有条目的表头）: {text}"
    );
    Ok(())
}

/// `:js-log <level>` 的过滤语义：**至少**这么严重（`:js-log warn` = warn + error），
/// 认不出的级别要**报错**（不能静默退化成"全部"，否则用户以为过滤生效了、只是恰好没条目）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_log_level_filter() -> anyhow::Result<()> {
    // 日志缓冲是进程级的 ⇒ 与同文件的其它日志用例串行（清空/断言会互相打架）
    let _log = plugin_log_lock().await;
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "hello\n")?;
    let path = dir.path().join("logger3.js");
    std::fs::write(
        &path,
        r#"
        helix.register_command("log-mixed", () => {
            helix.log("info", "info-line");
            helix.log("warn", "warn-line");
            helix.log("error", "error-line");
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", path.display())).await?;
    pump(&mut app, ":log-mixed<ret>").await?;

    // 只留 error（warn/info 不该出现）
    pump(&mut app, ":js-log error<ret>").await?;
    let (_, doc) = current_ref!(app.session.editor);
    let text = doc.text().to_string();
    assert!(
        text.contains("error-line"),
        ":js-log error 应含 error: {text}"
    );
    assert!(!text.contains("warn-line"), "error 档不该含 warn: {text}");
    assert!(!text.contains("info-line"), "error 档不该含 info: {text}");
    assert!(text.contains("级别 ≥ ERROR"), "头部要写明过滤条件: {text}");

    // `warn` = warn + error
    pump(&mut app, ":js-log warn<ret>").await?;
    let (_, doc) = current_ref!(app.session.editor);
    let text = doc.text().to_string();
    assert!(
        text.contains("warn-line") && text.contains("error-line"),
        "{text}"
    );
    assert!(!text.contains("info-line"), "warn 档不该含 info: {text}");

    // 不带参数 = 全部
    pump(&mut app, ":js-log<ret>").await?;
    let (_, doc) = current_ref!(app.session.editor);
    let text = doc.text().to_string();
    assert!(text.contains("info-line"), "不过滤时 info 也要在: {text}");

    // 认不出的级别：报错（状态栏可见），而不是静默当"全部"
    pump(&mut app, ":js-log nope<ret>").await?;
    let st = status_text(&app);
    assert!(st.contains("级别要"), "非法级别要报错: {st:?}");
    Ok(())
}
