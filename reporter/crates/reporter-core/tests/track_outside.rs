//! A tracker whose entries live in a file outside the folder, reached
//! through a link (plan 57 §6): a user's own entry writes through to it, an
//! automatic one is refused and writes nothing.

#![cfg(unix)]

use std::sync::Arc;

use ledgeline_core::Dec;
use ledgeline_core::vault::{LocalVault, Vault, VaultPath};
use reporter_core::track::{LogOptions, LogRequest, Outside, TrackError, Value, log};

#[test]
fn user_entries_write_through_links_and_automatic_ones_do_not() {
    let scratch = tempfile::tempdir().expect("scratch");
    let books = scratch.path().join("books");
    let shared = scratch.path().join("shared");
    std::fs::create_dir_all(&books).expect("books");
    std::fs::create_dir_all(&shared).expect("shared");
    let outside_text = "2026-01-01\n    (fitness:run)  2 mi\n";
    std::fs::write(shared.join("runs.journal"), outside_text).expect("runs");
    std::os::unix::fs::symlink(shared.join("runs.journal"), books.join("runs.journal"))
        .expect("link");
    std::fs::write(
        books.join("main.journal"),
        "account fitness:run  ; track: sum, unit: mi\ninclude runs.journal\n",
    )
    .expect("main");

    let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(&books).following_links_out());
    let main = VaultPath::new("main.journal").expect("path");
    let request = LogRequest {
        tracker: "run".into(),
        value: Value::Number(Dec::new(3, 0)),
        date: "2026-01-02".into(),
        tags: Vec::new(),
        note: String::new(),
    };
    let automatic = LogOptions {
        outside: Outside::Refuse,
        ..LogOptions::default()
    };
    let error = log(Arc::clone(&vault), &main, &request, &automatic).expect_err("refused");
    assert!(matches!(error, TrackError::Outside(_)), "{error}");
    assert_eq!(
        std::fs::read_to_string(shared.join("runs.journal")).expect("read"),
        outside_text
    );

    let logged = log(vault, &main, &request, &LogOptions::default()).expect("written through");
    assert_eq!(
        logged.target.file,
        VaultPath::new("runs.journal").expect("path")
    );
    assert_eq!(
        std::fs::read_to_string(shared.join("runs.journal")).expect("read"),
        "2026-01-01\n    (fitness:run)  2 mi\n\n2026-01-02\n    (fitness:run)  3 mi\n"
    );
    assert!(
        std::fs::symlink_metadata(books.join("runs.journal"))
            .expect("still there")
            .file_type()
            .is_symlink(),
        "the link stays a link"
    );
}
