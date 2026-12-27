use std::path::Path;
use std::sync::Arc;

use ledgeline_core::feeds::devices::{self, App, DeviceId, Latest, SyncDate, Unit};
use ledgeline_core::location::JournalLocation;
use ledgeline_core::vault::LocalVault;

use super::*;

/// 2026-12-14T15:00:00Z.
pub(crate) const NOW: i64 = 1_797_260_400;

/// A synthetic books folder (a journal and a `ledgeline.toml`) and a cache
/// folder beside it.
pub(crate) struct Books {
    pub dir: tempfile::TempDir,
    pub location: Arc<JournalLocation>,
}

impl Books {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let books = dir.path().join("books");
        std::fs::create_dir_all(&books).expect("books");
        let main = books.join("main.journal");
        std::fs::write(&main, "2026-12-01 Opening\n  assets:bank  $1\n  equity\n")
            .expect("journal");
        std::fs::write(books.join("ledgeline.toml"), "[sync]\n").expect("toml");
        let (vault, path) = LocalVault::for_journal(&main).expect("vault");
        Self {
            location: Arc::new(JournalLocation::new(Arc::new(vault), path)),
            dir,
        }
    }

    pub fn root(&self) -> std::path::PathBuf {
        self.dir.path().join("books")
    }

    pub fn cache(&self) -> std::path::PathBuf {
        self.dir.path().join("cache")
    }

    /// `me`'s store on these books, locking in the shared cache (two apps on
    /// one device) or in its own (two devices).
    pub fn store(&self, me: &DeviceId, cache: &Path) -> DeviceStore {
        DeviceStore::new(me.clone(), Arc::clone(&self.location), Some(cache))
    }

    /// The names in the books folder, sorted.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.root())
            .expect("list")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

pub(crate) fn device(n: u8) -> DeviceId {
    DeviceId::from_bytes([n; 6])
}

#[test]
fn my_file_is_the_only_file_written_into_the_books() {
    let books = Books::new();
    let me = device(1);
    let store = books.store(&me, &books.cache());
    store
        .update(NOW, |file| file.record_request("conn-1", NOW))
        .expect("written");
    store
        .update(NOW, |file| {
            file.set_claim(Unit::Source("amazon"), App::Ledgeline, NOW);
        })
        .expect("written");
    assert_eq!(
        books.names(),
        vec![
            devices::file_name(&me),
            "ledgeline.toml".to_string(),
            "main.journal".to_string()
        ],
        "no lock, temp or state file in the books"
    );
    // The lock lives in the cache.
    let lock = books
        .cache()
        .join("sync")
        .join("locks")
        .join(format!("{}.lock", store.books().as_str()));
    assert!(lock.is_file());
    let mine = store.read_all();
    assert_eq!(mine.files.len(), 1);
    assert_eq!(mine.files[0].connections["conn-1"].requests, vec![NOW]);
}

#[test]
fn every_device_file_is_merged_and_a_broken_one_skipped_with_a_warning() {
    let books = Books::new();
    let (a, b) = (device(1), device(2));
    books
        .store(&a, &books.cache())
        .update(NOW, |file| file.record_request("conn-1", NOW))
        .expect("a");
    books
        .store(&b, &books.dir.path().join("cache-b"))
        .update(NOW + 1, |file| file.record_request("conn-1", NOW + 1))
        .expect("b");
    // A cloud conflict copy of b's file is merged too (the same device
    // counts once), and a broken file is skipped.
    std::fs::copy(
        books.root().join(devices::file_name(&b)),
        books
            .root()
            .join(format!(".ledgeline-sync-{b} (conflicted copy).toml")),
    )
    .expect("copy");
    std::fs::write(
        books
            .root()
            .join(format!(".ledgeline-sync-{}.toml", device(3))),
        "not = [toml",
    )
    .expect("broken");
    let snapshot = books.store(&a, &books.cache()).read_all();
    assert_eq!(snapshot.files.len(), 3);
    assert_eq!(snapshot.warnings.len(), 1, "{:?}", snapshot.warnings);
    assert!(snapshot.warnings[0].contains("skipped"));
    let merged = snapshot.merged(NOW + 2);
    assert_eq!(devices::requests_today(&merged, "conn-1", NOW + 2), 2);
}

#[test]
fn an_unchanged_update_writes_nothing() {
    let books = Books::new();
    let me = device(1);
    let store = books.store(&me, &books.cache());
    store
        .update(NOW, |file| file.record_request("conn-1", NOW))
        .expect("written");
    let path = books.root().join(devices::file_name(&me));
    let before = std::fs::read_to_string(&path).expect("read");
    store.update(NOW + 600, |_| ()).expect("no-op");
    assert_eq!(
        std::fs::read_to_string(&path).expect("read"),
        before,
        "no write, so `updated` didn't move"
    );
}

#[test]
fn my_file_is_never_replaced_when_it_cant_be_read() {
    let books = Books::new();
    let me = device(1);
    let store = books.store(&me, &books.cache());
    let path = books.root().join(devices::file_name(&me));
    // A newer app on this device (one id, one file), a damaged file, and
    // one that names another device.
    for text in [
        format!("version = 99\ndevice = \"{me}\"\nupdated = {NOW}\n"),
        "not = [toml".to_string(),
        format!("version = 1\ndevice = \"{}\"\nupdated = {NOW}\n", device(2)),
    ] {
        std::fs::write(&path, &text).expect("written");
        let error = store
            .update(NOW, |file| file.record_request("conn-1", NOW))
            .expect_err("refused");
        let unreadable = unreadable_mine(&error).expect("says why");
        assert!(unreadable.to_string().contains("newer"), "{unreadable}");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), text);
    }
    // A missing file is still made.
    std::fs::remove_file(&path).expect("removed");
    store
        .update(NOW, |file| file.record_request("conn-1", NOW))
        .expect("created");
    assert!(path.is_file());
}

#[test]
fn the_migration_seeds_my_file_once() {
    let books = Books::new();
    let me = device(1);
    let store = books.store(&me, &books.cache());
    let legacy = Legacy {
        connections: [(
            "conn-1".to_string(),
            LegacyConnection {
                last_success: Some(NOW - 3_600),
                requests: [("2026-12-14".to_string(), 2), ("2026-11-01".to_string(), 9)]
                    .into_iter()
                    .collect(),
            },
        )]
        .into_iter()
        .collect(),
        sources: [(
            "amazon".to_string(),
            LegacySource {
                last_success: Some(NOW - 7_200),
                kept: dedup(
                    Some("2026-12-01 order-1\n2026-12-02 order-2\n"),
                    Some("2026-12-13\n2026-12-13\n"),
                ),
                // The books' old files: one row more, an older latest date.
                old_files: dedup(
                    Some("2026-11-30 order-0\n2026-12-01 order-1\n"),
                    Some("2026-12-01\n"),
                ),
            },
        )]
        .into_iter()
        .collect(),
    };
    let wrote = store
        .create_if_missing(|| seed_from_legacy(&me, &legacy, NOW, 0))
        .expect("seeded");
    assert!(wrote);
    let merged = store.merged(NOW);
    assert_eq!(
        devices::requests_today(&merged, "conn-1", NOW),
        2,
        "old days are dropped"
    );
    let connection = &merged.connections["conn-1"].progress;
    assert_eq!(
        connection.last_success.as_ref().map(|s| s.at),
        Some(NOW - 3_600)
    );
    assert_eq!(connection.fetched_through, SyncDate::from_iso("2026-12-14"));
    let source = &merged.sources["amazon"];
    assert_eq!(source.dedup.seen.len(), 3, "rows seen in either");
    assert_eq!(
        source.dedup.latest,
        Some(Latest {
            date: SyncDate::from_iso("2026-12-13").expect("date"),
            count: 2
        })
    );
    // Once only: my file exists now.
    let again = store
        .create_if_missing(|| panic!("not asked again"))
        .expect("checked");
    assert!(!again);
}

#[test]
fn nothing_to_migrate_writes_no_file() {
    let books = Books::new();
    let me = device(1);
    let store = books.store(&me, &books.cache());
    let wrote = store
        .create_if_missing(|| seed_from_legacy(&me, &Legacy::default(), NOW, 0))
        .expect("checked");
    assert!(!wrote);
    assert!(!books.root().join(devices::file_name(&me)).exists());
}

fn dedup(seen: Option<&str>, latest: Option<&str>) -> DedupState {
    DedupState {
        seen: seen.map(str::to_string),
        latest: latest.map(str::to_string),
    }
}

#[test]
fn the_dedup_seed_comes_from_every_device_and_a_commit_comes_back_to_mine() {
    let books = Books::new();
    let (a, b) = (device(1), device(2));
    let store_a = books.store(&a, &books.cache());
    let store_b = books.store(&b, &books.dir.path().join("cache-b"));
    store_a
        .record_commit("amazon", &dedup(Some("2026-12-01 order-1\n"), None), NOW)
        .expect("a");
    let warnings = store_b
        .record_commit(
            "amazon",
            &dedup(Some("2026-12-02 order-2\nnot a line\n"), None),
            NOW,
        )
        .expect("b");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let seed = dedup_seed(&store_a.merged(NOW), "amazon");
    assert_eq!(
        seed.seen.as_deref(),
        Some("2026-12-01 order-1\n2026-12-02 order-2\n")
    );
    assert_eq!(seed.latest, None);
    assert_eq!(
        dedup_seed(&store_a.merged(NOW), "other"),
        DedupState::default()
    );
    // A commit only adds dedup state: no last success, no claim.
    let mine = &store_a.read_all().files[0];
    assert_eq!(mine.device, a);
    assert_eq!(
        mine.sources["amazon"].progress,
        devices::Progress::default()
    );
}

/// A commit drops the kind of state hledger dropped from my file; another
/// device's file keeps it, so the seed is whichever kind reaches further.
#[test]
fn the_dedup_seed_is_the_kind_kept_up_to_date_since() {
    let books = Books::new();
    let store_a = books.store(&device(1), &books.cache());
    let store_b = books.store(&device(2), &books.dir.path().join("cache-b"));
    let commit = |store: &DeviceStore, seen, latest| {
        store
            .record_commit("bank", &dedup(seen, latest), NOW)
            .expect("recorded");
        dedup_seed(&store_a.merged(NOW), "bank")
    };
    // Both by date, then A by id: one more row on the newest date.
    let by_date = Some("2026-12-02\n");
    commit(&store_b, None, by_date);
    assert_eq!(commit(&store_a, None, by_date), dedup(None, by_date));
    let by_id = Some("2026-12-02 b\n2026-12-02 c\n");
    assert_eq!(commit(&store_a, by_id, None), dedup(by_id, None));
    let mine = store_a.read_mine().expect("read").expect("mine");
    assert_eq!(mine.sources["bank"].dedup.latest, None);
    // B by date again, with a third row that day, then A by id once more.
    let by_date = Some("2026-12-02\n2026-12-02\n2026-12-02\n");
    assert_eq!(commit(&store_b, None, by_date), dedup(None, by_date));
    let by_id = Some("2026-12-02 b\n2026-12-02 c\n2026-12-02 d\n2026-12-03 e\n");
    assert_eq!(commit(&store_a, by_id, None), dedup(by_id, None));
}

#[test]
fn two_apps_on_one_device_never_lose_a_write() {
    let books = Books::new();
    let me = device(1);
    let cache = books.cache();
    // Ledgeline and Reporter: one id, one cache, one file.
    std::thread::scope(|scope| {
        for app in 0..4_i64 {
            let store = books.store(&me, &cache);
            scope.spawn(move || {
                for n in 0..10 {
                    store
                        .update(NOW, |file| {
                            file.record_request("conn-1", NOW + app * 100 + n)
                        })
                        .expect("written");
                }
            });
        }
    });
    let merged = books.store(&me, &cache).merged(NOW + 1_000);
    assert_eq!(devices::requests_today(&merged, "conn-1", NOW + 1_000), 40);
}

#[test]
fn books_keys_are_stable_and_distinct() {
    let a = BooksKey::of_root(Path::new("/books/home"));
    assert_eq!(a, BooksKey::of_root(Path::new("/books/home")));
    assert_ne!(a, BooksKey::of_root(Path::new("/books/work")));
    assert_eq!(a.as_str().len(), 16);
}
