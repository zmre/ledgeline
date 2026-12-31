//! The process that locks books after the app has gone.
//!
//! An app can't do it itself. Quitting ends in `process::exit` a moment after
//! the window closes, while locking can take seconds; and after a crash or a
//! force quit nothing of the app runs at all. So opening protected books starts
//! this program a second time, with [`HELPER_ARG`] and the path of the app's
//! lease. It waits for the lease to come free, which the system sees to however
//! the app ends, and then locks the books if nobody else has them open.
//!
//! There is one for each app with the books open. The last app's does the work,
//! and the others find a live lease and stop.
//!
//! It is started in a process group of its own, so a Ctrl-C in the terminal
//! ends the app and not the helper, and in `/`, so it isn't in the books.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use super::session::{Leaving, lock_if_last};
use super::{Unlocker, system_unlocker};
use crate::child::spawn_reaped;

/// The hidden argument that makes an app's program the helper. The next one is
/// the lease.
pub const HELPER_ARG: &str = "--lock-books-when-left";

/// How long it goes on trying while another program has the books open. An
/// `hledger` the app was running ends well within it.
const PATIENCE: Duration = Duration::from_secs(30);
/// How long between tries.
const BETWEEN_TRIES: Duration = Duration::from_millis(250);

/// If this process was started as the helper, be it and answer with the exit
/// code; otherwise `None`, having touched nothing.
///
/// Each app's `main` calls this before it reads its arguments or makes a
/// window.
#[must_use]
pub fn run_helper_if_requested() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(HELPER_ARG)) {
        return None;
    }
    let (Some(lease), Some(unlocker)) = (args.next(), system_unlocker()) else {
        return Some(ExitCode::FAILURE);
    };
    let locked = finish_when_left(Path::new(&lease), unlocker.as_ref(), PATIENCE);
    Some(if locked {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Wait until the app that holds `lease` lets go of it, then lock its books if
/// it was the last, trying for as long as `patience`. Answers `false` if they
/// had to be left unlocked: the next start of an app locks them.
pub fn finish_when_left(lease: &Path, unlocker: &dyn Unlocker, patience: Duration) -> bool {
    let Some(folder) = lease.parent() else {
        return false;
    };
    wait_until_free(lease);
    let give_up = Instant::now() + patience;
    loop {
        let last_try = Instant::now() >= give_up;
        match lock_if_last(folder, unlocker, last_try) {
            Leaving::Done | Leaving::InUse => return true,
            Leaving::NotYet if last_try => return false,
            Leaving::NotYet => std::thread::sleep(BETWEEN_TRIES),
        }
    }
}

/// Wait for the lock on `lease`, and let go of it at once: while this process
/// holds it, the app that is gone looks alive to the others. No file means the
/// app has already finished in an orderly way.
fn wait_until_free(lease: &Path) {
    if let Ok(lease) = File::open(lease) {
        let _ = lease.lock();
    }
}

/// Start `command` as the helper.
pub(super) fn start(mut command: Command) -> io::Result<()> {
    command
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }
    spawn_reaped(&mut command).map(|_| ())
}
