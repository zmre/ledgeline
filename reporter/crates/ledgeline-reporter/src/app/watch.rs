//! The watcher (plan 57 §4.2 "Live updates"): the folder, recursively, plus
//! the real folder of every journal or include that really lives outside it
//! (`../` and absolute includes, and the target of a symlinked journal or
//! include wherever the link sits), as the pre-flights at open found them
//! ([`OpenFolder::outside_sources`]). Paths are compared by their real
//! (canonical) spelling ([`real_path`]). Each settled burst (250 ms quiet,
//! reads dropped):
//!
//! 1. forgets the cached pre-flights, so the next render re-reads journals
//!    (hledger's own results stay cached by each source's fingerprint: only
//!    blocks whose files changed run again);
//! 2. brings MBR up to date: it runs over embedded storage, so it has no
//!    watcher of its own ([`mbr_server::Server::refresh`]; a changed report
//!    reloads its page through MBR's live reload, a changed `.mbr/` template
//!    is reloaded, a changed `.mbr/config.toml` rebuilds the server);
//! 3. sends a `changed` event with the paths (root-relative; a file outside
//!    by its name), which the SPA forwards to the report frame, whose widget
//!    asks for its blocks again and swaps only those whose result changed;
//! 4. queues the snapshot writes of `snapshots: auto` reports whose data
//!    changed ([`auto_snapshots`], throttled per report).
//!
//! Build output is not watched (`target/`, `node_modules/`, … as MBR's own
//! watcher skips them), and a burst that never goes quiet is acted on after
//! [`MAX_BURST`] anyway (plan 58 D1: in a repo with a build running, edits
//! never reached the page). The editor's own writes don't wait for this at
//! all: their routes call [`apply`] themselves.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::APP;
use super::auto_snapshots::{self, AutoContext};
use super::folder::OpenFolder;

/// How long the filesystem must be quiet before a burst is acted on.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(250);

/// The longest a burst is held before it is acted on, however busy the
/// folder is.
pub(crate) const MAX_BURST: Duration = Duration::from_millis(1000);

/// MBR's settings folder.
const MBR_DIR: &str = ".mbr";

/// Folders whose changes are never a report's or a journal's: build output
/// and dependencies (MBR's `watcher_ignore_dirs`, plus the scan's skips).
const IGNORED_DIRS: &[&str] = &["target", "node_modules", "build", "dist", "result"];

/// Start watching `folder`. Dropping the watcher stops it (and its thread).
/// Must run inside the tokio runtime (MBR's refresh runs on it).
///
/// # Errors
/// When the folder can't be watched; the app then runs without live
/// updates.
pub(crate) fn spawn(
    folder: Arc<OpenFolder>,
    auto: AutoContext,
) -> notify::Result<RecommendedWatcher> {
    let runtime = tokio::runtime::Handle::try_current()
        .map_err(|e| notify::Error::generic(&format!("no async runtime: {e}")))?;
    let root = folder.root().to_path_buf();
    let (sender, receiver) = mpsc::channel::<Vec<PathBuf>>();
    let filter_root = root.clone();
    let mut watcher =
        notify::recommended_watcher(move |result: notify::Result<notify::Event>| match result {
            Ok(event) if !changes_files(&event.kind) => {}
            Ok(event) => {
                let paths: Vec<PathBuf> = event
                    .paths
                    .into_iter()
                    .filter(|p| !ignored(&filter_root, p))
                    .collect();
                if !paths.is_empty() {
                    let _ = sender.send(paths);
                }
            }
            Err(error) => eprintln!("{}: watch error: {error}", APP.log_prefix),
        })?;
    watcher.watch(&root, RecursiveMode::Recursive)?;
    let outside: BTreeSet<PathBuf> = folder
        .outside_sources()
        .iter()
        .filter_map(|f| f.parent().map(Path::to_path_buf))
        .collect();
    for dir in outside {
        if let Err(error) = watcher.watch(&dir, RecursiveMode::NonRecursive) {
            eprintln!(
                "{}: not watching {}: {error}",
                APP.log_prefix,
                dir.display()
            );
        }
    }
    std::thread::Builder::new()
        .name("reporter-watch".to_string())
        .spawn(move || {
            while let Ok(first) = receiver.recv() {
                let changed = collect_burst(first, &receiver, DEBOUNCE, MAX_BURST);
                runtime.block_on(apply(&folder, &changed));
                auto_snapshots::after_change(&runtime, &folder, &auto, &changed);
            }
        })
        .map_err(notify::Error::io)?;
    Ok(watcher)
}

/// `path` with every symlink resolved: canonical when it exists, else its
/// folder canonical and its name kept (a file just deleted), else as given.
pub(crate) fn real_path(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => std::fs::canonicalize(parent)
            .map_or_else(|_| path.to_path_buf(), |parent| parent.join(name)),
        _ => path.to_path_buf(),
    }
}

/// One burst: `first` and whatever follows it until the channel is quiet
/// for `quiet`, or `max` has passed since `first` (so a folder that never
/// goes quiet is still acted on). Sorted, without repeats.
pub(crate) fn collect_burst(
    first: Vec<PathBuf>,
    receiver: &mpsc::Receiver<Vec<PathBuf>>,
    quiet: Duration,
    max: Duration,
) -> Vec<PathBuf> {
    let started = std::time::Instant::now();
    let mut changed: BTreeSet<PathBuf> = first.into_iter().collect();
    loop {
        let left = max.saturating_sub(started.elapsed());
        if left.is_zero() {
            break;
        }
        match receiver.recv_timeout(quiet.min(left)) {
            Ok(more) => changed.extend(more),
            Err(_) => break,
        }
    }
    changed.into_iter().collect()
}

/// React to the files `changed` on disk (one settled burst).
pub(crate) async fn apply(folder: &OpenFolder, changed: &[PathBuf]) {
    folder.apply_changes(changed).await;
}

/// Whether an event can mean a file changed (reads don't: a reader polling
/// faster than [`DEBOUNCE`] would keep a burst from settling).
fn changes_files(kind: &EventKind) -> bool {
    match kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        EventKind::Access(_) => false,
        _ => true,
    }
}

/// Whether `path` is in a hidden folder (or is a hidden file) under `root`,
/// other than `.mbr/` (`.git`, editors' swap files), or in a build or
/// dependency folder ([`IGNORED_DIRS`]).
fn ignored(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|rel| {
        let mut parts = rel.components();
        let first_is_mbr = matches!(parts.next(), Some(Component::Normal(n)) if n == MBR_DIR);
        let last = rel.components().count().saturating_sub(1);
        rel.components().enumerate().any(|(i, c)| match c {
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                (name.starts_with('.') && !(i == 0 && first_is_mbr))
                    || (i < last && IGNORED_DIRS.contains(&name.as_ref()))
            }
            _ => false,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_files_are_ignored_but_mbr_settings_are_not() {
        let root = Path::new("/r");
        assert!(ignored(root, Path::new("/r/.git/index")));
        assert!(ignored(root, Path::new("/r/reports/.health.md.swp")));
        assert!(!ignored(root, Path::new("/r/.mbr/config.toml")));
        assert!(ignored(root, Path::new("/r/.mbr/.cache/x")));
        assert!(!ignored(root, Path::new("/r/reports/health.md")));
        assert!(!ignored(root, Path::new("/elsewhere/.hidden/x.journal")));
    }

    // Plan 58 D1: in a repo, build output never settles a burst.
    #[test]
    fn build_output_is_ignored_like_mbr_ignores_it() {
        let root = Path::new("/r");
        assert!(ignored(root, Path::new("/r/target/debug/x.d")));
        assert!(ignored(root, Path::new("/r/web/node_modules/a/b.js")));
        assert!(ignored(root, Path::new("/r/result/bin/x")));
        assert!(ignored(root, Path::new("/r/build/out.o")));
        assert!(!ignored(root, Path::new("/r/reports/target.md")));
        assert!(!ignored(root, Path::new("/elsewhere/target/x.journal")));
    }

    // Plan 58 D1: a folder that keeps changing (a build, an editor's
    // indexer) still has its bursts acted on.
    #[test]
    fn a_burst_that_never_goes_quiet_is_flushed() {
        let (sender, receiver) = mpsc::channel::<Vec<PathBuf>>();
        let feeder = std::thread::spawn(move || {
            for i in 0..60 {
                if sender
                    .send(vec![PathBuf::from(format!("/r/x{i}"))])
                    .is_err()
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let started = std::time::Instant::now();
        let first = receiver.recv().expect("first");
        let burst = collect_burst(first, &receiver, DEBOUNCE, MAX_BURST);
        assert!(
            started.elapsed() < MAX_BURST + Duration::from_millis(400),
            "the burst waited {:?}",
            started.elapsed()
        );
        assert!(burst.len() > 1);
        drop(receiver);
        feeder.join().expect("feeder");
    }

    #[test]
    fn reads_are_not_changes() {
        use notify::event::{CreateKind, ModifyKind};
        assert!(!changes_files(&EventKind::Access(AccessKind::Read)));
        assert!(changes_files(&EventKind::Access(AccessKind::Close(
            AccessMode::Write
        ))));
        assert!(changes_files(&EventKind::Modify(ModifyKind::Any)));
        assert!(changes_files(&EventKind::Create(CreateKind::File)));
    }
}
