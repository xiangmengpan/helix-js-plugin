#[macro_use]
pub mod macros;

pub mod action;
pub mod annotations;
pub mod breakpoint_remap;
pub mod clipboard;
pub mod content;
pub mod document;
pub mod editor;
pub mod events;
pub mod expansion;
pub mod fold;
pub mod graphics;
pub mod gutter;
pub mod handlers;
pub mod info;
pub mod input;
pub mod keyboard;
pub mod layout;
pub mod register;
pub mod scene;
pub mod session;
pub mod theme;
pub mod tree;
pub mod view;

use std::num::NonZeroUsize;

// uses NonZeroUsize so Option<DocumentId> use a byte rather than two
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct DocumentId(NonZeroUsize);

impl Default for DocumentId {
    fn default() -> DocumentId {
        DocumentId(NonZeroUsize::new(1).unwrap())
    }
}

/// 数值表示(JS 插件 buffers() 的 id;会话内有效,文档关闭后失效)
impl DocumentId {
    pub fn as_u64(&self) -> u64 {
        self.0.get() as u64
    }
}

#[cfg(test)]
impl DocumentId {
    /// Constructs a `DocumentId` with the given non-zero id, for use in tests
    /// that need several distinct ids without spinning up an `Editor`.
    pub(crate) fn new(id: usize) -> DocumentId {
        DocumentId(NonZeroUsize::new(id).expect("document id must be non-zero"))
    }
}

impl std::fmt::Display for DocumentId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_fmt(format_args!("{}", self.0))
    }
}

slotmap::new_key_type! {
    pub struct ViewId;
}

impl ViewId {
    /// JS/快照用的稳定数字 id（slotmap 的 idx + version，关闭后不会复用同一值）。
    pub fn as_u64(self) -> u64 {
        slotmap::Key::data(&self).as_ffi()
    }

    /// 从 [`ViewId::as_u64`] 的值还原；无效值只会得到不存在的 key，不会 panic。
    pub fn from_u64(raw: u64) -> Self {
        slotmap::KeyData::from_ffi(raw).into()
    }
}

pub enum Align {
    Top,
    Center,
    Bottom,
}

pub fn align_view(doc: &mut Document, view: &View, align: Align) {
    let doc_text = doc.text().slice(..);
    let cursor = doc.selection(view.id).primary().cursor(doc_text);
    let viewport = view.inner_area(doc);
    let last_line_height = viewport.height.saturating_sub(1);
    let mut view_offset = doc.view_offset(view.id);

    let relative = match align {
        Align::Center => last_line_height / 2,
        Align::Top => 0,
        Align::Bottom => last_line_height,
    };

    let text_fmt = doc.text_format(viewport.width, None);
    (view_offset.anchor, view_offset.vertical_offset) = char_idx_at_visual_offset(
        doc_text,
        cursor,
        -(relative as isize),
        0,
        &text_fmt,
        &view.text_annotations(doc, None, None),
    );
    doc.set_view_offset(view.id, view_offset);
}

pub use document::Document;
pub use editor::Editor;
use helix_core::char_idx_at_visual_offset;
pub use theme::Theme;
pub use view::View;
