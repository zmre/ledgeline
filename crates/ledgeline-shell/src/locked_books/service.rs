//! Protected books as an app has them: what the unlock page asks, what is open
//! now, and moving from one to the other.
//!
//! [`ProtectedBooks`] is held by an app's state, which is also its
//! [`BooksHost`]: the half that opens and closes the books themselves. The
//! routes in `routes.rs` and the desktop window drive it.
//!
//! Every method that runs a program or opens books is for a blocking thread,
//! and only one runs at a time. [`ProtectedBooks::status`] is quick.

mod new_books;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use ledgeline_core::dirscan::list_books_files;
use ledgeline_core::main_journal::{
    SCAN_DEPTH, SCAN_FILES, is_journal_name, is_kept_beside_books, main_journal,
    standalone_journals,
};
use ledgeline_core::vault::{LocalVault, VaultPath};
use serde::Serialize;
use tokio::sync::watch;

use super::book_dirs::{self, BookDirs};
use super::remembered::{self, MainJournal};
use super::{
    Holder, LockError, LockedBooks, OpenBooks, Password, UnlockError, canonical,
    has_protected_name, is_protected_file, space,
};
use crate::recents::{self, Recent};
use crate::{AppDirs, AppIdentity, cloud};

pub use new_books::{NoPlace, PlaceForNew, StillLocked};

const STORE_FILE: &str = "locked-books.toml";
/// How long an `hledger` of ours that has the books open may take to finish.
const OUR_OWN_PROGRAMS: Duration = Duration::from_secs(5);
/// How long to try again when no program is seen to have a file open: it is
/// often one that is just letting go.
const NOBODY_KNOWN: Duration = Duration::from_secs(1);
const BETWEEN_TRIES: Duration = Duration::from_millis(100);

/// Why [`ProtectedBooks::open_journal`] opened nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OpenJournalError<E> {
    /// It is in a file with a password that couldn't be kept track of, or that
    /// couldn't be ruled out. Opened all the same, what the app keeps about the books would
    /// be left unprotected. For the user.
    #[error("{0}")]
    Protected(String),
    /// What opening it said.
    #[error("{0}")]
    Journal(E),
}

/// What an app does with books, once their folder is there.
pub trait BooksHost: Send + Sync {
    fn protected(&self) -> &ProtectedBooks;

    /// Open the books whose main journal is `main`, in place of what is open.
    ///
    /// # Errors
    /// Why not, for the user. What was open stays open.
    fn open_books(&self, main: &Path) -> Result<(), String>;

    /// Let go of the open books, and stop what is running on them. The app is
    /// then as it is with none.
    ///
    /// # Errors
    /// Something that must not be cut short is still being saved. Nothing has
    /// changed then.
    fn close_books(&self) -> Result<(), String>;

    /// Whether there are books to go back to.
    fn has_books(&self) -> bool;
}

/// What the desktop window does about a change it didn't ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BooksEvent {
    /// The books at this journal are open: watch them, and list them in Open
    /// Recent. The page goes there by itself.
    Opened(PathBuf),
    /// None are.
    Closed,
    /// Whether there is something to lock may have changed.
    Changed,
    /// Show File > Open.
    OpenOther,
}

/// Which page a window shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// The books.
    Books,
    /// The unlock page.
    Unlock,
}

/// What an app starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// No books: a first run.
    Nothing,
    Journal(PathBuf),
    /// A protected file.
    Protected(PathBuf),
    /// The last books, which are not there: their drive isn't connected, or is
    /// locked.
    Away(PathBuf),
}

impl Launch {
    /// `asked` if the user named something, else the last books.
    #[must_use]
    pub fn new(asked: Option<PathBuf>, dirs: &AppDirs) -> Self {
        match asked {
            Some(path) if is_protected_file(&path) => Self::Protected(path),
            Some(path) => Self::Journal(path),
            None => recents::away(dirs)
                .map(Self::Away)
                .or_else(|| {
                    recents::last(dirs).map(|recent| match recent {
                        Recent::Journal(path) => Self::Journal(path),
                        Recent::Protected(path) => Self::Protected(path),
                    })
                })
                .unwrap_or(Self::Nothing),
        }
    }
}

/// How something the unlock page asked for went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "result", rename_all = "camelCase")]
pub enum Outcome {
    /// The books are open, or locked, as asked.
    Ok,
    /// The page asks for a password now, and none was given.
    NeedsPassword,
    WrongPassword,
    /// They are unlocked, and the user says which journal is the main one.
    ChooseMain,
    /// They are unlocked, and hold no journal.
    Empty,
    /// The file is still in the cloud. It is on its way.
    Downloading,
    Unsupported,
    /// Another program is using the file. It may work in a moment.
    InUse,
    /// The file or folder isn't there.
    Missing,
    /// They can't be locked. An empty list: nobody can be named.
    Busy {
        holders: Vec<WireHolder>,
    },
    Failed {
        message: String,
        /// What a program said about it, which may not be in plain words.
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
}

/// A [`Holder`], for the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WireHolder {
    program: String,
    /// The names of its files, without where they are.
    files: Vec<String>,
}

impl Outcome {
    fn failed(message: impl Into<String>) -> Self {
        Self::Failed {
            message: message.into(),
            detail: None,
        }
    }

    fn busy(holders: &[Holder], folders: &[PathBuf]) -> Self {
        Self::Busy {
            holders: holders
                .iter()
                .filter(|holder| holder.is_others())
                .map(|holder| WireHolder {
                    program: holder.program.clone(),
                    files: holder
                        .paths
                        .iter()
                        .filter(|path| !folders.contains(path))
                        .filter_map(|path| path.file_name())
                        .map(|name| name.to_string_lossy().into_owned())
                        .collect(),
                })
                .collect(),
        }
    }
}

impl From<UnlockError> for Outcome {
    fn from(error: UnlockError) -> Self {
        let because = |message: &str, detail: String| Self::Failed {
            message: message.into(),
            detail: Some(detail),
        };
        match error {
            UnlockError::NeedsPassword => Self::NeedsPassword,
            UnlockError::WrongPassword => Self::WrongPassword,
            UnlockError::Missing => Self::Missing,
            UnlockError::Unsupported => Self::Unsupported,
            UnlockError::InUse => Self::InUse,
            UnlockError::NotRecognized => Self::failed("There are no books in this file."),
            UnlockError::Unclear(said) => because(
                "These books couldn't be unlocked. The password may be wrong.",
                format!("macOS said: {said}"),
            ),
            UnlockError::Failed(why) => because(
                "These books couldn't be unlocked.",
                format!("Details: {why}"),
            ),
        }
    }
}

/// A message and its detail, where there is one place for both.
fn in_full(message: String, detail: Option<String>) -> String {
    match detail {
        Some(detail) => format!("{message}\n\n{detail}"),
        None => message,
    }
}

/// `GET /api/locked-books`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub state: StateName,
    /// What the user calls them: the file's name without its ending.
    pub name: String,
    /// Whether there is a password, and so something to lock.
    pub has_password: bool,
    /// The journals to choose from, best guess first.
    pub candidates: Vec<String>,
    /// Whether other books are open behind the question.
    pub can_go_back: bool,
    /// Whether File > Open can be shown from here.
    pub can_open_other: bool,
    /// The books were open a moment ago, and their folder went away.
    pub gone: bool,
    /// The user has just locked them.
    pub just_locked: bool,
    /// The cloud the file syncs with.
    pub cloud: Option<&'static str>,
    /// Whether the file is still on its way from there.
    pub downloading: bool,
    /// The page asks for a file that has been unlocked since, in Finder or by
    /// another of our apps: trying again opens it, with no password.
    pub open_elsewhere: bool,
    /// Nothing can be saved in them.
    pub read_only: bool,
    /// How many bytes still fit, when that is few.
    pub left: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StateName {
    /// Ordinary books, or none.
    #[default]
    None,
    /// Protected books are open.
    Open,
    Locked,
    ChooseMain,
    Empty,
    Unsupported,
    InUse,
    Away,
}

/// Protected books that are open in the app.
#[derive(Debug, Clone)]
struct Open {
    books: Arc<OpenBooks>,
    main: PathBuf,
    /// The size of the largest journal in them.
    largest: u64,
}

impl Open {
    fn folder(&self) -> &Path {
        folder_of(self.books.folders(), &self.main)
    }

    fn has_password(&self) -> bool {
        self.books.identity().needs_password
    }
}

/// What the unlock page asks.
#[derive(Debug, Clone)]
enum Question {
    Password {
        file: PathBuf,
        /// Whether there is one: a file without a password can go away too.
        has_password: bool,
        gone: bool,
        just_locked: bool,
    },
    Main {
        books: Arc<OpenBooks>,
        candidates: Vec<Candidate>,
    },
    Empty {
        books: Arc<OpenBooks>,
    },
    Unsupported {
        file: PathBuf,
    },
    /// Another program is using the file.
    InUse {
        file: PathBuf,
    },
    Away {
        path: PathBuf,
    },
}

impl Question {
    /// The password of `file`.
    fn locked(file: PathBuf) -> Self {
        Self::Password {
            file,
            has_password: true,
            gone: false,
            just_locked: false,
        }
    }

    /// What to ask after `error`, if there is anything.
    fn about(file: &Path, error: &UnlockError) -> Option<Self> {
        let file = file.to_path_buf();
        match error {
            UnlockError::NeedsPassword => Some(Self::locked(file)),
            UnlockError::Unsupported => Some(Self::Unsupported { file }),
            UnlockError::InUse => Some(Self::InUse { file }),
            _ => None,
        }
    }

    /// What to ask after `error`, when `asked` is up. The page that asks for the
    /// password stays for as long as that is what would help.
    fn after(asked: Option<&Self>, file: &Path, error: &UnlockError) -> Option<Self> {
        let asks_already =
            matches!(asked, Some(Self::Password { file: asked, .. }) if asked == file);
        if asks_already && *error != UnlockError::Unsupported {
            return None;
        }
        Self::about(file, error)
    }

    /// What the page shows, on top of what `base` says.
    fn status(&self, base: Status) -> Status {
        let base = Status {
            has_password: true,
            ..base
        };
        match self {
            Question::Password {
                file,
                gone,
                just_locked,
                has_password,
            } => Status {
                state: StateName::Locked,
                name: name_of(file),
                has_password: *has_password,
                // They are gone, and what was typed is still on the page.
                can_go_back: base.can_go_back && !gone,
                gone: *gone,
                just_locked: *just_locked,
                cloud: cloud::provider(file),
                downloading: cloud::is_only_in_the_cloud(file),
                ..base
            },
            Question::Main {
                books, candidates, ..
            } => Status {
                state: StateName::ChooseMain,
                name: name_of(books.file()),
                candidates: candidates.iter().map(|one| one.label.clone()).collect(),
                ..base
            },
            Question::Empty { books } => Status {
                state: StateName::Empty,
                name: name_of(books.file()),
                ..base
            },
            Question::Unsupported { file } => Status {
                state: StateName::Unsupported,
                name: name_of(file),
                ..base
            },
            Question::InUse { file } => Status {
                state: StateName::InUse,
                name: name_of(file),
                ..base
            },
            Question::Away { path } => Status {
                state: StateName::Away,
                name: name_of(path),
                ..base
            },
        }
    }
}

#[derive(Debug, Default)]
struct State {
    open: Option<Open>,
    /// The protected books that what the app keeps for itself belongs in. Known
    /// from before they are opened until ordinary ones are: once they are
    /// locked or gone, an answer still on its way has nowhere else to go.
    home: Option<Home>,
    question: Option<Question>,
}

/// See [`State::home`].
#[derive(Debug, Clone)]
struct Home {
    folder: PathBuf,
    /// The size of the largest journal.
    largest: u64,
}

struct Listener {
    hear: Box<dyn Fn(BooksEvent) + Send>,
    /// Whether it does anything about [`BooksEvent::OpenOther`].
    can_open_other: bool,
}

type Hook = Box<dyn Fn() + Send>;

struct Inner {
    /// `None` where only ordinary books can be opened.
    locked: Option<LockedBooks>,
    store: Option<PathBuf>,
    /// Held by whatever is unlocking, locking or opening.
    work: Mutex<()>,
    /// Never held while a program runs or books open.
    state: Mutex<State>,
    /// What is held for new books: see [`PlaceForNew`].
    for_new: Mutex<Vec<Weak<OpenBooks>>>,
    listener: Mutex<Option<Listener>>,
    /// See [`ProtectedBooks::on_leaving`].
    let_go: Mutex<Vec<Hook>>,
    /// See [`ProtectedBooks::on_left`].
    forget: Mutex<Vec<Hook>>,
    /// Changes when [`Self::let_go`] runs.
    left: watch::Sender<()>,
}

/// See the module docs. Cheap to clone.
#[derive(Clone)]
pub struct ProtectedBooks {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for ProtectedBooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProtectedBooks").finish_non_exhaustive()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ProtectedBooks {
    /// For `app` on this computer.
    #[must_use]
    pub fn for_app(app: &AppIdentity, dirs: &AppDirs) -> Self {
        Self::new(LockedBooks::for_app(app, dirs), dirs)
    }

    /// Where no protected file can be opened.
    #[must_use]
    pub fn unavailable() -> Self {
        Self::with(None, None)
    }

    #[must_use]
    pub fn new(locked: Option<LockedBooks>, dirs: &AppDirs) -> Self {
        Self::with(locked, dirs.config_file(STORE_FILE))
    }

    fn with(locked: Option<LockedBooks>, store: Option<PathBuf>) -> Self {
        Self {
            inner: Arc::new(Inner {
                locked,
                store,
                work: Mutex::default(),
                state: Mutex::default(),
                for_new: Mutex::default(),
                listener: Mutex::default(),
                let_go: Mutex::default(),
                forget: Mutex::default(),
                left: watch::Sender::new(()),
            }),
        }
    }

    /// The desktop window hears of changes through `hear`, which must not wait
    /// for anything.
    pub fn listen(&self, hear: impl Fn(BooksEvent) + Send + 'static) {
        self.set_listener(hear, true);
    }

    /// [`Self::listen`] for a server without a window.
    pub fn listen_headless(&self, hear: impl Fn(BooksEvent) + Send + 'static) {
        self.set_listener(hear, false);
    }

    fn set_listener(&self, hear: impl Fn(BooksEvent) + Send + 'static, can_open_other: bool) {
        *lock(&self.inner.listener) = Some(Listener {
            hear: Box::new(hear),
            can_open_other,
        });
    }

    fn tell(&self, event: BooksEvent) {
        if let Some(listener) = lock(&self.inner.listener).as_ref() {
            (listener.hear)(event);
        }
    }

    fn can_open_other(&self) -> bool {
        lock(&self.inner.listener)
            .as_ref()
            .is_some_and(|listener| listener.can_open_other)
    }

    /// Lock, on a thread of its own, books an earlier run of an app left
    /// unlocked. For a start, after the app has opened its books.
    pub fn lock_abandoned(&self) {
        if let Some(locked) = self.inner.locked.clone() {
            let _ = std::thread::Builder::new()
                .name("lock-abandoned-books".to_string())
                .spawn(move || locked.lock_abandoned());
        }
    }

    /// Whether protected files can be opened on this computer.
    #[must_use]
    pub fn can_unlock_files(&self) -> bool {
        self.inner.locked.is_some()
    }

    /// Whether protected books with a password are open.
    #[must_use]
    pub fn can_lock(&self) -> bool {
        lock(&self.inner.state)
            .open
            .as_ref()
            .is_some_and(Open::has_password)
    }

    /// Whether `path` is in the protected books that are open.
    #[must_use]
    pub fn holds(&self, path: &Path) -> bool {
        lock(&self.inner.state)
            .open
            .as_ref()
            .is_some_and(|open| is_in(&canonical(path), open.books.folders()))
    }

    /// What Open Recent remembers for the books at `main`: the protected file
    /// they are in, or the journal itself.
    #[must_use]
    pub fn recent(&self, main: &Path) -> PathBuf {
        lock(&self.inner.state)
            .open
            .as_ref()
            .filter(|open| is_in(main, open.books.folders()))
            .map_or_else(
                || main.to_path_buf(),
                |open| open.books.file().to_path_buf(),
            )
    }

    /// Where the page may show a folder.
    pub(super) fn folder_to_show(&self) -> Option<PathBuf> {
        match &lock(&self.inner.state).question {
            Some(Question::Empty { books }) => books.folders().first().cloned(),
            _ => None,
        }
    }

    pub(super) fn show_other(&self) -> bool {
        let can = self.can_open_other();
        if can {
            self.tell(BooksEvent::OpenOther);
        }
        can
    }

    /// Where what the app keeps for itself about the open books goes: in the
    /// protected file they are in, or its own folders. Ask each time.
    #[must_use]
    pub fn book_dirs(&self, app: &AppDirs) -> BookDirs {
        let home = lock(&self.inner.state).home.clone();
        home.map_or_else(
            || BookDirs::of_app(app),
            |home| BookDirs::in_books(&home.folder, home.largest),
        )
    }

    /// `let_go` puts away what the app keeps open in [`Self::book_dirs`]. It
    /// runs when protected books are locked, and when they or the ones opened in
    /// their place are left for others: they can't be locked before. Locking can
    /// still fail then, and the books stay open.
    pub fn on_leaving(&self, let_go: impl Fn() + Send + 'static) {
        lock(&self.inner.let_go).push(Box::new(let_go));
    }

    /// `forget` drops what the app remembers of the books. It runs once they are
    /// locked, or others are open in their place.
    pub fn on_left(&self, forget: impl Fn() + Send + 'static) {
        lock(&self.inner.forget).push(Box::new(forget));
    }

    /// `work`, or `None` if the books are left (as [`Self::on_leaving`] says)
    /// before it is done. It is then dropped where it waits.
    pub async fn unless_left<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut left = self.inner.left.subscribe();
        tokio::select! {
            biased;
            done = work => Some(done),
            _ = left.changed() => None,
        }
    }

    fn let_go(&self) {
        self.inner.left.send_replace(());
        lock(&self.inner.let_go).iter().for_each(|let_go| let_go());
    }

    fn forget(&self) {
        lock(&self.inner.forget).iter().for_each(|forget| forget());
    }

    /// The books in `held` are about to be opened with `open`: what the app
    /// writes about them goes there from the first moment.
    fn moving_in<T, E>(
        &self,
        held: Option<&Held>,
        main: &Path,
        open: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let Some(books) = held.map(|held| &held.books) else {
            return open();
        };
        let home = Home {
            folder: folder_of(books.folders(), &canonical(main)).to_path_buf(),
            largest: largest_journal(books.folders()),
        };
        let already_here = lock(&self.inner.state)
            .open
            .as_ref()
            .is_some_and(|open| open.books.file() == books.file());
        if !already_here && books.writable() && books.other_apps().is_empty() {
            book_dirs::sweep(&home.folder);
        }
        let before = lock(&self.inner.state).home.replace(home);
        open().inspect_err(|_| lock(&self.inner.state).home = before)
    }

    /// Whether `bytes` more fit in the open books, `rewriting` the file at that
    /// path beside itself. Always, in ordinary ones: the disk says so itself.
    ///
    /// # Errors
    /// Why not, for the user.
    pub fn check_room(&self, bytes: u64, rewriting: &Path) -> Result<(), String> {
        let Some(open) = lock(&self.inner.state).open.clone() else {
            return Ok(());
        };
        let Some(left) = open.books.room(open.folder()) else {
            return Ok(());
        };
        let rewritten = std::fs::metadata(rewriting).map_or(0, |meta| meta.len());
        let needed = bytes.saturating_add(rewritten);
        if needed <= left {
            return Ok(());
        }
        Err(not_enough_room(needed, left))
    }

    /// Whether what the app has read may be from protected books: also once they
    /// are locked, or their disk was pulled out, until ordinary ones are open.
    pub(super) fn may_be_showing(&self) -> bool {
        lock(&self.inner.state).home.is_some()
    }

    /// What the page shows. Also where a disk that was pulled out is noticed, and
    /// a file that was unlocked elsewhere: that runs a program, so this is for a
    /// blocking thread too.
    #[must_use]
    pub fn status(&self, host: &dyn BooksHost) -> Status {
        self.notice_gone();
        let open_elsewhere = self.is_open_elsewhere();
        let can_go_back = host.has_books();
        let state = lock(&self.inner.state);
        let base = Status {
            can_open_other: self.can_open_other(),
            ..Status::default()
        };
        let Some(question) = &state.question else {
            return state.open.as_ref().map_or(base.clone(), |open| {
                let writable = open.books.writable();
                Status {
                    state: StateName::Open,
                    name: name_of(open.books.file()),
                    has_password: open.has_password(),
                    read_only: !writable,
                    left: open
                        .books
                        .room(open.folder())
                        .filter(|left| writable && space::is_low(*left, open.largest)),
                    ..base
                }
            });
        };
        question.status(Status {
            can_go_back,
            open_elsewhere,
            ..base
        })
    }

    /// See [`Status::open_elsewhere`].
    fn is_open_elsewhere(&self) -> bool {
        let asked = match &lock(&self.inner.state).question {
            Some(Question::Password { file, .. } | Question::InUse { file }) => file.clone(),
            _ => return false,
        };
        self.has_somebody_else(&asked)
    }

    /// If the folder of the open books is gone, ask for them again. The app
    /// keeps what it read: a page may have something typed on it.
    fn notice_gone(&self) {
        // Locking makes it go away too.
        let Ok(_work) = self.inner.work.try_lock() else {
            return;
        };
        let gone = {
            let mut state = lock(&self.inner.state);
            let gone = state.open.take_if(|open| !open.folder().exists());
            if let Some(open) = &gone {
                state.question = Some(Question::Password {
                    file: open.books.file().to_path_buf(),
                    has_password: open.has_password(),
                    gone: true,
                    just_locked: false,
                });
            }
            gone
        };
        if gone.is_some() {
            self.tell(BooksEvent::Changed);
        }
    }

    /// Start with `launch`, on the thread the app starts on. An app opens an
    /// ordinary journal itself, before this.
    ///
    /// # Errors
    /// See [`Self::ask_for`] and [`OpenJournalError::Protected`]. No books are open
    /// then.
    pub fn begin(&self, host: &dyn BooksHost, launch: &Launch) -> Result<Page, String> {
        match launch {
            Launch::Nothing => Ok(Page::Books),
            Launch::Journal(journal) => self
                .open_journal(journal, |_| Ok::<_, String>(Page::Books))
                .map_err(|error| {
                    if let Err(why) = host.close_books() {
                        eprintln!("{}: not closed: {why}", journal.display());
                    }
                    error.to_string()
                }),
            Launch::Protected(file) => self.ask_for(host, file),
            Launch::Away(path) => {
                self.ask_for_away(path.clone());
                Ok(Page::Unlock)
            }
        }
    }

    /// Ask about the last books, whose drive isn't there.
    fn ask_for_away(&self, path: PathBuf) {
        lock(&self.inner.state).question = Some(Question::Away { path });
    }

    /// Open the protected `file`: straight away if it has no password or is
    /// unlocked already, else by asking on the unlock page.
    ///
    /// # Errors
    /// Why there is nothing to ask, for the user.
    pub fn ask_for(&self, host: &dyn BooksHost, file: &Path) -> Result<Page, String> {
        let _work = lock(&self.inner.work);
        let Some(locked) = &self.inner.locked else {
            return Err(
                "This computer can't open this kind of protected file. Unlock it first, then \
                 open the journal in it."
                    .into(),
            );
        };
        let file = canonical(file);
        let already_open = lock(&self.inner.state)
            .open
            .as_ref()
            .is_some_and(|open| open.books.file() == file);
        if already_open {
            lock(&self.inner.state).question = None;
            return Ok(Page::Books);
        }
        if cloud::is_only_in_the_cloud(&file) {
            fetch(&file);
            lock(&self.inner.state).question = Some(Question::locked(file));
            return Ok(Page::Unlock);
        }
        match locked.open(&file, None) {
            Ok(books) => match self.settle(host, books) {
                Outcome::Ok => Ok(Page::Books),
                Outcome::Failed { message, detail } => Err(in_full(message, detail)),
                _ => Ok(Page::Unlock),
            },
            Err(error) => {
                if let Some(question) = Question::about(&file, &error) {
                    lock(&self.inner.state).question = Some(question);
                    return Ok(Page::Unlock);
                }
                Err(match error.into() {
                    Outcome::Failed { message, detail } => in_full(message, detail),
                    _ => "This file isn't there any more.".into(),
                })
            }
        }
    }

    /// Answer the page's question with a password, or try again without one.
    pub fn unlock(&self, host: &dyn BooksHost, password: Option<Password>) -> Outcome {
        let _work = lock(&self.inner.work);
        let (file, may_be_a_journal) = match &lock(&self.inner.state).question {
            Some(Question::Password { file, .. } | Question::InUse { file }) => {
                (file.clone(), false)
            }
            Some(Question::Away { path }) => (path.clone(), true),
            _ => return Outcome::failed("There is nothing to unlock."),
        };
        if !file.exists() {
            return Outcome::Missing;
        }
        if may_be_a_journal && !has_protected_name(&file) {
            return self.back_again(host, &file);
        }
        let Some(locked) = &self.inner.locked else {
            return Outcome::Unsupported;
        };
        if cloud::is_only_in_the_cloud(&file) {
            fetch(&file);
            // The page that says it is on its way.
            self.ask_about(&file, &UnlockError::NeedsPassword);
            return Outcome::Downloading;
        }
        let opened = locked.open(&file, password.as_ref());
        drop(password);
        match opened {
            Ok(books) => self.settle(host, books),
            Err(error) => {
                self.ask_about(&file, &error);
                error.into()
            }
        }
    }

    /// `file` wasn't unlocked, and `error` may be a page of its own.
    fn ask_about(&self, file: &Path, error: &UnlockError) {
        let mut state = lock(&self.inner.state);
        if let Some(question) = Question::after(state.question.as_ref(), file, error) {
            state.question = Some(question);
        }
    }

    /// The drive that wasn't there at the start is, with a journal on it.
    fn back_again(&self, host: &dyn BooksHost, path: &Path) -> Outcome {
        let held = match self.hold(path) {
            Ok(held) => held,
            Err(message) => return Outcome::failed(message),
        };
        match self.moving_in(held.as_ref(), path, || host.open_books(path)) {
            Ok(()) => {
                self.keep(held, path);
                self.tell(BooksEvent::Opened(path.to_path_buf()));
                Outcome::Ok
            }
            Err(message) => Outcome::failed(message),
        }
    }

    /// The books are unlocked: open their main journal, or ask which it is.
    fn settle(&self, host: &dyn BooksHost, books: OpenBooks) -> Outcome {
        let books = Arc::new(books);
        let candidates = candidates(books.folders());
        let remembered = self
            .inner
            .store
            .as_deref()
            .and_then(|store| {
                remembered::main_of(store, books.file(), id_of(&books, store).as_deref())
            })
            .and_then(|main| find(&main, books.folders()));
        let main = remembered.or_else(|| match candidates.as_slice() {
            [only] => Some(only.path.clone()),
            [best, others @ ..] if best.is_clear && others.iter().all(|o| !o.is_clear) => {
                Some(best.path.clone())
            }
            _ => None,
        });
        if let Some(main) = main {
            return self.install(host, books, &main);
        }
        let (question, outcome) = if candidates.is_empty() {
            (Question::Empty { books }, Outcome::Empty)
        } else {
            (Question::Main { books, candidates }, Outcome::ChooseMain)
        };
        lock(&self.inner.state).question = Some(question);
        outcome
    }

    fn install(&self, host: &dyn BooksHost, books: Arc<OpenBooks>, main: &Path) -> Outcome {
        let held = Held { books, asked: true };
        if let Err(message) = self.moving_in(Some(&held), main, || host.open_books(main)) {
            return Outcome::failed(format!(
                "These books are unlocked, but {} couldn't be opened: {message}",
                label(main, held.books.folders()),
            ));
        }
        self.keep(Some(held), main);
        self.tell(BooksEvent::Opened(main.to_path_buf()));
        Outcome::Ok
    }

    /// Say which of [`Status::candidates`] is the main journal.
    pub fn choose_main(&self, host: &dyn BooksHost, choice: usize) -> Outcome {
        let _work = lock(&self.inner.work);
        let chosen = match &lock(&self.inner.state).question {
            Some(Question::Main { books, candidates }) => candidates
                .get(choice)
                .map(|one| (Arc::clone(books), one.path.clone())),
            _ => None,
        };
        match chosen {
            Some((books, main)) => self.install(host, books, &main),
            None => Outcome::failed("That journal isn't in the list any more."),
        }
    }

    /// Go back to the books that are open behind the question.
    pub fn cancel(&self, host: &dyn BooksHost) -> Outcome {
        let _work = lock(&self.inner.work);
        if !host.has_books() {
            return Outcome::failed("No other books are open.");
        }
        let question = lock(&self.inner.state).question.take();
        // Out of the lock: it may hold books, which are locked again.
        drop(question);
        Outcome::Ok
    }

    /// Open the ordinary journal at `journal` with `open`. When it is in a
    /// protected file, unlocked in Finder or by another of our apps, this app
    /// then counts among those that have it open. Protected books that were open
    /// before are let go of.
    ///
    /// Not for the thread that draws the window: another open may be waiting for a
    /// program, and this waits for that one.
    ///
    /// # Errors
    /// What `open` says, or why it wasn't asked. Then nothing changes.
    pub fn open_journal<T, E>(
        &self,
        journal: &Path,
        open: impl FnOnce(&Path) -> Result<T, E>,
    ) -> Result<T, OpenJournalError<E>> {
        let _work = lock(&self.inner.work);
        let held = self.hold(journal).map_err(OpenJournalError::Protected)?;
        let opened = self
            .moving_in(held.as_ref(), journal, || open(journal))
            .map_err(OpenJournalError::Journal)?;
        self.keep(held, journal);
        self.tell(BooksEvent::Changed);
        Ok(opened)
    }

    /// Hold the protected file `path` is in, if it is in one.
    ///
    /// # Errors
    /// That isn't known, or the file has a password and can't be kept track of. For
    /// the user.
    fn hold(&self, path: &Path) -> Result<Option<Held>, String> {
        let path = canonical(path);
        let ours = lock(&self.inner.state)
            .open
            .clone()
            .filter(|open| is_in(&path, open.books.folders()));
        if let Some(open) = ours {
            return Ok(Some(Held {
                books: open.books,
                asked: false,
            }));
        }
        let Some(locked) = &self.inner.locked else {
            return Ok(None);
        };
        let Some(file) = locked.file_holding(&path).map_err(|error| {
            in_full(
                "These books weren't opened, because it couldn't be checked whether they are in \
                 a protected file. Try again."
                    .into(),
                Some(format!("Details: {error}")),
            )
        })?
        else {
            return Ok(None);
        };
        match locked.open(&file.path, None) {
            Ok(books) => Ok(Some(Held {
                books: Arc::new(books),
                asked: false,
            })),
            // Nothing in it is protected, so there is nothing to keep it from. Its
            // file may have been deleted, or be on a share that dropped.
            Err(_) if !file.needs_password => Ok(None),
            Err(error) => Err(in_full(
                format!(
                    "These books are in the protected file {}, and it couldn't be opened \
                     safely. Try again.",
                    name_of(&file.path)
                ),
                Some(format!("Details: {error}")),
            )),
        }
    }

    /// The books at `main` are open now, in `held` if that is a protected file.
    fn keep(&self, held: Option<Held>, main: &Path) {
        let open = held.map(|held| {
            let main = canonical(main);
            if (held.asked || is_journal(&main))
                && let Some(store) = &self.inner.store
                && let Some(name) = name_in(&main, held.books.folders())
            {
                let id = id_of(&held.books, store);
                // Without its id it would be taken for another file next time, and
                // what is remembered about it would be lost.
                if id.is_some() || !held.books.identity().needs_password {
                    remembered::remember(store, held.books.file(), id.as_deref(), &name);
                }
            }
            Open {
                largest: largest_journal(held.books.folders()),
                books: held.books,
                main,
            }
        });
        let now = open.as_ref().map(|open| Arc::clone(&open.books));
        let before = {
            let mut state = lock(&self.inner.state);
            state.home = open.as_ref().map(|open| Home {
                folder: open.folder().to_path_buf(),
                largest: open.largest,
            });
            (
                std::mem::replace(&mut state.open, open),
                state.question.take(),
            )
        };
        let stayed = match (&before.0, &now) {
            (None, None) => true,
            (Some(before), Some(now)) => Arc::ptr_eq(&before.books, now),
            _ => false,
        };
        if !stayed {
            self.let_go();
            self.forget();
        }
        // Last: dropping them may lock them.
        drop(before);
    }

    /// Lock the open books and ask for their password. Anything of ours that
    /// still has them open gets a moment to finish.
    pub fn lock(&self, host: &dyn BooksHost) -> Outcome {
        let _work = lock(&self.inner.work);
        let Some(open) = lock(&self.inner.state).open.clone() else {
            return Outcome::failed("No protected books are open.");
        };
        // Known before anything is closed.
        let others = open.books.other_apps();
        if !others.is_empty() {
            return Outcome::Busy {
                holders: others
                    .into_iter()
                    .map(|program| WireHolder {
                        program,
                        files: Vec::new(),
                    })
                    .collect(),
            };
        }
        if let Err(message) = host.close_books() {
            return Outcome::failed(message);
        }
        self.tell(BooksEvent::Closed);
        match self.leave_and_lock(&open.books) {
            Ok(()) => {
                self.forget();
                let mut state = lock(&self.inner.state);
                state.question = Some(Question::Password {
                    file: open.books.file().to_path_buf(),
                    has_password: open.has_password(),
                    gone: false,
                    just_locked: true,
                });
                state.open = None;
                drop(state);
                self.tell(BooksEvent::Changed);
                Outcome::Ok
            }
            Err(error) => {
                if let Err(message) = host.open_books(&open.main) {
                    eprintln!("{}: not opened again: {message}", open.main.display());
                }
                self.tell(BooksEvent::Opened(open.main.clone()));
                match error {
                    LockError::Busy(holders) => Outcome::busy(&holders, open.books.folders()),
                    LockError::Failed(message) => {
                        Outcome::failed(format!("These books couldn't be locked: {message}"))
                    }
                }
            }
        }
    }
}

impl ProtectedBooks {
    /// Lock `books`, which are closed, and let go of what the app has in them.
    ///
    /// They can't be locked before it lets go, but that also puts away statements
    /// waiting to be imported, for good. So not while somebody else's program is
    /// in the way.
    fn leave_and_lock(&self, books: &OpenBooks) -> Result<(), LockError> {
        if books.holders().iter().any(Holder::is_in_the_way) {
            // Some programs let go when they are asked to, as this does.
            match books.lock() {
                Err(LockError::Busy(holders)) if !holders.iter().any(Holder::is_in_the_way) => {}
                Err(error) => return Err(error),
                Ok(()) => {
                    self.let_go();
                    return Ok(());
                }
            }
        }
        self.let_go();
        lock_patiently(books)
    }
}

/// A protected file held while the books in it are opened.
struct Held {
    books: Arc<OpenBooks>,
    /// The user or the file itself said which journal is the main one.
    asked: bool,
}

/// Why `needed` bytes weren't saved where `left` still fit, for the user.
fn not_enough_room(needed: u64, left: u64) -> String {
    format!(
        "There isn't enough room left in this protected file, so nothing was saved. \
         This needs {}, and {} is left.",
        space::in_words(needed),
        space::in_words(left),
    )
}

/// The id `books` are remembered by in `store`. One that couldn't be read while
/// they were open is the one their file had last time.
fn id_of(books: &OpenBooks, store: &Path) -> Option<String> {
    let identity = books.identity();
    identity.id.clone().or_else(|| {
        identity
            .needs_password
            .then(|| remembered::id_at(store, books.file()))
            .flatten()
    })
}

/// Lock `books`, waiting for the tools this app runs and then stopping them.
fn lock_patiently(books: &OpenBooks) -> Result<(), LockError> {
    let started = Instant::now();
    // When a tool of ours was last seen, or told to stop. The disk is let go of a
    // moment later.
    let mut seen = started;
    let mut stopped = false;
    loop {
        let holders = match books.lock() {
            Err(LockError::Busy(holders)) => holders,
            done => return done,
        };
        if holders.iter().any(Holder::is_in_the_way) {
            return Err(LockError::Busy(holders));
        }
        let holders: Vec<Holder> = holders
            .into_iter()
            .filter(|holder| !holder.has_ended())
            .collect();
        // This process counts as ours, and may never let go.
        if started.elapsed() < OUR_OWN_PROGRAMS && holders.iter().any(Holder::is_ours) {
            seen = Instant::now();
        }
        let only_ours = !holders.is_empty() && holders.iter().all(Holder::is_ours);
        if only_ours && !stopped {
            if started.elapsed() >= OUR_OWN_PROGRAMS {
                holders.iter().for_each(stop_our_tool);
                stopped = true;
                seen = Instant::now();
            }
        } else if seen.elapsed() >= NOBODY_KNOWN {
            return Err(LockError::Busy(holders));
        }
        std::thread::sleep(BETWEEN_TRIES);
    }
}

/// End `holder` if it is a tool this process runs. Never this process, nor
/// anybody else's.
fn stop_our_tool(holder: &Holder) {
    #[cfg(unix)]
    if let Some(process) = holder
        .process
        // Both: a number can be given to another program.
        .filter(|process| {
            process.parent == std::process::id()
                && ledgeline_core::own_programs::is_running(process.id)
        })
        && let Some(id) = i32::try_from(process.id)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(id, rustix::process::Signal::TERM);
    }
    #[cfg(not(unix))]
    let _ = holder;
}

/// Have the cloud send `file`, by reading it on a thread that may wait.
fn fetch(file: &Path) {
    let file = file.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("fetch-books".to_string())
        .spawn(move || {
            use std::io::Read as _;
            let _ = std::fs::File::open(file).and_then(|mut file| file.read(&mut [0]));
        });
}

/// A journal that may be the main one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    path: PathBuf,
    /// How the list names it.
    label: String,
    /// The one its folder's names or includes point to.
    is_clear: bool,
}

/// The journals in `folders` that no other one includes, best guess first.
fn candidates(folders: &[PathBuf]) -> Vec<Candidate> {
    let mut all: Vec<Candidate> = folders
        .iter()
        .flat_map(|folder| {
            let standalone = standalone_journals(&LocalVault::new(folder));
            let main = main_journal(&standalone).or_else(|| {
                let mut books = standalone.iter().filter(|one| !is_kept_beside_books(one));
                books.next().filter(|_| books.next().is_none()).cloned()
            });
            standalone
                .into_iter()
                .map(|journal: VaultPath| {
                    let path = folder.join(journal.as_str());
                    Candidate {
                        label: label(&path, folders),
                        is_clear: Some(&journal) == main.as_ref(),
                        path,
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect();
    let depth = |one: &Candidate| one.path.components().count();
    all.sort_by_key(|one| (!one.is_clear, depth(one), one.label.clone()));
    all
}

fn is_in(path: &Path, folders: &[PathBuf]) -> bool {
    folders.iter().any(|folder| path.starts_with(folder))
}

/// The one of `folders` `path` is in.
fn folder_of<'a>(folders: &'a [PathBuf], path: &'a Path) -> &'a Path {
    folders
        .iter()
        .find(|folder| path.starts_with(folder))
        .map_or(path, PathBuf::as_path)
}

fn is_journal(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| is_journal_name(&name.to_string_lossy()))
        && path.is_file()
}

/// `path`, relative to a folder of books, as [`VaultPath`] writes it on every
/// system.
fn with_slashes(path: &Path) -> String {
    path.iter()
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// What `main` is called inside its protected file.
fn name_in(main: &Path, folders: &[PathBuf]) -> Option<MainJournal> {
    let folder = folders.iter().find(|folder| main.starts_with(folder))?;
    Some(MainJournal {
        folder: (folders.len() > 1)
            .then(|| folder.file_name())
            .flatten()
            .map(|name| name.to_string_lossy().into_owned()),
        path: with_slashes(
            main.strip_prefix(folder)
                .ok()
                .filter(|path| path.to_str().is_some())?,
        ),
    })
}

/// Where `main` is now, if it is still there.
fn find(main: &MainJournal, folders: &[PathBuf]) -> Option<PathBuf> {
    let relative = VaultPath::new(&main.path).ok()?;
    folders
        .iter()
        .filter(|folder| {
            main.folder.as_ref().is_none_or(|name| {
                folder
                    .file_name()
                    .is_some_and(|found| found.to_string_lossy() == *name)
            })
        })
        .map(|folder| folder.join(relative.as_str()))
        .find(|path| path.is_file())
}

/// How a journal in `folders` is named to the user: "Books/main.journal", with
/// the folder's own name first when there are several.
fn label(path: &Path, folders: &[PathBuf]) -> String {
    let folder = folder_of(folders, path);
    let base = if folders.len() > 1 {
        folder.parent().unwrap_or(folder)
    } else {
        folder
    };
    path.strip_prefix(base)
        .map_or_else(|_| path.display().to_string(), with_slashes)
}

fn largest_journal(folders: &[PathBuf]) -> u64 {
    folders
        .iter()
        .flat_map(|folder| {
            list_books_files(
                &LocalVault::new(folder),
                VaultPath::root(),
                is_journal_name,
                SCAN_DEPTH,
                SCAN_FILES,
            )
            .0
        })
        .map(|(_, size)| size)
        .max()
        .unwrap_or_default()
}

fn name_of(file: &Path) -> String {
    file.file_stem()
        .unwrap_or(file.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests;
