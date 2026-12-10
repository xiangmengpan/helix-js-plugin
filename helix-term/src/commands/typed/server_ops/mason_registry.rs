//! `:server registry` —— Mason registry → 本地生成配方（显式命令，启动不联网）。

use super::*;

use server_manager::mason;

pub(super) fn run(
    editor: &mut Editor,
    op: Option<&str>,
    source: Option<&str>,
) -> anyhow::Result<()> {
    match op {
        Some("update") => update(editor, source, false),
        Some("check") => update(editor, source, true),
        Some("status") => status(editor),
        Some("clear") => clear(editor),
        _ => Err(anyhow!(
            "usage: server registry update|check|status|clear [source]"
        )),
    }
}

fn update(editor: &mut Editor, source: Option<&str>, dry_run: bool) -> anyhow::Result<()> {
    let (bytes, source) = mason::load_registry(source)?;
    let conversion = mason::convert(&bytes, &source)?;
    let summary = conversion.report.summary();
    if dry_run {
        editor.set_status(format!("mason registry: {summary}（未写入）"));
        return Ok(());
    }
    let path = mason::registry_path();
    mason::write_atomic(&path, &conversion.toml)?;
    server_manager::apply_merged_server_config()?;
    server_manager::attach::mark_dirty();
    editor.set_status(format!(
        "mason registry updated: {summary} sha256={} -> {}",
        &conversion.sha256[..conversion.sha256.len().min(12)],
        path.display()
    ));
    Ok(())
}

fn status(editor: &mut Editor) -> anyhow::Result<()> {
    let path = mason::registry_path();
    if !path.is_file() {
        editor.set_status(format!(
            "mason registry: 未生成（{}）；运行 :server registry update",
            path.display()
        ));
        return Ok(());
    }
    let meta = mason::read_meta(&path)
        .ok_or_else(|| anyhow!("mason registry: 无法读取 {}", path.display()))?;
    let entries = meta
        .get("entries")
        .and_then(toml::Value::as_integer)
        .unwrap_or(0);
    let skipped = meta
        .get("skipped")
        .and_then(toml::Value::as_integer)
        .unwrap_or(0);
    let source = meta
        .get("source")
        .and_then(toml::Value::as_str)
        .unwrap_or("?");
    let generated = meta
        .get("generated-unix")
        .and_then(toml::Value::as_integer)
        .unwrap_or(0);
    editor.set_status(format!(
        "mason registry: {entries} 条（跳过 {skipped}）; 生成于 {generated}; 来源 {source}; {}",
        path.display()
    ));
    Ok(())
}

fn clear(editor: &mut Editor) -> anyhow::Result<()> {
    let path = mason::registry_path();
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    server_manager::apply_merged_server_config()?;
    server_manager::attach::mark_dirty();
    editor.set_status(format!("mason registry cleared: {}", path.display()));
    Ok(())
}
