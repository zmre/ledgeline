//! Includes outside the granted folder (`crate::located`, `super::locate`):
//! every one asked for at once, by its in-folder name; once located, read and
//! conditionally written where it is, through the coordinator; never created
//! through; its text never in an error.
//!
//! The tree is `books/` (the grant) beside `elsewhere/` (where links lead and
//! picks are made), both under one canonical temp dir.

use std::path::{Path, PathBuf};

use ledgeline_core::vault::{Revision, VaultError};

use super::*;
use crate::located::{LocateItem, LocateKind};

const SHARED: &str = "\
2026-01-02 shared rent
    expenses:rent    $900.00
    assets:checking
";

const ARCHIVE: &str = "\
2025-06-01 archived purchase
    expenses:books    $30.00
    assets:checking
";

struct Tree {
    _dir: tempfile::TempDir,
    books: PathBuf,
    elsewhere: PathBuf,
    _cache: tempfile::TempDir,
}

impl Tree {
    fn new(main: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let books = base.join("books");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir_all(&books).unwrap();
        std::fs::create_dir_all(elsewhere.join("archive")).unwrap();
        std::fs::write(books.join("main.journal"), main).unwrap();
        std::fs::write(elsewhere.join("shared.journal"), SHARED).unwrap();
        std::fs::write(elsewhere.join("archive/2026.journal"), ARCHIVE).unwrap();
        Self {
            _dir: dir,
            books,
            elsewhere,
            _cache: tempfile::tempdir().unwrap(),
        }
    }

    /// `books/<name>` → `to`.
    fn link(&self, name: &str, to: &Path) {
        std::os::unix::fs::symlink(to, self.books.join(name)).unwrap();
    }

    fn located(&self, picks: &[(&str, &str)]) -> HashMap<String, String> {
        picks
            .iter()
            .map(|(at, pick)| {
                (
                    (*at).to_string(),
                    self.elsewhere.join(pick).to_string_lossy().into_owned(),
                )
            })
            .collect()
    }

    fn open(
        &self,
        located: HashMap<String, String>,
        coordinator: Option<Arc<FakeCoordinator>>,
    ) -> Result<Arc<LedgelineApp>, MobileError> {
        LedgelineApp::open(
            self.books.to_string_lossy().into_owned(),
            "main.journal".into(),
            Some(self._cache.path().to_string_lossy().into_owned()),
            None,
            coordinator.map(|c| c as Arc<dyn FileCoordinator>),
            located,
        )
    }

    /// The folder's vault, as `open` builds it.
    fn vault(
        &self,
        picks: &[(&str, &str)],
        coordinator: &Arc<FakeCoordinator>,
    ) -> CoordinatedVault {
        CoordinatedVault::new(
            &self.books,
            Some(Arc::clone(coordinator) as Arc<dyn FileCoordinator>),
        )
        .with_located(&self.located(picks))
        .unwrap()
    }
}

fn item(path: &str, kind: LocateKind, hint: Option<&str>) -> LocateItem {
    LocateItem {
        path: path.into(),
        kind,
        hint: hint.map(Into::into),
    }
}

fn needs_locate(result: Result<Arc<LedgelineApp>, MobileError>) -> (Vec<LocateItem>, String) {
    match result.err().expect("the open fails") {
        MobileError::NeedsLocate { items, message } => (items, message),
        other => panic!("expected NeedsLocate, got {other:?}"),
    }
}

/// A link out, a folder link out, a link to a Mac path that does not exist
/// here, and an include that is simply missing (a link iCloud did not sync):
/// all four asked for in ONE failed open, by in-folder name, with only the
/// link target's last component as a hint — never where it leads, never its
/// text. The probe that found them past the first left nothing behind.
#[test]
fn every_include_outside_the_folder_is_asked_for_at_once() {
    let tree = Tree::new(
        "include shared.journal\ninclude archive/2026.journal\ninclude gone.journal\n\
         include missing.journal\ninclude inside.journal\n",
    );
    std::fs::write(tree.books.join("inside.journal"), JOURNAL).unwrap();
    tree.link("shared.journal", &tree.elsewhere.join("shared.journal"));
    tree.link("archive", &tree.elsewhere.join("archive"));
    tree.link(
        "gone.journal",
        Path::new("/Users/somebody-else/Dropbox/gone.journal"),
    );

    let (items, message) = needs_locate(tree.open(HashMap::new(), None));
    assert_eq!(
        items,
        vec![
            item("archive", LocateKind::Folder, Some("archive")),
            item("gone.journal", LocateKind::File, Some("gone.journal")),
            item("missing.journal", LocateKind::File, None),
            item("shared.journal", LocateKind::File, Some("shared.journal")),
        ]
    );
    assert!(
        message.contains("archive, gone.journal, missing.journal, shared.journal")
            && message.contains("Locate each one"),
        "{message}"
    );
    for leak in [
        tree.elsewhere.to_string_lossy().as_ref(),
        "somebody-else",
        "shared rent",
    ] {
        assert!(!message.contains(leak), "{leak} in {message}");
    }
    // Nothing was written anywhere while probing.
    assert_eq!(
        std::fs::read_to_string(tree.elsewhere.join("shared.journal")).unwrap(),
        SHARED
    );
}

/// Once located — the file through its link, the folder with no link left at
/// all (iCloud dropped it) — the books open, every transaction is there, the
/// located place is named nowhere a client sees, and an edit to a located
/// file is the coordinator's conditional replace of the located file, with
/// the link left a link.
#[test]
fn located_includes_are_read_and_written_where_they_are() {
    let tree = Tree::new("include shared.journal\ninclude archive/2026.journal\n");
    tree.link("shared.journal", &tree.elsewhere.join("shared.journal"));
    let coordinator = Arc::new(FakeCoordinator::default());
    let app = tree
        .open(
            tree.located(&[("shared.journal", "shared.journal"), ("archive", "archive")]),
            Some(Arc::clone(&coordinator)),
        )
        .unwrap();
    assert_eq!(transaction_count(&app), 2);
    let elsewhere = tree.elsewhere.to_string_lossy().into_owned();
    for route in ["/transactions", "/api/journal"] {
        let body = String::from_utf8_lossy(&get(&app, route).body).into_owned();
        assert!(!body.contains(&elsewhere), "{route} names the pick: {body}");
    }

    // tindex 1 is the first transaction read: the located file's.
    let item: serde_json::Value =
        serde_json::from_slice(&get(&app, "/api/review/item/1").body).unwrap();
    let fingerprint = item["item"]["fingerprint"].as_str().unwrap();
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/transactions/1?fingerprint={fingerprint}"),
        None,
        true,
    );
    assert_eq!(
        deleted.status,
        200,
        "{}",
        String::from_utf8_lossy(&deleted.body)
    );
    assert_eq!(
        coordinator.calls(),
        vec![format!(
            "replace {}",
            tree.elsewhere.join("shared.journal").display()
        )]
    );
    assert!(
        !std::fs::read_to_string(tree.elsewhere.join("shared.journal"))
            .unwrap()
            .contains("shared rent")
    );
    assert!(
        std::fs::symlink_metadata(tree.books.join("shared.journal"))
            .unwrap()
            .file_type()
            .is_symlink(),
        "the link survives"
    );
    assert_eq!(transaction_count(&app), 1);
}

/// The Revision check holds through a located name: a change made since the
/// read is refused in Rust before the coordinator is asked, and one that lands
/// inside the coordinated write is refused there — both `Changed`, named by
/// the in-folder path, nothing written.
#[test]
fn a_conflicting_edit_to_a_located_file_is_refused() {
    let tree = Tree::new("include shared.journal\n");
    let coordinator = Arc::new(FakeCoordinator::default());
    let vault = tree.vault(&[("shared.journal", "shared.journal")], &coordinator);
    let shared = vp("shared.journal");
    let target = tree.elsewhere.join("shared.journal");

    let (bytes, read) = vault.read_pinned(&shared, None).unwrap();
    assert_eq!(bytes, SHARED.as_bytes());
    assert_eq!(read.identity, None, "coordinated: content-only revisions");
    std::fs::write(&target, "; edited on the Mac\n").unwrap();
    let refused = vault.replace(&shared, b"; mine\n", &read).unwrap_err();
    assert!(
        matches!(&refused, VaultError::Changed { path } if path == "shared.journal"),
        "{refused:?}"
    );
    assert!(coordinator.calls().is_empty());

    let (_, read) = vault.read_pinned(&shared, None).unwrap();
    *coordinator.sneak_in.lock().unwrap() = Some(b"; synced in\n".to_vec());
    assert!(matches!(
        vault.replace(&shared, b"; mine\n", &read),
        Err(VaultError::Changed { .. })
    ));
    assert_eq!(std::fs::read(&target).unwrap(), b"; synced in\n");

    let (_, read) = vault.read_pinned(&shared, None).unwrap();
    let written = vault.replace(&shared, b"; mine\n", &read).unwrap();
    assert_eq!(written, Revision::of_bytes(b"; mine\n"));
    assert_eq!(std::fs::read(&target).unwrap(), b"; mine\n");
}

/// Creates, unconditional writes and removals never go through a located
/// name (nor make a file beside it that would shadow the pick); reads below a
/// located folder name the in-folder path in their errors; listing and stat
/// below it describe the located entries under in-folder names; availability
/// and downloads go to the located place.
#[test]
fn creates_never_go_through_a_located_name() {
    let tree = Tree::new("include shared.journal\n");
    let coordinator = Arc::new(FakeCoordinator::default());
    let vault = tree.vault(
        &[("shared.journal", "shared.journal"), ("archive", "archive")],
        &coordinator,
    );
    let read_only = |result: Result<(), VaultError>| {
        assert!(
            matches!(result, Err(VaultError::ReadOnly { .. })),
            "{result:?}"
        );
    };
    read_only(vault.create_new(&vp("shared.journal"), b"x").map(drop));
    read_only(
        vault
            .create_new_shared(&vp("archive/new.journal"), b"x")
            .map(drop),
    );
    read_only(vault.write_atomic(&vp("shared.journal"), b"x").map(drop));
    read_only(vault.create_dir_all(&vp("archive/2027")));
    read_only(vault.remove_file(&vp("archive/2026.journal")));
    assert!(coordinator.calls().is_empty());
    assert!(!tree.books.join("shared.journal").exists());
    assert!(!tree.elsewhere.join("archive/new.journal").exists());
    assert!(tree.elsewhere.join("archive/2026.journal").exists());

    let missing = vault.read(&vp("archive/nope.journal")).unwrap_err();
    assert!(
        matches!(&missing, VaultError::NotFound { path } if path == "archive/nope.journal"),
        "{missing:?}"
    );
    let listed: Vec<String> = vault
        .list_dir(&vp("archive"), None)
        .unwrap()
        .into_iter()
        .map(|e| e.path.to_string())
        .collect();
    assert_eq!(listed, vec!["archive/2026.journal"]);
    let entry = vault.stat(&vp("archive/2026.journal")).unwrap().unwrap();
    assert!(entry.is_file());
    assert_eq!(entry.path, vp("archive/2026.journal"));
    assert_eq!(
        vault.local_path(&vp("archive/2026.journal")),
        Some(tree.elsewhere.join("archive/2026.journal"))
    );
    vault.request_download(&[vp("archive/2026.journal"), vp("main.journal")]);
    let mut downloads = coordinator.downloads.lock().unwrap().clone();
    downloads.sort();
    let mut expected = vec![
        tree.elsewhere
            .join("archive/2026.journal")
            .display()
            .to_string(),
        tree.books.join("main.journal").display().to_string(),
    ];
    expected.sort();
    assert_eq!(downloads, expected);
}

/// A located file's text is outside the folder, so — as for a desktop link
/// out — none of it reaches an error: the line number stays, the text and the
/// parser's quote of it go.
#[test]
fn a_located_files_text_never_reaches_an_error() {
    let tree = Tree::new("include shared.journal\n");
    std::fs::write(
        tree.elsewhere.join("shared.journal"),
        "2026-01-02 secret payee\n    expenses:rent    $sekrit\n    assets:checking\n",
    )
    .unwrap();
    let error = tree
        .open(tree.located(&[("shared.journal", "shared.journal")]), None)
        .err()
        .expect("the open fails");
    let MobileError::Open { message } = &error else {
        panic!("expected an open error, got {error:?}");
    };
    assert!(message.contains("shared.journal"), "{message}");
    assert!(message.contains("is not shown"), "{message}");
    for leak in [
        "secret",
        "sekrit",
        tree.elsewhere.to_string_lossy().as_ref(),
    ] {
        assert!(!message.contains(leak), "{leak} in {message}");
    }
}

/// A pick is only in force while the folder holds nothing of its own at the
/// name: books that arrive in the folder win over a stale pick.
#[test]
fn the_folders_own_file_wins_over_a_stale_pick() {
    let tree = Tree::new("include shared.journal\n");
    std::fs::write(tree.books.join("shared.journal"), JOURNAL).unwrap();
    let app = tree
        .open(tree.located(&[("shared.journal", "shared.journal")]), None)
        .unwrap();
    let descriptions = get(&app, "/transactions").json().to_string();
    assert!(descriptions.contains("coffee"), "{descriptions}");
    assert!(!descriptions.contains("shared rent"), "{descriptions}");
}

/// A pick that is gone is asked for again; a file missing INSIDE a located
/// folder that is still there is an ordinary missing include, not a pick to
/// remake.
#[test]
fn a_pick_that_is_gone_is_asked_for_again() {
    let tree = Tree::new("include shared.journal\n");
    let (items, _) =
        needs_locate(tree.open(tree.located(&[("shared.journal", "moved.journal")]), None));
    assert_eq!(items, vec![item("shared.journal", LocateKind::File, None)]);

    let inside = Tree::new("include archive/nope.journal\n");
    let error = inside
        .open(inside.located(&[("archive", "archive")]), None)
        .err()
        .expect("the open fails");
    assert!(matches!(error, MobileError::Open { .. }), "{error:?}");
}

/// A file opened on its own whose include is a sibling link out still asks
/// for its folder first: only with the folder can a link be told from a
/// sibling the grant hides.
#[test]
fn a_single_file_still_asks_for_its_folder_first() {
    let tree = Tree::new("include shared.journal\n");
    tree.link("shared.journal", &tree.elsewhere.join("shared.journal"));
    let error = LedgelineApp::open_file(
        tree.books
            .join("main.journal")
            .to_string_lossy()
            .into_owned(),
        None,
        None,
    )
    .err()
    .expect("the open fails");
    assert!(
        matches!(error, MobileError::NeedsFolder { .. }),
        "{error:?}"
    );
}

/// A refresh that finds a new include outside the folder fails as any failed
/// refresh does (the last good snapshot still served), naming what to locate.
#[test]
fn a_refresh_names_a_new_include_outside_the_folder() {
    let tree = Tree::new(JOURNAL);
    let app = tree.open(HashMap::new(), None).unwrap();
    tree.link("shared.journal", &tree.elsewhere.join("shared.journal"));
    std::fs::write(
        tree.books.join("main.journal"),
        format!("{JOURNAL}\ninclude shared.journal\n"),
    )
    .unwrap();
    let summary = block_on(app.refresh()).unwrap();
    assert_eq!(summary.outcome, RefreshOutcome::Failed);
    assert_eq!(
        summary.needs_locate,
        vec![item(
            "shared.journal",
            LocateKind::File,
            Some("shared.journal")
        )]
    );
    assert!(
        summary
            .message
            .as_deref()
            .is_some_and(|m| m.contains("shared.journal")),
        "{summary:?}"
    );
    assert_eq!(transaction_count(&app), 2, "the last good snapshot");
}

/// A pick in a hidden location is refused as a desktop link there is.
#[test]
fn a_pick_in_a_hidden_location_is_refused() {
    let tree = Tree::new("include shared.journal\n");
    std::fs::create_dir_all(tree.elsewhere.join(".private")).unwrap();
    std::fs::write(tree.elsewhere.join(".private/shared.journal"), SHARED).unwrap();
    let error = tree
        .open(
            tree.located(&[("shared.journal", ".private/shared.journal")]),
            None,
        )
        .err()
        .expect("the open fails");
    let MobileError::Open { message } = &error else {
        panic!("expected an open error, got {error:?}");
    };
    assert!(message.contains("hidden location"), "{message}");
}

#[cfg(target_vendor = "apple")]
/// A located folder whose file is still in iCloud: not downloaded, named by
/// its in-folder path, and its download asked for where it really is.
#[test]
fn a_located_file_still_in_the_cloud_is_downloaded_where_it_is() {
    let tree = Tree::new("include archive/2026.journal\n");
    std::fs::remove_file(tree.elsewhere.join("archive/2026.journal")).unwrap();
    std::fs::write(tree.elsewhere.join("archive/.2026.journal.icloud"), "plist").unwrap();
    let coordinator = Arc::new(FakeCoordinator::default());
    let error = tree
        .open(
            tree.located(&[("archive", "archive")]),
            Some(Arc::clone(&coordinator)),
        )
        .err()
        .expect("the open waits");
    let MobileError::NotDownloaded { paths } = &error else {
        panic!("expected NotDownloaded, got {error:?}");
    };
    assert_eq!(paths, &vec!["archive/2026.journal".to_string()]);
    assert_eq!(
        *coordinator.downloads.lock().unwrap(),
        vec![
            tree.elsewhere
                .join("archive/2026.journal")
                .display()
                .to_string()
        ]
    );
}

/// An include that leaves the folder by a path (#157) — `..`, an absolute
/// path, `~/` — cannot be read on a phone, which reads only the grant: it is
/// offered for Locate… by its spelling from the folder, nothing of the file is
/// read or quoted, and once located it is read from the pick.
#[test]
fn a_dotdot_absolute_or_home_include_is_offered_for_locate_by_its_spelling() {
    let tree = Tree::new("");
    let absolute = tree.elsewhere.join("shared.journal");
    for (include, asked) in [
        (
            "../elsewhere/shared.journal".to_string(),
            "../elsewhere/shared.journal".to_string(),
        ),
        (
            absolute.display().to_string(),
            "../elsewhere/shared.journal".to_string(),
        ),
        (
            "~/books/shared.journal".to_string(),
            "~/books/shared.journal".to_string(),
        ),
    ] {
        std::fs::write(
            tree.books.join("main.journal"),
            format!("include {include}\n"),
        )
        .unwrap();
        let (items, message) = needs_locate(tree.open(HashMap::new(), None));
        assert_eq!(
            items,
            vec![item(&asked, LocateKind::File, None)],
            "{include}"
        );
        assert!(message.contains(&asked), "{message}");
        assert!(!message.contains("shared rent"), "{message}");

        // Located: read from the pick, keyed by that spelling.
        let app = tree
            .open(tree.located(&[(&asked, "shared.journal")]), None)
            .unwrap_or_else(|e| panic!("{include}: {e:?}"));
        assert_eq!(transaction_count(&app), 1, "{include}");
    }
}

/// A glob include out of the folder asks for the FOLDER it walks, once; the
/// located folder is walked as the desktop walks it.
#[test]
fn a_glob_out_of_the_folder_asks_for_its_folder() {
    let tree = Tree::new("include ../elsewhere/archive/*.journal\n");
    let (items, _) = needs_locate(tree.open(HashMap::new(), None));
    assert_eq!(
        items,
        vec![item("../elsewhere/archive", LocateKind::Folder, None)]
    );
    let app = tree
        .open(tree.located(&[("../elsewhere/archive", "archive")]), None)
        .expect("the located folder is walked");
    assert_eq!(transaction_count(&app), 1);
}

/// A pick for a path out of the folder keeps the guards of every pick: one in
/// a hidden location is refused.
#[test]
fn a_located_outside_include_in_a_hidden_place_is_refused() {
    let tree = Tree::new("include ../elsewhere/shared.journal\n");
    let hidden = tree.elsewhere.join(".private");
    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(hidden.join("shared.journal"), SHARED).unwrap();
    let located = HashMap::from([(
        "../elsewhere/shared.journal".to_string(),
        hidden.join("shared.journal").to_string_lossy().into_owned(),
    )]);
    let error = tree.open(located, None).err().expect("refused");
    assert!(
        format!("{error:?}").contains("hidden location"),
        "{error:?}"
    );
}
