//! 边界适配：从 helix-loader 目录与当前进程环境构造 `helix_servers::service::ServiceConfig`。

use std::sync::Arc;

use anyhow::Result;
use helix_servers::service::ServiceConfig;
pub(crate) use helix_servers::service::ServerService;

pub(crate) fn from_loader() -> Result<Arc<ServerService>> {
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
    ServerService::new(ServiceConfig {
        managed_root: helix_loader::managed_dir(),
        path_env: std::env::var_os("PATH"),
        recipes_file: Some(helix_loader::config_dir().join("server-manager-recipes.toml")),
        config_file: helix_loader::config_file_opt(),
        probe_versions: false,
        proxy,
    })
}
