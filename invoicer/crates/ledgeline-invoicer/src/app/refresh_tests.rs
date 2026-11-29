//! The watcher-less refresh (plan 51 V8, [`super::refresh`]) over books
//! opened the iOS app's way ([`OpenBooks::open_in`]): over a vault, with MBR
//! on embedded storage. The iOS crate's own tests (`invoicer-ffi`) drive the
//! same path through the scheme handler.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ledgeline_core::vault::{LocalVault, Vault, VaultPath};
use tokio::sync::broadcast::error::TryRecvError;

use super::books::{Changed, OpenBooks};
use super::refresh::RefreshKind;
use super::tests::copy_tree;

const INVOICE_105: &str = "invoices/2026-11-10 Customer X Invoice 105.md";

/// A copy of `invoicer/fixtures/accrual`, opened over a vault.
fn books() -> (tempfile::TempDir, PathBuf, Arc<OpenBooks>) {
    let dir = tempfile::tempdir().expect("tempdir");
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/accrual");
    let root = dir.path().join("books");
    copy_tree(&src, &root);
    let vault: Arc<dyn Vault> = Arc::new(LocalVault::new(&root));
    let books =
        OpenBooks::open_in(vault, VaultPath::new("books.journal").unwrap(), None).expect("opens");
    let root = books.vault().root().to_path_buf();
    (dir, root, Arc::new(books))
}

fn edit(path: &Path, from: &str, to: &str) {
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{from:?} in {}", path.display());
    std::fs::write(path, text.replace(from, to)).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_changed_is_unchanged() {
    let (_dir, _root, books) = books();
    let refreshed = books.refresh().await;
    assert_eq!(refreshed.kind, RefreshKind::Unchanged, "{refreshed:?}");
    assert!(refreshed.changed.is_empty());
    assert_eq!(books.refresh().await.kind, RefreshKind::Unchanged);
}

/// An edit the watcher would have reported: re-read, reconciled, and the
/// same `Changed` event the desktop sends.
#[tokio::test(flavor = "multi_thread")]
async fn an_edit_is_applied_as_the_watcher_would() {
    let (_dir, root, books) = books();
    let mut events = books.subscribe();
    edit(
        &root.join(INVOICE_105),
        "Senior architect hours",
        "Principal architect hours",
    );
    let refreshed = books.refresh().await;
    assert_eq!(refreshed.kind, RefreshKind::Reloaded, "{refreshed:?}");
    assert_eq!(refreshed.changed, vec![INVOICE_105.to_string()]);
    assert_eq!(
        events.try_recv().expect("an event"),
        Changed {
            paths: vec![INVOICE_105.to_string()]
        }
    );
    {
        let session = books.session();
        let doc = session.find("105").expect("105");
        assert!(
            session
                .vault()
                .read(&doc.path)
                .is_ok_and(|b| String::from_utf8_lossy(&b).contains("Principal architect hours"))
        );
    }
    assert_eq!(
        books.refresh().await.kind,
        RefreshKind::Unchanged,
        "applied once"
    );
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));

    // The journal: re-read (by content too, so an edit that kept the size
    // and time is still seen).
    let journal = root.join("books.journal");
    let text = std::fs::read_to_string(&journal).unwrap();
    std::fs::write(
        &journal,
        format!("{text}\n2026-11-20 Coffee\n    expenses:office  $4\n    assets:checking\n"),
    )
    .unwrap();
    let refreshed = books.refresh().await;
    assert_eq!(refreshed.kind, RefreshKind::Reloaded, "{refreshed:?}");
    assert_eq!(refreshed.changed, vec!["books.journal".to_string()]);
    assert!(
        books.session().changed_journal_files().is_empty(),
        "re-read"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_journal_that_no_longer_reads_fails_and_keeps_the_books() {
    let (_dir, root, books) = books();
    let journal = root.join("books.journal");
    let text = std::fs::read_to_string(&journal).unwrap();
    std::fs::write(&journal, format!("{text}\ninclude missing.journal\n")).unwrap();
    let refreshed = books.refresh().await;
    assert_eq!(refreshed.kind, RefreshKind::Failed, "{refreshed:?}");
    assert!(refreshed.problem.is_some());
    // Still served as they were.
    assert!(books.session().find("105").is_ok());
}

/// MBR's index follows without its watcher: a new note is in it after a
/// refresh, a removed one is gone; a change under `.mbr/` rebuilds it.
#[tokio::test(flavor = "multi_thread")]
async fn mbrs_index_follows_added_and_removed_notes() {
    let (_dir, root, books) = books();
    let note =
        |books: &OpenBooks, name: &str| books.mbr_site().notes().any(|n| n.path == Path::new(name));
    // The first refresh waits for MBR's first scan.
    assert_eq!(books.refresh().await.kind, RefreshKind::Unchanged);
    assert!(note(&books, INVOICE_105));
    let added = "customers/Northwind.md";
    std::fs::write(
        root.join(added),
        "---\ntitle: Northwind\n---\n\n# Northwind\n",
    )
    .unwrap();
    assert!(!note(&books, added));
    let refreshed = books.refresh().await;
    assert_eq!(refreshed.kind, RefreshKind::Reloaded, "{refreshed:?}");
    assert!(refreshed.mbr_changed);
    assert!(note(&books, added), "indexed");
    std::fs::remove_file(root.join(added)).unwrap();
    books.refresh().await;
    assert!(!note(&books, added), "dropped");

    let before = books.mbr_site().repo().vault().root().to_path_buf();
    std::fs::create_dir_all(root.join(".mbr")).unwrap();
    std::fs::write(root.join(".mbr/config.toml"), "sidebar_max_items = 7\n").unwrap();
    let refreshed = books.refresh().await;
    assert!(refreshed.mbr_changed, "{refreshed:?}");
    assert!(
        refreshed.changed.is_empty(),
        ".mbr/ is MBR's, not the books'"
    );
    assert_eq!(books.mbr_site().repo().vault().root(), before);
}
