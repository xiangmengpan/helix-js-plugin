use super::*;

use helix_term::application::Application;
use helix_term::job::Jobs;

// Windows 上这些用例的 `Event`/`KeyEvent` 用法已随 pty/流式路径 gate 掉 ⇒
// 导入留着但允许未使用（否则整仓 Windows gate 会因 warning 变红）。
#[cfg(windows)]
#[allow(unused_imports)]
use crossterm::event::{Event, KeyEvent};

// open_panel(left) 插件脚本(模拟 filetree):注册 rail
fn rail_plugin(dir: &std::path::Path, side: &str) -> std::path::PathBuf {
    let p = dir.join(format!("rail_{side}.js"));
    std::fs::write(
        &p,
        format!(
            r#"
            helix.register_command("open-rail", () => {{
                __helix_open_surface("panel", {{ side: "{side}", size: 24, rail: true, render: () => ["row1", "row2"] }});
            }});
            "#
        ),
    )
    .unwrap();
    p
}

#[tokio::test(flavor = "multi_thread")]
async fn open_panel_left_registers_full_height_rail() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let p = rail_plugin(dir.path(), "left");
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", p.display())).await?;
    pump(&mut app, ":open-rail<ret>").await?;
    // 2 叶;rail 标记存在;root = Split(rail | main)
    let dump = app.compositor.layout_tree().dump();
    let rail_leafs: Vec<_> = dump.leafs.iter().filter(|l| l.rail).collect();
    assert_eq!(rail_leafs.len(), 1, "恰一条 rail");
    assert_eq!(dump.leafs.len(), 2, "rail + 编辑器");
    // C-p r(main 分裂)→ rail 不被切,仍在 root first,main 内多一叶
    pump(&mut app, "<C-p>v<esc>").await?;
    let dump = app.compositor.layout_tree().dump();
    let rail_leafs: Vec<_> = dump.leafs.iter().filter(|l| l.rail).collect();
    assert_eq!(rail_leafs.len(), 1, "rail 保持单条");
    assert_eq!(dump.leafs.len(), 3, "main 内新增一叶");
    // root first 仍含 rail
    let first_has_rail = dump
        .tree
        .get("first")
        .and_then(|f| f.get("id"))
        .map(|v| v.as_u64() == Some(rail_leafs[0].id));
    assert_eq!(first_has_rail, Some(true), "rail 仍在 root 边缘");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn rail_close_via_x_and_resplit() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let p = rail_plugin(dir.path(), "right");
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", p.display())).await?;
    pump(&mut app, ":open-rail<ret>").await?;
    let dump = app.compositor.layout_tree().dump();
    assert_eq!(dump.leafs.len(), 2, "右 rail + 编辑器");
    // main 最右(即编辑器)按 C-p l 应聚焦 rail? (T3) —— 本测试只验 x 关 rail 的免疫入口:
    // 对 rail 的 remove 免疫 → x 应走 take_rail 路径(compositor 层,T3 接线),先跳过
    Ok(())
}

// T3 焦点:main 最左叶 C-p h 聚焦 rail;rail 上 Esc(未消费)/C-p l 回 main;v/s 分裂落 main
#[tokio::test(flavor = "multi_thread")]
async fn rail_focus_enter_leave_and_split_stays_in_main() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let p = rail_plugin(dir.path(), "left");
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", p.display())).await?;
    pump(&mut app, ":open-rail<ret>").await?;
    let rid = app.compositor.layout_tree().rail_leaf().unwrap();
    // C-p h:main(leaf0) 向左聚焦 → rail
    pump(&mut app, "<C-p>h<esc>").await?;
    assert_eq!(
        app.compositor.layout_tree().active(),
        rid,
        "C-p h 聚焦 rail"
    );
    // rail 聚焦态:无 onKey 插件未消费键按"非模态"穿透编辑器(filetree 等面板设计意图)
    // Esc(插件未消费)→ 回 main
    pump(&mut app, "<esc>").await?;
    assert_ne!(app.compositor.layout_tree().active(), rid, "Esc 回 main");
    // 再进 rail,C-p r → 分裂落在 main(rail 不被切)
    pump(&mut app, "<C-p>h<esc>").await?;
    assert_eq!(app.compositor.layout_tree().active(), rid);
    pump(&mut app, "<C-p>v<esc>").await?;
    let dump = app.compositor.layout_tree().dump();
    let rails: Vec<_> = dump.leafs.iter().filter(|x| x.rail).collect();
    assert_eq!(rails.len(), 1, "rail 仍唯一");
    assert!(app.compositor.layout_tree().is_rail(rails[0].id));
    assert_eq!(dump.leafs.len(), 3, "main 分裂成 2 叶 + rail");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn rail_focused_can_type_colon_commands() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let p = rail_plugin(dir.path(), "left");
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", p.display())).await?;
    pump(&mut app, ":open-rail<ret>").await?;
    let rid = app.compositor.layout_tree().rail_leaf().unwrap();
    assert_eq!(app.compositor.layout_tree().active(), rid, "rail 活动");
    // rail 聚焦态输入 :no-such 命令 → 应出现错误(证明 prompt 能从 rail 打开)
    pump(&mut app, ":no-such-cmd-xyz<ret>").await?;
    let (status, _) = app.session.editor.get_status().unwrap();
    assert!(
        status.contains("no-such-cmd-xyz") || status.contains("no such"),
        "命令应执行并报错: {status}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn probe_key_dispatch_under_rail() -> anyhow::Result<()> {
    let fp = repo_plugin("filetree/plugin.js").display().to_string();
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("readme.md"), "hi\n").unwrap();
    let plugin = dir.path().join("filetree.js");
    std::fs::write(&plugin, std::fs::read_to_string(&fp).unwrap()).unwrap();
    let mut app = AppBuilder::new()
        .with_file(dir.path().join("readme.md"), None)
        .build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", plugin.display())).await?;
    pump(&mut app, ":filetree<ret>").await?;
    eprintln!(
        "DBG open status: {:?}",
        app.session.editor.get_status().map(|(s, _)| s.to_string())
    );
    pump(&mut app, ":filetree-reveal<ret>").await?;
    eprintln!(
        "DBG reveal status: {:?}",
        app.session.editor.get_status().map(|(s, _)| s.to_string())
    );
    let act = |app: &mut Application| app.compositor.layout_tree().active();
    eprintln!("DBG open active={}", act(&mut app));
    pump(&mut app, "H").await?;
    eprintln!(
        "DBG after H1: {:?}",
        app.session.editor.get_status().map(|(s, _)| s.to_string())
    );
    // dump rail rows
    let area = app.compositor.area();
    let mut buf = tui::buffer::Buffer::empty(area);
    let mut jobs = Jobs::new();
    let mut cx = helix_term::compositor::Context {
        editor: &mut app.session.editor,
        scroll: None,
        jobs: &mut jobs,
        js: None,
    };
    app.compositor.render(area, &mut buf, &mut cx);
    let w = area.width as usize;
    let s: String = buf.content[0..w.min(44)]
        .iter()
        .map(|c| c.symbol.as_str())
        .collect();
    eprintln!("DBG row0 after H: [{s}]");
    Ok(())
}

/// `rail: true` 才是"**面板拿到键盘焦点**"的开关（`focusable` 只管面板内 button/input 的 Tab 焦点）。
///
/// 这条测试钉的是用户实际踩到的坑：面板开出来按键却落在编辑器里 —— 因为插件只写了
/// `focusable: true`。两个变体对照，把语义差别写成可执行的断言。
fn keyed_panel_plugin(dir: &std::path::Path, rail: bool) -> std::path::PathBuf {
    let p = dir.join(format!("keyed_panel_{rail}.js"));
    std::fs::write(
        &p,
        format!(
            r#"
            helix.register_command("open-keyed", () => {{
                __helix_open_surface("panel", {{
                    side: "right",
                    size: 24,
                    rail: {rail},
                    focusable: true,
                    render: () => ["panel-row"],
                    onKey: (k) => {{ helix.echo("PANELKEY:" + (k && k.name)); return "handled"; }},
                }});
            }});
            "#
        ),
    )
    .unwrap();
    p
}

async fn press_and_get_status(rail: bool) -> anyhow::Result<String> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let p = keyed_panel_plugin(dir.path(), rail);
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", p.display())).await?;
    pump(&mut app, ":open-keyed<ret>").await?;
    // 面板已开：按一个普通键，看它落到哪
    pump(&mut app, "a").await?;
    let (status, _) = app.session.editor.get_status().unwrap();
    Ok(status.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn rail_panel_receives_keys() -> anyhow::Result<()> {
    let status = press_and_get_status(true).await?;
    assert!(
        status.contains("PANELKEY:a"),
        "rail 面板应拿到键盘焦点（注册即聚焦）: {status:?}"
    );
    Ok(())
}

/// 不写 `rail` 的面板**也能**拿到按键（打开后它就是活动叶子）—— 之前"面板拿不到焦点"的
/// 结论是错的（那是屏幕抓取撞上脏格 diff 渲染造成的误判）。`rail` 的额外语义只有两条：
/// 固定贴边全高、注册即聚焦（且**同侧只能有一个 rail**：注册新的会取掉旧的）。
#[tokio::test(flavor = "multi_thread")]
async fn plain_panel_receives_keys_without_being_a_rail() -> anyhow::Result<()> {
    let status = press_and_get_status(false).await?;
    assert!(
        status.contains("PANELKEY:a"),
        "普通面板打开后即活动叶子，按键应直达 onKey: {status:?}"
    );
    Ok(())
}

/// 事件里打开的面板（`dap-stopped` 那种）是否也能拿到按键 —— 与命令里打开对照。
#[tokio::test(flavor = "multi_thread")]
async fn panel_opened_from_event_receives_keys() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let a = dir.path().join("a.txt");
    std::fs::write(&a, "AAA\n")?;
    let p = dir.path().join("event_panel.js");
    std::fs::write(
        &p,
        r#"
        helix.on("save", () => {
            __helix_open_surface("panel", {
                side: "right",
                size: 24,
                focusable: true,
                render: () => ["event-panel"],
                onKey: (k) => { helix.echo("EVENTPANEL:" + (k && k.name)); return "handled"; },
            });
        });
        "#,
    )?;
    let mut app = AppBuilder::new().with_file(a, None).build()?;
    pump(&mut app, &format!(":plugin-load {}<ret>", p.display())).await?;
    pump(&mut app, ":w<ret>").await?; // 触发 save → 事件里开面板
    pump(&mut app, "a").await?;
    let (status, _) = app.session.editor.get_status().unwrap();
    assert!(
        status.to_string().contains("EVENTPANEL:a"),
        "事件里打开的面板同样应拿到按键: {status:?}"
    );
    Ok(())
}
