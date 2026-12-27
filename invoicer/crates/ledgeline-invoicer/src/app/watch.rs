//! The watcher (ARCHITECTURE §5.4): the books folder, recursively (its
//! markdown and its journal files), plus the folder of any journal file
//! outside it; every settled burst of changes goes to
//! [`OpenBooks::apply_changes`], which re-reads what changed and runs the
//! reconciler over the invoices it touched.
//!
//! Debounced as Ledgeline's is: one editor save is several events, so the
//! loop waits for the filesystem to be quiet for [`DEBOUNCE`] before acting.
//! The reconciler's own `paid:` writes come back as events too; the index
//! sees their content unchanged, so they end there.
//!
//! Time files are inside the books folder too (every time path is
//! placed inside the journal's folder), so the recursive watch already sees
//! the roll-up and every file it includes, and a new month's file the
//! glob will reach; [`OpenBooks::apply_changes`] drops the cached time book
//! and reports them to the SPA.
//!
//! MBR's server has its own watcher for its pages and index; this one is the
//! invoicer's books only, and, in the desktop window ([`spawn_with_prefs`]),
//! this computer's `ui-prefs.toml`: Ledgeline Timer saves the running
//! time's choice, the pins and slot 0 there, and Ledgeline the shared theme,
//! so the open window must hear of them. Its folder is watched on its own
//! (non-recursively), and only that file counts; a settled change to it is
//! [`OpenBooks::prefs_changed`], the SPA's `prefs` event.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::books::{OpenBooks, SETTINGS_FILE};
use super::{APP, AppState};

/// How long the filesystem must be quiet before a burst is acted on.
const DEBOUNCE: Duration = Duration::from_millis(250);

/// Start watching `books`. Dropping the watcher stops it (and its thread).
///
/// # Errors
/// When the books folder can't be watched; the app then runs without live
/// reconciling.
pub(crate) fn spawn(books: Arc<OpenBooks>) -> notify::Result<RecommendedWatcher> {
    spawn_with_prefs(books, None)
}

/// This computer's `ui-prefs.toml`, for [`spawn_with_prefs`]: none when
/// `state` keeps its preferences in the browser (the e2e servers), or has no
/// config folder.
#[cfg_attr(
    not(feature = "gui"),
    allow(
        dead_code,
        reason = "the desktop window's; `--server` watches the books only"
    )
)]
pub(crate) fn prefs_file(state: &AppState) -> Option<PathBuf> {
    if state.ui_prefs().is_browser() {
        return None;
    }
    state
        .app_dirs()
        .config_file(ledgeline_core::ui_prefs::GLOBAL_FILE)
}

/// [`spawn`], and the shared preferences file `prefs` too (the desktop
/// window's: [`prefs_file`]). Its folder is made when missing, so the first
/// save another app makes there is seen; a folder that can't be made or
/// watched leaves the books watched without it.
///
/// # Errors
/// As [`spawn`].
pub(crate) fn spawn_with_prefs(
    books: Arc<OpenBooks>,
    prefs: Option<PathBuf>,
) -> notify::Result<RecommendedWatcher> {
    let root = books.vault().root().to_path_buf();
    let outside: BTreeSet<PathBuf> = books
        .session()
        .journal_files()
        .iter()
        .filter(|f| !f.starts_with(&root))
        .filter_map(|f| f.parent().map(Path::to_path_buf))
        .collect();
    let prefs = prefs.and_then(|file| PrefsWatch::at(&file, &root, &outside));
    let (sender, receiver) = mpsc::channel::<Vec<PathBuf>>();
    let filter_root = root.clone();
    let filter_prefs = prefs.clone();
    let mut watcher =
        notify::recommended_watcher(move |result: notify::Result<notify::Event>| match result {
            Ok(event) if !changes_files(&event.kind) => {}
            Ok(event) => {
                let paths: Vec<PathBuf> = event
                    .paths
                    .into_iter()
                    .filter(|p| route(&filter_root, filter_prefs.as_ref(), p) != Route::Ignore)
                    .collect();
                if !paths.is_empty() {
                    // A closed receiver means the loop is gone (shutdown).
                    let _ = sender.send(paths);
                }
            }
            Err(error) => eprintln!("{}: watch error: {error}", APP.log_prefix),
        })?;
    watcher.watch(&root, RecursiveMode::Recursive)?;
    for dir in &outside {
        if let Err(error) = watcher.watch(dir, RecursiveMode::NonRecursive) {
            eprintln!(
                "{}: not watching {}: {error}",
                APP.log_prefix,
                dir.display()
            );
        }
    }
    let prefs = prefs.filter(|prefs| prefs.shared_dir || prefs.watch(&mut watcher));
    std::thread::Builder::new()
        .name("invoicer-watch".to_string())
        .spawn(move || watch_loop(&receiver, &books, &root, prefs.as_ref()))
        .map_err(notify::Error::io)?;
    Ok(watcher)
}

/// The shared preferences file a watcher follows besides the books.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PrefsWatch {
    /// The file, in its folder's canonical spelling (the one events use).
    file: PathBuf,
    /// Whether its folder is watched for the books anyway (inside the books
    /// folder, or the folder of a journal outside it): then the folder's
    /// other files are the books' business, not ignored.
    shared_dir: bool,
}

impl PrefsWatch {
    /// `file`, its folder made if missing, beside the books at `root` and
    /// the journals' folders `outside` it. `None` (logged) when the folder
    /// can't be made or read.
    fn at(file: &Path, root: &Path, outside: &BTreeSet<PathBuf>) -> Option<Self> {
        let (Some(dir), Some(name)) = (file.parent(), file.file_name()) else {
            return None;
        };
        let dir = std::fs::create_dir_all(dir)
            .and_then(|()| dir.canonicalize())
            .map_err(|error| {
                eprintln!(
                    "{}: not watching {}: {error}",
                    APP.log_prefix,
                    file.display()
                );
            })
            .ok()?;
        let shared_dir = dir.starts_with(root) || outside.contains(&dir);
        Some(Self {
            file: dir.join(name),
            shared_dir,
        })
    }

    /// Watch the file's folder (non-recursively) with `watcher`; false, and
    /// logged, when it can't be.
    fn watch(&self, watcher: &mut RecommendedWatcher) -> bool {
        let Some(dir) = self.file.parent() else {
            return false;
        };
        match watcher.watch(dir, RecursiveMode::NonRecursive) {
            Ok(()) => true,
            Err(error) => {
                eprintln!(
                    "{}: not watching {}: {error}",
                    APP.log_prefix,
                    self.file.display()
                );
                false
            }
        }
    }
}

/// What a watched path is to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// One of the books' files, or one beside an included journal.
    Books,
    /// The shared preferences file.
    Prefs,
    /// A hidden file under the books folder, or another file in the
    /// preferences' own folder (the app's state, a save's temporary file).
    Ignore,
}

/// Where `path` goes, under the books at `root`, with `prefs` followed too.
fn route(root: &Path, prefs: Option<&PrefsWatch>, path: &Path) -> Route {
    if let Some(prefs) = prefs {
        if path == prefs.file {
            return Route::Prefs;
        }
        if !prefs.shared_dir && path.parent() == prefs.file.parent() {
            return Route::Ignore;
        }
    }
    if hidden_under(root, path) {
        Route::Ignore
    } else {
        Route::Books
    }
}

/// Coalesce events and act once per settled burst, until the watcher goes:
/// the books' files first, then the preferences file, if it changed.
fn watch_loop(
    events: &mpsc::Receiver<Vec<PathBuf>>,
    books: &OpenBooks,
    root: &Path,
    prefs: Option<&PrefsWatch>,
) {
    while let Ok(first) = events.recv() {
        let mut changed: BTreeSet<PathBuf> = first.into_iter().collect();
        while let Ok(more) = events.recv_timeout(DEBOUNCE) {
            changed.extend(more);
        }
        let (prefs_changed, changed): (Vec<PathBuf>, Vec<PathBuf>) = changed
            .into_iter()
            .partition(|p| route(root, prefs, p) == Route::Prefs);
        if !changed.is_empty() {
            books.apply_changes(&changed);
        }
        if !prefs_changed.is_empty() {
            books.prefs_changed();
        }
        // Either file may hold `receivableMatching`.
        if !prefs_changed.is_empty() || changed.iter().any(|p| p.ends_with(SETTINGS_FILE)) {
            books.follow_matching();
        }
    }
}

/// Whether an event can mean a file changed. Linux's inotify also reports
/// reads (open, close-after-read); every page MBR serves and every check
/// reads the books, and a reader polling faster than [`DEBOUNCE`] would keep
/// a burst from ever settling. A close after writing still counts: it is
/// the end of a save.
fn changes_files(kind: &EventKind) -> bool {
    match kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        EventKind::Access(_) => false,
        _ => true,
    }
}

/// Whether `path` is inside a hidden folder (or is a hidden file) under
/// `root`: `.git`, `.mbr`, the invoicer's own `.ledgeline-invoicer/`.
/// Discovery skips them too.
fn hidden_under(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|rel| {
        rel.components().any(|c| match c {
            Component::Normal(name) => name.to_string_lossy().starts_with('.'),
            _ => false,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{
        PrefsWatch, Route, changes_files, hidden_under, prefs_file, route, spawn_with_prefs,
    };
    use ledgeline_core::ui_prefs::{GLOBAL_FILE, UiPrefsSession};
    use ledgeline_shell::AppDirs;
    use notify::EventKind;
    use notify::event::{AccessKind, AccessMode, CreateKind, DataChange, ModifyKind};
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    fn prefs_at(file: &str, shared_dir: bool) -> PrefsWatch {
        PrefsWatch {
            file: PathBuf::from(file),
            shared_dir,
        }
    }

    /// The prefs file is its own route; the rest of its folder is ignored
    /// unless the books watch that folder too; the books' own files go as
    /// before.
    #[test]
    fn the_prefs_file_is_routed_apart_and_its_neighbours_ignored() {
        let root = Path::new("/books");
        let prefs = prefs_at("/config/ledgeline/ui-prefs.toml", false);
        let to = |path: &str| route(root, Some(&prefs), Path::new(path));
        assert_eq!(to("/config/ledgeline/ui-prefs.toml"), Route::Prefs);
        assert_eq!(to("/config/ledgeline/recents.toml"), Route::Ignore);
        assert_eq!(to("/config/ledgeline/.ui-prefs.toml.tmp"), Route::Ignore);
        assert_eq!(to("/books/invoices/105.md"), Route::Books);
        assert_eq!(to("/books/.git/index"), Route::Ignore);
        // A journal outside the books in another folder still counts.
        assert_eq!(to("/other/rent.journal"), Route::Books);
        // Without the prefs, the folder is nothing special.
        assert_eq!(
            route(root, None, Path::new("/config/ledgeline/ui-prefs.toml")),
            Route::Books
        );
    }

    #[test]
    fn a_prefs_folder_the_books_watch_too_keeps_its_other_files() {
        let root = Path::new("/books");
        let prefs = prefs_at("/books/ui-prefs.toml", true);
        let to = |path: &str| route(root, Some(&prefs), Path::new(path));
        assert_eq!(to("/books/ui-prefs.toml"), Route::Prefs);
        assert_eq!(to("/books/books.journal"), Route::Books);
    }

    /// The folder is made when missing (so another app's first save is
    /// seen), named as events name it, and shared when the books watch it.
    #[test]
    fn the_prefs_folder_is_made_and_spelled_as_events_spell_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("books");
        std::fs::create_dir_all(&root).expect("books");
        let root = root.canonicalize().expect("canonical");
        let file = dir.path().join("config/ledgeline").join(GLOBAL_FILE);
        let none = BTreeSet::new();
        let prefs = PrefsWatch::at(&file, &root, &none).expect("made");
        assert!(file.parent().expect("dir").is_dir());
        assert_eq!(
            prefs.file,
            file.parent()
                .expect("dir")
                .canonicalize()
                .expect("canonical")
                .join(GLOBAL_FILE)
        );
        assert!(!prefs.shared_dir);
        assert!(
            PrefsWatch::at(&root.join(GLOBAL_FILE), &root, &none)
                .expect("inside")
                .shared_dir
        );
        let config = prefs.file.parent().expect("dir").to_path_buf();
        assert!(
            PrefsWatch::at(&file, &root, &BTreeSet::from([config]))
                .expect("beside a journal")
                .shared_dir
        );
    }

    /// The desktop window watches the global file; an app whose prefs live
    /// in the browser (the e2e servers) has none to watch.
    #[test]
    fn only_prefs_kept_in_files_are_watched() {
        let dir = tempfile::tempdir().expect("tempdir");
        let app_dirs = AppDirs::under(dir.path());
        let files =
            super::AppState::with_prefs(None, app_dirs.clone(), None, UiPrefsSession::default());
        assert_eq!(
            prefs_file(&files),
            Some(dir.path().join("config").join(GLOBAL_FILE))
        );
        let browser = super::AppState::with_prefs(None, app_dirs, None, UiPrefsSession::browser());
        assert_eq!(prefs_file(&browser), None);
    }

    /// `GET /api/events` carries it as its own `prefs` event, so the SPA
    /// reads its preferences (and the tracker its pins) again.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_events_route_sends_a_prefs_change_as_prefs() {
        let app = super::super::tests::app();
        let mut body = super::super::tests::events(&app).await;
        app.books.prefs_changed();
        let event = super::super::tests::next_event(&mut body, Duration::from_secs(5))
            .await
            .expect("an event");
        assert_eq!(event, "event: prefs\ndata: {}\n\n");
    }

    /// End to end, on real file-system events: another app's save to
    /// `ui-prefs.toml` reaches the prefs listeners (the SPA's `prefs`
    /// event), in a config folder that didn't exist when the watch began,
    /// and a neighbour's write is no change to the books.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_save_to_ui_prefs_reaches_the_prefs_listeners() {
        let app = super::super::tests::app();
        let config = tempfile::tempdir().expect("tempdir");
        let file = config.path().join("ledgeline").join(GLOBAL_FILE);
        let mut prefs = app.books.subscribe_prefs();
        let mut changes = app.books.subscribe();
        let _watcher =
            spawn_with_prefs(Arc::clone(&app.books), Some(file.clone())).expect("watches");
        // Let the watcher settle (macOS reports the copy's own writes late).
        tokio::time::sleep(Duration::from_millis(500)).await;
        std::fs::write(file.with_file_name("recents.toml"), "recent = []\n").expect("write");
        std::fs::write(&file, "[time]\nrunning-shows = \"day\"\n").expect("write");
        tokio::time::timeout(Duration::from_secs(20), prefs.recv())
            .await
            .expect("a prefs event in time")
            .expect("a prefs event");
        while let Ok(changed) = changes.try_recv() {
            assert!(
                !changed
                    .paths
                    .iter()
                    .any(|p| p.ends_with(".toml") && !p.starts_with("ledgeline")),
                "{changed:?}"
            );
        }
    }

    /// Reads don't count (inotify reports them; a poller would starve the
    /// debounce); writes, creates, renames, removals and a close after a
    /// write do.
    #[test]
    fn only_events_that_can_change_a_file_count() {
        assert!(!changes_files(&EventKind::Access(AccessKind::Open(
            AccessMode::Any
        ))));
        assert!(!changes_files(&EventKind::Access(AccessKind::Close(
            AccessMode::Read
        ))));
        assert!(!changes_files(&EventKind::Access(AccessKind::Read)));
        assert!(changes_files(&EventKind::Access(AccessKind::Close(
            AccessMode::Write
        ))));
        assert!(changes_files(&EventKind::Modify(ModifyKind::Data(
            DataChange::Any
        ))));
        assert!(changes_files(&EventKind::Create(CreateKind::File)));
        assert!(changes_files(&EventKind::Any));
    }

    #[test]
    fn hidden_folders_under_the_root_are_skipped() {
        let root = Path::new("/books");
        assert!(hidden_under(root, Path::new("/books/.git/index")));
        assert!(hidden_under(
            root,
            Path::new("/books/.ledgeline-invoicer/undo/x.json")
        ));
        assert!(hidden_under(root, Path::new("/books/invoices/.x.md.swp")));
        assert!(!hidden_under(root, Path::new("/books/invoices/105.md")));
        assert!(!hidden_under(root, Path::new("/books/books.journal")));
        // Outside the root (an included journal elsewhere): never hidden.
        assert!(!hidden_under(root, Path::new("/other/.hidden/x.journal")));
    }
}
