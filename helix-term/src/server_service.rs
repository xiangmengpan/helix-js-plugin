//! 边界适配：从 helix-loader 目录与当前进程环境构造 `helix_servers::service::ServiceConfig`。

use std::sync::Arc;

use anyhow::Result;
use helix_servers::service::ServiceConfig;
pub(crate) use helix_servers::service::ServerService;

#[cfg(feature = "integration")]
static TEST_CONFIG: std::sync::Mutex<Option<ServiceConfig>> = std::sync::Mutex::new(None);

#[cfg(feature = "integration")]
pub(crate) fn set_test_config(config: Option<ServiceConfig>) {
    *TEST_CONFIG
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = config;
}

#[cfg(feature = "integration")]
fn test_config() -> Option<ServiceConfig> {
    TEST_CONFIG
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn config(probe_versions: bool) -> ServiceConfig {
    if let Some(mut cfg) = test_override_config() {
        cfg.probe_versions = probe_versions;
        return cfg;
    }
    let proxy = [
        "https_proxy",
        "HTTPS_PROXY",
        "http_proxy",
        "HTTP_PROXY",
        "all_proxy",
        "ALL_PROXY",
    ]
    .iter()
    .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()));
    ServiceConfig {
        managed_root: helix_loader::managed_dir(),
        path_env: std::env::var_os("PATH"),
        recipes_file: Some(helix_loader::config_dir().join("server-manager-recipes.toml")),
        config_file: helix_loader::config_file_opt(),
        probe_versions,
        proxy,
    }
}

#[cfg(feature = "integration")]
fn test_override_config() -> Option<ServiceConfig> {
    test_config()
}

#[cfg(not(feature = "integration"))]
fn test_override_config() -> Option<ServiceConfig> {
    None
}

pub(crate) fn from_loader() -> Result<Arc<ServerService>> {
    ServerService::new(config(false))
}

/// 供 `server_rows` 这类需要 `--version` 探测的旧接口使用（后台线程内执行）。
pub(crate) fn from_loader_with_probes() -> Result<Arc<ServerService>> {
    ServerService::new(config(true))
}
