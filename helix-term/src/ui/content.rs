//! 内容表：`ContentId` 独立于布局 pane id。
//!
//! `ContentRegistry` 持有组件本体与元数据；`LayoutTree` 只保存
//! `pane -> ContentId` 映射。隐藏内容就是没有 pane 指向的 entry。

use std::collections::HashMap;

use super::displayable::{ContentCaps, ContentKind, ContentMeta};
use crate::compositor::Component;

/// 内容 id：单调递增，不复用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentId(u64);

impl ContentId {
    pub fn as_u64(self) -> u64 {
        self.0
    }

    /// 从 JS 请求里的数字恢复 id；不保证存在，调用方必须再查表。
    pub fn from_u64(value: u64) -> Self {
        Self(value)
    }
}

/// 内容元数据、组件本体与存活状态。
pub struct ContentEntry {
    pub id: ContentId,
    pub kind: ContentKind,
    pub title: String,
    pub caps: ContentCaps,
    pub owner: Option<String>,
    /// 绑定文本视图的内容会带上 view id；terminal/panel 为 None。
    pub view_id: Option<helix_view::ViewId>,
    pub alive: bool,
    /// 创建代数；Phase C 暴露给 JS 做 stale 检测。
    pub generation: u64,
    component: Box<dyn Component>,
}

impl ContentEntry {
    pub fn component(&self) -> &dyn Component {
        &*self.component
    }

    pub fn component_mut(&mut self) -> &mut Box<dyn Component> {
        &mut self.component
    }

    pub fn into_component(self) -> Box<dyn Component> {
        self.component
    }
}

/// `ContentId -> ContentEntry` 表。
#[derive(Default)]
pub struct ContentRegistry {
    entries: HashMap<ContentId, ContentEntry>,
    next_id: u64,
    next_generation: u64,
}

impl ContentRegistry {
    pub fn insert(&mut self, component: Box<dyn Component>) -> ContentId {
        let meta = ContentMeta::of(&*component);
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
                view_id: meta.view_id,
                alive: true,
                generation: self.next_generation,
                component,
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

    pub fn component(&self, id: ContentId) -> Option<&dyn Component> {
        self.get(id).map(ContentEntry::component)
    }

    pub fn component_mut(&mut self, id: ContentId) -> Option<&mut Box<dyn Component>> {
        self.get_mut(id).map(ContentEntry::component_mut)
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

    pub fn entries(&self) -> impl Iterator<Item = &ContentEntry> {
        self.entries.values()
    }

    pub fn entries_mut(&mut self) -> impl Iterator<Item = &mut ContentEntry> {
        self.entries.values_mut()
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
    use crate::compositor::{Context, Event, EventResult};
    use helix_view::graphics::Rect;

    struct Dummy(ContentKind);

    impl Component for Dummy {
        fn render(&mut self, _area: Rect, _surface: &mut tui::buffer::Buffer, _ctx: &mut Context) {}

        fn handle_event(&mut self, _event: &Event, _ctx: &mut Context) -> EventResult {
            EventResult::Ignored(None)
        }
    }

    impl super::super::displayable::Displayable for Dummy {
        fn kind(&self) -> ContentKind {
            self.0
        }

        fn title(&self) -> std::borrow::Cow<'_, str> {
            self.0.as_str().into()
        }

        fn capabilities(&self) -> ContentCaps {
            ContentCaps::empty()
        }
    }

    fn component(kind: ContentKind) -> Box<dyn Component> {
        Box::new(Dummy(kind))
    }

    #[test]
    fn ids_are_monotonic_and_removed_ids_are_not_reused() {
        let mut registry = ContentRegistry::default();
        let a = registry.insert(component(ContentKind::Terminal));
        let b = registry.insert(component(ContentKind::Panel));
        assert!(a < b);
        assert_eq!(registry.len(), 2);
        registry.remove(a);
        let c = registry.insert(component(ContentKind::Custom));
        assert!(c > b, "removed id must not be reused");
    }

    #[test]
    fn hidden_reports_entries_without_a_pane() {
        let mut registry = ContentRegistry::default();
        let attached = registry.insert(component(ContentKind::Buffer));
        let hidden = registry.insert(component(ContentKind::Terminal));
        let panes = HashMap::from([(7, attached)]);
        assert_eq!(registry.hidden(&panes), vec![hidden]);
    }

    #[test]
    fn remove_owner_only_removes_matching_entries() {
        let mut registry = ContentRegistry::default();
        // insert 后手工改 owner，模拟插件归属。
        let id = registry.insert(component(ContentKind::Panel));
        registry.get_mut(id).unwrap().owner = Some("filetree".into());
        registry.insert(component(ContentKind::Panel));
        assert_eq!(registry.remove_owner("filetree"), 1);
        assert_eq!(registry.len(), 1);
    }
}
