//! Private folders in the temp directory that belong to one running process.
//!
//! What goes in them is the user's own: a bank statement waiting to be
//! imported, a draft invoice's PDF. So each is made `0700` under a name nobody
//! can guess, and is meant to go when the process does. Two things see to that:
//!
//! * a process that ends in an orderly way calls [`SessionDir::remove`]. The
//!   desktop apps do it from the event loop's last event, because quitting ends
//!   in `process::exit`, which runs no destructor;
//! * a process that was killed can't, so the next start calls [`sweep`].
//!
//! # How a sweep knows a folder is abandoned
//!
//! By a lock, not by age. Every folder holds a [`LOCK_FILE`] its process keeps
//! locked for as long as it runs; the system lets go of the lock when the
//! process ends, however it ends. A sweep removes a folder only once it holds
//! that lock itself, so it can never take one from another window, a headless
//! server or a test run. The file is locked before it gets its name, so a
//! folder caught half made has no lock file rather than an unlocked one.
//!
//! A folder with no lock file was made by a version from before there was one
//! (or its file system has no locks), and may still be in use by such a version.
//! No process outlives a restart, so it is removed only if nothing was added to
//! it since the computer last started, with [`CLOCK_MARGIN`] to spare. Where the
//! start time isn't known (Windows), it is left alone.
//!
//! A sweep looks only at real folders (never links) directly inside the
//! directory it is given, owned by this user, and named exactly as
//! [`SessionDir::create`] names them.

use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::import::stage::StageId;

/// The file in each folder its process keeps locked.
const LOCK_FILE: &str = "lock";

/// How long before the last start a folder with no lock file must have been
/// left alone. A day covers a clock that was hours out until the network
/// corrected it, which would date a folder made just after a start to before it.
const CLOCK_MARGIN: Duration = Duration::from_secs(24 * 60 * 60);

/// One process's private folder. It stays until [`remove`](Self::remove).
#[derive(Debug)]
pub struct SessionDir {
    path: PathBuf,
    /// The held [`LOCK_FILE`]. `None` when it couldn't be locked: the folder is
    /// still usable, and a sweep treats it as one from an older version.
    lock: Option<File>,
}

impl SessionDir {
    /// Make a folder named `prefix` plus 32 random hex digits in `parent`.
    ///
    /// # Errors
    /// The folder couldn't be made, or the system's random source refused.
    pub fn create(parent: &Path, prefix: &str) -> io::Result<Self> {
        let id = StageId::mint().ok_or_else(|| {
            io::Error::other("the operating system's random source is unavailable")
        })?;
        let path = parent.join(format!("{prefix}{}", id.as_str()));
        create_private_dir(&path)?;
        let lock = add_lock_file(&path).ok();
        Ok(Self { path, lock })
    }

    /// The folder.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Remove the folder and everything in it. Best effort: what can't be
    /// removed now is left with an unlocked [`LOCK_FILE`], for the next sweep.
    pub fn remove(self) {
        let entries: Vec<_> = std::fs::read_dir(&self.path)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name() != LOCK_FILE)
            .collect();
        let emptied = entries.iter().fold(true, |emptied, entry| {
            let removed = if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                std::fs::remove_dir_all(entry.path())
            } else {
                std::fs::remove_file(entry.path())
            };
            emptied && removed.is_ok()
        });
        // Windows can't finish removing a file that is still open.
        drop(self.lock);
        if emptied {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    /// The folder at `path`, if the process that made it is gone.
    fn abandoned(path: PathBuf, started: Option<SystemTime>) -> Option<Self> {
        let folder = std::fs::symlink_metadata(&path).ok()?;
        if !folder.is_dir() || !is_ours(&folder) {
            return None;
        }
        let lock_file = path.join(LOCK_FILE);
        let lock = match std::fs::symlink_metadata(&lock_file) {
            Ok(found) if found.is_file() => {
                let file = File::open(&lock_file).ok()?;
                file.try_lock().ok()?;
                file
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let untouched_since = started?.checked_sub(CLOCK_MARGIN)?;
                if folder.modified().ok()? >= untouched_since {
                    return None;
                }
                // So a sweep cut short leaves a folder the next one can finish.
                add_lock_file(&path).ok()?
            }
            _ => return None,
        };
        Some(Self {
            path,
            lock: Some(lock),
        })
    }
}

/// Remove the folders `prefix` names in `parent` whose process is gone, and
/// answer how many that was. See the module docs for how it knows.
///
/// Deletes for good, so only an app that is starting calls it. A test passes a
/// folder it made itself, never the system's temp directory.
pub fn sweep(parent: &Path, prefix: &str) -> usize {
    sweep_started_at(parent, prefix, system_started())
}

/// [`sweep`] on its own thread, so a start never waits for it.
pub fn sweep_in_background(parent: &Path, prefix: &'static str) {
    let parent = parent.to_path_buf();
    // Not started: the next launch tries again.
    let _ = std::thread::Builder::new()
        .name("temp-sweep".into())
        .spawn(move || sweep(&parent, prefix));
}

/// [`sweep`] on a computer that started at `started` (`None`: not known).
fn sweep_started_at(parent: &Path, prefix: &str, started: Option<SystemTime>) -> usize {
    std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| is_session_name(&entry.file_name(), prefix))
        .filter_map(|entry| SessionDir::abandoned(entry.path(), started))
        .map(SessionDir::remove)
        .count()
}

/// Whether [`SessionDir::create`] could have given a folder this name.
fn is_session_name(name: &OsStr, prefix: &str) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(prefix))
        .is_some_and(|id| StageId::parse(id).is_some())
}

/// Put a locked [`LOCK_FILE`] in `folder`. Locked under another name first, so
/// it is never seen unlocked while its process runs.
fn add_lock_file(folder: &Path) -> io::Result<File> {
    let unnamed = folder.join(format!("{LOCK_FILE}.{}", std::process::id()));
    let file = File::options()
        .write(true)
        .create_new(true)
        .open(&unnamed)?;
    file.try_lock()?;
    std::fs::rename(&unnamed, folder.join(LOCK_FILE))?;
    Ok(file)
}

/// Whether this user owns `folder`: a temp directory can be shared (`/tmp`).
#[cfg(unix)]
fn is_ours(folder: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    folder.uid() == rustix::process::geteuid().as_raw()
}

/// The temp directory is the user's own elsewhere.
#[cfg(not(unix))]
fn is_ours(_folder: &Metadata) -> bool {
    true
}

/// When this computer started, from the clock that has counted since then,
/// sleep included. `Instant` won't do: it stops while a Mac or Linux sleeps,
/// which would put the start too late.
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
fn system_started() -> Option<SystemTime> {
    use rustix::time::{ClockId, clock_gettime};
    #[cfg(target_os = "linux")]
    const SINCE_START: ClockId = ClockId::Boottime;
    #[cfg(target_vendor = "apple")]
    const SINCE_START: ClockId = ClockId::Monotonic;
    let up = clock_gettime(SINCE_START);
    SystemTime::now().checked_sub(Duration::new(
        up.tv_sec.try_into().ok()?,
        up.tv_nsec.try_into().ok()?,
    ))
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
fn system_started() -> Option<SystemTime> {
    None
}

/// Create a directory only this user can enter.
///
/// `create` rather than `create_dir_all`: the name carries 128 bits of CSPRNG
/// output, so it cannot already exist unless somebody is trying to make it
/// exist — and failing on that is the point.
#[cfg(unix)]
pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

/// Windows has no mode bits; the per-user temp directory is the protection
/// there.
#[cfg(not(unix))]
pub(crate) fn create_private_dir(path: &Path) -> io::Result<()> {
    std::fs::create_dir(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use tempfile::TempDir;

    const PREFIX: &str = "ledgeline-stage-";
    /// Set for the child half of the two-process test: the folder to work in.
    const CHILD_ENV: &str = "LEDGELINE_TEST_SESSION_DIR_CHILD";

    /// Every sweep here is of a folder the test made: the system's temp
    /// directory may hold a real user's leftovers.
    fn temp() -> TempDir {
        tempfile::tempdir().expect("a scratch folder")
    }

    fn session(parent: &Path) -> SessionDir {
        let made = SessionDir::create(parent, PREFIX).expect("a session folder");
        std::fs::create_dir(made.path().join("stage")).expect("a stage");
        std::fs::write(made.path().join("stage/data.csv"), "a,b\n1,2\n").expect("a file");
        made
    }

    /// A folder as a version with no lock file made it.
    fn unmarked(parent: &Path) -> PathBuf {
        let made = session(parent);
        std::fs::remove_file(made.path().join(LOCK_FILE)).expect("unmark");
        made.path().to_path_buf()
    }

    /// A start late enough that everything on disk predates it.
    fn started_long_after() -> Option<SystemTime> {
        Some(SystemTime::now() + 2 * CLOCK_MARGIN)
    }

    /// Sweep until something goes. A program another test is starting holds a
    /// copy of every open lock until it has started, so a lock let go just now
    /// can look held for a moment. A sweep then leaves the folder, as it should.
    fn sweep_let_go(parent: &Path, started: Option<SystemTime>) -> usize {
        (0..500)
            .map(|_| sweep_started_at(parent, PREFIX, started))
            .inspect(|swept| {
                if *swept == 0 {
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
            .find(|swept| *swept > 0)
            .unwrap_or(0)
    }

    #[test]
    fn removing_a_folder_takes_everything_in_it() {
        let temp = temp();
        let made = session(temp.path());
        let path = made.path().to_path_buf();
        assert!(path.join(LOCK_FILE).is_file());
        made.remove();
        assert!(!path.exists());
    }

    #[test]
    fn a_held_folder_is_kept_and_a_let_go_one_is_swept() {
        let temp = temp();
        let held = session(temp.path());
        let gone = session(temp.path());
        let gone_path = gone.path().to_path_buf();
        drop(gone);
        // The start time makes no difference to a folder with a lock file.
        assert_eq!(sweep_let_go(temp.path(), started_long_after()), 1);
        assert!(!gone_path.exists());
        assert!(held.path().join("stage/data.csv").is_file());
    }

    /// The child half of the next test: hold a folder until killed.
    #[test]
    fn child_holds_a_folder() {
        let Some(parent) = std::env::var_os(CHILD_ENV).map(PathBuf::from) else {
            return;
        };
        let _held = session(&parent);
        std::fs::write(parent.join("ready"), "").expect("say so");
        std::thread::sleep(Duration::from_secs(120));
    }

    #[test]
    fn another_process_keeps_its_folder_until_it_dies() {
        let temp = temp();
        let mut child = Command::new(std::env::current_exe().expect("this test binary"))
            .args(["--exact", "session_dir::tests::child_holds_a_folder"])
            .env(CHILD_ENV, temp.path())
            .stdout(Stdio::null())
            .spawn()
            .expect("the child starts");
        let ready = temp.path().join("ready");
        for _ in 0..1200 {
            if ready.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let was_ready = ready.exists();
        let while_alive = sweep_started_at(temp.path(), PREFIX, started_long_after());
        // Killed, as a crash or a force quit would: nothing of its own runs.
        child.kill().expect("kill it");
        child.wait().expect("it ends");
        let once_dead = sweep_started_at(temp.path(), PREFIX, None);
        assert!(was_ready, "the child made its folder");
        assert_eq!((while_alive, once_dead), (0, 1));
    }

    #[test]
    fn a_folder_with_no_lock_file_goes_only_if_it_predates_the_last_start() {
        let temp = temp();
        let old = unmarked(temp.path());
        let now = SystemTime::now();
        for keeps in [None, Some(now), Some(now + CLOCK_MARGIN / 2)] {
            assert_eq!(sweep_started_at(temp.path(), PREFIX, keeps), 0, "{keeps:?}");
            assert!(old.join("stage/data.csv").is_file());
        }
        assert_eq!(
            sweep_started_at(temp.path(), PREFIX, started_long_after()),
            1
        );
        assert!(!old.exists());
    }

    #[test]
    fn other_names_and_plain_files_are_left_alone() {
        let temp = temp();
        let id = "0123456789abcdef0123456789abcdef";
        let folders = [
            PREFIX.to_string(),
            format!("{PREFIX}test-{id}"),
            format!("{PREFIX}{}", &id[1..]),
            format!("{PREFIX}{id}0"),
            format!("{PREFIX}{}", id.to_uppercase()),
            format!("x{PREFIX}{id}"),
            format!("ledgeline-other-{id}"),
        ];
        for name in &folders {
            std::fs::create_dir(temp.path().join(name)).expect(name);
        }
        let file = temp.path().join(format!("{PREFIX}{}", "f".repeat(32)));
        std::fs::write(&file, "not a folder").expect("a file");
        assert_eq!(
            sweep_started_at(temp.path(), PREFIX, started_long_after()),
            0
        );
        for name in &folders {
            assert!(temp.path().join(name).is_dir(), "{name}");
        }
        assert!(file.is_file());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_never_followed() {
        use std::os::unix::fs::symlink;
        let (temp, outside) = (temp(), temp());
        std::fs::write(outside.path().join("keep.csv"), "mine").expect("a file");
        // One with our exact name, pointing at someone's folder.
        let link = temp.path().join(format!("{PREFIX}{}", "a".repeat(32)));
        symlink(outside.path(), &link).expect("link");
        // And links inside a folder that is swept.
        let swept = session(temp.path());
        symlink(outside.path(), swept.path().join("folder-link")).expect("link");
        symlink(
            outside.path().join("keep.csv"),
            swept.path().join("file-link"),
        )
        .expect("link");
        drop(swept);
        assert_eq!(
            sweep_started_at(temp.path(), PREFIX, started_long_after()),
            1
        );
        assert!(std::fs::symlink_metadata(&link).is_ok(), "the link stays");
        assert_eq!(
            std::fs::read_to_string(outside.path().join("keep.csv")).expect("still there"),
            "mine"
        );
    }

    /// A folder that can't be emptied keeps its lock file, so a later sweep
    /// still knows its process is gone.
    #[cfg(unix)]
    #[test]
    fn a_half_removed_folder_is_finished_by_the_next_sweep() {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            return; // Root can remove anything.
        }
        let temp = temp();
        let made = session(temp.path());
        let path = made.path().to_path_buf();
        let stage = path.join("stage");
        let set_mode = |mode| {
            std::fs::set_permissions(&stage, std::fs::Permissions::from_mode(mode)).expect("mode");
        };
        set_mode(0o500);
        made.remove();
        assert!(path.join(LOCK_FILE).is_file());
        set_mode(0o700);
        assert_eq!(sweep_let_go(temp.path(), None), 1);
        assert!(!path.exists());
    }

    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    #[test]
    fn the_last_start_is_in_the_past_and_does_not_move() {
        let first = system_started().expect("known here");
        assert!(first < SystemTime::now());
        let second = system_started().expect("known here");
        let apart = second
            .duration_since(first)
            .unwrap_or_else(|error| error.duration());
        assert!(apart < Duration::from_secs(5), "{apart:?}");
    }
}
