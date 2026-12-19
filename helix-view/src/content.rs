//! Pure content-table data shared by the session layout and term UI.
//!
//! `ContentId`, content metadata, and the generic registry live here without
//! knowing the frontend's component trait. The terminal crate instantiates the
//! registry with its `Box<dyn Component>` handle and stores it inside
//! [`crate::layout::LayoutState`].

use std::collections::HashMap;

use bitflags::bitflags;

use crate::ViewId;

/// Stable content identity independent from pane ids; never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContentId(u64);

impl ContentId {
    pub fn as_u64(self) -> u64 {
        self.0
    }

    /// Restore an id from a JS-requested number; callers must still look it up.
    pub fn from_u64(value: u64) -> Self {
        Self(value)
    }
}

/// Stable content category, decoupled from component type names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentKind {
    Editor,
    Buffer,
    Terminal,
    Panel,
    Picker,
    Custom,
}

impl ContentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ContentKind::Editor => "editor",
            ContentKind::Buffer => "buffer",
            ContentKind::Terminal => "terminal",
            ContentKind::Panel => "panel",
            ContentKind::Picker => "picker",
            ContentKind::Custom => "custom",
        }
    }
}

bitflags! {
    /// Content capability bits declared by providers.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct ContentCaps: u16 {
        const EDITABLE   = 1 << 0;
        const SCROLLABLE = 1 << 1;
        const SEARCHABLE = 1 << 2;
        const CLOSABLE   = 1 << 3;
        const SPLITTABLE = 1 << 5;
    }
}

/// Metadata snapshot captured when a content entry is inserted.
#[derive(Debug, Clone)]
pub struct ContentMeta {
    pub kind: ContentKind,
    pub title: String,
    pub caps: ContentCaps,
    pub owner: Option<String>,
    /// View bound to buffer-like content; terminal/panel contents use `None`.
    pub view_id: Option<ViewId>,
}

/// Metadata plus the frontend-owned component handle for one content id.
pub struct ContentEntry<C> {
    pub id: ContentId,
    pub kind: ContentKind,
    pub title: String,
    pub caps: ContentCaps,
    pub owner: Option<String>,
    pub view_id: Option<ViewId>,
    pub alive: bool,
    /// Creation generation exposed to JS for stale-reference detection.
    pub generation: u64,
    component: C,
}

impl<C> ContentEntry<C> {
    pub fn component(&self) -> &C {
        &self.component
    }

    pub fn component_mut(&mut self) -> &mut C {
        &mut self.component
    }

    pub fn into_component(self) -> C {
        self.component
    }
}

/// `ContentId -> ContentEntry<C>` table.
pub struct ContentRegistry<C> {
    entries: HashMap<ContentId, ContentEntry<C>>,
    next_id: u64,
    next_generation: u64,
}

impl<C> Default for ContentRegistry<C> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            next_id: 0,
            next_generation: 0,
        }
    }
}

impl<C> ContentRegistry<C> {
    pub fn insert_with(&mut self, meta: ContentMeta, component: C) -> ContentId {
        self.next_id = self.next_id.saturating_add(1);
        let id = ContentId::from_u64(self.next_id);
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

    pub fn get(&self, id: ContentId) -> Option<&ContentEntry<C>> {
        self.entries.get(&id)
    }

    pub fn get_mut(&mut self, id: ContentId) -> Option<&mut ContentEntry<C>> {
        self.entries.get_mut(&id)
    }

    pub fn component(&self, id: ContentId) -> Option<&C> {
        self.entries.get(&id).map(|entry| &entry.component)
    }

    pub fn component_mut(&mut self, id: ContentId) -> Option<&mut C> {
        self.entries.get_mut(&id).map(|entry| &mut entry.component)
    }

    pub fn remove(&mut self, id: ContentId) -> Option<ContentEntry<C>> {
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

    pub fn entries(&self) -> impl Iterator<Item = &ContentEntry<C>> {
        self.entries.values()
    }

    pub fn entries_mut(&mut self) -> impl Iterator<Item = &mut ContentEntry<C>> {
        self.entries.values_mut()
    }

    /// Ids with no pane pointing at them.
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
