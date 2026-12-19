use std::sync::Arc;

use arc_swap::ArcSwap;
use helix_core::{syntax, Rope, Selection, Transaction};
use helix_view::{document::Document, editor::Config, ViewId};

#[test]
fn headless_open_edit_selection_and_view_snapshot() {
    let mut doc = Document::from(
        Rope::from("alpha\nbeta"),
        None,
        Arc::new(ArcSwap::new(Arc::new(Config::default()))),
        Arc::new(ArcSwap::from_pointee(syntax::Loader::default())),
    );
    let view = ViewId::default();
    doc.set_selection(view, Selection::single(0, 0));

    let txn = Transaction::change(
        doc.text(),
        vec![(0usize, 0usize, Some("hello ".into()))].into_iter(),
    )
    .with_selection(Selection::single(0, 6));
    assert!(doc.apply(&txn, view));

    assert_eq!(doc.text().to_string(), "hello alpha\nbeta");
    let selection = doc.selection(view);
    assert_eq!(selection.primary().anchor, 0);
    assert_eq!(selection.primary().head, 6);
    assert_eq!(selection.primary().fragment(doc.text().slice(..)), "hello ");

    let snapshot = doc
        .text()
        .to_string()
        .lines()
        .take(2)
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(snapshot, "hello alpha\nbeta");
}
