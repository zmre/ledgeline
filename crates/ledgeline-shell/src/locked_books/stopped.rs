//! Where a server of the tests was when the system stopped it.
//!
//! A framework of macOS stops a process that misuses it with a trap. That is no
//! panic, so nothing is logged, and only a crash report says where. A build user
//! can't read those, so the tests keep a note of their own. It changes nothing
//! else: the process still ends the way it would have.

use std::os::fd::IntoRawFd as _;
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};

use super::fake::STOPPED;

/// The file the note goes to, open from the start: a stopped process can't do much.
static NOTE: AtomicI32 = AtomicI32::new(-1);
/// The most calls of a thread that are noted.
const CALLS: usize = 128;

/// From now on, note in `world`, a made-up one, where this process is stopped.
pub(super) fn note_stops(world: &Path) {
    let Ok(file) = std::fs::File::options()
        .create(true)
        .append(true)
        .open(world.join(STOPPED))
    else {
        return;
    };
    NOTE.store(file.into_raw_fd(), Ordering::Relaxed);
    let handler: extern "C" fn(libc::c_int) = stopped;
    for signal in [libc::SIGTRAP, libc::SIGILL, libc::SIGABRT] {
        // SAFETY: a zeroed `sigaction` is a valid one, and `stopped` is a handler
        // that takes only the signal, as the flags say. Rust gives its threads the
        // stack `SA_ONSTACK` asks for; one without it uses its own.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler as libc::sighandler_t;
            action.sa_flags = libc::SA_ONSTACK;
            libc::sigaction(signal, &raw const action, std::ptr::null_mut());
        }
    }
}

extern "C" fn stopped(signal: libc::c_int) {
    note(signal, NOTE.load(Ordering::Relaxed));
    // SAFETY: with the default back, this ends the process once the handler returns.
    // `SA_RESETHAND` would not do: macOS never resets a trap's.
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

/// Write to `to` that `signal` came, and the calls this thread is in. It allocates
/// nothing: the thread may have been stopped while it did.
#[inline(never)]
fn note(signal: libc::c_int, to: libc::c_int) {
    let write = |text: &[u8]| {
        // SAFETY: `text` is as long as it says.
        unsafe { libc::write(to, text.as_ptr().cast(), text.len()) };
    };
    write(match signal {
        libc::SIGTRAP => b"SIGTRAP",
        libc::SIGILL => b"SIGILL",
        libc::SIGABRT => b"SIGABRT",
        _ => b"a signal",
    });
    let mut name = [0_u8; 64];
    let mut calls = [std::ptr::null_mut(); CALLS];
    // SAFETY: both buffers are as long as is said, and `backtrace` answers with how
    // many calls it wrote.
    unsafe {
        if libc::pthread_main_np() == 1 {
            write(b" on the main thread\n");
        } else {
            libc::pthread_getname_np(libc::pthread_self(), name.as_mut_ptr().cast(), name.len());
            write(b" on the thread ");
            write(name.split(|byte| *byte == 0).next().unwrap_or_default());
            write(b"\n");
        }
        let count = libc::backtrace(
            calls.as_mut_ptr(),
            libc::c_int::try_from(CALLS).unwrap_or(0),
        );
        libc::backtrace_symbols_fd(calls.as_ptr(), count, to);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_names_the_signal_the_thread_and_its_calls() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let at = scratch.path().join(STOPPED);
        let file = std::fs::File::create(&at).expect("a file");
        std::thread::Builder::new()
            .name("a-worker".into())
            .spawn(move || note(libc::SIGTRAP, file.into_raw_fd()))
            .expect("started")
            .join()
            .expect("noted");
        let said = std::fs::read_to_string(at).expect("text");
        let mut lines = said.lines();
        assert_eq!(lines.next(), Some("SIGTRAP on the thread a-worker"));
        assert!(
            lines.any(|line| line.contains("thread_start")),
            "down to where the thread began:\n{said}"
        );
    }
}
