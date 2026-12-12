//! A save that spans several files and fails part-way is rolled back, and is
//! never reported as "nothing written" while a file holds the new text.
//!
//! The failure is injected by a vault that refuses chosen `replace` calls, so
//! the check pass succeeds and the write pass fails on a later file — the
//! state that used to leave the first file saved behind an error saying the
//! save had not landed.

use ledgeline_core::edit::{EditError, JournalEditor};
use ledgeline_core::model::Tindex;
use ledgeline_core::vault::{Entry, MemVault, Revision, Vault, VaultError, VaultPath};
use std::path::Path;
use std::sync::{Arc, Mutex};

const MAIN: &str = "\
include other.journal

2026-01-01 * Opening
    assets:cash  $100.00
    equity:opening
";

const OTHER: &str = "\
2026-01-02 * Groceries
    expenses:food  $10.00
    assets:cash
";

/// [`MemVault`], except that the listed `(path, nth)` replaces fail: the
/// `nth` (1-based) `replace` of `path` returns an I/O error and writes nothing.
#[derive(Debug)]
struct Failing {
    inner: Arc<MemVault>,
    fail: Vec<(&'static str, usize)>,
    calls: Mutex<Vec<String>>,
}

impl Vault for Failing {
    fn root(&self) -> &Path {
        self.inner.root()
    }
    fn stat(&self, path: &VaultPath) -> Result<Option<Entry>, VaultError> {
        self.inner.stat(path)
    }
    fn list_dir(&self, dir: &VaultPath, cap: Option<usize>) -> Result<Vec<Entry>, VaultError> {
        self.inner.list_dir(dir, cap)
    }
    fn canonicalize(&self, path: &VaultPath) -> Result<VaultPath, VaultError> {
        self.inner.canonicalize(path)
    }
    fn read_prefix(&self, path: &VaultPath, max_len: u64) -> Result<Vec<u8>, VaultError> {
        self.inner.read_prefix(path, max_len)
    }
    fn read_pinned(
        &self,
        path: &VaultPath,
        cap: Option<u64>,
    ) -> Result<(Vec<u8>, Revision), VaultError> {
        self.inner.read_pinned(path, cap)
    }
    fn replace(
        &self,
        path: &VaultPath,
        bytes: &[u8],
        expected: &Revision,
    ) -> Result<Revision, VaultError> {
        let nth = {
            let mut calls = self.calls.lock().expect("calls");
            calls.push(path.to_string());
            calls.iter().filter(|p| *p == path.as_str()).count()
        };
        if self.fail.contains(&(path.as_str(), nth)) {
            return Err(VaultError::PermissionDenied {
                path: path.to_string(),
            });
        }
        self.inner.replace(path, bytes, expected)
    }
    fn write_atomic(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.inner.write_atomic(path, bytes)
    }
    fn create_new(&self, path: &VaultPath, bytes: &[u8]) -> Result<Revision, VaultError> {
        self.inner.create_new(path, bytes)
    }
    fn create_dir_all(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.inner.create_dir_all(path)
    }
    fn remove_file(&self, path: &VaultPath) -> Result<(), VaultError> {
        self.inner.remove_file(path)
    }
}

/// Both files edited in one editor over a vault failing `fail`.
fn edited(fail: Vec<(&'static str, usize)>) -> (Arc<MemVault>, JournalEditor) {
    let inner = Arc::new(
        MemVault::new()
            .with_file("main.journal", MAIN)
            .with_file("other.journal", OTHER),
    );
    let vault: Arc<dyn Vault> = Arc::new(Failing {
        inner: Arc::clone(&inner),
        fail,
        calls: Mutex::new(Vec::new()),
    });
    let mut editor =
        JournalEditor::open_in(vault, VaultPath::new("main.journal").expect("path")).expect("open");
    let opening = find(&editor, "Opening");
    let groceries = find(&editor, "Groceries");
    editor
        .set_description(opening, "Opening balance")
        .expect("edit main");
    editor
        .set_description(groceries, "Grocery store")
        .expect("edit other");
    (inner, editor)
}

fn find(editor: &JournalEditor, description: &str) -> Tindex {
    editor
        .journal()
        .transactions
        .iter()
        .find(|txn| txn.description == description)
        .map(|txn| txn.index)
        .expect("transaction")
}

#[test]
fn a_save_failing_on_the_second_file_puts_the_first_back() {
    // Files are written in path order: main.journal, then other.journal.
    let (inner, mut editor) = edited(vec![("other.journal", 1)]);
    let error = editor.save().expect_err("the second write fails");
    assert!(matches!(error, EditError::Io(_)), "{error:?}");
    assert_eq!(
        inner.text("main.journal").as_deref(),
        Some(MAIN),
        "the first file is rolled back"
    );
    assert_eq!(inner.text("other.journal").as_deref(), Some(OTHER));

    // The editor still holds both edits, and a retry (the vault no longer
    // failing) lands both — the rolled-back file is not "changed externally".
    editor.save().expect("a retry saves");
    assert!(
        inner
            .text("main.journal")
            .is_some_and(|text| text.contains("Opening balance"))
    );
    assert!(
        inner
            .text("other.journal")
            .is_some_and(|text| text.contains("Grocery store"))
    );
}

#[test]
fn a_roll_back_that_fails_too_names_the_partially_saved_file() {
    // The second file fails, and so does putting the first one back.
    let (inner, mut editor) = edited(vec![("other.journal", 1), ("main.journal", 2)]);
    let error = editor.save().expect_err("partially saved");
    match &error {
        EditError::PartiallySaved { files, .. } => {
            assert_eq!(files, &["main.journal".to_string()]);
        }
        other => panic!("expected PartiallySaved, got {other:?}"),
    }
    let message = error.to_string();
    assert!(message.contains("partially saved"), "{message}");
    assert!(message.contains("main.journal"), "{message}");
    assert!(
        inner
            .text("main.journal")
            .is_some_and(|text| text.contains("Opening balance")),
        "the file it names does hold the new text"
    );
    assert_eq!(inner.text("other.journal").as_deref(), Some(OTHER));
}
