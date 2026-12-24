use helix_view::current_ref;
use helix_view::input::parse_macro;
use tokio_stream::wrappers::UnboundedReceiverStream;

#[cfg(windows)]
use crossterm::event::{Event, KeyEvent};
#[cfg(not(windows))]
use termina::event::{Event, KeyEvent};

use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_renders() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("st.txt");
    std::fs::write(&file, "data\n")?;
    let plugin_path = dir.path().join("statusline.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.set_statusline((ctx) => "PLUGIN|" + ctx.mode + "|" + ctx.cursor.row);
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
                Some("i"), // 进入 insert 模式，触发重渲染
                Some(&|app| {
                    // 构造 RenderContext 渲染状态栏到独立 surface（仿 bufferline 集成测试）
                    let (view, doc) = current_ref!(app.session.editor);
                    let area = helix_view::graphics::Rect::new(0, 0, 200, 1);
                    let mut buf = tui::buffer::Buffer::empty(area);
                    let spinners = helix_term::ui::ProgressSpinners::default();
                    let mut rc = helix_term::ui::statusline::RenderContext::new(
                        &app.session.editor,
                        doc,
                        view,
                        true,
                        &spinners,
                        false,
                        None,
                        String::new(), // input_badges（RenderContext::new 第 8 个参数）
                        "editor",
                        None,
                        None,
                    )
                    .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
                    helix_term::ui::statusline::render(&mut rc, area, &mut buf);
                    let rendered: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
                    assert!(
                        rendered.contains("PLUGIN|insert|0"),
                        "statusline missing plugin text: {rendered:?}"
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
async fn isolated_plugin_statusline_renders() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("iso.txt");
    std::fs::write(&file, "data\n")?;
    let proc_dir = dir.path().join("iso-sl");
    std::fs::create_dir_all(&proc_dir)?;
    let manifest = proc_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"iso-statusline","schema_version":3,"main":"main.js"}"#,
    )?;
    std::fs::write(
        proc_dir.join("main.js"),
        r#"helix.set_statusline((ctx) => "ISO|" + ctx.mode + "|" + ctx.path);"#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    assert_eq!(app.protocol_plugin_count(), 1);
    let area = helix_view::graphics::Rect::new(0, 0, 200, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    let spinners = helix_term::ui::ProgressSpinners::default();
    {
        let (view, doc) = current_ref!(app.session.editor);
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(),
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    }
    let rendered: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
    assert!(
        rendered.contains("ISO|normal|") && rendered.contains("iso.txt"),
        "isolated statusline missing expected parts: {rendered:?}"
    );
    Ok(())
}

/// Repo statusline plugin runs through the contract runtime (manifest
/// `contract: true`) and still registers its declarative statusline hook.
#[tokio::test(flavor = "multi_thread")]
async fn repo_statusline_contract_renders() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("st.txt");
    std::fs::write(&file, "data\n")?;
    let plugin_dir = dir.path().join("statusline");
    std::fs::create_dir_all(&plugin_dir)?;
    std::fs::write(
        plugin_dir.join("plugin.js"),
        std::fs::read_to_string(repo_plugin("statusline/plugin.js"))?,
    )?;
    let manifest = plugin_dir.join("plugin.json");
    std::fs::write(
        &manifest,
        r#"{"name":"statusline","schema_version":3,"runtime":"inprocess","deps":[],"permissions":{"process":true,"fs_read":true}}"#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(
        &mut app,
        &format!(":plugin-load {}<ret>", manifest.display()),
    )
    .await?;
    assert_eq!(app.protocol_plugin_count(), 1);
    let has_statusline = app
        .session
        .editor
        .with_extension::<helix_term::plugin_protocol::ProtocolPlugins, _>(|plugins| {
            plugins.has_statusline()
        });
    assert!(
        has_statusline,
        "protocol runtime should advertise statusline hook"
    );
    let area = helix_view::graphics::Rect::new(0, 0, 200, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    let spinners = helix_term::ui::ProgressSpinners::default();
    {
        let (view, doc) = current_ref!(app.session.editor);
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(),
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    }
    let rendered: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
    assert!(
        rendered.contains("NORMAL") && rendered.contains("st.txt"),
        "contract statusline missing expected text: {rendered:?}"
    );
    Ok(())
}

/// replace 模式：整个状态栏由 JS 控制（默认组件不渲染），左右分栏（right 段右对齐）
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_replace_mode() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("sl.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("slr.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.set_statusline((ctx) => [
            { text: "LL", style: "ui.statusline.insert" },
            { text: "CC", zone: "center" },
            { text: "RR", zone: "right" },
        ], { replace: true, zones: [1, 1, 1] });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>", plugin_path.display()))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    // 渲染状态栏行（最后一行）
    let area = helix_view::graphics::Rect::new(0, 0, 80, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    // 渲染状态栏（RenderContext 构造）
    let spinners = helix_term::ui::ProgressSpinners::default();
    {
        let (view, doc) = current_ref!(app.session.editor);
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(), // input_badges（RenderContext::new 第 8 个参数）
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    }
    let row0: String = buf
        .content
        .iter()
        .take(80)
        .map(|c| c.symbol.as_str())
        .collect();
    // replace 模式 + zones 1:1:1（宽 80 → 左 26 / 中 26 / 右 26）：
    // 左区 "LL" 在 x0，中区 "CC" 在 x≈27（居中），右区 "RR" 在右侧
    assert!(row0.starts_with("LL"), "left 区从左渲染: {row0:?}");
    // 左区段间 gap：left 区右边界（x=26）应为空格
    assert_eq!(
        row0.chars().nth(2).unwrap(),
        ' ',
        "left 区段尾 gap: {row0:?}"
    );
    // 中区居中：left_w=26, right_w=26, center_w=80-52=28，内容 "CC" 居中 → x=26+(28-2)/2=39
    assert_eq!(
        row0.chars().nth(39).unwrap(),
        'C',
        "center 区居中: {row0:?}"
    );
    assert_eq!(
        row0.chars().nth(40).unwrap(),
        'C',
        "center 区第二字符: {row0:?}"
    );
    // 右区右对齐（末尾 "RR"）
    assert!(row0.trim_end().ends_with("RR"), "right 区右对齐: {row0:?}");
    assert!(
        !row0.contains("sl.txt"),
        "replace 模式不显示默认文件名组件: {row0:?}"
    );

    Ok(())
}

/// 真实内容 + zones [2,3,1]：右区（位置信息）必须贴屏幕最右
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_right_flush_edge() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("rf.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("slf.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.set_statusline((ctx) => [
            { text: " N ", style: "ui.statusline.normal" },
            { text: "main.rs", style: null },
            { text: "1:1", style: null, zone: "right" },
            { text: "1%", style: "ui.virtual", zone: "right" },
            { text: "126", style: "ui.virtual", zone: "right" },
        ], { replace: true, zones: [2, 3, 1] });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>", plugin_path.display()))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let area = helix_view::graphics::Rect::new(0, 0, 126, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    let spinners = helix_term::ui::ProgressSpinners::default();
    {
        let (view, doc) = current_ref!(app.session.editor);
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(), // input_badges（RenderContext::new 第 8 个参数）
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    }
    let row: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
    // 右区右对齐贴行尾：最后 4 字符应为 " 126"（右区内容 "1:1 1% 126" 右对齐）
    let trimmed_end = row.trim_end();
    assert!(trimmed_end.ends_with("126"), "右区内容应贴行尾: {row:?}");
    // 右区内容后不应有空白（右对齐到 126 列）
    assert!(row.ends_with("126"), "行尾应为 126，无尾随空白: {row:?}");
    Ok(())
}

/// **弹性布局**：三段都放得下时，`zones` 比例**不参与** —— 左贴左、右贴右、中区居中于两者之间。
///
/// 回归锁（用户实测的 bug）：以前按 `zones` 硬分宽，中区空着时那段宽度白扔，
/// 左边稍微长一点就被截断。现在先量内容宽度，比例只在"真放不下"时当压缩权重（见下一条）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_flex_ignores_zones_when_content_fits() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("zr.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("slz.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.set_statusline((ctx) => [
            { text: "L", style: "ui.statusline.insert" },
            { text: "M", zone: "center" },
            { text: "R", zone: "right" },
        ], { replace: true, zones: [2, 3, 1] });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>", plugin_path.display()))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let area = helix_view::graphics::Rect::new(0, 0, 90, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    let spinners = helix_term::ui::ProgressSpinners::default();
    {
        let (view, doc) = current_ref!(app.session.editor);
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(), // input_badges（RenderContext::new 第 8 个参数）
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    }
    let row: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
    // 内容自适应（宽 90）：L 在 x0，R 在 x89，M 居中于 [1, 89) ⇒ x = 1 + (87-1)/2 = 44
    // （旧行为是 52：那时按 zones 2:3:1 硬分 30/45/15）
    assert_eq!(row.chars().next().unwrap(), 'L', "左区 x0: {row:?}");
    assert_eq!(
        row.chars().nth(44).unwrap(),
        'M',
        "中区居中于左右之间: {row:?}"
    );
    assert_eq!(row.chars().nth(89).unwrap(), 'R', "右区右对齐: {row:?}");
    assert_eq!(row.chars().nth(2).unwrap(), ' ', "段尾不留内容: {row:?}");
    Ok(())
}

/// 用户报的场景：中区空着 ⇒ 左边**不该**被截断（旧实现 left_w = 40*1/6 ≈ 6 ⇒ 长文件名被切）。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_flex_no_truncate_when_center_empty() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("fx.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("slfx.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.set_statusline((ctx) => [
            { text: "a-very-long-file-name.rs" },
            { text: "1:1", zone: "right" },
        ], { replace: true, zones: [1, 3, 2] });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>", plugin_path.display()))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    let area = helix_view::graphics::Rect::new(0, 0, 40, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    let spinners = helix_term::ui::ProgressSpinners::default();
    {
        let (view, doc) = current_ref!(app.session.editor);
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(),
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    }
    let row: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
    assert!(
        row.starts_with("a-very-long-file-name.rs"),
        "中区空着时左侧不得被压缩/截断: {row:?}"
    );
    assert_eq!(row.len(), 40, "整行就是视口宽度: {row:?}");
    assert!(row.ends_with("1:1"), "右侧仍贴行尾: {row:?}");
    assert!(
        row[24..37].chars().all(|c| c == ' '),
        "左右之间的中间空隙应是纯空格: {row:?}"
    );
    Ok(())
}

/// 中区挤不下（但左右都放得下）⇒ 中区**整段不画**，不是画一半。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_center_skipped_when_no_room() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("cn.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("slcn.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.set_statusline((ctx) => [
            { text: "LLLLLLLL" },
            { text: "CCCCCCCCCC", zone: "center" },
            { text: "RRRR", zone: "right" },
        ], { replace: true, zones: [1, 1, 1] });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>", plugin_path.display()))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    // 宽 16：需要 8+1+10+1+4=24 ⇒ 超；但 8+1+4=13 ≤ 16 ⇒ 情形 2
    let area = helix_view::graphics::Rect::new(0, 0, 16, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    let spinners = helix_term::ui::ProgressSpinners::default();
    {
        let (view, doc) = current_ref!(app.session.editor);
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(),
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    }
    let row: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
    assert!(row.starts_with("LLLLLLLL"), "左侧完整: {row:?}");
    assert!(row.ends_with("RRRR"), "右侧完整: {row:?}");
    assert!(!row.contains('C'), "中区挤不下就整段不画: {row:?}");
    Ok(())
}

/// **真放不下**时 `zones` 才生效（当压缩权重）：左右按比例分宽，中区让位。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_zones_compress_on_overflow() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("ov.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("slov.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.set_statusline((ctx) => [
            { text: "LLLLLLLL" },
            { text: "CC", zone: "center" },
            { text: "RRRR", zone: "right" },
        ], { replace: true, zones: [1, 1, 1] });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>", plugin_path.display()))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    // 宽 10：内容需要 8+1+4=13 ⇒ 超载。zones [1,*,1] ⇒ usable=9，左 4 / 右 5
    let area = helix_view::graphics::Rect::new(0, 0, 10, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    let spinners = helix_term::ui::ProgressSpinners::default();
    {
        let (view, doc) = current_ref!(app.session.editor);
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(),
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    }
    let row: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
    assert!(row.starts_with("LLLL"), "超载时按 zones 压缩左侧: {row:?}");
    assert!(row.ends_with("RRRR"), "右侧贴行尾: {row:?}");
    assert!(!row.contains('C'), "超载时中区让位: {row:?}");
    Ok(())
}

/// window_mode 透传给 JS 状态栏钩子（replace 钩子可据此渲染 [WINDOW]）
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_window_mode_field() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let plugin_path = dir.path().join("sl.js");
    std::fs::write(
        &plugin_path,
        r#"helix.set_statusline((ctx) => ctx.window_mode ? "MODE_ON" : "MODE_OFF");"#,
    )?;
    test_key_sequences(
        &mut AppBuilder::new().build()?,
        vec![
            (
                Some(&format!(":plugin-load {}<ret>", plugin_path.display())),
                None,
            ),
            (
                Some("C-p"),
                Some(&|app| {
                    let (view, doc) = current_ref!(app.session.editor);
                    let area = helix_view::graphics::Rect::new(0, 0, 120, 1);
                    let mut buf = tui::buffer::Buffer::empty(area);
                    let spinners = helix_term::ui::ProgressSpinners::default();
                    let mut rc = helix_term::ui::statusline::RenderContext::new(
                        &app.session.editor,
                        doc,
                        view,
                        true,
                        &spinners,
                        true,
                        None,
                        String::new(), // input_badges（RenderContext::new 第 8 个参数）
                        "editor",
                        None, // window_mode=true
                        None,
                    )
                    .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
                    helix_term::ui::statusline::render(&mut rc, area, &mut buf);
                    let rendered: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
                    assert!(
                        rendered.contains("MODE_ON"),
                        "window_mode 透传给 JS: {rendered:?}"
                    );
                }),
            ),
        ],
        false,
    )
    .await?;
    Ok(())
}

/// 窗口图标链路:active_leaf_type/active_leaf_path 透传给 replace 模式 JS 钩子
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_window_leaf_fields() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let plugin_path = dir.path().join("sl.js");
    std::fs::write(
        &plugin_path,
        r#"helix.set_statusline((ctx) => ctx.active_leaf_type + "|" + (ctx.active_leaf_path || "null"));"#,
    )?;
    let mut app = AppBuilder::new().build()?;
    // 泵入插件加载(仿 filetree 测试的 pump;plugin_statusline 模块无 pump helper,内联)
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>", plugin_path.display()))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;
    // 手动渲染:window_mode + active_leaf=editor(/tmp/a.rs)
    let (view, doc) = current_ref!(app.session.editor);
    let area = helix_view::graphics::Rect::new(0, 0, 120, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    let spinners = helix_term::ui::ProgressSpinners::default();
    let mut rc = helix_term::ui::statusline::RenderContext::new(
        &app.session.editor,
        doc,
        view,
        true,
        &spinners,
        true,          // window_mode
        None,          // pane_mode
        String::new(), // input_badges（RenderContext::new 第 8 个参数）
        "editor",
        Some("/tmp/a.rs".to_string()),
        None,
    )
    .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
    helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    let rendered: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
    assert!(
        rendered.contains("editor|/tmp/a.rs"),
        "active_leaf 透传: {rendered:?}"
    );
    Ok(())
}

/// replace 模式下每段可带自己的主题色：两段不同 scope ⇒ 单元格 fg 各自等于 theme.get(scope)。
///
/// 回归锁（计划任务 5 / 审查重点）：运行时早已支持 `{text, style, zone}`，但
/// `plugins/helix.d.ts` 一度只声明 `string`。这条测试钉住"每段样式真的生效"，
/// 防止文档升级后被当成装饰性字段。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_parts_have_per_part_style() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("slp.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("slp.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.set_statusline((ctx) => [
            { text: "L", style: "ui.statusline" },
            { text: "R", style: "error", zone: "right" },
        ], { replace: true, zones: [1, 0, 1] });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>", plugin_path.display()))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    // zones 1:0:1，宽 90 ⇒ L 在 x=0，R 右对齐在 x=89
    let area = helix_view::graphics::Rect::new(0, 0, 90, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    let spinners = helix_term::ui::ProgressSpinners::default();
    {
        let (view, doc) = current_ref!(app.session.editor);
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(), // input_badges（RenderContext::new 第 8 个参数）
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    }

    let expect_l = app.session.editor.theme.get("ui.statusline").fg;
    let expect_r = app.session.editor.theme.get("error").fg;
    assert_ne!(
        expect_l, expect_r,
        "测试主题里两个 scope 的 fg 相同，无法区分（换 scope 而不是删断言）"
    );
    // 单元格是 helix_tui::Color，主题是 Option<Color>：用 Some(..) 对齐
    assert_eq!(Some(buf.content[0].fg), expect_l, "左段样式未生效");
    assert_eq!(Some(buf.content[89].fg), expect_r, "右段样式未生效");
    Ok(())
}

/// 右区溢出必须**保留尾部**（用户报的“只剩左半边 `╭`”）：
/// 窄终端下右区内容超宽时，从行尾倒着裁，左侧标 `…`，不能从头保留。
#[tokio::test(flavor = "multi_thread")]
async fn plugin_statusline_right_overflow_keeps_tail() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("ovr.txt");
    std::fs::write(&file, "x\n")?;
    let plugin_path = dir.path().join("slovr.js");
    std::fs::write(
        &plugin_path,
        r#"
        helix.set_statusline((ctx) => [
            { text: "LLLL" },
            { text: "RRRRRRRR", zone: "right" },
        ], { replace: true, zones: [1, 1, 1] });
        "#,
    )?;

    let mut app = AppBuilder::new().with_file(file, None).build()?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx_stream = UnboundedReceiverStream::new(rx);
    for key_event in parse_macro(&format!(":plugin-load {}<ret>", plugin_path.display()))? {
        tx.send(Ok(Event::Key(KeyEvent::from(key_event))))?;
    }
    app.event_loop_until_idle(&mut rx_stream).await;

    // 宽 10：4 + 1 + 8 = 13 ⇒ 超载；zones [1,*,1] ⇒ 左 4 / 右 5。
    let area = helix_view::graphics::Rect::new(0, 0, 10, 1);
    let mut buf = tui::buffer::Buffer::empty(area);
    let spinners = helix_term::ui::ProgressSpinners::default();
    {
        let (view, doc) = current_ref!(app.session.editor);
        let mut rc = helix_term::ui::statusline::RenderContext::new(
            &app.session.editor,
            doc,
            view,
            true,
            &spinners,
            false,
            None,
            String::new(),
            "editor",
            None,
            None,
        )
        .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
        helix_term::ui::statusline::render(&mut rc, area, &mut buf);
    }
    let row: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
    assert!(row.starts_with("LLLL"), "左侧从头保留: {row:?}");
    assert!(row.ends_with("RRRR"), "右侧必须保留尾部: {row:?}");
    assert!(row.contains('…'), "溢出时左侧应有省略号: {row:?}");
    assert_eq!(row.chars().count(), 10, "整行仍是视口宽度: {row:?}");
    Ok(())
}

/// 只读快照字段（git 分支 / 输入徽标 / 进程统计 / 配置与主题版本）在
/// inprocess 与 process 两种状态栏运行时都经协议上下文到达插件。
#[tokio::test(flavor = "multi_thread")]
async fn statusline_snapshot_fields_reach_both_runtimes() -> anyhow::Result<()> {
    for runtime in ["inprocess", "process"] {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("snap.txt");
        std::fs::write(&file, "data\n")?;
        let name = format!("sl-{runtime}");
        let proc_dir = dir.path().join(&name);
        std::fs::create_dir_all(&proc_dir)?;
        std::fs::write(
            proc_dir.join("main.js"),
            r#"
            helix.set_statusline((ctx) => [
                "CTX",
                ctx.input_badges,
                String(ctx.git_branch),
                ctx.proc_stats ? "proc" : "noproc",
                String(ctx.config_revision),
                String(ctx.theme_revision),
            ].join("|"), { replace: true, zones: [1, 0, 1] });
            "#,
        )?;
        let manifest = proc_dir.join("plugin.json");
        std::fs::write(
            &manifest,
            serde_json::json!({
                "name": name,
                "schema_version": 3,
                "main": "main.js",
                "runtime": runtime,
            })
            .to_string(),
        )?;

        let mut app = AppBuilder::new().with_file(file, None).build()?;
        pump(
            &mut app,
            &format!(":plugin-load {}<ret>", manifest.display()),
        )
        .await?;
        assert_eq!(app.protocol_plugin_count(), 1, "{runtime}");
        let (cfg_rev, theme_rev) = app
            .session
            .js_host
            .as_deref()
            .map(|h| {
                (
                    helix_js::config_revision_in(h.state()),
                    helix_js::theme_revision_in(h.state()),
                )
            })
            .unwrap_or((0, 0));
        let area = helix_view::graphics::Rect::new(0, 0, 200, 1);
        let mut buf = tui::buffer::Buffer::empty(area);
        let spinners = helix_term::ui::ProgressSpinners::default();
        {
            let (view, doc) = current_ref!(app.session.editor);
            let mut rc = helix_term::ui::statusline::RenderContext::new(
                &app.session.editor,
                doc,
                view,
                true,
                &spinners,
                false,
                None,
                "DEBUG│PANE".to_string(),
                "editor",
                None,
                None,
            )
            .with_state(app.session.js_host.as_deref().map(|h| h.state_rc().clone()));
            helix_term::ui::statusline::render(&mut rc, area, &mut buf);
        }
        let rendered: String = buf.content.iter().map(|c| c.symbol.as_str()).collect();
        let expected = format!("CTX|DEBUG│PANE|null|proc|{cfg_rev}|{theme_rev}");
        assert!(
            rendered.contains(&expected),
            "{runtime} statusline snapshot fields missing {expected:?}: {rendered:?}"
        );
    }
    Ok(())
}
