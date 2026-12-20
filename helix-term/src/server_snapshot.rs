//! `StateSnapshot` + `EffectiveTools` → 契约层 `HelixServersSnapshot` 行数据。

use helix_protocol::ui::{HelixServersSnapshot, ServerAvailability};
use helix_servers::resolve::{Availability, BlockReason, EffectiveTools};
use helix_servers::state::StateSnapshot;

fn block_reason(reason: BlockReason) -> &'static str {
    match reason {
        BlockReason::Unverified => "unverified",
        BlockReason::MissingRequires => "missing_requires",
        BlockReason::NoSource => "no_source",
    }
}

/// 在后台构造探测版服务并生成 JS 行数据（不阻塞 UI 线程）。
pub(crate) fn load_rows_with_probes() -> Vec<HelixServersSnapshot> {
    match crate::server_service::from_loader_with_probes() {
        Ok(service) => {
            let snapshot = service.snapshot();
            let effective = service.effective();
            rows_for_js(&snapshot, &effective)
        }
        Err(err) => {
            log::error!("server rows service: {err:#}");
            Vec::new()
        }
    }
}

pub(crate) fn rows_for_js(
    state: &StateSnapshot,
    effective: &EffectiveTools,
) -> Vec<HelixServersSnapshot> {
    rows(state, effective)
        .into_iter()
        .map(|mut row| {
            row.version = row.version.and_then(|v| {
                let bin = state
                    .spec(&row.name)
                    .map(|s| s.bin_name.as_str())
                    .unwrap_or("");
                if !bin.is_empty() {
                    v.strip_prefix(bin)
                        .and_then(|rest| rest.strip_prefix(' '))
                        .map(str::to_string)
                        .or(Some(v))
                } else {
                    Some(v)
                }
            });
            row
        })
        .collect()
}

pub(crate) fn rows(
    state: &StateSnapshot,
    effective: &EffectiveTools,
) -> Vec<HelixServersSnapshot> {
    let _ = state;
    effective
        .tools
        .iter()
        .map(|tool| {
            let (availability, bin) = match &tool.availability {
                Availability::Managed { path, .. } => (
                    ServerAvailability::Managed,
                    Some(path.to_string_lossy().into_owned()),
                ),
                Availability::Local { path, .. } => (
                    ServerAvailability::Local,
                    Some(path.to_string_lossy().into_owned()),
                ),
                Availability::Missing => (ServerAvailability::Missing, None),
                Availability::Blocked { reason } => (
                    ServerAvailability::Blocked {
                        reason: block_reason(*reason).to_string(),
                    },
                    None,
                ),
            };
            HelixServersSnapshot {
                name: tool.name.clone(),
                kind: tool.kind.as_str().to_string(),
                languages: tool.languages.clone(),
                availability,
                installed: matches!(
                    tool.availability,
                    Availability::Managed { .. } | Availability::Local { .. }
                ),
                local: matches!(tool.availability, Availability::Local { .. }),
                version: tool.version.clone(),
                description: tool.description.clone(),
                homepage: tool.homepage.clone(),
                installable: tool.installable,
                upgradable: tool.upgradable,
                needs_version: tool.needs_version,
                bin,
                source: tool.source.clone(),
                requires: tool.requires.clone(),
                missing_requires: tool.missing_requires.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_servers::manifest::Manifest;
    use helix_servers::resolve::{resolve, EnvSnapshot};
    use helix_servers::state::StateSnapshot;
    use helix_servers::version::Platform;
    use std::path::PathBuf;

    #[test]
    fn maps_effective_tools_to_contract_rows() {
        let manifest = Manifest::load(
            r#"
            [server-manager.registry.ra]
            url = "https://x/{version}/ra.gz"
            version = "1"
            sha256 = "abc"
            bin = "rust-analyzer"
            bin-name = "rust-analyzer"
            languages = ["rust"]
            description = "Rust language server"
            "#,
            None,
            None,
        )
        .unwrap();
        let state = StateSnapshot {
            manifest,
            ..Default::default()
        };
        let mut env = EnvSnapshot {
            managed_root: PathBuf::from("/m"),
            platform: Platform::new("linux", "x86_64"),
            ..Default::default()
        };
        env.managed_bins.insert("rust-analyzer".to_string());
        env.probe.insert(
            PathBuf::from("/m/bin/rust-analyzer"),
            Some("rust-analyzer 0.9.0".into()),
        );
        let effective = resolve(&state, &env);
        let rows = rows(&state, &effective);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "ra");
        assert_eq!(rows[0].kind, "lsp");
        assert_eq!(rows[0].availability, ServerAvailability::Managed);
        assert!(rows[0].installed);
        assert!(!rows[0].local);
        assert_eq!(rows[0].bin.as_deref(), Some("/m/bin/rust-analyzer"));
        assert_eq!(rows[0].version.as_deref(), Some("rust-analyzer 0.9.0"));
    }
}
