use super::*;

// 真实用户环境渲染复现:加载用户 init.js + :filetree 打开面板 + 渲染,检查 render failed。
#[tokio::test(flavor = "multi_thread")]
async fn reload_user_env_filetree_render() -> anyhow::Result<()> {
    let home = std::env::var("HOME").unwrap_or_default();
    let config_dir = std::path::PathBuf::from(&home).join(".config/helix");
    let init_path = config_dir.join("init.js");
    if !init_path.is_file() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a.rs");
    std::fs::write(&file, "fn main() {}\n")?;
    let mut app = AppBuilder::new().with_file(file, None).build()?;
    // 在本会话自己的宿主上设置插件目录 + 加载用户 init.js
    let st = app
        .session
        .js_host
        .as_deref()
        .expect("Application 始终持有 JS 宿主")
        .state_rc()
        .clone();
    helix_js::set_plugin_roots(&st, vec![config_dir.join("plugins")]);
    let init_src = std::fs::read_to_string(&init_path)?;
    helix_js::load_script_named(&st, &init_path.display().to_string(), &init_src)
        .map_err(|e| anyhow::anyhow!("init load: {e}"))?;
    let _ = helix_js::take_messages_in(&st);
    let _ = helix_js::take_ui_requests_in(&st);

    // 先 reload(用户场景:reload 后才坏)
    let reload_err = helix_js::reload_all(&st).err().map(|e| e.to_string());
    let _ = helix_js::take_messages_in(&st);
    let _ = helix_js::take_ui_requests_in(&st);
    eprintln!("reload_err: {reload_err:?}");
    // 通过事件循环执行 :filetree(渲染面板)
    test_key_sequences(
        &mut app,
        vec![(
            Some(":filetree<ret>"),
            Some(&|app| {
                // 渲染后检查:面板不应显示 render failed
                let status = app.session.editor.get_status();
                if let Some((s, _)) = &status {
                    eprintln!("status: {s}");
                    assert!(
                        !s.contains("render failed") && !s.contains("call stack"),
                        "面板渲染不应失败, got: {s}"
                    );
                }
            }),
        )],
        false,
    )
    .await?;
    Ok(())
}
