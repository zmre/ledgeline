//! Automatic writes never leave the journal folder (#157). A file reached
//! through a symlink out of the folder and one reached by an include path out
//! of it (`../elsewhere/shared.journal`) are treated alike: the user's own
//! edit of what they hold writes through, but nothing the app does on its own
//! — placing a new transaction, sorting, tracking lots, an import target, an
//! automatic save — touches them.
#![cfg(unix)]

use ledgeline_core::edit::{EditError, InsertPosition, JournalEditor};
use ledgeline_core::model::{Commodity, Tindex};
use ledgeline_core::parse::parse_journal_in;
use ledgeline_core::vault::LocalVault;
use ledgeline_core::{journals, parse_journal};
use std::collections::HashMap;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

const SHARED: &str = "\
commodity 1 AAPL

2026-03-01 march
    expenses:a   $3.00
    assets:b

2026-01-01 january
    expenses:a   $1.00
    assets:b
";

/// How the shared file is reached from the folder.
#[derive(Clone, Copy, Debug)]
enum Reach {
    Link,
    Path,
}

/// `base/books/main.journal` including `base/elsewhere/shared.journal`, by a
/// link in `books` or by a `..` path; removed on drop.
struct Books {
    base: PathBuf,
}

impl Books {
    fn new(tag: &str, reach: Reach) -> Self {
        let base = std::env::temp_dir().join(format!(
            "ledgeline_automatic_writes_{}_{tag}_{reach:?}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("books")).expect("books");
        std::fs::create_dir_all(base.join("elsewhere")).expect("elsewhere");
        let base = base.canonicalize().expect("canonical");
        std::fs::write(base.join("elsewhere/shared.journal"), SHARED).expect("shared");
        let include = match reach {
            Reach::Link => {
                symlink(
                    base.join("elsewhere/shared.journal"),
                    base.join("books/shared.journal"),
                )
                .expect("link");
                "shared.journal"
            }
            Reach::Path => "../elsewhere/shared.journal",
        };
        std::fs::write(
            base.join("books/main.journal"),
            format!("include {include}\n"),
        )
        .expect("main");
        Self { base }
    }

    fn main(&self) -> PathBuf {
        self.base.join("books/main.journal")
    }

    fn shared_text(&self) -> String {
        std::fs::read_to_string(self.base.join("elsewhere/shared.journal")).expect("shared")
    }

    fn editor(&self) -> JournalEditor {
        JournalEditor::open(self.main()).expect("opens")
    }
}

impl Drop for Books {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn both(test: impl Fn(Reach)) {
    test(Reach::Link);
    test(Reach::Path);
}

/// The shared file's key, the journal's second source.
fn shared_key(editor: &JournalEditor) -> PathBuf {
    editor.journal().source_files[1].clone()
}

#[test]
fn a_new_transaction_is_never_placed_in_a_file_outside_the_folder() {
    both(|reach| {
        let books = Books::new("place", reach);
        let mut editor = books.editor();
        let txn = parse_journal(
            "2026-02-01 february\n    expenses:a   $2.00\n    assets:b\n",
            "x.journal",
        )
        .expect("parses")
        .transactions
        .remove(0);
        editor
            .add_transaction(&txn, InsertPosition::DateOrdered)
            .expect("added");
        editor
            .check_within_folder()
            .expect("only the folder changed");
        editor.save().expect("saves");
        assert_eq!(books.shared_text(), SHARED, "{reach:?}");
        let main = std::fs::read_to_string(books.main()).expect("main");
        assert!(main.contains("2026-02-01 february"), "{reach:?}: {main}");
    });
}

#[test]
fn a_sort_never_reorders_a_file_outside_the_folder() {
    both(|reach| {
        let books = Books::new("sort", reach);
        let mut editor = books.editor();
        let shared = editor.source_path(&shared_key(&editor)).expect("source");
        assert!(editor.is_outside_folder(&shared), "{reach:?}");
        assert_eq!(
            editor.sort_sources(&[shared]).expect("sorts"),
            0,
            "{reach:?}"
        );
        assert!(editor.dirty_sources().is_empty());
    });
}

#[test]
fn the_user_s_edit_writes_through_but_an_automatic_save_refuses() {
    both(|reach| {
        let books = Books::new("edit", reach);
        let mut editor = books.editor();
        let index = editor
            .journal()
            .transactions
            .iter()
            .find(|t| t.description == "january")
            .map(|t| t.index)
            .unwrap_or(Tindex(0));
        editor.set_description(index, "edited").expect("applies");
        assert!(
            matches!(
                editor.check_within_folder(),
                Err(EditError::OutsideFolder { .. })
            ),
            "{reach:?}: an automatic writer refuses"
        );
        assert!(editor.outside_folder_source(index).is_some(), "{reach:?}");
        editor.save().expect("the user's own edit writes through");
        assert!(
            books.shared_text().contains("2026-01-01 edited"),
            "{reach:?}"
        );
    });
}

#[test]
fn lot_tracking_never_edits_a_directive_outside_the_folder() {
    both(|reach| {
        let books = Books::new("lots", reach);
        let mut editor = books.editor();
        let refused = editor.set_commodity_lots(&Commodity("AAPL".to_string()), Some("fifo"));
        assert!(
            matches!(refused, Err(EditError::OutsideFolder { .. })),
            "{reach:?}: {refused:?}"
        );
        assert_eq!(books.shared_text(), SHARED);
    });
}

#[test]
fn a_file_outside_the_folder_is_never_a_write_target_but_is_editable() {
    both(|reach| {
        let books = Books::new("targets", reach);
        let (vault, main) = LocalVault::for_journal(&books.main()).expect("vault");
        let journal = parse_journal_in(&vault, &main, &HashMap::new())
            .expect("parses")
            .journal;
        let key = journal.source_files[1].clone();
        let targets = journals::targets_in(&vault, &journal);
        assert!(
            targets
                .iter()
                .all(|target| target.id == "main.journal" || !target.writable),
            "{reach:?}: {targets:?}"
        );
        assert!(!journals::writable_sources(&vault, &journal).contains(&key));
        assert!(journals::editable_sources(&vault, &journal).contains(&key));
    });
}
