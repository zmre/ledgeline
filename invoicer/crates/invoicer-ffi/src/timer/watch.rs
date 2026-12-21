//! [`TimerCore::watch`](super::TimerCore::watch)'s watcher: the Timer's own
//! (each app has its own), on the books' folder, recursively, and on the
//! config folder for `ui-prefs.toml` (pins, slot 0, the person, the books
//! the Invoicer opened the Timer on).
//!
//! Debounced as the Invoicer's is: one save is several events, so a burst is
//! acted on once the files have been quiet for [`DEBOUNCE`]. Then the
//! tracker is read afresh and compared with what this `TimerCore` last saw
//! ([`super::Shared::look`]); the listener hears only a real difference, and
//! the Timer's own writes, already seen, never come back. When the chosen
//! books change, the watch moves to them.
//!
//! The thread owns the `notify` watcher; [`Watch`] stops it on drop.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use ledgeline_core::ui_prefs::GLOBAL_FILE;
use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::{LOG_PREFIX, Shared, TimerChange, TimerListener, TimerState};

/// How long the files must be quiet before a burst is acted on.
const DEBOUNCE: Duration = Duration::from_millis(250);

/// The extensions of the files the tracker reads: time files, the roll-up
/// and the accounts file (journals), and `ledgeline.toml` (the time
/// settings).
const TRACKED: &[&str] = &[
    "timedot",
    "timeclock",
    "journal",
    "j",
    "hledger",
    "ledger",
    "toml",
];

/// What the watcher thread hears.
enum Message {
    /// Files changed.
    Changed(Vec<PathBuf>),
    /// The chosen books changed: watch them instead.
    Repoint,
    /// A start or stop made elsewhere that a write of the Timer's own would
    /// hide from the next look: for the listener as it is.
    Tell(Box<(TimerChange, TimerState)>),
    /// Stop.
    Stop,
}

/// A running watcher; dropping it stops the thread.
pub(super) struct Watch {
    control: mpsc::Sender<Message>,
    /// Cleared on stop: a look already under way doesn't call the listener.
    active: Arc<AtomicBool>,
}

impl Watch {
    /// Watch the books chosen now (after the Timer chose others).
    pub(super) fn repoint(&self) {
        let _ = self.control.send(Message::Repoint);
    }

    /// Tell the listener `change` (made elsewhere) with `state`, from the
    /// watcher's thread as every report.
    pub(super) fn tell(&self, change: TimerChange, state: TimerState) {
        let _ = self.control.send(Message::Tell(Box::new((change, state))));
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.active.store(false, Ordering::SeqCst);
        let _ = self.control.send(Message::Stop);
    }
}

/// Start watching for `shared`'s books, telling `listener`.
pub(super) fn spawn(shared: Arc<Shared>, listener: Arc<dyn TimerListener>) -> Watch {
    let (control, messages) = mpsc::channel();
    let active = Arc::new(AtomicBool::new(true));
    let events = control.clone();
    let still = Arc::clone(&active);
    // What this TimerCore sees now is what the first burst compares with
    // (taken between writes, as every look is).
    {
        let _writing = super::lock(&shared.writes);
        shared.saw(&shared.snapshot(&(shared.clock)()));
    }
    let spawned = std::thread::Builder::new()
        .name("timer-watch".to_string())
        .spawn(move || run(&shared, &*listener, &events, &messages, &still));
    if let Err(error) = spawned {
        eprintln!("{LOG_PREFIX}: not watching the books: {error}");
    }
    Watch { control, active }
}

/// The thread: watch, coalesce, look, tell; until stopped.
fn run(
    shared: &Shared,
    listener: &dyn TimerListener,
    events: &mpsc::Sender<Message>,
    messages: &mpsc::Receiver<Message>,
    active: &AtomicBool,
) {
    let sender = events.clone();
    let watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        match result {
            Ok(event) if changes_files(&event.kind) => {
                // A closed receiver means the thread is gone.
                let _ = sender.send(Message::Changed(event.paths));
            }
            Ok(_) => {}
            Err(error) => eprintln!("{LOG_PREFIX}: watch error: {error}"),
        }
    });
    let mut watched = match watcher {
        Ok(watcher) => Watched::new(watcher),
        Err(error) => {
            eprintln!("{LOG_PREFIX}: not watching the books: {error}");
            return;
        }
    };
    watched.point(shared);
    while let Ok(first) = messages.recv() {
        let mut burst = Burst::default();
        if !burst.add(first) {
            return;
        }
        loop {
            match messages.recv_timeout(DEBOUNCE) {
                Ok(message) => {
                    if !burst.add(message) {
                        return;
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        for (change, state) in std::mem::take(&mut burst.told) {
            if active.load(Ordering::SeqCst) {
                listener.on_change(Some(change), state);
            }
        }
        if !burst.repoint && !burst.paths.iter().any(|path| watched.matters(path)) {
            continue;
        }
        if burst.repoint || watched.books != shared.settings().books {
            watched.point(shared);
        }
        if let Some((change, state)) = shared.look()
            && active.load(Ordering::SeqCst)
        {
            listener.on_change(change, state);
        }
    }
}

/// One settled burst of messages.
#[derive(Default)]
struct Burst {
    paths: Vec<PathBuf>,
    repoint: bool,
    told: Vec<(TimerChange, TimerState)>,
}

impl Burst {
    /// Take `message`; `false` to stop.
    fn add(&mut self, message: Message) -> bool {
        match message {
            Message::Changed(paths) => self.paths.extend(paths),
            Message::Repoint => self.repoint = true,
            Message::Tell(told) => self.told.push(*told),
            Message::Stop => return false,
        }
        true
    }
}

/// What is watched.
struct Watched {
    watcher: RecommendedWatcher,
    /// The books (`timer.books`) the watch is for.
    books: Option<String>,
    /// Their folder, as watched (canonical).
    root: Option<PathBuf>,
    /// The config folder, as watched (canonical).
    config: Option<PathBuf>,
}

impl Watched {
    fn new(watcher: RecommendedWatcher) -> Self {
        Self {
            watcher,
            books: None,
            root: None,
            config: None,
        }
    }

    /// Watch the books chosen now, and the config folder once it exists.
    fn point(&mut self, shared: &Shared) {
        if let Some(root) = self.root.take() {
            let _ = self.watcher.unwatch(&root);
        }
        self.books = shared.settings().books;
        let folder = self
            .books
            .as_deref()
            .and_then(|books| Path::new(books).parent())
            .map(Path::to_path_buf);
        self.root = folder.and_then(|dir| self.watch(&dir, RecursiveMode::Recursive));
        if self.config.is_none() {
            self.config = shared
                .dirs
                .config_dir
                .as_deref()
                .and_then(|dir| self.watch(dir, RecursiveMode::NonRecursive));
        }
    }

    /// Watch `dir`, canonical; `None` (logged) when it can't be.
    fn watch(&mut self, dir: &Path, mode: RecursiveMode) -> Option<PathBuf> {
        let dir = dunce::canonicalize(dir).ok()?;
        match self.watcher.watch(&dir, mode) {
            Ok(()) => Some(dir),
            Err(error) => {
                eprintln!("{LOG_PREFIX}: not watching {}: {error}", dir.display());
                None
            }
        }
    }

    /// Whether a change to `path` can change the tracker: `ui-prefs.toml`
    /// in the config folder, or a file the tracker reads in the books'
    /// folder (not in a hidden folder: `.git`, the Invoicer's own).
    fn matters(&self, path: &Path) -> bool {
        let in_config = self
            .config
            .as_deref()
            .is_some_and(|config| path.parent() == Some(config));
        if in_config {
            return path.file_name().is_some_and(|name| name == GLOBAL_FILE);
        }
        self.root.as_deref().is_some_and(|root| {
            path.strip_prefix(root).is_ok_and(|relative| {
                !hidden(relative)
                    && path
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| TRACKED.contains(&ext))
            })
        })
    }
}

/// Whether an event can mean a file changed (Linux's inotify reports reads
/// too; a close after writing is the end of a save).
fn changes_files(kind: &EventKind) -> bool {
    match kind {
        EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        EventKind::Access(_) => false,
        _ => true,
    }
}

/// Whether `relative` is in a hidden folder, or is a hidden file.
fn hidden(relative: &Path) -> bool {
    relative.components().any(|component| match component {
        Component::Normal(name) => name.to_string_lossy().starts_with('.'),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_files_count_and_hidden_ones_dont() {
        let watched = Watched {
            watcher: notify::recommended_watcher(|_: notify::Result<notify::Event>| {})
                .expect("watcher"),
            books: None,
            root: Some(PathBuf::from("/books")),
            config: Some(PathBuf::from("/config")),
        };
        for path in [
            "/books/time/pat/2026-11.timedot",
            "/books/time/2026-11.timeclock",
            "/books/time.journal",
            "/books/ledgeline.toml",
            "/config/ui-prefs.toml",
        ] {
            assert!(watched.matters(Path::new(path)), "{path}");
        }
        for path in [
            "/books/invoices/105.md",
            "/books/.git/index",
            "/books/time/.2026-11.timedot.swp",
            "/config/other.toml",
            "/elsewhere/time.journal",
        ] {
            assert!(!watched.matters(Path::new(path)), "{path}");
        }
    }
}
