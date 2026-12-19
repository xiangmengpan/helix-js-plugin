//! Term-side content registry facade: metadata types + generic registry live in
//! `helix_view::content`; this module just instantiates the registry with the
//! terminal `Box<dyn Component>` handle and computes metadata from components.

use std::collections::HashMap;

use super::displayable::content_meta_of;
use crate::compositor::Component;

pub use helix_view::content::{ContentCaps, ContentId, ContentKind, ContentMeta};

pub type ContentEntry = helix_view::content::ContentEntry<Box<dyn Component>>;
pub type ContentRegistry = helix_view::content::ContentRegistry<Box<dyn Component>>;

/// Insert a component by capturing its `Displayable` metadata first.
pub trait ContentRegistryExt {
    fn insert_component(&mut self, component: Box<dyn Component>) -> ContentId;
}

impl ContentRegistryExt for ContentRegistry {
    fn insert_component(&mut self, component: Box<dyn Component>) -> ContentId {
        let meta = content_meta_of(&*component);
        self.insert_with(meta, component)
    }
}

// Keep the old free-function path available for callers/tests that only need
// hidden-content queries without importing the trait.
pub fn hidden_content_ids(
    registry: &ContentRegistry,
    pane_content: &HashMap<u64, ContentId>,
) -> Vec<ContentId> {
    registry.hidden(pane_content)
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
        let a = registry.insert_component(component(ContentKind::Terminal));
        let b = registry.insert_component(component(ContentKind::Panel));
        assert!(a < b);
        assert_eq!(registry.len(), 2);
        registry.remove(a);
        let c = registry.insert_component(component(ContentKind::Custom));
        assert!(c > b, "removed id must not be reused");
    }

    #[test]
    fn hidden_reports_entries_without_a_pane() {
        let mut registry = ContentRegistry::default();
        let attached = registry.insert_component(component(ContentKind::Buffer));
        let hidden = registry.insert_component(component(ContentKind::Terminal));
        let panes = HashMap::from([(7, attached)]);
        assert_eq!(registry.hidden(&panes), vec![hidden]);
        assert_eq!(hidden_content_ids(&registry, &panes), vec![hidden]);
    }

    #[test]
    fn remove_owner_only_removes_matching_entries() {
        let mut registry = ContentRegistry::default();
        // insert 后手工改 owner，模拟插件归属。
        let id = registry.insert_component(component(ContentKind::Panel));
        registry.get_mut(id).unwrap().owner = Some("filetree".into());
        registry.insert_component(component(ContentKind::Panel));
        assert_eq!(registry.remove_owner("filetree"), 1);
        assert_eq!(registry.len(), 1);
    }
}
