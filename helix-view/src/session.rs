use crate::Editor;

/// Explicit owner for one editor session.
///
/// `H` is the host-owned extension/runtime handle (for the terminal frontend this
/// is the JS plugin host). Keeping it generic lets `helix-view` own the shell
/// without depending on `helix-js`.
pub struct Session<H = ()> {
    pub editor: Editor,
    pub js_host: H,
}

impl<H> Session<H> {
    pub fn new(editor: Editor, js_host: H) -> Self {
        Self { editor, js_host }
    }

    pub fn into_parts(self) -> (Editor, H) {
        (self.editor, self.js_host)
    }

    pub fn split_mut(&mut self) -> (&mut Editor, &mut H) {
        (&mut self.editor, &mut self.js_host)
    }
}
