//! 会话状态快照：配方清单 + 归属记录 + 忽略名单 + 上游最新版缓存。全部按值传递。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::manifest::Manifest;

/// 一次受管安装的归属记录（`.meta/<name>.json`）。
/// `files` 是相对受管根的路径，卸载只删这里列出的文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedRecord {
    pub name: String,
    pub bin_name: String,
    pub bin_rel: String,
    pub version: String,
    pub source: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct StateSnapshot {
    pub manifest: Manifest,
    pub records: BTreeMap<String, ManagedRecord>,
    pub ignored: BTreeSet<String>,
    /// `:server update check` 拉到的上游最新版缓存。
    pub latest_versions: BTreeMap<String, String>,
}

impl StateSnapshot {
    pub fn spec(&self, name: &str) -> Option<&crate::manifest::ToolSpec> {
        self.manifest.get(name)
    }

    pub fn record(&self, name: &str) -> Option<&ManagedRecord> {
        self.records.get(name)
    }

    pub fn is_ignored(&self, name: &str) -> bool {
        self.ignored.contains(name)
    }
}
