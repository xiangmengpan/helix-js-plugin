//! Helix 的 LSP/DAP/linter/formatter 工具管理核心：
//! 清单解析、纯解析器、计划与原子执行器、provider 接口。
//!
//! 设计原则：状态按值传递，不变式由纯函数计算；IO 与子进程经边界注入。

pub mod archive;
pub mod download;
pub mod executor;
pub mod manifest;
pub mod mason;
pub mod paths;
pub mod plan;
pub mod project;
pub mod provider;
pub mod resolve;
pub mod service;
pub mod state;
pub mod version;

/// 内置配方数据文件（编译进二进制；用户 recipes 同名覆盖）。
pub const BUILTIN_RECIPES_TOML: &str = include_str!("../../runtime/server-manager-builtin.toml");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;
    use std::collections::BTreeSet;

    #[test]
    fn builtin_recipes_parse_and_cover_core_tools() {
        let manifest = Manifest::load(BUILTIN_RECIPES_TOML, None, None).unwrap();
        assert!(manifest.specs.len() >= 7);
        assert!(manifest.get("rust-analyzer").is_some());
        // 内置 rust-analyzer 是真实模板；其余惰性占位保留
        let ra = manifest.get("rust-analyzer").unwrap();
        assert!(ra.is_installable());
        assert!(ra.is_unverified(), "内置 ra 缺 sha256 应标为未校验");
        let names: BTreeSet<_> = manifest.specs.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains("pyright"));
    }
}
