//! Session-owned overlay layer stack.
//!
//! The component handles and their `SceneOverlay` metadata live in a cloneable
//! handle attached to the `Editor` session extension slot. `Compositor` keeps
//! only a clone of that handle, so the session is the single owner of layer
//! state and rendering/event/cursor dispatch all observe the same Scene source.

use std::cell::RefCell;
use std::rc::Rc;

use helix_view::scene::OverlayStack;
use helix_view::Editor;

use crate::compositor::Component;

#[derive(Clone, Default)]
pub(crate) struct SessionLayers {
    stack: Rc<RefCell<OverlayStack<Box<dyn Component>>>>,
}

impl SessionLayers {
    pub(crate) fn with_ref<R>(&self, f: impl FnOnce(&OverlayStack<Box<dyn Component>>) -> R) -> R {
        f(&self.stack.borrow())
    }

    pub(crate) fn with_mut<R>(
        &self,
        f: impl FnOnce(&mut OverlayStack<Box<dyn Component>>) -> R,
    ) -> R {
        f(&mut self.stack.borrow_mut())
    }

    #[cfg(test)]
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.stack, &other.stack)
    }
}

#[derive(Clone, Default)]
struct SessionLayersExtension(SessionLayers);

/// Attach the compositor's layer handle to the editor session extension slot.
pub(crate) fn bind(editor: &mut Editor, layers: &SessionLayers) {
    editor.with_extension::<SessionLayersExtension, _>(|slot| slot.0 = layers.clone());
}

#[cfg(test)]
pub(crate) fn attached(editor: &Editor) -> SessionLayers {
    editor.with_extension::<SessionLayersExtension, _>(|slot| slot.0.clone())
}
