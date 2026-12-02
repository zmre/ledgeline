//! [`JournalEditor::sort_sources`]: the in-memory date sort the
//! `autoSortJournal` preference runs over the files a change touched.
//!
//! Byte-exact on purpose: the sort is [`ledgeline_core::sort`]'s, so the
//! expected texts are that module's output, and the editor must neither
//! re-render nor lose anything on the way through.

use ledgeline_core::edit::JournalEditor;
use ledgeline_core::model::Tindex;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// A unique scratch directory that removes itself on drop, including on panic.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ledgeline-edit-sort-{name}-{}-{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        Self(dir)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, text).expect("write file");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn editor(text: &str) -> JournalEditor {
    JournalEditor::from_text("/ledgeline-edit-sort/inline.journal", text).expect("journal parses")
}

/// Sort every source file of `editor`'s journal.
fn sort_all(editor: &mut JournalEditor) -> usize {
    let paths: Vec<_> = editor
        .source_fingerprints()
        .map(|(path, _)| path.clone())
        .collect();
    editor.sort_sources(&paths).expect("sorts")
}

fn txn(date: &str, payee: &str) -> String {
    format!("{date} {payee}\n    expenses:food  $1.00\n    assets:checking\n")
}

#[test]
fn an_out_of_order_file_is_sorted_in_memory_and_marked_dirty() {
    let text = format!(
        "account assets:checking\n\n{}\n{}\n{}",
        txn("2026-01-05", "Early"),
        txn("2026-01-20", "Late"),
        txn("2026-01-10", "Imported"),
    );
    let mut editor = editor(&text);

    // Both rows change lines: "moved" counts what Re-sort by date reports.
    assert_eq!(sort_all(&mut editor), 2);
    assert_eq!(
        editor.text(),
        format!(
            "account assets:checking\n\n{}\n{}\n{}",
            txn("2026-01-05", "Early"),
            txn("2026-01-10", "Imported"),
            txn("2026-01-20", "Late"),
        )
    );
    assert_eq!(editor.dirty_sources().len(), 1);
    let dates: Vec<_> = editor
        .journal()
        .transactions
        .iter()
        .map(|t| t.date.as_str())
        .collect();
    assert_eq!(dates, ["2026-01-05", "2026-01-10", "2026-01-20"]);
}

#[test]
fn a_sorted_file_is_left_alone() {
    let text = format!("{}\n{}", txn("2026-01-05", "A"), txn("2026-01-06", "B"));
    let mut editor = editor(&text);

    assert_eq!(sort_all(&mut editor), 0);
    assert_eq!(editor.text(), text);
    assert!(editor.dirty_sources().is_empty());
}

#[test]
fn a_yearless_date_leaves_the_file_as_it_is_rather_than_failing() {
    let text = format!(
        "Y 2026\n\n{}\n{}",
        txn("01/20", "Late"),
        txn("2026-01-10", "Early"),
    );
    let mut editor = editor(&text);

    assert_eq!(sort_all(&mut editor), 0);
    assert_eq!(editor.text(), text);
    assert!(editor.dirty_sources().is_empty());
}

#[test]
fn only_the_named_files_are_sorted() {
    let scratch = Scratch::new("named");
    let unsorted = format!("{}\n{}", txn("2026-02-20", "B"), txn("2026-02-10", "A"));
    scratch.write("other.journal", &unsorted);
    let main = scratch.write(
        "main.journal",
        &format!(
            "include other.journal\n\n{}\n{}",
            txn("2026-01-20", "B"),
            txn("2026-01-10", "A"),
        ),
    );
    let mut editor = JournalEditor::open(&main).expect("opens");
    let main_path = editor
        .source_fingerprints()
        .map(|(path, _)| path.clone())
        .find(|path| path.as_str().ends_with("main.journal"))
        .expect("main is a source");

    assert_eq!(
        editor
            .sort_sources(std::slice::from_ref(&main_path))
            .expect("sorts"),
        2
    );
    assert_eq!(editor.dirty_sources(), vec![main_path]);
    editor.save().expect("saves");
    assert_eq!(
        std::fs::read_to_string(&main).expect("reads"),
        format!(
            "include other.journal\n\n{}\n{}",
            txn("2026-01-10", "A"),
            txn("2026-01-20", "B"),
        )
    );
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("other.journal")).expect("reads"),
        unsorted
    );
}

#[test]
fn a_followed_transaction_is_found_at_its_new_index() {
    // `Late` (#2) moves to the end. The `Same` twins keep their order, so
    // following the second one (#3) finds the second one (#2 after the sort).
    let text = format!(
        "{}\n{}\n{}\n{}",
        txn("2026-01-05", "Same"),
        txn("2026-01-30", "Late"),
        txn("2026-01-05", "Same"),
        txn("2026-01-10", "Middle"),
    );
    let mut editor = editor(&text);
    let paths: Vec<_> = editor
        .source_fingerprints()
        .map(|(path, _)| path.clone())
        .collect();
    let follow = [Tindex(2), Tindex(3), Tindex(4), Tindex(99)];

    let (moved, followed) = editor
        .sort_sources_following(&paths, &follow)
        .expect("sorts");

    assert!(moved > 0);
    let found = |index: Tindex| {
        editor
            .journal()
            .transactions
            .iter()
            .find(|t| t.index == index)
            .map(|t| t.description.clone())
    };
    assert_eq!(found(followed[0]).as_deref(), Some("Late"));
    assert_eq!(followed[1], Tindex(2), "the second twin is second still");
    assert_eq!(found(followed[2]).as_deref(), Some("Middle"));
    assert_eq!(
        followed[3],
        Tindex(99),
        "an unknown index comes back as it was"
    );
    assert_eq!(followed[0], Tindex(4), "Late is last now");
}

#[test]
fn following_without_a_sort_returns_the_indices_unchanged() {
    let text = format!("{}\n{}", txn("2026-01-05", "A"), txn("2026-01-06", "B"));
    let mut editor = editor(&text);
    let paths: Vec<_> = editor
        .source_fingerprints()
        .map(|(path, _)| path.clone())
        .collect();
    assert_eq!(
        editor
            .sort_sources_following(&paths, &[Tindex(2)])
            .expect("no-op"),
        (0, vec![Tindex(2)])
    );
}
