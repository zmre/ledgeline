//! Undoing a saved change puts every file back byte for byte, and only when
//! it still is what the change wrote.

use ledgeline_core::edit::{
    EditError, InsertPosition, JournalEditor, LineEdit, SavedChange, UndoError,
};
use ledgeline_core::model::{Status, Tindex, Transaction};
use ledgeline_core::vault::{MemVault, Vault, VaultPath};
use std::sync::Arc;

const MAIN: &str = "\
\u{feff}; Household
include other.journal
include accounts.journal

2026-01-01 * Opening
    assets:cash  $100.00
    equity:opening

; the café one
2026-01-03 Café Größe  ; note:kept
    expenses:food     $4.50
    assets:cash

2026-01-03 Café Größe
    expenses:food     $5.50
    assets:cash
";

const OTHER: &str = "2026-01-02 * Corner Shop\r\n    expenses:food  $10.00\r\n    assets:cash\r\n";

const ACCOUNTS: &str = "account assets:cash\naccount expenses:food\n";

fn path(name: &str) -> VaultPath {
    VaultPath::new(name).expect("path")
}

fn books() -> (Arc<MemVault>, JournalEditor) {
    let vault = Arc::new(
        MemVault::with_root("/books")
            .with_file("main.journal", MAIN)
            .with_file("other.journal", OTHER)
            .with_file("accounts.journal", ACCOUNTS),
    );
    let editor = JournalEditor::open_in(vault.clone(), path("main.journal")).expect("opens");
    (vault, editor)
}

fn on_disk(vault: &MemVault) -> [String; 3] {
    ["main.journal", "other.journal", "accounts.journal"]
        .map(|name| String::from_utf8(vault.read(&path(name)).expect("read")).expect("utf-8"))
}

/// Make `edit`, save it, and answer what undoes it.
fn saved(
    editor: &mut JournalEditor,
    edit: impl FnOnce(&mut JournalEditor) -> Result<(), EditError>,
) -> SavedChange {
    edit(editor).expect("edits");
    let change = editor.pending_change().expect("something changed");
    editor.save().expect("saves");
    change
}

fn find(editor: &JournalEditor, description: &str) -> Tindex {
    editor
        .journal()
        .transactions
        .iter()
        .find(|txn| txn.description == description)
        .expect("transaction")
        .index
}

fn like(editor: &JournalEditor, date: &str, description: &str) -> Transaction {
    let mut txn = editor.journal().transactions[0].clone();
    txn.date = date.to_string();
    txn.description = description.to_string();
    txn
}

type Edit = fn(&mut JournalEditor) -> Result<(), EditError>;

#[test]
fn every_kind_of_edit_is_undone_byte_for_byte() {
    let edits: Vec<(&str, Edit, Option<&str>)> = vec![
        (
            "add in date order",
            |e| {
                let txn = like(e, "2026-01-02", "Added");
                e.add_transaction(&txn, InsertPosition::DateOrdered)
            },
            None,
        ),
        (
            "add at the end",
            |e| {
                let txn = like(e, "2026-01-09", "Added");
                e.add_transaction(&txn, InsertPosition::Append)
            },
            None,
        ),
        (
            "delete one with its comment, before one that starts the same",
            |e| {
                let index = find(e, "Café Größe");
                e.delete_transaction(index)
            },
            Some("Café Größe"),
        ),
        (
            "delete the only entry of a CRLF file",
            |e| {
                let index = find(e, "Corner Shop");
                e.delete_transaction(index)
            },
            Some("Corner Shop"),
        ),
        (
            "rename",
            |e| {
                let index = find(e, "Corner Shop");
                e.set_description(index, "Cornér Shop")
            },
            Some("Corner Shop"),
        ),
        (
            "status",
            |e| {
                let index = find(e, "Opening");
                e.set_status(index, Status::Unmarked)
            },
            Some("Opening"),
        ),
        (
            "account",
            |e| {
                let index = find(e, "Corner Shop");
                e.set_posting_account(index, 0, "expenses:household")
            },
            Some("Corner Shop"),
        ),
        (
            "two files at once",
            |e| {
                let (shop, opening) = (find(e, "Corner Shop"), find(e, "Opening"));
                e.set_description(shop, "Shop")?;
                e.set_description(opening, "Start")
            },
            Some("Opening"),
        ),
        (
            "a file of directives only",
            |e| {
                e.edit_lines(
                    &path("accounts.journal"),
                    &[LineEdit {
                        line: 2,
                        expected: "account expenses:food".to_string(),
                        replacement: None,
                    }],
                )
            },
            None,
        ),
    ];
    // Also through an editor that re-read the files since, as the app's does
    // when its file watcher notices the save.
    for ((name, edit, shows), reopened) in edits
        .into_iter()
        .flat_map(|edit| [(edit, false), (edit, true)])
    {
        let (vault, mut editor) = books();
        let before = on_disk(&vault);
        let change = saved(&mut editor, edit);
        let written = on_disk(&vault);
        assert_ne!(written, before, "{name}: wrote something");
        if reopened {
            editor = editor.reopen().expect("reopens");
        }
        let index = editor.undo_change(&change).expect(name);
        assert_eq!(on_disk(&vault), written, "{name}: nothing until the save");
        let shown = index.map(|index| {
            let txns = &editor.journal().transactions;
            let txn = txns.iter().find(|txn| txn.index == index);
            txn.expect("it is there").description.clone()
        });
        assert_eq!(shown.as_deref(), shows, "{name}: the entry it is about");
        editor.save().expect("saves");
        assert_eq!(on_disk(&vault), before, "{name}: undone");
        let fresh = JournalEditor::open_in(vault.clone(), path("main.journal")).expect("opens");
        assert_eq!(editor.journal(), fresh.journal(), "{name}: re-read");
    }
}

#[test]
fn several_undos_in_a_row_walk_back_to_the_start() {
    let (vault, mut editor) = books();
    let mut states = vec![on_disk(&vault)];
    let mut changes = Vec::new();
    for name in ["One", "Two", "Three"] {
        changes.push(saved(&mut editor, |e| {
            let index = Tindex(1);
            e.set_description(index, name)
        }));
        states.push(on_disk(&vault));
    }
    states.pop();
    while let (Some(change), Some(before)) = (changes.pop(), states.pop()) {
        editor.undo_change(&change).expect("undone");
        editor.save().expect("saves");
        assert_eq!(on_disk(&vault), before);
    }
}

#[test]
fn an_older_change_to_the_same_file_waits_for_the_newer_one() {
    let (_, mut editor) = books();
    let first = saved(&mut editor, |e| {
        let index = find(e, "Opening");
        e.set_description(index, "Start")
    });
    let elsewhere = saved(&mut editor, |e| {
        let index = find(e, "Corner Shop");
        e.set_description(index, "Shop")
    });
    let second = saved(&mut editor, |e| {
        let index = find(e, "Start");
        e.set_description(index, "Beginning")
    });
    assert!(first.shares_a_file_with(&second));
    assert!(!first.shares_a_file_with(&elsewhere));
    let refused = editor.undo_change(&first).expect_err("refused");
    assert_eq!(
        refused.to_string(),
        "main.journal has changed since, so this can no longer be undone"
    );
    editor
        .undo_change(&elsewhere)
        .expect("another file is free to go back");
}

#[test]
fn saves_joined_are_undone_as_one() {
    let (vault, mut editor) = books();
    let before = on_disk(&vault);
    let change = ["One", "Two", "Three"]
        .map(|name| saved(&mut editor, |e| e.set_description(Tindex(1), name)))
        .into_iter()
        .reduce(SavedChange::join)
        .expect("changes");
    editor.undo_change(&change).expect("undone");
    editor.save().expect("saves");
    assert_eq!(on_disk(&vault), before);
}

#[test]
fn an_outside_change_is_never_written_over() {
    let (vault, mut editor) = books();
    let change = saved(&mut editor, |e| {
        let (shop, opening) = (find(e, "Corner Shop"), find(e, "Opening"));
        e.set_description(shop, "Shop")?;
        e.set_description(opening, "Start")
    });
    let theirs = format!("{}\n; theirs\n", on_disk(&vault)[0]);
    let (_, revision) = vault
        .read_pinned(&path("main.journal"), None)
        .expect("read");
    vault
        .replace(&path("main.journal"), theirs.as_bytes(), &revision)
        .expect("their save");
    let after = on_disk(&vault);

    let refused = editor.undo_change(&change).expect_err("refused");
    assert!(matches!(
        refused,
        UndoError::Edit(EditError::ExternalChange)
    ));
    let mut editor = editor.reopen().expect("reopens");
    let refused = editor.undo_change(&change).expect_err("refused");
    assert!(
        matches!(&refused, UndoError::ChangedSince { file } if file == "main.journal"),
        "{refused:?}"
    );
    assert!(editor.dirty_sources().is_empty(), "neither file is touched");
    assert_eq!(on_disk(&vault), after);
}

#[test]
fn a_file_that_left_the_journal_is_refused() {
    let (vault, mut editor) = books();
    let change = saved(&mut editor, |e| {
        let index = find(e, "Corner Shop");
        e.set_description(index, "Shop")
    });
    let without = MAIN.replace("include other.journal\n", "");
    let (_, revision) = vault
        .read_pinned(&path("main.journal"), None)
        .expect("read");
    vault
        .replace(&path("main.journal"), without.as_bytes(), &revision)
        .expect("their save");
    let mut editor = editor.reopen().expect("reopens");
    let refused = editor.undo_change(&change).expect_err("refused");
    assert!(
        matches!(&refused, UndoError::Gone { file } if file == "other.journal"),
        "{refused:?}"
    );
}

#[test]
fn an_edit_that_changes_no_text_leaves_nothing_to_undo() {
    let (_, mut editor) = books();
    assert!(editor.pending_change().is_none());
    editor
        .set_description(Tindex(1), "Corner Shop")
        .expect("edits");
    assert!(editor.pending_change().is_none());
}
