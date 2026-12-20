//! `:server trust` / `:server untrust` —— 管理 `.helix/servers.toml` 的项目信任。

use super::*;

pub(super) fn run(editor: &mut Editor, untrust: bool) -> anyhow::Result<()> {
    let manifest = server_manager::project::config_path();
    let project_root = manifest
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let store_path = helix_servers::project::trust_store_path(&helix_loader::data_dir());
    let mut store = helix_servers::project::TrustStore::load(&store_path)?;
    if untrust {
        let removed = store.untrust(&project_root);
        store.save(&store_path)?;
        editor.set_status(if removed {
            format!("已取消对 {} 的信任", manifest.display())
        } else {
            format!("没有 {} 的信任记录", manifest.display())
        });
        return Ok(());
    }
    let text = std::fs::read_to_string(&manifest)
        .map_err(|e| anyhow!("读取项目清单 {} 失败: {e}", manifest.display()))?;
    // 信任前先按当前清单做一次结构校验，拒绝未知名/URL 等非法内容。
    let service = service(editor)?;
    let snapshot = service.snapshot();
    helix_servers::manifest::parse_project_manifest(&text, &snapshot.manifest)
        .map_err(|e| anyhow!("{} 不合法: {e:#}", manifest.display()))?;
    store.trust(&project_root, &text);
    store.save(&store_path)?;
    editor.set_status(format!(
        "已信任 {}（内容哈希 {}）",
        manifest.display(),
        &helix_servers::project::manifest_hash(&text)[..12]
    ));
    Ok(())
}
