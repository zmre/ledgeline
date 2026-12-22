//! [`TimerCore::watch`](super::TimerCore::watch)'s watcher: the Timer's own
//! (each app has its own), on the books' folder, recursively, on each
//! folder of time files outside it (a time folder symlinked elsewhere: the
//! events name the real paths), and on the config folder for
//! `ui-prefs.toml` (pins, slot 0, the person, the books the Invoicer opened
//! the Timer on).
//!
//! Debounced as the Invoicer's is: one save is several events, so a burst is
//! acted on once the files have been quiet for [`DEBOUNCE`], or after
//! [`LONGEST_WAIT`] when they never are (a sync writing for minutes). Events
//! about files the tracker doesn't read are dropped as they come, so they
//! can't hold a burst open. Then the tracker is read afresh and compared
//! with what this `TimerCore` last saw ([`super::Shared::look`]); the
//! listener hears only a real difference, and the Timer's own writes,
//! already seen, never come back. When the chosen books change, the watch
//! moves to them; books whose folder isn't there yet (a volume not mounted)
//! are tried again every [`RETRY_EVERY`].
//!
//! The thread owns the `notify` watcher; [`Watch`] stops it on drop.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ledgeline_core::ui_prefs::GLOBAL_FILE;
use notify::event::{AccessKind, AccessMode};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::{LOG_PREFIX, Shared, TimerChange, TimerListener, TimerState, lock};

/// How long the files must be quiet before a burst is acted on.
const DEBOUNCE: Duration = Duration::from_millis(250);

/// The longest a burst waits for quiet: a look by then, whatever goes on.
const LONGEST_WAIT: Duration = Duration::from_millis(1500);

/// How often books whose folder can't be watched are tried again.
const RETRY_EVERY: Duration = if cfg!(test) {
    Duration::from_millis(500)
} else {
    Duration::from_secs(30)
};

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
    /// A file the tracker reads changed.
    Changed,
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
    let folders = {
        let _writing = lock(&shared.writes);
        let read = shared.read(&(shared.clock)());
        shared.saw(&read.snapshot);
        read.folders()
    };
    let spawned = std::thread::Builder::new()
        .name("timer-watch".to_string())
        .spawn(move || run(&shared, &*listener, &events, &messages, &still, &folders));
    if let Err(error) = spawned {
        eprintln!("{LOG_PREFIX}: not watching the books: {error}");
    }
    Watch { control, active }
}

/// The thread: watch, coalesce, look, tell; until stopped. `folders` are
/// the time book's, as first read.
fn run(
    shared: &Shared,
    listener: &dyn TimerListener,
    events: &mpsc::Sender<Message>,
    messages: &mpsc::Receiver<Message>,
    active: &AtomicBool,
    folders: &BTreeSet<PathBuf>,
) {
    let filter = Arc::new(Mutex::new(Filter::default()));
    let sender = events.clone();
    let heard = Arc::clone(&filter);
    let watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        match result {
            Ok(event) if changes_files(&event.kind) => {
                let filter = lock(&heard);
                if event.need_rescan() || event.paths.iter().any(|path| filter.matters(path)) {
                    // A closed receiver means the thread is gone.
                    let _ = sender.send(Message::Changed);
                }
            }
            Ok(_) => {}
            Err(error) => eprintln!("{LOG_PREFIX}: watch error: {error}"),
        }
    });
    let mut watched = match watcher {
        Ok(watcher) => Watched::new(watcher, filter),
        Err(error) => {
            eprintln!("{LOG_PREFIX}: not watching the books: {error}");
            return;
        }
    };
    watched.point(shared);
    watched.follow(folders);
    loop {
        // Books whose folder isn't there are tried again now and then.
        let first = if watched.waiting() {
            match messages.recv_timeout(RETRY_EVERY) {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => Message::Repoint,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match messages.recv() {
                Ok(message) => message,
                Err(_) => return,
            }
        };
        let Some(burst) = Burst::settle(first, messages) else {
            return;
        };
        for (change, state) in burst.told {
            if active.load(Ordering::SeqCst) {
                listener.on_change(Some(change), state);
            }
        }
        if !burst.repoint && !burst.changed {
            continue;
        }
        if burst.repoint || watched.waiting() || watched.books != shared.settings().books {
            watched.point(shared);
        }
        let look = shared.look();
        watched.follow(&look.folders);
        if let Some((change, state)) = look.report
            && active.load(Ordering::SeqCst)
        {
            listener.on_change(change, state);
        }
    }
}

/// One settled burst of messages.
#[derive(Default)]
struct Burst {
    changed: bool,
    repoint: bool,
    told: Vec<(TimerChange, TimerState)>,
}

impl Burst {
    /// `first` and what follows it until [`DEBOUNCE`] of quiet, or
    /// [`LONGEST_WAIT`] after it; `None` to stop.
    fn settle(first: Message, messages: &mpsc::Receiver<Message>) -> Option<Self> {
        let mut burst = Self::default();
        if !burst.add(first) {
            return None;
        }
        let deadline = Instant::now() + LONGEST_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Some(burst);
            }
            match messages.recv_timeout(DEBOUNCE.min(left)) {
                Ok(message) => {
                    if !burst.add(message) {
                        return None;
                    }
                }
                Err(RecvTimeoutError::Timeout) => return Some(burst),
                Err(RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    /// Take `message`; `false` to stop.
    fn add(&mut self, message: Message) -> bool {
        match message {
            Message::Changed => self.changed = true,
            Message::Repoint => self.repoint = true,
            Message::Tell(told) => self.told.push(*told),
            Message::Stop => return false,
        }
        true
    }
}

/// What a change must touch to matter: shared with the `notify` callback,
/// which drops the rest as it comes.
#[derive(Debug, Default)]
struct Filter {
    /// The books' folder, as watched (canonical).
    root: Option<PathBuf>,
    /// The config folder, as watched (canonical).
    config: Option<PathBuf>,
    /// Folders of time files outside [`Self::root`], as watched (canonical).
    outside: BTreeSet<PathBuf>,
}

impl Filter {
    /// Whether a change to `path` can change the tracker: `ui-prefs.toml`
    /// in the config folder, a file the tracker reads in the books' folder
    /// (not in a hidden folder: `.git`, the Invoicer's own), or one in a
    /// folder of time files outside it.
    fn matters(&self, path: &Path) -> bool {
        let parent = path.parent();
        if self.config.is_some() && parent == self.config.as_deref() {
            return path.file_name().is_some_and(|name| name == GLOBAL_FILE);
        }
        let tracked = |relative: &Path| {
            !hidden(relative)
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| TRACKED.contains(&ext))
        };
        if let Some(relative) = self
            .root
            .as_deref()
            .and_then(|root| path.strip_prefix(root).ok())
        {
            return tracked(relative);
        }
        parent.is_some_and(|dir| self.outside.contains(dir))
            && path
                .file_name()
                .is_some_and(|name| tracked(Path::new(name)))
    }
}

/// What is watched.
struct Watched {
    watcher: RecommendedWatcher,
    /// The books (`timer.books`) the watch is for.
    books: Option<String>,
    filter: Arc<Mutex<Filter>>,
}

impl Watched {
    fn new(watcher: RecommendedWatcher, filter: Arc<Mutex<Filter>>) -> Self {
        Self {
            watcher,
            books: None,
            filter,
        }
    }

    /// Whether books are chosen whose folder isn't watched (not there yet).
    fn waiting(&self) -> bool {
        self.books.is_some() && lock(&self.filter).root.is_none()
    }

    /// Watch the books chosen now, and the config folder, made first if it
    /// isn't there yet (as the Invoicer's own prefs watch makes it), so books
    /// another app hands over into it are heard. The folders outside them
    /// are the next look's ([`Self::follow`]).
    fn point(&mut self, shared: &Shared) {
        let (root, outside) = {
            let mut filter = lock(&self.filter);
            (filter.root.take(), std::mem::take(&mut filter.outside))
        };
        for dir in root.iter().chain(&outside) {
            let _ = self.watcher.unwatch(dir);
        }
        self.books = shared.settings().books;
        let folder = self
            .books
            .as_deref()
            .and_then(|books| Path::new(books).parent())
            .map(Path::to_path_buf);
        let root = folder.and_then(|dir| self.watch(&dir, RecursiveMode::Recursive));
        let known = lock(&self.filter).config.clone();
        let config = known.or_else(|| {
            let dir = shared.dirs.config_dir.as_deref()?;
            if let Err(error) = std::fs::create_dir_all(dir) {
                eprintln!("{LOG_PREFIX}: no config folder to watch: {error}");
            }
            self.watch(dir, RecursiveMode::NonRecursive)
        });
        let mut filter = lock(&self.filter);
        filter.root = root;
        filter.config = config;
    }

    /// Watch the time book's `folders` that are outside the books' folder,
    /// and only those.
    fn follow(&mut self, folders: &BTreeSet<PathBuf>) {
        let (root, before) = {
            let filter = lock(&self.filter);
            (filter.root.clone(), filter.outside.clone())
        };
        let Some(root) = root else {
            return;
        };
        let wanted: BTreeSet<PathBuf> = folders
            .iter()
            .filter(|dir| !dir.starts_with(&root))
            .cloned()
            .collect();
        for gone in before.difference(&wanted) {
            let _ = self.watcher.unwatch(gone);
        }
        let outside: BTreeSet<PathBuf> = wanted
            .iter()
            .filter(|dir| {
                before.contains(*dir) || self.watch(dir, RecursiveMode::NonRecursive).is_some()
            })
            .cloned()
            .collect();
        lock(&self.filter).outside = outside;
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
        let filter = Filter {
            root: Some(PathBuf::from("/books")),
            config: Some(PathBuf::from("/config")),
            outside: BTreeSet::from([PathBuf::from("/elsewhere/time/pat")]),
        };
        for path in [
            "/books/time/pat/2026-11.timedot",
            "/books/time/2026-11.timeclock",
            "/books/time.journal",
            "/books/ledgeline.toml",
            "/config/ui-prefs.toml",
            "/elsewhere/time/pat/2026-12.timedot",
        ] {
            assert!(filter.matters(Path::new(path)), "{path}");
        }
        for path in [
            "/books/invoices/105.md",
            "/books/.git/index",
            "/books/time/.2026-11.timedot.swp",
            "/config/other.toml",
            "/elsewhere/time.journal",
            "/elsewhere/time/pat/.2026-12.timedot",
            "/elsewhere/time/pat/notes.md",
            "/elsewhere/time/pat/old/2026-01.timedot",
        ] {
            assert!(!filter.matters(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn a_burst_that_never_goes_quiet_is_acted_on_anyway() {
        let (sender, messages) = mpsc::channel();
        let noisy = std::thread::spawn(move || {
            // A change every 100 ms for 4 s: never DEBOUNCE of quiet.
            for _ in 0..40 {
                if sender.send(Message::Changed).is_err() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let started = Instant::now();
        let burst = Burst::settle(Message::Changed, &messages).expect("a burst");
        let waited = started.elapsed();
        assert!(burst.changed);
        assert!(waited >= LONGEST_WAIT, "{waited:?}");
        assert!(waited < LONGEST_WAIT + Duration::from_secs(1), "{waited:?}");
        drop(messages);
        noisy.join().expect("joins");
    }

    #[test]
    fn a_quiet_burst_settles_after_the_debounce() {
        let (sender, messages) = mpsc::channel();
        sender.send(Message::Repoint).expect("sends");
        let started = Instant::now();
        let burst = Burst::settle(Message::Changed, &messages).expect("a burst");
        assert!(burst.changed && burst.repoint);
        assert!(started.elapsed() < LONGEST_WAIT, "{:?}", started.elapsed());
        sender.send(Message::Stop).expect("sends");
        assert!(Burst::settle(Message::Changed, &messages).is_none());
    }
}
