//! 项目清单信任存储：`<data>/helix/trusted-projects.toml`。
//! 每项 = 规范化项目路径 → `.helix/servers.toml` 内容 sha256；内容变化即失效。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::download::sha256_bytes;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustStore {
    #[serde(default)]
    pub projects: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustDecision {
    Trusted,
    Untrusted,
    Changed,
}

pub fn manifest_hash(text: &str) -> String {
    sha256_bytes(text.as_bytes())
}

/// 项目根规范化键（可以是相对/空格路径，规范化为绝对路径字符串）。
pub fn project_key(project_root: &Path) -> String {
    std::fs::canonicalize(project_root)
        .unwrap_or_else(|_| project_root.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

pub fn trust_store_path(data_dir: &Path) -> PathBuf {
    data_dir.join("trusted-projects.toml")
}

/// 项目清单路径：`<project_root>/.helix/servers.toml`。
pub fn manifest_path(project_root: &Path) -> PathBuf {
    project_root.join(".helix").join("servers.toml")
}

impl TrustStore {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                if text.trim().is_empty() {
                    return Ok(Self::default());
                }
                let store: Self = toml::from_str(&text)
                    .with_context(|| format!("解析信任列表 {}", path.display()))?;
                Ok(store)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("读取信任列表 {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self).context("序列化信任列表")?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// 记录信任：写入当前清单内容哈希。
    pub fn trust(&mut self, project_root: &Path, manifest_text: &str) {
        self.projects
            .insert(project_key(project_root), manifest_hash(manifest_text));
    }

    pub fn untrust(&mut self, project_root: &Path) -> bool {
        self.projects.remove(&project_key(project_root)).is_some()
    }

    pub fn decide(
        &self,
        project_root: &Path,
        manifest_text: &str,
    ) -> TrustDecision {
        match self.projects.get(&project_key(project_root)) {
            None => TrustDecision::Untrusted,
            Some(stored) if stored == &manifest_hash(manifest_text) => TrustDecision::Trusted,
            Some(_) => TrustDecision::Changed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trust_roundtrip_and_content_change_invalidates() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join(".helix/servers.toml");
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        let root = dir.path();
        let text = "server = [\"ra\"]\n[version]\nra = \"1.0.0\"\n";
        let store_path = trust_store_path(&dir.path().join("data"));
        let mut store = TrustStore::load(&store_path).unwrap();
        assert_eq!(store.decide(root, text), TrustDecision::Untrusted);
        store.trust(root, text);
        store.save(&store_path).unwrap();

        let reloaded = TrustStore::load(&store_path).unwrap();
        assert_eq!(reloaded.decide(root, text), TrustDecision::Trusted);
        assert_eq!(
            reloaded.decide(root, "server = [\"ra\"]\n"),
            TrustDecision::Changed
        );
        let mut store = reloaded;
        assert!(store.untrust(root));
        assert!(!store.untrust(root));
        assert_eq!(store.decide(root, text), TrustDecision::Untrusted);
    }
}
