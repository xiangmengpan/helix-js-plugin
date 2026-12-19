use helix_event::register_hook;
use helix_view::events::DocumentFocusLost;
use helix_view::handlers::Handlers;

use crate::job::{self};
use crate::ui;

pub(super) fn register_hooks(_handlers: &Handlers) {
    register_hook!(move |_event: &mut DocumentFocusLost<'_>| {
        job::dispatch_blocking(move |_, compositor, mut _js| {
            if compositor.with_find_mut::<ui::Prompt, _>(|_| ()).is_some() {
                compositor.remove_type::<ui::Prompt>(None);
            }
        });
        Ok(())
    });
}
