//! 内容表（Phase A 影子层）。
//!
//! `ContentId` 与布局 pane id 分离；`ContentRegistry` 保存内容元数据与生命周期。
//! Phase A 中组件本体仍在 `LayoutTree::components` 里，registry 只做影子记录；
//! Phase B 才把 `Box<dyn Displayable>` 的所有权移进来。

use std::collections::HashMap;

use super::displayable::{ContentCaps, ContentKind, ContentMeta};

/// 内容 id：单调递增，不复用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentId(u64);

impl ContentId {
    pub fn as_u64(self) -> u64 {
        self.0
    }
}

/// 内容元数据与存活状态。
#[derive(Debug, Clone)]
pub struct ContentEntry {
    pub id: ContentId,
    pub kind: ContentKind,
    pub title: String,
    pub caps: ContentCaps,
    pub owner: Option<String>,
    pub alive: bool,
    /// 创建代数；Phase C 暴露给 JS 做 stale 检测。
    pub generation: u64,
}

/// `ContentId -> ContentEntry` 表。
#[derive(Debug, Default)]
pub struct ContentRegistry {
    entries: HashMap<ContentId, ContentEntry>,
    next_id: u64,
    next_generation: u64,
}

impl ContentRegistry {
    pub fn insert(&mut self, meta: ContentMeta) -> ContentId {
        self.next_id = self.next_id.saturating_add(1);
        let id = ContentId(self.next_id);
        self.next_generation = self.next_generation.saturating_add(1);
        self.entries.insert(
            id,
            ContentEntry {
                id,
                kind: meta.kind,
                title: meta.title,
                caps: meta.caps,
                owner: meta.owner,
                alive: true,
                generation: self.next_generation,
            },
        );
        id
    }

    pub fn get(&self, id: ContentId) -> Option<&ContentEntry> {
        self.entries.get(&id)
    }

    pub fn get_mut(&mut self, id: ContentId) -> Option<&mut ContentEntry> {
        self.entries.get_mut(&id)
    }

    pub fn remove(&mut self, id: ContentId) -> Option<ContentEntry> {
        self.entries.remove(&id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn list(&self) -> Vec<ContentId> {
        let mut ids: Vec<_> = self.entries.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// 没有被任何 pane 指向的内容 id。
    pub fn hidden(&self, pane_content: &HashMap<u64, ContentId>) -> Vec<ContentId> {
        let attached: std::collections::HashSet<ContentId> =
            pane_content.values().copied().collect();
        self.list()
            .into_iter()
            .filter(|id| !attached.contains(id))
            .collect()
    }

    pub fn remove_owner(&mut self, owner: &str) -> usize {
        let ids: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.owner.as_deref() == Some(owner))
            .map(|(id, _)| *id)
            .collect();
        for id in &ids {
            self.entries.remove(id);
        }
        ids.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(kind: ContentKind) -> ContentMeta {
        ContentMeta {
            kind,
            title: kind.as_str().to_string(),
            caps: ContentCaps::empty(),
            owner: None,
        }
    }

    #[test]
    fn ids_are_monotonic_and_removed_ids_are_not_reused() {
        let mut registry = ContentRegistry::default();
        let a = registry.insert(meta(ContentKind::Terminal));
        let b = registry.insert(meta(ContentKind::Panel));
        assert!(a < b);
        assert_eq!(registry.len(), 2);
        registry.remove(a);
        let c = registry.insert(meta(ContentKind::Custom));
        assert!(c > b, "removed id must not be reused");
    }

    #[test]
    fn hidden_reports_entries_without_a_pane() {
        let mut registry = ContentRegistry::default();
        let attached = registry.insert(meta(ContentKind::Buffer));
        let hidden = registry.insert(meta(ContentKind::Terminal));
        let panes = HashMap::from([(7, attached)]);
        assert_eq!(registry.hidden(&panes), vec![hidden]);
    }

    #[test]
    fn remove_owner_only_removes_matching_entries() {
        let mut registry = ContentRegistry::default();
        let mut owned = meta(ContentKind::Panel);
        owned.owner = Some("filetree".into());
        registry.insert(owned);
        registry.insert(meta(ContentKind::Panel));
        assert_eq!(registry.remove_owner("filetree"), 1);
        assert_eq!(registry.len(), 1);
    }
}
