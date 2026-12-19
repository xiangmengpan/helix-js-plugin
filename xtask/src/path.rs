use std::path::{Path, PathBuf};

pub fn project_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

/// `plugins/tools/check_api_surface.mjs` —— 对账 `plugins/helix.d.ts` 与 Rust 侧注册的 JS API。
pub fn plugin_api_surface_script() -> PathBuf {
    project_root()
        .join("plugins")
        .join("tools")
        .join("check_api_surface.mjs")
}

/// `能力检查点 ↔ 注册的 JS API` 的对账脚本(api-check 的第三半)
pub fn plugin_capability_surface_script() -> PathBuf {
    project_root()
        .join("plugins")
        .join("tools")
        .join("check_capability_surface.mjs")
}

/// `docs/plugin-api.md ↔ 注册表` 的对账脚本(api-check 的第二半)
pub fn plugin_doc_surface_script() -> PathBuf {
    project_root()
        .join("plugins")
        .join("tools")
        .join("check_doc_surface.mjs")
}

pub fn docs_generated() -> PathBuf {
    project_root().join("docs/generated/")
}

/// Generated `helix.*` JS API IDL artifact (from `helix_js::api::describe`).
pub fn api_idl_file() -> PathBuf {
    project_root()
        .join("docs")
        .join("protocol")
        .join("helix-api.idl.json")
}

/// Generated plugin protocol JSON Schema artifact.
pub fn protocol_schema_file() -> PathBuf {
    project_root()
        .join("docs")
        .join("protocol")
        .join("plugin-protocol.schema.json")
}

/// Generated plugin protocol TypeScript declaration artifact.
pub fn protocol_types_file() -> PathBuf {
    project_root().join("plugins").join("helix.protocol.d.ts")
}

/// Runtime mirror of the generated protocol TypeScript artifact.
pub fn protocol_types_mirror_file() -> PathBuf {
    runtime().join("plugins").join("helix.protocol.d.ts")
}

/// 内置插件**源**目录（仓库 `plugins/`，git 跟踪）。运行时副本不在这里 —— 见
/// `cargo xtask install-plugins` / `sync-runtime`。
pub fn plugins_source() -> PathBuf {
    project_root().join("plugins")
}

pub fn runtime() -> PathBuf {
    project_root().join("runtime")
}

pub fn ts_queries() -> PathBuf {
    runtime().join("queries")
}

pub fn themes() -> PathBuf {
    runtime().join("themes")
}

pub fn tests_indent() -> PathBuf {
    project_root().join("tests").join("indent")
}

pub fn tests_highlight() -> PathBuf {
    project_root()
        .join("tests")
        .join("query")
        .join("highlights")
}
