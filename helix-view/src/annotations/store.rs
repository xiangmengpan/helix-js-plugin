//! Anchored annotations with stable IDs and transaction remapping.
//!
//! Coordinates are character indices in the document. Points follow edits with
//! `Assoc::After`; ranges keep their start (`Assoc::Before`) and end
//! (`Assoc::After`), are clamped to the new text length, and collapsed ranges
//! are dropped.

use helix_core::{Assoc, ChangeSet, Diagnostic, RopeSlice};

/// Stable annotation identity; preserved across transactions until removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AnnotationId(u64);

impl AnnotationId {
    pub fn as_u64(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnnotationAnchor {
    Point(usize),
    Range {
        start: usize,
        end: usize,
    },
    /// Diagnostic range with its legacy word-boundary association rules.
    DiagnosticRange {
        start: usize,
        end: usize,
        starts_at_word: bool,
        ends_at_word: bool,
        zero_width: bool,
    },
    /// Fold range aligned to line starts during remapping.
    FoldRange {
        start: usize,
        end: usize,
    },
    /// View-level metadata without a text anchor (for example inlay-hint request state).
    Unanchored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlayHintKind {
    Type,
    Parameter,
    Other,
    PaddingBefore,
    PaddingAfter,
}

#[derive(Debug, Clone)]
pub enum AnnotationData {
    VirtualText {
        text: String,
        style: Option<String>,
    },
    Highlight {
        style: Option<String>,
    },
    Diagnostic {
        diagnostic: Diagnostic,
    },
    InlayHintsMarker {
        view_id: u64,
        first_line: usize,
        last_line: usize,
    },
    InlayHint {
        view_id: u64,
        kind: InlayHintKind,
        text: String,
    },
    Fold,
}

#[derive(Debug, Clone)]
pub struct Annotation {
    pub id: AnnotationId,
    pub anchor: AnnotationAnchor,
    pub data: AnnotationData,
}

/// Per-document annotation store. Revision increases on every mutation.
#[derive(Debug, Clone, Default)]
pub struct AnnotationStore {
    next_id: u64,
    revision: u64,
    entries: Vec<Annotation>,
}

impl AnnotationStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Annotation> {
        self.entries.iter()
    }

    pub fn get(&self, id: AnnotationId) -> Option<&Annotation> {
        self.entries.iter().find(|a| a.id == id)
    }

    fn alloc_id(&mut self) -> AnnotationId {
        self.next_id = self.next_id.saturating_add(1);
        AnnotationId(self.next_id)
    }

    fn bump(&mut self) {
        self.revision = self.revision.saturating_add(1);
    }

    pub fn insert(&mut self, anchor: AnnotationAnchor, data: AnnotationData) -> AnnotationId {
        let id = self.alloc_id();
        let anchor = match anchor {
            AnnotationAnchor::Range { start, end } if start > end => AnnotationAnchor::Range {
                start: end,
                end: start,
            },
            anchor => anchor,
        };
        self.entries.push(Annotation { id, anchor, data });
        self.bump();
        id
    }

    pub fn insert_virtual_text(
        &mut self,
        char_idx: usize,
        text: impl Into<String>,
        style: Option<String>,
    ) -> AnnotationId {
        self.insert(
            AnnotationAnchor::Point(char_idx),
            AnnotationData::VirtualText {
                text: text.into(),
                style,
            },
        )
    }

    pub fn insert_highlight(
        &mut self,
        start: usize,
        end: usize,
        style: Option<String>,
    ) -> AnnotationId {
        self.insert(
            AnnotationAnchor::Range { start, end },
            AnnotationData::Highlight { style },
        )
    }

    pub fn insert_inlay_hint_point(
        &mut self,
        view_id: u64,
        kind: InlayHintKind,
        char_idx: usize,
        text: impl Into<String>,
    ) -> AnnotationId {
        self.insert(
            AnnotationAnchor::Point(char_idx),
            AnnotationData::InlayHint {
                view_id,
                kind,
                text: text.into(),
            },
        )
    }

    pub fn insert_inlay_hints_marker(
        &mut self,
        view_id: u64,
        first_line: usize,
        last_line: usize,
    ) -> AnnotationId {
        self.insert(
            AnnotationAnchor::Unanchored,
            AnnotationData::InlayHintsMarker {
                view_id,
                first_line,
                last_line,
            },
        )
    }

    pub fn insert_fold(&mut self, fold: crate::fold::Fold) -> AnnotationId {
        self.insert(
            AnnotationAnchor::FoldRange {
                start: fold.start,
                end: fold.end,
            },
            AnnotationData::Fold,
        )
    }

    pub fn insert_diagnostic(&mut self, diagnostic: Diagnostic) -> AnnotationId {
        let anchor = AnnotationAnchor::DiagnosticRange {
            start: diagnostic.range.start,
            end: diagnostic.range.end,
            starts_at_word: diagnostic.starts_at_word,
            ends_at_word: diagnostic.ends_at_word,
            zero_width: diagnostic.zero_width,
        };
        self.insert(anchor, AnnotationData::Diagnostic { diagnostic })
    }

    pub fn remove(&mut self, id: AnnotationId) -> bool {
        let before = self.entries.len();
        self.entries.retain(|a| a.id != id);
        let removed = self.entries.len() != before;
        if removed {
            self.bump();
        }
        removed
    }

    pub fn clear(&mut self) {
        if !self.entries.is_empty() {
            self.entries.clear();
            self.bump();
        }
    }

    /// Retain only entries matching `keep`; returns whether anything was removed.
    pub fn retain(&mut self, mut keep: impl FnMut(&Annotation) -> bool) -> bool {
        let before = self.entries.len();
        self.entries.retain(|a| keep(a));
        let changed = self.entries.len() != before;
        if changed {
            self.bump();
        }
        changed
    }

    /// Remap all anchors through `changes` using only the new text length.
    pub fn remap(&mut self, changes: &ChangeSet, text_len: usize) -> bool {
        self.remap_impl(changes, text_len, None)
    }

    /// Remap all anchors; fold anchors also align to line starts using `text`.
    pub fn remap_with_text(&mut self, changes: &ChangeSet, text: RopeSlice) -> bool {
        self.remap_impl(changes, text.len_chars(), Some(text))
    }

    fn remap_impl(
        &mut self,
        changes: &ChangeSet,
        text_len: usize,
        text: Option<RopeSlice>,
    ) -> bool {
        let mut changed = false;
        let mut kept = Vec::with_capacity(self.entries.len());
        for mut annotation in self.entries.drain(..) {
            match &mut annotation.anchor {
                AnnotationAnchor::Point(pos) => {
                    let next = changes.map_pos(*pos, Assoc::After).min(text_len);
                    if next != *pos {
                        changed = true;
                        *pos = next;
                    }
                    kept.push(annotation);
                }
                AnnotationAnchor::Range { start, end } => {
                    let next_start = changes.map_pos(*start, Assoc::Before).min(text_len);
                    let next_end = changes.map_pos(*end, Assoc::After).min(text_len);
                    if next_start != *start || next_end != *end {
                        changed = true;
                    }
                    if next_start >= next_end {
                        changed = true;
                        continue;
                    }
                    *start = next_start;
                    *end = next_end;
                    kept.push(annotation);
                }
                AnnotationAnchor::DiagnosticRange {
                    start,
                    end,
                    starts_at_word,
                    ends_at_word,
                    zero_width,
                } => {
                    let start_assoc = if *starts_at_word {
                        Assoc::BeforeWord
                    } else {
                        Assoc::After
                    };
                    let next_start = changes.map_pos(*start, start_assoc).min(text_len);
                    let next_end = if *zero_width {
                        next_start
                    } else {
                        let end_assoc = if *ends_at_word {
                            Assoc::AfterWord
                        } else {
                            Assoc::Before
                        };
                        changes.map_pos(*end, end_assoc).min(text_len)
                    };
                    if next_start != *start || next_end != *end {
                        changed = true;
                    }
                    if !*zero_width && next_start >= next_end {
                        changed = true;
                        continue;
                    }
                    *start = next_start;
                    *end = next_end;
                    kept.push(annotation);
                }
                AnnotationAnchor::FoldRange { start, end } => {
                    let next_start = changes.map_pos(*start, Assoc::After).min(text_len);
                    let next_end = changes.map_pos(*end, Assoc::After).min(text_len);
                    let Some(text) = text else {
                        if next_start >= next_end {
                            changed = true;
                            continue;
                        }
                        if next_start != *start || next_end != *end {
                            changed = true;
                            *start = next_start;
                            *end = next_end;
                        }
                        kept.push(annotation);
                        continue;
                    };
                    let start_line = text.char_to_line(next_start);
                    let end_line = text.char_to_line(next_end);
                    if next_end <= next_start || end_line < start_line + 2 {
                        changed = true;
                        continue;
                    }
                    let aligned_start = text.line_to_char(start_line);
                    let aligned_end = text.line_to_char(end_line);
                    if aligned_start != *start || aligned_end != *end {
                        changed = true;
                    }
                    *start = aligned_start;
                    *end = aligned_end;
                    kept.push(annotation);
                }
                AnnotationAnchor::Unanchored => {
                    kept.push(annotation);
                }
            }
        }
        self.entries = kept;
        if changed {
            self.bump();
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use helix_core::{Rope, Transaction};

    fn changes_for(doc: &Rope, edit: (usize, usize, Option<&str>)) -> ChangeSet {
        Transaction::change(
            doc,
            std::iter::once((edit.0, edit.1, edit.2.map(|s| s.into()))),
        )
        .changes()
        .clone()
    }

    #[test]
    fn insert_remove_clear_preserve_ids_and_bump_revision() {
        let mut store = AnnotationStore::new();
        assert_eq!(store.revision(), 0);
        let a = store.insert_virtual_text(1, "a", None);
        let b = store.insert_highlight(0, 2, Some("ui.selection".into()));
        assert!(a < b);
        assert_eq!(store.len(), 2);
        assert_eq!(store.revision(), 2);

        assert!(store.remove(a));
        assert!(!store.remove(a));
        assert_eq!(store.len(), 1);
        assert_eq!(store.get(b).unwrap().id, b);
        assert_eq!(store.revision(), 3);

        store.clear();
        assert!(store.is_empty());
        assert_eq!(store.revision(), 4);
        // ID allocation is monotonic and never reused.
        let c = store.insert_virtual_text(0, "c", None);
        assert!(c > b);
    }

    #[test]
    fn remap_moves_points_and_ranges_and_drops_collapsed() {
        let doc = Rope::from("one two");
        // Insert "XY" at char 4 ("two" -> "XYtwo").
        let changes = changes_for(&doc, (4, 4, Some("XY")));
        let mut store = AnnotationStore::new();
        let before = store.insert_virtual_text(2, "before", None);
        let at_insert = store.insert_virtual_text(4, "after", None);
        let range = store.insert_highlight(2, 5, None);
        let at_end = store.insert_virtual_text(7, "end", None);
        let rev = store.revision();

        assert!(store.remap(&changes, 9));
        assert!(store.revision() > rev);
        assert_eq!(
            store.get(before).unwrap().anchor,
            AnnotationAnchor::Point(2)
        );
        assert_eq!(
            store.get(at_insert).unwrap().anchor,
            AnnotationAnchor::Point(6)
        );
        assert_eq!(
            store.get(range).unwrap().anchor,
            AnnotationAnchor::Range { start: 2, end: 7 }
        );
        assert_eq!(
            store.get(at_end).unwrap().anchor,
            AnnotationAnchor::Point(9)
        );
        // Stable ID survived remap.
        assert_eq!(store.get(range).unwrap().id, range);
        assert_eq!(store.get(at_end).unwrap().id, at_end);
    }

    #[test]
    fn diagnostic_ranges_follow_word_assoc_and_keep_zero_width_points() {
        let doc = Rope::from("fn foo()\n");
        // Insert "x" right before "foo": word-boundary start tracks before the word.
        let changes = changes_for(&doc, (3, 3, Some("x")));
        let mut store = AnnotationStore::new();
        let mut diag = Diagnostic {
            range: helix_core::diagnostic::Range { start: 3, end: 6 },
            ends_at_word: true,
            starts_at_word: true,
            zero_width: false,
            line: 0,
            message: "m".into(),
            severity: None,
            code: None,
            provider: helix_core::diagnostic::DiagnosticProvider::Linter { name: "t".into() },
            tags: Vec::new(),
            source: None,
            data: None,
        };
        let id = store.insert_diagnostic(diag.clone());
        let point = {
            diag.range = helix_core::diagnostic::Range { start: 3, end: 3 };
            diag.zero_width = true;
            diag.starts_at_word = false;
            diag.ends_at_word = false;
            store.insert_diagnostic(diag)
        };
        assert!(store.remap(&changes, 10));
        // BeforeWord keeps the word start at 3; AfterWord end shifts to 7.
        let kept = store.get(id).unwrap();
        assert_eq!(
            kept.anchor,
            AnnotationAnchor::DiagnosticRange {
                start: 3,
                end: 7,
                starts_at_word: true,
                ends_at_word: true,
                zero_width: false,
            }
        );
        let point_anchor = &store.get(point).unwrap().anchor;
        assert!(matches!(
            point_anchor,
            AnnotationAnchor::DiagnosticRange {
                start: 4,
                end: 4,
                zero_width: true,
                ..
            }
        ));
    }

    #[test]
    fn fold_anchors_remap_and_align_to_line_starts() {
        use crate::fold::Fold;
        let old = Rope::from("aaa\nbbb\nccc\n");
        let txn = Transaction::change(
            &old,
            std::iter::once((0, 0, Some(helix_core::Tendril::from("x")))),
        );
        let mut new = old.clone();
        assert!(txn.changes().apply(&mut new));
        let mut store = AnnotationStore::new();
        let id = store.insert_fold(Fold::new(0, 8).unwrap());
        assert!(store.remap_with_text(txn.changes(), new.slice(..)));
        assert_eq!(
            store.get(id).unwrap().anchor,
            AnnotationAnchor::FoldRange { start: 0, end: 9 }
        );

        // Deleting the folded body drops the fold.
        let txn = Transaction::change(
            &old,
            std::iter::once((4, 8, Some(helix_core::Tendril::new()))),
        );
        let mut new = old.clone();
        assert!(txn.changes().apply(&mut new));
        let mut store = AnnotationStore::new();
        let id = store.insert_fold(Fold::new(0, 8).unwrap());
        assert!(store.remap_with_text(txn.changes(), new.slice(..)));
        assert!(store.get(id).is_none());
    }

    #[test]
    fn remap_clamps_to_new_text_length() {
        let doc = Rope::from("abc");
        // Delete "bc": new len 1.
        let changes = changes_for(&doc, (1, 3, None));
        let mut store = AnnotationStore::new();
        let point = store.insert_virtual_text(3, "end", None);
        let range = store.insert_highlight(2, 3, None);
        assert!(store.remap(&changes, 1));
        assert_eq!(store.get(point).unwrap().anchor, AnnotationAnchor::Point(1));
        assert!(
            store.get(range).is_none(),
            "range collapsing to same start/end is dropped"
        );
    }
}
