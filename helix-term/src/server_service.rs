//! 边界适配：从 helix-loader 目录与当前进程环境构造 `helix_servers::service::ServiceConfig`。

use std::sync::Arc;

use anyhow::Result;
use helix_servers::service::ServiceConfig;
pub(crate) use helix_servers::service::ServerService;

fn config(probe_versions: bool) -> ServiceConfig {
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
    #[cfg(feature = "integration")]
    let (path_env, recipes_file, config_file) = {
        // 过渡：尚未迁移的集成夹具仍用 SM_* 注入，阶段 4 完成迁移后删除。
        let path_env = std::env::var_os("SM_PATH").or_else(|| std::env::var_os("PATH"));
        let recipes_file = std::env::var_os("SM_SERVER_RECIPES")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("SM_SERVER_CONFIG")
                    .filter(|v| !v.is_empty())
                    .map(std::path::PathBuf::from)
            })
            .or_else(|| Some(helix_loader::config_dir().join("server-manager-recipes.toml")));
        let config_file = helix_loader::config_file_opt();
        (path_env, recipes_file, config_file)
    };
    #[cfg(not(feature = "integration"))]
    let (path_env, recipes_file, config_file) = (
        std::env::var_os("PATH"),
        Some(helix_loader::config_dir().join("server-manager-recipes.toml")),
        helix_loader::config_file_opt(),
    );
    ServiceConfig {
        managed_root: helix_loader::managed_dir(),
        path_env,
        recipes_file,
        config_file,
        probe_versions,
        proxy,
        force_allow_unverified: cfg!(feature = "integration"),
    }
}

pub(crate) fn from_loader() -> Result<Arc<ServerService>> {
    ServerService::new(config(false))
}

/// 供 `server_rows` 这类需要 `--version` 探测的旧接口使用（后台线程内执行）。
pub(crate) fn from_loader_with_probes() -> Result<Arc<ServerService>> {
    ServerService::new(config(true))
}
