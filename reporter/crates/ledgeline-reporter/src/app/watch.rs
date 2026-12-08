//! The watcher (plan 57 §4.2 "Live updates"): the folder, recursively, plus
//! the folder of every journal or include read from outside it. Each settled
//! burst (250 ms quiet, reads dropped):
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
//!    asks for its blocks again and swaps only those whose result changed.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use mbr_core::change_event::{ChangeEventType, FileChangeEvent};
use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::APP;
use super::folder::OpenFolder;

/// How long the filesystem must be quiet before a burst is acted on.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(250);

/// MBR's settings folder.
const MBR_DIR: &str = ".mbr";

/// Start watching `folder`. Dropping the watcher stops it (and its thread).
/// Must run inside the tokio runtime (MBR's refresh runs on it).
///
/// # Errors
/// When the folder can't be watched; the app then runs without live
/// updates.
pub(crate) fn spawn(folder: Arc<OpenFolder>) -> notify::Result<RecommendedWatcher> {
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
                let mut changed: BTreeSet<PathBuf> = first.into_iter().collect();
                while let Ok(more) = receiver.recv_timeout(DEBOUNCE) {
                    changed.extend(more);
                }
                let changed: Vec<PathBuf> = changed.into_iter().collect();
                runtime.block_on(apply(&folder, &changed));
            }
        })
        .map_err(notify::Error::io)?;
    Ok(watcher)
}

/// React to the files `changed` on disk (one settled burst).
pub(crate) async fn apply(folder: &OpenFolder, changed: &[PathBuf]) {
    folder.forget_inputs();
    let root = folder.root();
    let server = folder.mbr_server();
    let repo = Arc::clone(server.repo());
    repo.wait_for_scan().await;
    server.refresh().await;
    let in_mbr = |p: &&PathBuf| {
        p.strip_prefix(root)
            .is_ok_and(|rel| rel.starts_with(MBR_DIR))
    };
    if changed
        .iter()
        .filter(in_mbr)
        .any(|p| p.extension().is_some_and(|e| e == "html"))
    {
        server.reload_templates();
    }
    if let Some(config) = changed
        .iter()
        .filter(in_mbr)
        .find(|p| p.file_name().is_some_and(|n| n == "config.toml"))
    {
        // MBR's live server follows its config file through this channel.
        let _ = server.file_changes().send(FileChangeEvent {
            path: config.to_string_lossy().into_owned(),
            relative_path: format!("{MBR_DIR}/config.toml"),
            event: ChangeEventType::Modified,
        });
    }
    let mut paths: Vec<String> = changed
        .iter()
        .filter(|p| !in_mbr(p))
        .filter_map(|p| match p.strip_prefix(root) {
            Ok(rel) => Some(rel.to_string_lossy().replace('\\', "/")),
            Err(_) => p.file_name().map(|n| n.to_string_lossy().into_owned()),
        })
        .collect();
    paths.sort();
    paths.dedup();
    if !paths.is_empty() {
        folder.announce(paths);
    }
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
/// other than `.mbr/`: `.git`, editors' swap files.
fn ignored(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|rel| {
        let mut parts = rel.components();
        let first_is_mbr = matches!(parts.next(), Some(Component::Normal(n)) if n == MBR_DIR);
        rel.components().enumerate().any(|(i, c)| match c {
            Component::Normal(name) => {
                name.to_string_lossy().starts_with('.') && !(i == 0 && first_is_mbr)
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
