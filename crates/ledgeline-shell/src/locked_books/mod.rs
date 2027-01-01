//! Books kept in a file that needs a password.
//!
//! While it is unlocked such a file is an ordinary folder, so everything that
//! works on books works on it: hledger, git, an editor. This module turns the
//! file into that folder and back, and keeps the three desktop apps from
//! getting in each other's way over it.
//!
//! - [`Unlocker`] is the tool that does it. [`Hdiutil`] opens encrypted Mac
//!   disk images, some of them through `diskutil`; [`system_unlocker`] picks one
//!   for this computer. Nothing outside `hdiutil.rs`, `diskutil.rs` and `tool.rs`
//!   knows it is a disk image, so something else can supply the folder one day.
//! - [`LockedBooks`] opens a file for an app and answers with [`OpenBooks`],
//!   which holds the books open until it is dropped.
//! - [`ProtectedBooks`] is what an app's state holds: the question the unlock
//!   page asks, the books that are open, and going from one to the other. Its
//!   [`routes`] are the same in every app.
//! - `helper.rs` is the process that locks them again once the last app has
//!   gone, whether it quit, crashed or was forced to quit.
//!
//! The words the user sees are "locked" and "protected file", never "image",
//! "mount" or "volume".

mod book_dirs;
#[cfg(any(target_os = "macos", test))]
mod diskutil;
#[cfg(any(test, feature = "test-fakes"))]
mod fake;
#[cfg(any(target_os = "macos", test))]
mod hdiutil;
mod helper;
#[cfg(any(target_os = "macos", test))]
mod plist;
mod remembered;
mod routes;
mod service;
mod session;
mod space;
#[cfg(all(target_os = "macos", any(test, feature = "test-fakes")))]
mod stopped;
#[cfg(test)]
mod testdata;
#[cfg(any(test, feature = "test-fakes"))]
pub mod testing;
#[cfg(any(target_os = "macos", test))]
mod tool;
mod writes;

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use ledgeline_core::own_programs;
use zeroize::Zeroizing;

pub use book_dirs::{BookDirs, PRIVATE_DIR};
#[cfg(any(test, feature = "test-fakes"))]
pub use fake::FakeUnlocker;
#[cfg(any(target_os = "macos", test))]
pub use hdiutil::Hdiutil;
pub use helper::{HELPER_ARG, finish_when_left};
pub use routes::{password_in, routes, unless_left, unlock_body_limit, while_protected};
pub use service::{
    BooksEvent, BooksHost, Launch, NoPlace, OpenJournalError, Outcome, Page, PlaceForNew,
    ProtectedBooks, StateName, Status, StillLocked,
};
pub use session::{HoldingFile, LockedBooks, OpenBooks};
pub use writes::wait_for_writes;

/// A password for a protected file. It is wiped from memory when dropped, and
/// prints as `***`.
///
/// It can't be cloned, so there is one copy to wipe.
pub struct Password(Zeroizing<String>);

impl Password {
    #[must_use]
    pub fn new(password: String) -> Self {
        Self(Zeroizing::new(password))
    }

    /// The password itself: for an [`Unlocker`] to hand to its tool, and for
    /// the keychain. Never for an argument, an environment variable, a log or an
    /// error.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

impl fmt::Display for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// What a protected file says about itself. The same whether it is locked or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// An id the file carries, the same wherever it is moved. A copy of the
    /// file has the same one, so it says which password fits, not which file
    /// this is. `None` for a file with no password, which carries none, and for
    /// one that couldn't be read while it was open.
    pub id: Option<String>,
    /// Whether it needs a password. A file can be of the right kind and have
    /// none.
    pub needs_password: bool,
}

/// A protected file that is unlocked now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unlocked {
    /// The protected file, where it was when it was unlocked. The tool may keep
    /// saying this after the file is renamed.
    pub file: PathBuf,
    /// Names this unlocking to the tool that did it, and changes when the file
    /// is locked and unlocked again. So it can tell books this app unlocked
    /// from the same books unlocked since by somebody else.
    pub instance: String,
    /// The folders it became: usually one, but a file can hold several, or have
    /// none open just now. Where they are changes from one time to the next, so
    /// nothing may remember them.
    pub folders: Vec<PathBuf>,
    /// Whether anything can be saved in them.
    pub writable: bool,
    /// Whether the file has a password.
    pub needs_password: bool,
}

/// A program that keeps books from being locked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Holder {
    /// Its name, as the system gives it: "Microsoft Excel".
    pub program: String,
    /// The files and folders of the books it has open.
    pub paths: Vec<PathBuf>,
    /// Which process it is, where that is known.
    pub process: Option<Process>,
}

/// A running program and the one that started it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Process {
    pub id: u32,
    pub parent: u32,
}

impl Holder {
    /// Whether it is this app, or a tool it runs. Not any program it started: an
    /// editor opened from the app is the user's.
    fn is_ours(&self) -> bool {
        self.process.is_some_and(|process| {
            process.id == std::process::id() || own_programs::is_running(process.id)
        })
    }

    /// Whether it is somebody else's, and still running. A tool of ours may have
    /// finished since it was listed, and then nothing says any more that it was
    /// ours. That is asked first: it stops being ours only once it has ended.
    fn is_others(&self) -> bool {
        !self.is_ours() && !self.has_ended()
    }

    fn has_ended(&self) -> bool {
        #[cfg(unix)]
        {
            self.process
                .and_then(|process| i32::try_from(process.id).ok())
                .and_then(rustix::process::Pid::from_raw)
                .is_some_and(|id| {
                    rustix::process::test_kill_process(id) == Err(rustix::io::Errno::SRCH)
                })
        }
        #[cfg(not(unix))]
        false
    }

    /// Whether it is somebody else's program with something of the books open.
    /// One that is only named, with nothing open, may be letting go.
    fn is_in_the_way(&self) -> bool {
        !self.paths.is_empty() && self.is_others()
    }
}

/// The tool itself failed: it couldn't be run, or said something unexpected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ToolError(pub String);

/// Why books could not be unlocked. Never says the password.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UnlockError {
    #[error("these books need a password")]
    NeedsPassword,
    #[error("that password didn't work")]
    WrongPassword,
    #[error("the file isn't there")]
    Missing,
    #[error("this isn't a file that can hold protected books")]
    NotRecognized,
    /// The right sort of file, in a format this tool can't open, or can't on
    /// this version of the system.
    #[error("this kind of protected file can't be opened here")]
    Unsupported,
    /// Another program has the file open, and it isn't unlocked: a sync tool
    /// that is copying it, say. It may work in a moment.
    #[error("another program is using this file")]
    InUse,
    /// The tool refused, in words that aren't understood. Perhaps for the
    /// password.
    #[error("the books couldn't be unlocked. The password may be wrong. macOS said: {0}")]
    Unclear(String),
    #[error("the books couldn't be unlocked: {0}")]
    Failed(String),
}

impl From<ToolError> for UnlockError {
    fn from(error: ToolError) -> Self {
        Self::Failed(error.0)
    }
}

/// Why books could not be locked. They are still unlocked, and nothing in them
/// was harmed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LockError {
    /// Something has them open. The list can be empty: a program of another
    /// user's can't be named.
    #[error("the books are still open in another program")]
    Busy(Vec<Holder>),
    #[error("the books couldn't be locked: {0}")]
    Failed(String),
}

impl From<ToolError> for LockError {
    fn from(error: ToolError) -> Self {
        Self::Failed(error.0)
    }
}

/// A tool that turns a protected file into a folder and back.
///
/// Every call may take a while (it runs a program), so none belongs on a UI or
/// async thread. Callers hold a lock that keeps two of Ledgeline's apps from
/// working on one file at once; an implementation only has to allow for other
/// programs.
pub trait Unlocker: fmt::Debug + Send + Sync {
    /// What `file` says about itself while it is locked, without a password. A
    /// file of the wrong sort may pass for one with no password: only
    /// [`unlock`](Self::unlock) tells.
    ///
    /// **Not for a file that is unlocked**: the system may keep that one to
    /// itself, and then this is [`UnlockError::InUse`]. [`Unlocked`] and
    /// [`id_in`](Self::id_in) say the same about it.
    ///
    /// # Errors
    /// [`UnlockError::Missing`], [`UnlockError::Unsupported`],
    /// [`UnlockError::InUse`] or [`UnlockError::Failed`].
    fn identify(&self, file: &Path) -> Result<Identity, UnlockError>;

    /// The [`Identity::id`] of `file`, read in a way that also works while it is
    /// unlocked. `None` if it has none, or it can't be read.
    fn id_in(&self, file: &Path) -> Option<String>;

    /// Every protected file unlocked now, whoever unlocked it.
    ///
    /// # Errors
    /// The tool failed.
    fn unlocked(&self) -> Result<Vec<Unlocked>, ToolError>;

    /// Unlock `file`. It must never ask the user anything itself.
    ///
    /// A file that is unlocked already may be answered as it is, **whatever the
    /// password**. So only an [`Unlocked::instance`] that wasn't there before
    /// proves a password right.
    ///
    /// # Errors
    /// See [`UnlockError`].
    fn unlock(&self, file: &Path, password: Option<&Password>) -> Result<Unlocked, UnlockError>;

    /// Lock what `books` names, as [`unlocked`](Self::unlocked) just listed it.
    /// Never by force: that loses what other programs have yet to save.
    ///
    /// # Errors
    /// [`LockError::Busy`] with the programs the tool itself names, often none
    /// ([`holders`](Self::holders) knows more), or [`LockError::Failed`].
    fn lock(&self, books: &Unlocked) -> Result<(), LockError>;

    /// The programs that have something open in `books`. Best effort.
    fn holders(&self, books: &Unlocked) -> Vec<Holder>;

    /// How many bytes can still be saved in `folder`, one of an [`Unlocked`]'s.
    fn room(&self, folder: &Path) -> Option<u64> {
        space::room(folder)
    }

    /// The unlocked file `path` is in, if it is in one.
    ///
    /// # Errors
    /// The tool failed.
    fn holding(&self, path: &Path) -> Result<Option<Unlocked>, ToolError> {
        Ok(containing(self.unlocked()?, &canonical(path)))
    }
}

/// The one of `unlocked` that `path` is in.
fn containing(unlocked: Vec<Unlocked>, path: &Path) -> Option<Unlocked> {
    unlocked
        .into_iter()
        .find(|books| books.folders.iter().any(|folder| path.starts_with(folder)))
}

/// `path` with links followed, or as it is when it leads nowhere.
fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The variable that names a made-up world of protected books (`fake.rs`) to use
/// instead of this computer's tool.
#[cfg(any(target_os = "macos", test, feature = "test-fakes"))]
const FAKE_ENV: &str = "LEDGELINE_LOCKED_BOOKS_FAKE";

/// Why an app must not start: it is told to use `world`, a made-up one, and is a
/// build that can't, so it would use this computer's own tool instead.
#[cfg(any(target_os = "macos", test))]
fn no_stand_ins(world: Option<&std::ffi::OsStr>, has_them: bool) -> Option<String> {
    world
        .filter(|world| !world.is_empty() && !has_them)
        .map(|_| {
            format!(
                "{FAKE_ENV} is set, but this build has no made-up protected files and would \
                 use the real ones of this Mac. Build one app at a time, with \
                 `cargo build -p <app> --features test-fakes`."
            )
        })
}

/// What an app's `main` does before it reads its arguments or makes a window: answer
/// with the exit code when this process isn't to be the app. It was started as the
/// helper ([`run_helper_if_requested`]), or for a test that this build can't keep off
/// the computer's own tool.
#[must_use]
pub fn run_before_the_app() -> Option<ExitCode> {
    #[cfg(target_os = "macos")]
    if let Some(why) = no_stand_ins(
        std::env::var_os(FAKE_ENV).as_deref(),
        cfg!(any(test, feature = "test-fakes")),
    ) {
        eprintln!("{why}");
        return Some(ExitCode::FAILURE);
    }
    helper::run_helper_if_requested()
}

/// The tool for this computer. `None` where there isn't one: there the user
/// unlocks the books, and an app opens the folder like any other.
///
/// A test build never gets it: it has a made-up one, or none.
#[must_use]
pub fn system_unlocker() -> Option<Arc<dyn Unlocker>> {
    #[cfg(any(test, feature = "test-fakes"))]
    {
        FakeUnlocker::from_env().map(|fake| Arc::new(fake) as Arc<dyn Unlocker>)
    }
    #[cfg(all(target_os = "macos", not(any(test, feature = "test-fakes"))))]
    {
        Some(Arc::new(Hdiutil::system()))
    }
    #[cfg(not(any(target_os = "macos", test, feature = "test-fakes")))]
    {
        None
    }
}

/// The endings of files that can hold protected books.
pub const PROTECTED_EXTENSIONS: [&str; 4] = ["dmg", "sparseimage", "sparsebundle", "asif"];
/// The one that is a folder to everything but Finder.
const BUNDLE_EXTENSION: &str = "sparsebundle";

/// Whether `path` is there and looks, by its name, like a file that can hold
/// protected books. Cheap, so a menu can ask it of every entry.
#[must_use]
pub fn is_protected_file(path: &Path) -> bool {
    has_protected_name(path)
        && std::fs::metadata(path).is_ok_and(|meta| {
            if has_extension(path, BUNDLE_EXTENSION) {
                meta.is_dir()
            } else {
                meta.is_file()
            }
        })
}

/// [`is_protected_file`] going by the name alone.
#[must_use]
pub fn has_protected_name(path: &Path) -> bool {
    PROTECTED_EXTENSIONS
        .iter()
        .any(|extension| has_extension(path, extension))
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(extension))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_never_prints() {
        let password = Password::new("four unrelated words".into());
        let error = format!("{:?}", Some(&password));
        assert_eq!(format!("{password} {password:?}"), "*** ***");
        assert!(!error.contains("unrelated"), "{error}");
        assert_eq!(password.expose(), "four unrelated words");
    }

    #[test]
    fn a_build_without_stand_ins_refuses_to_use_a_made_up_world() {
        let world = Some(std::ffi::OsStr::new("target/no-protected-files"));
        let refusal = no_stand_ins(world, false).expect("it must not start");
        assert!(refusal.contains(FAKE_ENV), "{refusal}");
        assert!(refusal.contains("--features test-fakes"), "{refusal}");
        // What a user's app is: nothing set.
        assert_eq!(no_stand_ins(None, false), None);
        assert_eq!(no_stand_ins(Some(std::ffi::OsStr::new("")), false), None);
        assert_eq!(no_stand_ins(world, true), None);
    }

    #[test]
    fn a_test_build_never_gets_this_computers_tool() {
        assert!(system_unlocker().is_none() || std::env::var_os(FAKE_ENV).is_some());
    }

    #[test]
    fn protected_files_are_known_by_name_and_kind() {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let file = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, "").expect("a file");
            path
        };
        let folder = |name: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir(&path).expect("a folder");
            path
        };
        assert!(is_protected_file(&file("Our Books.dmg")));
        assert!(is_protected_file(&file("b.DMG")));
        assert!(is_protected_file(&file("b.sparseimage")));
        assert!(is_protected_file(&file("b.asif")));
        assert!(is_protected_file(&folder("b.sparsebundle")));
        assert!(!is_protected_file(&file("c.sparsebundle")));
        assert!(!is_protected_file(&folder("c.dmg")));
        assert!(!is_protected_file(&file("main.journal")));
        assert!(!is_protected_file(&dir.path().join("gone.dmg")));
    }
}
