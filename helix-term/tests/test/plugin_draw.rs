//! 组件树边框端到端:`helix.el("box")` 一路走到真实 surface(断言**渲染出来的字符**,不是中间结构)。
//!
//! 绘制原语 `helix.draw.*` 已按契约 v3 移除；真实插件仍通过声明式组件树渲染。

use super::*;

use helix_term::application::Application;
use helix_term::ui::{js_picker::PickerRow, overlay::Overlay, picker::Picker};

/// 整个 60×20 视口拼成文本(去掉行尾空白,便于 `contains`)
fn screen(app: &mut Application) -> String {
    render_rows(app, helix_view::graphics::Rect::new(0, 0, 60, 20))
        .iter()
        .map(|r| r.trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

async fn setup(plugin_src: &str) -> anyhow::Result<(tempfile::TempDir, Application)> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.txt");
    std::fs::write(&file, "x\n")?;
    let plugin = dir.path().join("draw.js");
    std::fs::write(&plugin, plugin_src)?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;
    Ok((dir, app))
}

/// `helix.el("box")`:框里装子节点(含 button),焦点提取与渲染都不受影响
#[tokio::test(flavor = "multi_thread")]
async fn el_box_renders_frame_and_children() -> anyhow::Result<()> {
    let (_dir, mut app) = setup(
        r#"
    helix.register_command("box-ui", () => {
        __helix_open_surface("popup", {
            width: 24, height: 7, position: "center",
            render: () =>
                helix.el("box", [
                    helix.el("text", "inner"),
                    helix.el("button", "ok", { id: "b1", onPress: () => helix.echo("pressed") }),
                ], { border: "double", title: "B", width: 16, height: 5 }),
            onKey: (k) => k.name === "Esc" ? "close" : "handled",
        });
    });
    "#,
    )
    .await?;

    pump(&mut app, ":box-ui<ret>").await?;
    let text = screen(&mut app);
    assert!(text.contains("╔ B "), "双线框 + 标题: {text}");
    assert!(text.contains("╚"), "下边框: {text}");
    assert!(text.contains("inner"), "子节点在框内: {text}");
    assert!(text.contains("ok"), "button 标签: {text}");

    // Tab 聚焦 button → Enter 触发 onPress(框不参与交互,但框**里的**节点照旧)
    pump(&mut app, "<tab>").await?;
    pump(&mut app, "<ret>").await?;
    let (status, _) = app.session.editor.get_status().unwrap();
    assert_eq!(status.as_ref(), "pressed", "框内的 button 仍可聚焦并触发");
    pump(&mut app, "<esc>").await?;
    Ok(())
}

/// picker 插件统一渲染层（共享 `plugin.ui.box` 基线）：圆角框/标题/查询行/选中行/底栏/滚动条。
#[tokio::test(flavor = "multi_thread")]
async fn picker_ui_uses_shared_box_baseline() -> anyhow::Result<()> {
    // 列表内容**自己造**:否则依赖跑测试时的 cwd,会被别处的 `:cd` 干扰(踩过)
    let dir = tempfile::tempdir()?;
    for i in 0..30 {
        std::fs::write(dir.path().join(format!("f{i:02}.txt")), "x\n")?;
    }
    let _cwd = CwdScope::enter(dir.path()).await;

    let root = repo_root();
    let plugin = root.join("plugins/picker/plugin.js");
    assert!(plugin.is_file(), "仓库里应有 {}", plugin.display());

    let mut app = AppBuilder::new().build()?;
    // picker 默认启用插件渲染器（共享 plugin.ui.box 基线）；核心原生 picker 保留为回退。
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(
        root.join("plugins/picker/plugin.json"),
    )?)?;
    if let Some(host) = app.session.js_host.as_deref() {
        host.seed_config_schema("picker", &manifest["contributes"]["settings"].to_string());
        host.cache_plugin_overrides(r#"{"picker":{"renderer":"plugin"}}"#);
    }
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;

    let picker_type = std::any::type_name::<Overlay<Picker<PickerRow, ()>>>();
    pump_until(
        &mut app,
        ":pick<ret>",
        std::time::Duration::from_secs(10),
        "picker open",
        |app| app.compositor.has_component(picker_type),
    )
    .await?;

    let text = screen(&mut app);
    assert!(text.contains("picker · files"), "圆角外框 + 标题: {text}");
    assert!(text.contains("> ▏"), "查询行(带光标): {text}");
    assert!(text.contains('▸'), "选中行标记: {text}");
    assert!(
        text.contains("Enter") && text.contains("Esc"),
        "底部状态行: {text}"
    );
    assert!(
        text.contains('█'),
        "30 个文件装不下 ⇒ 应有滚动条当前位置: {text}"
    );

    // 按 Down 若干次:选中行仍在框内(滚动窗口跟随),但画面已经变了
    for _ in 0..12 {
        pump(&mut app, "<down>").await?;
    }
    let text2 = screen(&mut app);
    assert!(text2.contains('▸'), "滚动后选中行仍可见: {text2}");
    assert_ne!(text, text2, "按 Down 之后画面应变化(选中+滚动窗口)");
    // 滚到中途:第一行不再是 f00(内容坐标 + offset 真的生效了)
    assert!(
        !text2.contains("f00.txt"),
        "多次 Down 后 f00 应已滚出窗口: {text2}"
    );

    pump(&mut app, "<esc>").await?;
    assert!(!screen(&mut app).contains("╭ picker"), "Esc 关闭弹层");
    pump(&mut app, ":plugin-unload picker<ret>").await?;
    Ok(())
}

/// `filetree` 的面板骨架（头 + 分隔线 + 滚动树）使用声明式组件树。
#[tokio::test(flavor = "multi_thread")]
async fn filetree_draws_panel_skeleton() -> anyhow::Result<()> {
    let _cfg = plugin_config_lock().await; // 同上:进程级配置缓存
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "x\n")?;
    std::fs::create_dir_all(dir.path().join("sub"))?;
    std::fs::write(dir.path().join("sub/b.txt"), "y\n")?;
    let root_name = dir
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();

    let _cwd = CwdScope::enter(dir.path()).await;
    let mut app = AppBuilder::new().with_file(&a, None).build()?;
    pump(
        &mut app,
        &format!(
            ":plugin-load {}<ret>",
            repo_plugin("filetree/plugin.js").display()
        ),
    )
    .await?;
    pump(&mut app, &format!(":cd {}<ret>", dir.path().display())).await?;
    pump(&mut app, ":filetree<ret>").await?;

    let text = screen(&mut app);
    assert!(text.contains(&root_name), "头行应显示根目录名: {text}");
    // 开关状态标记(默认跟随开)
    assert!(text.contains('F'), "头行应有跟随标记: {text}");
    // 树内容(目录在前)
    assert!(text.contains("sub"), "应列出子目录: {text}");
    assert!(text.contains("a.txt"), "应列出文件: {text}");

    // 打开树里的文件 ⇒ buffer-open ⇒ 当前文件标记(右缘圆点)
    pump(&mut app, &format!(":open {}<ret>", a.display())).await?;
    let text2 = screen(&mut app);
    assert!(text2.contains('●'), "当前文件应有圆点标记: {text2}");

    pump(&mut app, ":filetree<ret>").await?;
    let text3 = screen(&mut app);
    assert!(
        !text3.contains("a.txt") || !text3.contains(&root_name),
        "再按一次应关面板: {text3}"
    );
    Ok(())
}
