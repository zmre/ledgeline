//! Books in a file with a password: the server's log never holds it.

use std::process::Command;

use ledgeline_shell::locked_books::testing::{
    FakeWorld, assert_no_password, log_of_an_unlock, unlock_with_nobody_reading,
};

/// Not in a request line, a body, an error or a trace, however talkative the
/// log.
#[test]
fn no_log_holds_the_password() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut server = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"));
    server.args(["--server", "--port", "0"]);
    let log = log_of_an_unlock(
        server,
        "LEDGELINE_REPORTER_TOKEN",
        &FakeWorld::new(scratch.path()),
    );
    assert!(log.contains(" TRACE "), "it says a lot:\n{log}");
    assert_no_password(&log);
}

/// The terminal it was started from is closed, say: the app goes on, and says
/// what it has to into nothing.
#[test]
fn books_open_when_nobody_reads_the_log() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut server = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"));
    server.args(["--server", "--port", "0"]);
    unlock_with_nobody_reading(
        server,
        "LEDGELINE_REPORTER_TOKEN",
        &FakeWorld::new(scratch.path()),
    );
}
