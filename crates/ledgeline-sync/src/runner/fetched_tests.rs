use std::time::{Duration, SystemTime};

use ledgeline_core::feeds::watch;

use super::*;
use crate::runner::shared::tests::{Books, NOW};

fn age(path: &Path, days: u64) {
    let when = SystemTime::UNIX_EPOCH + Duration::from_secs(u64::try_from(NOW).expect("now"))
        - Duration::from_secs(days * 86_400);
    std::fs::File::options()
        .write(true)
        .open(path)
        .expect("open")
        .set_modified(when)
        .expect("touch");
}

#[test]
fn fetched_csvs_stay_in_the_cache_for_thirty_days() {
    let books = Books::new();
    let cache = books.cache();
    let key = BooksKey::of(&books.location);
    let old = keep_in_cache(&cache, &key, "sources/amazon", b"date,id\n", NOW, 0).expect("kept");
    let fresh = keep_in_cache(&cache, &key, "sources/amazon", b"date,id\n", NOW, 0).expect("kept");
    let other =
        keep_in_cache(&cache, &key, "first-tech/checking-abc123", b"x\n", NOW, 0).expect("kept");
    assert_eq!(
        old,
        fetched_dir(&cache, &key)
            .join("sources")
            .join("amazon")
            .join("2026-12-14T1500.csv")
    );
    assert_eq!(
        fresh.file_name().and_then(|n| n.to_str()),
        Some("2026-12-14T1500-2.csv"),
        "never over another"
    );
    age(&old, 31);
    age(&other, 31);
    age(&fresh, 29);
    assert_eq!(sweep(&cache, NOW), 2);
    assert!(!old.exists());
    assert!(fresh.exists());
    assert!(
        !other.parent().expect("dir").exists(),
        "a folder the sweep emptied goes too"
    );
    assert_eq!(sweep(&cache, NOW), 0);
    assert_eq!(sweep(&books.dir.path().join("no-cache"), NOW), 0);
}

#[test]
fn a_hostile_unit_stays_inside_the_cache() {
    let books = Books::new();
    let cache = books.cache();
    let key = BooksKey::of(&books.location);
    let path = keep_in_cache(&cache, &key, "../../escape", b"x", NOW, 0).expect("kept");
    assert!(path.starts_with(fetched_dir(&cache, &key)), "{path:?}");
}

#[test]
fn the_keep_folder_gets_a_copy_and_a_watch_skips_it() {
    let books = Books::new();
    let written = copy_to_keep_folder(
        &books.location,
        "imports/kept",
        "sources/amazon",
        b"date,amount\n2026-12-01,5\n",
        NOW,
        0,
    )
    .expect("copied");
    assert_eq!(written, "imports/kept/sources/amazon/2026-12-14T1500.csv");
    let again = copy_to_keep_folder(
        &books.location,
        "imports/kept/",
        "sources/amazon",
        b"x",
        NOW,
        0,
    )
    .expect("copied");
    assert_eq!(again, "imports/kept/sources/amazon/2026-12-14T1500-2.csv");
    // The user's own statement beside it, under the same glob.
    std::fs::write(books.root().join("imports").join("statement.csv"), "a,b\n").expect("mine");

    let root = books.location.root_dir();
    let vault = &**books.location.vault();
    // The user's folder, and a glob deep enough to reach the kept copies.
    let mut files = watch::expand(vault, &root, "imports", "csv")
        .expect("folder")
        .files;
    files.extend(
        watch::expand(vault, &root, "imports/*/*/*/*.csv", "csv")
            .expect("glob")
            .files,
    );
    let everything = files.len();
    assert_eq!(everything, 3, "the glob reaches the kept copies");
    let skips = watch_skips(&books.location, &["imports/kept", "imports/sync"]);
    files.retain(|file| !skipped(&file.path, &skips));
    let names: Vec<&str> = files.iter().filter_map(|f| f.path.file_name()).collect();
    assert_eq!(names, vec!["statement.csv"], "of {everything}");
}

#[test]
fn a_keep_folder_outside_the_books_is_refused() {
    let books = Books::new();
    assert!(resolve_keep_dir(&books.location, "").is_none());
    assert!(resolve_keep_dir(&books.location, "../outside").is_none());
    #[cfg(unix)]
    {
        let outside = books.dir.path().join("outside");
        std::fs::create_dir_all(&outside).expect("outside");
        std::os::unix::fs::symlink(&outside, books.root().join("link")).expect("link");
        let refused = copy_to_keep_folder(&books.location, "link", "sources/x", b"x", NOW, 0);
        assert!(refused.is_err(), "{refused:?}");
        assert_eq!(std::fs::read_dir(&outside).expect("list").count(), 0);
    }
}

#[test]
fn stamps_are_local_minutes() {
    assert_eq!(stamp(NOW, 0), "2026-12-14T1500");
    assert_eq!(stamp(NOW, -7 * 3_600), "2026-12-14T0800");
}
