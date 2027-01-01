//! Which apps have a protected file open, and who has to lock it.
//!
//! Each protected file in use has a folder under
//! `<data dir>/locked-books/`, shared by all the apps. A test build keeps it in its
//! made-up world instead:
//!
//! | File | What it says |
//! | --- | --- |
//! | `gate.lock` | locked by whoever is unlocking or locking the file, or looking at the other two |
//! | `<random>.<app>.lease` | that app has the books open. The app keeps it locked, and the system lets go of that lock when the app ends, however it ends |
//! | `unlocked-by-us.json` | one of our apps unlocked the file, so we lock it. Missing when somebody else did, in Finder say: then it is left as it was found |
//!
//! The folder is named after the file's place on its disk (device and inode),
//! not its path, so renaming the file while it is open changes nothing, and a
//! copy of it is a different file. An app's name is in the name of its lease
//! because nobody else can read a locked file on Windows.
//!
//! # Leaving
//!
//! Dropping [`OpenBooks`] lets go of the lease. So does the process ending, and
//! either way the [helper](super::helper) then locks the books if nobody else
//! has them open. Only [`OpenBooks::lock`], for a user who asked, does it in this
//! process, because its answer is something to show.

use std::cell::OnceCell;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ledgeline_core::pinned::FileIdentity;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{
    HELPER_ARG, Holder, Identity, LockError, Password, ToolError, UnlockError, Unlocked, Unlocker,
    canonical, helper, system_unlocker,
};
use crate::{AppDirs, AppIdentity};

pub(super) const STATE_DIR: &str = "locked-books";
const GATE_FILE: &str = "gate.lock";
const LEASE_EXTENSION: &str = "lease";
pub(super) const MARKER_FILE: &str = "unlocked-by-us.json";
/// How long to wait, in all, for a gate whose folder keeps being tidied away. Not a
/// number of tries: on a busy computer those are soon used up, while whoever tidies
/// hasn't had its turn.
const GATE_PATIENCE: Duration = Duration::from_secs(3);
/// How long between the first two tries. It doubles each time, up to the longest.
const GATE_PAUSE: Duration = Duration::from_micros(50);
const LONGEST_GATE_PAUSE: Duration = Duration::from_millis(10);
/// How long a file somebody is ejecting may take to go.
const LEAVING: Duration = Duration::from_secs(3);
const BETWEEN_LOOKS: Duration = Duration::from_millis(50);
/// How long to try again to open a file another program is using.
const IN_USE: Duration = Duration::from_secs(2);
const BETWEEN_TRIES: Duration = Duration::from_millis(100);
/// What to call an app whose name can't be read.
const SOME_APP: &str = "another Ledgeline app";

/// Makes the command that runs this program as the helper for a lease.
type HelperCommand = dyn Fn(&Path) -> io::Result<Command> + Send + Sync;

/// The unlocked file a path is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldingFile {
    /// Where it was when it was unlocked.
    pub path: PathBuf,
    /// Whether it has a password, and so protects what is in it.
    pub needs_password: bool,
}

/// Opens protected books for one app.
#[derive(Clone)]
pub struct LockedBooks {
    /// `locked-books`, in the data folder or a made-up world.
    state: PathBuf,
    unlocker: Arc<dyn Unlocker>,
    /// The app's name, for another app's "still open in".
    app: &'static str,
    helper: Arc<HelperCommand>,
}

impl LockedBooks {
    /// For `app` on this computer. `None` where no protected file can be opened,
    /// or there is nowhere to keep track of them.
    #[must_use]
    pub fn for_app(app: &AppIdentity, dirs: &AppDirs) -> Option<Self> {
        // Never the data folder for made-up books: the user's own aren't among those, so
        // they would count as locked already, and be forgotten.
        #[cfg(any(test, feature = "test-fakes"))]
        let keep_in = {
            let _ = dirs;
            super::FakeUnlocker::world_from_env()
        };
        #[cfg(not(any(test, feature = "test-fakes")))]
        let keep_in = dirs.data_dir.clone();
        let state = keep_in?.join(STATE_DIR);
        Some(Self::new(state, system_unlocker()?, app.name, |lease| {
            let mut command = Command::new(std::env::current_exe()?);
            command.arg(HELPER_ARG).arg(lease);
            Ok(command)
        }))
    }

    /// Over any `unlocker`, keeping track in `state`. `helper` is the command
    /// that calls [`finish_when_left`](super::finish_when_left) with the lease
    /// it is given and the same `unlocker`.
    pub fn new(
        state: PathBuf,
        unlocker: Arc<dyn Unlocker>,
        app: &'static str,
        helper: impl Fn(&Path) -> io::Result<Command> + Send + Sync + 'static,
    ) -> Self {
        Self {
            // The helper works somewhere else.
            state: std::path::absolute(&state).unwrap_or(state),
            unlocker,
            app,
            helper: Arc::new(helper),
        }
    }

    /// Whether `file` is unlocked now, by an app of ours or anybody else.
    #[must_use]
    pub fn is_unlocked(&self, file: &Path) -> bool {
        let file = canonical(file);
        self.unlocker.unlocked().is_ok_and(|unlocked| {
            unlocked
                .iter()
                .any(|books| is_file(books, &file) && !books.folders.is_empty())
        })
    }

    /// Whether somebody else has `file` unlocked: another of our apps, or anybody
    /// with Finder. `ours` is what this app holds itself. A file we unlocked and
    /// nobody uses any more is about to be locked, so that isn't it either.
    pub(super) fn is_open_elsewhere(&self, file: &Path, ours: &[Arc<OpenBooks>]) -> bool {
        // Nobody waits at the gate for a file that is locked.
        if !self.is_unlocked(file) {
            return false;
        }
        let file = canonical(file);
        let folder = self.state.join(folder_name(&file));
        let Ok(_gate) = Gate::enter(&folder) else {
            return false;
        };
        let unlocked = self.unlocker.unlocked().unwrap_or_default();
        let Some(books) = unlocked
            .iter()
            .find(|books| is_file(books, &file) && !books.folders.is_empty())
        else {
            return false;
        };
        let ours: Vec<&Path> = ours
            .iter()
            .map(|books| books.lease.path.as_path())
            .collect();
        !live_leases(&folder, &ours).is_empty()
            || !Marker::read(&folder).is_some_and(|marker| marker.covers(books))
    }

    /// The protected file `path` is in, if it is in one that is unlocked now.
    /// Any open may be handed such a path, by Finder or another of our apps;
    /// [`open`](Self::open) with the answer and no password then counts this app
    /// among those using the books. That can fail while the books are open: their
    /// file may be gone since.
    ///
    /// # Errors
    /// The tool failed.
    pub fn file_holding(&self, path: &Path) -> Result<Option<HoldingFile>, ToolError> {
        Ok(self.unlocker.holding(path)?.map(|books| HoldingFile {
            path: books.file,
            needs_password: books.needs_password,
        }))
    }

    /// Unlock `file`, or join whoever has it unlocked already. That takes no
    /// password, and one given goes untested
    /// ([`OpenBooks::password_proven`]).
    ///
    /// # Errors
    /// See [`UnlockError`]. Nothing is left behind.
    pub fn open(&self, file: &Path, password: Option<&Password>) -> Result<OpenBooks, UnlockError> {
        let file = std::fs::canonicalize(file).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => UnlockError::Missing,
            _ => UnlockError::Failed(error.to_string()),
        })?;
        let folder = self.state.join(folder_name(&file));
        // Declared first, so it is let go of last: nobody sees the lease of an
        // open that then fails.
        let _gate = Gate::enter(&folder).map_err(untracked)?;
        let lease = Lease::take(&folder, self.app).map_err(untracked)?;
        let helper = OnceCell::new();
        // A file that is in use may be one somebody is unlocking or ejecting at
        // this moment: Finder doesn't wait at the gate. So each try looks again
        // whether it is unlocked.
        let give_up = Instant::now() + IN_USE;
        let (books, identity, password_proven) = loop {
            let start_helper = || {
                helper.get_or_init(|| self.start_helper(&lease));
            };
            match self.join_or_unlock(&file, &folder, password, start_helper) {
                Err(UnlockError::InUse) if Instant::now() < give_up => {
                    std::thread::sleep(BETWEEN_TRIES);
                }
                answer => break answer?,
            }
        };
        Ok(OpenBooks {
            file,
            books,
            identity,
            password_proven,
            lease,
            unlocker: Arc::clone(&self.unlocker),
        })
    }

    /// One try of [`Self::open`], inside the gate of `folder`. Answers too with
    /// whether the password was proven right.
    fn join_or_unlock(
        &self,
        file: &Path,
        folder: &Path,
        password: Option<&Password>,
        start_helper: impl FnOnce(),
    ) -> Result<(Unlocked, Identity, bool), UnlockError> {
        let marker = Marker::read(folder);
        let is_it = |books: &&Unlocked| {
            is_file(books, file) || marker.as_ref().is_some_and(|m| m.names(books))
        };
        let before = self.settled(is_it)?;
        let already = before.iter().find(is_it);
        let ours = match (&marker, already) {
            (Some(marker), Some(books)) => marker.covers(books),
            _ => false,
        };
        if marker.is_some() && !ours {
            // It speaks of an unlocking that is over.
            Marker::remove(folder);
        }

        // While it is unlocked the system may not let anything ask about it.
        let identity = match already {
            Some(books) => Identity {
                id: self.unlocker.id_in(file),
                needs_password: books.needs_password,
            },
            None => self.unlocker.identify(file)?,
        };
        let joining = already.filter(|books| !books.folders.is_empty());
        if joining.is_none() {
            if identity.needs_password && password.is_none() {
                return Err(UnlockError::NeedsPassword);
            }
            if already.is_none() {
                // Before, not after: if this process dies in between, what finds
                // the books unlocked has to know it was us.
                Marker::begun(file).write(folder).map_err(untracked)?;
            }
        }
        start_helper();
        let is_new = |books: &Unlocked| before.iter().all(|old| old.instance != books.instance);
        let books = match joining {
            Some(books) => books.clone(),
            None => self
                .unlocker
                .unlock(file, password)
                .and_then(|books| {
                    if books.folders.is_empty() {
                        if is_new(&books) {
                            self.unlocker
                                .lock(&books)
                                .map_err(|error| UnlockError::Failed(error.to_string()))?;
                        }
                        return Err(UnlockError::NotRecognized);
                    }
                    Ok(books)
                })
                .inspect_err(|error| {
                    // Any other failure says why the file is still locked. This
                    // one may have come too late, so the helper has a look.
                    if already.is_none() && !matches!(error, UnlockError::Failed(_)) {
                        Marker::remove(folder);
                    }
                })?,
        };
        if ours || is_new(&books) {
            Marker::done(file, &books)
                .write(folder)
                .map_err(untracked)?;
        } else {
            Marker::remove(folder);
        }
        let password_proven = joining.is_none() && identity.needs_password && is_new(&books);
        Ok((books, identity, password_proven))
    }

    /// Everything unlocked now, once the one `is_it` picks isn't on its way out.
    ///
    /// The gate keeps our own apps from locking a file while another opens it,
    /// but not Finder, nor the tool of an app that was killed while locking. In
    /// the middle of an eject the file is still listed, with its folders already
    /// gone, and unlocking it then fails or answers with folders that are about
    /// to go. A file nobody is ejecting can look the same, so this gives up.
    fn settled(&self, is_it: impl Fn(&&Unlocked) -> bool) -> Result<Vec<Unlocked>, ToolError> {
        let give_up = Instant::now() + LEAVING;
        loop {
            let unlocked = self.unlocker.unlocked()?;
            let leaving = unlocked
                .iter()
                .find(&is_it)
                .is_some_and(|books| books.folders.is_empty());
            if !leaving || Instant::now() >= give_up {
                return Ok(unlocked);
            }
            std::thread::sleep(BETWEEN_LOOKS);
        }
    }

    /// Lock books that an app and its helper both left unlocked: the helper was
    /// killed too, or gave up on a program that had them open. For a start,
    /// after the app holds the books it is opening itself.
    pub fn lock_abandoned(&self) {
        std::fs::read_dir(&self.state)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .for_each(|entry| {
                lock_if_last(&entry.path(), self.unlocker.as_ref(), true);
            });
    }

    /// The books are still usable without it, and [`Self::lock_abandoned`]
    /// locks them in the end.
    fn start_helper(&self, lease: &Lease) {
        if let Err(error) = (self.helper)(&lease.path).and_then(helper::start) {
            eprintln!(
                "{}: these books may stay unlocked after a quit: {error}",
                self.app
            );
        }
    }
}

/// Protected books an app has open. Dropping it says the app has finished with
/// them: see the module docs.
#[derive(Debug)]
pub struct OpenBooks {
    file: PathBuf,
    /// As they were when they were opened.
    books: Unlocked,
    identity: Identity,
    password_proven: bool,
    lease: Lease,
    unlocker: Arc<dyn Unlocker>,
}

impl OpenBooks {
    /// The protected file: what recents and settings remember.
    #[must_use]
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The folders it became. At least one, and good only until it is locked.
    #[must_use]
    pub fn folders(&self) -> &[PathBuf] {
        &self.books.folders
    }

    /// Whether anything can be saved.
    #[must_use]
    pub fn writable(&self) -> bool {
        self.books.writable
    }

    /// Whether the file has a password, and its id. Its id may be missing when
    /// somebody else had unlocked it.
    #[must_use]
    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Whether the password given is known to be the right one. Not when the
    /// books were unlocked already: then any password would have done, and
    /// this one must not be remembered.
    #[must_use]
    pub fn password_proven(&self) -> bool {
        self.password_proven
    }

    /// How many bytes still fit in `folder`, one of [`Self::folders`].
    #[must_use]
    pub fn room(&self, folder: &Path) -> Option<u64> {
        self.unlocker.room(folder)
    }

    /// The programs that have something open in the books, this one too. Best
    /// effort.
    pub(super) fn holders(&self) -> Vec<Holder> {
        self.unlocker.holders(&self.books)
    }

    /// The other Ledgeline apps that have the books open, by name.
    #[must_use]
    pub fn other_apps(&self) -> Vec<String> {
        let folder = self.lease.folder();
        Gate::enter(folder).map_or_else(
            |_| Vec::new(),
            |_gate| live_leases(folder, &[&self.lease.path]),
        )
    }

    /// Lock the books now, whoever unlocked them. The app first stops what it
    /// has running on them.
    ///
    /// # Errors
    /// [`LockError::Busy`] says which programs have them open, which another of
    /// our apps counts as. The books then stay open here too.
    pub fn lock(&self) -> Result<(), LockError> {
        let folder = self.lease.folder();
        let _gate = Gate::enter(folder).map_err(|error| LockError::Failed(error.to_string()))?;
        let others = live_leases(folder, &[&self.lease.path]);
        if !others.is_empty() {
            return Err(LockError::Busy(
                others
                    .into_iter()
                    .map(|program| Holder {
                        program,
                        ..Holder::default()
                    })
                    .collect(),
            ));
        }
        let marker = Marker::read(folder);
        let unlocked = self.unlocker.unlocked()?;
        // The file may have another name or place by now. What it was unlocked as
        // hasn't changed, unless it was ejected and unlocked again since.
        let books = unlocked
            .iter()
            .find(|books| books.instance == self.books.instance)
            .or_else(|| {
                unlocked.iter().find(|books| {
                    is_file(books, &self.file) || marker.as_ref().is_some_and(|m| m.names(books))
                })
            });
        match books {
            Some(books) => self.unlocker.lock(books).map_err(|error| match error {
                LockError::Busy(named) => {
                    let holders = self.unlocker.holders(books);
                    LockError::Busy(if holders.is_empty() { named } else { holders })
                }
                failed => failed,
            })?,
            // Never say they are locked while they can be read.
            None if self.folders().iter().any(|folder| folder.exists()) => {
                return Err(LockError::Failed(
                    "the file may have been renamed or moved. Eject its disk in Finder instead."
                        .into(),
                ));
            }
            None => {}
        }
        Marker::remove(folder);
        Ok(())
    }
}

fn untracked(error: io::Error) -> UnlockError {
    UnlockError::Failed(format!(
        "can't keep track of which app has them open: {error}"
    ))
}

/// What came of trying to lock books an app has left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leaving {
    /// They are locked, or it isn't for us to do.
    Done,
    /// Another app has them open. Its own helper sees to them.
    InUse,
    /// Something is in the way that may go.
    NotYet,
}

/// Lock the books `folder` keeps track of, if we unlocked them and no app has
/// them open. `last_try` says nothing will ask again soon.
pub(super) fn lock_if_last(folder: &Path, unlocker: &dyn Unlocker, last_try: bool) -> Leaving {
    if !folder.is_dir() {
        return Leaving::Done;
    }
    let Ok(_gate) = Gate::enter(folder) else {
        return Leaving::NotYet;
    };
    if !live_leases(folder, &[]).is_empty() {
        return Leaving::InUse;
    }
    let Some(marker) = Marker::read(folder) else {
        return Leaving::Done;
    };
    let Ok(unlocked) = unlocker.unlocked() else {
        return Leaving::NotYet;
    };
    let books = unlocked
        .iter()
        .find(|books| marker.names(books) || is_file(books, &marker.file));
    match books {
        // Locked since, and unlocked again by somebody else.
        Some(books) if !marker.covers(books) => {}
        Some(books) => {
            if unlocker.lock(books).is_err() {
                return Leaving::NotYet;
            }
        }
        // An app that died while unlocking leaves the tool to finish by itself.
        None if marker.instance.is_none() && !last_try => return Leaving::NotYet,
        // Should macOS still open it after this, it counts as opened in Finder and
        // stays open after a quit. That takes longer than the limit on attaching
        // and the helper's patience together. Keeping the marker would be worse:
        // it fits any unlocking of the file, so books the user opened in Finder
        // days later would be ejected.
        None => {}
    }
    Marker::remove(folder);
    Leaving::Done
}

/// `unlocked-by-us.json`.
#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    /// The protected file, where it was then.
    file: PathBuf,
    /// The [`Unlocked::instance`] we made. `None` from when we start until it is
    /// known.
    instance: Option<String>,
}

impl Marker {
    fn begun(file: &Path) -> Self {
        Self {
            file: file.to_path_buf(),
            instance: None,
        }
    }

    fn done(file: &Path, books: &Unlocked) -> Self {
        Self {
            file: file.to_path_buf(),
            instance: Some(books.instance.clone()),
        }
    }

    /// Whether `books` are the very ones we unlocked.
    fn names(&self, books: &Unlocked) -> bool {
        self.instance.as_ref() == Some(&books.instance)
    }

    /// Whether `books`, which are of this file, are ours to lock.
    fn covers(&self, books: &Unlocked) -> bool {
        self.instance.is_none() || self.names(books)
    }

    fn read(folder: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(folder.join(MARKER_FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn write(&self, folder: &Path) -> io::Result<()> {
        ledgeline_core::edit::atomic_write(
            &folder.join(MARKER_FILE),
            serde_json::to_string(self)?.as_bytes(),
        )
    }

    fn remove(folder: &Path) {
        let _ = std::fs::remove_file(folder.join(MARKER_FILE));
    }
}

/// The right to unlock and lock one file, and to look at who is using it.
/// Letting go of it tidies the folder away if it says nothing any more.
struct Gate {
    folder: PathBuf,
    _lock: File,
}

impl Gate {
    /// Wait for the gate of `folder`, making the folder if need be.
    fn enter(folder: &Path) -> io::Result<Self> {
        keep_trying(|| Self::try_to_enter(folder))
    }

    /// `None` if the one before us tidied the folder away at that moment.
    fn try_to_enter(folder: &Path) -> io::Result<Option<Self>> {
        let path = folder.join(GATE_FILE);
        let made = make_private_dirs(folder).and_then(|()| {
            File::options()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)
        });
        let lock = match made {
            Ok(lock) => lock,
            Err(error) if is_being_removed(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        lock.lock()?;
        // It may also have gone while we waited, and then a lock on it keeps nobody
        // out.
        let same = std::fs::metadata(&path).is_ok_and(|now| {
            lock.metadata()
                .is_ok_and(|held| FileIdentity::of(&now) == FileIdentity::of(&held))
        });
        Ok(same.then(|| Self {
            folder: folder.to_path_buf(),
            _lock: lock,
        }))
    }
}

/// `attempt` until it answers, with a pause after each that doesn't.
fn keep_trying<T>(mut attempt: impl FnMut() -> io::Result<Option<T>>) -> io::Result<T> {
    // Only the pauses count: an attempt may rightly wait long for another app.
    let (mut paused, mut pause) = (Duration::ZERO, GATE_PAUSE);
    while paused < GATE_PATIENCE {
        if let Some(answer) = attempt()? {
            return Ok(answer);
        }
        std::thread::sleep(pause);
        paused += pause;
        pause = (pause * 2).min(LONGEST_GATE_PAUSE);
    }
    Err(io::Error::other("the folder keeps being removed"))
}

/// Whether a file couldn't be made because its folder was being removed at that
/// moment. macOS then says "Invalid argument".
fn is_being_removed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::InvalidInput | io::ErrorKind::AlreadyExists
    )
}

impl Drop for Gate {
    fn drop(&mut self) {
        // Windows won't remove a file that is open, and has no inode to tell a
        // new one by.
        if !cfg!(unix) {
            return;
        }
        let empty = std::fs::read_dir(&self.folder)
            .is_ok_and(|entries| entries.flatten().all(|e| e.file_name() == GATE_FILE));
        if empty {
            let _ = std::fs::remove_file(self.folder.join(GATE_FILE));
            // Fails, as it should, if somebody has just made a new gate.
            let _ = std::fs::remove_dir(&self.folder);
        }
    }
}

/// This app has the books open. Taken and looked for only inside the gate.
#[derive(Debug)]
struct Lease {
    path: PathBuf,
    _lock: File,
}

impl Lease {
    fn take(folder: &Path, app: &str) -> io::Result<Self> {
        let mut name = [0_u8; 8];
        getrandom::fill(&mut name)?;
        let path = folder.join(format!(
            "{:016x}.{app}.{LEASE_EXTENSION}",
            u64::from_ne_bytes(name)
        ));
        let lock = File::options().create_new(true).write(true).open(&path)?;
        lock.try_lock()?;
        Ok(Self { path, _lock: lock })
    }

    fn folder(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }

    /// The name of the app whose lease `path` is.
    fn app(path: &Path) -> String {
        path.file_stem()
            .and_then(|name| name.to_str()?.split_once('.'))
            .map_or(SOME_APP, |(_, app)| app)
            .to_string()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The names of the apps with a live lease in `folder`, but for `except`. The
/// leases of apps that are gone are removed.
fn live_leases(folder: &Path, except: &[&Path]) -> Vec<String> {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|found| found == LEASE_EXTENSION)
                && !except.contains(&path.as_path())
        })
        .filter_map(|path| {
            match File::open(&path).map(|lease| lease.try_lock()) {
                Ok(Ok(())) => {
                    let _ = std::fs::remove_file(&path);
                    None
                }
                // Let go of since the folder was listed.
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                _ => Some(Lease::app(&path)),
            }
        })
        .collect()
}

/// Whether `books` are what `file` holds, however either path is spelled.
fn is_file(books: &Unlocked, file: &Path) -> bool {
    books.file == file
        || match (identity(&books.file), identity(file)) {
            (Some(one), Some(other)) => one == other,
            _ => canonical(&books.file) == file,
        }
}

fn identity(path: &Path) -> Option<FileIdentity> {
    std::fs::metadata(path)
        .ok()
        .and_then(|meta| FileIdentity::of(&meta))
}

/// The name of the folder that keeps track of `file`: the same for every
/// spelling of its path, and after a rename.
fn folder_name(file: &Path) -> String {
    let what = identity(file).map_or_else(
        || file.to_string_lossy().into_owned(),
        |identity| {
            let (device, inode) = identity.to_raw();
            format!("{device}:{inode}")
        },
    );
    Sha256::digest(what.as_bytes())
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Make `path` and what is missing above it, for this user only.
fn make_private_dirs(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(path)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// One app opens a file while the helper of another tidies away what was kept
    /// about it, over and over.
    #[test]
    fn a_gate_whose_folder_is_being_removed_is_made_again() {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let folder = dir.path().join("state/one");
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..500 {
                        Gate::enter(&folder).expect("entered");
                    }
                });
            }
        });
        assert!(!folder.exists(), "the last one tidied it away");
    }

    /// On a busy computer, every try can come too late for quite a while.
    #[test]
    fn a_gate_is_waited_for_by_time_and_not_by_tries() {
        let free = Instant::now() + Duration::from_millis(200);
        let tried = keep_trying(|| Ok((Instant::now() >= free).then_some("entered")));
        assert_eq!(tried.expect("there is time"), "entered");
    }

    /// As on Windows, where nobody can read a file somebody else has locked.
    #[test]
    fn an_app_is_named_without_reading_its_lease() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().expect("a scratch folder");
        let lease = Lease::take(dir.path(), "Ledgeline Reporter").expect("taken");
        std::fs::set_permissions(&lease.path, std::fs::Permissions::from_mode(0o0))
            .expect("nobody may read it");
        assert_eq!(live_leases(dir.path(), &[]), ["Ledgeline Reporter"]);
        assert!(live_leases(dir.path(), &[&lease.path]).is_empty());
        drop(lease);
        assert!(live_leases(dir.path(), &[]).is_empty());
    }
}
