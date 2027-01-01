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

/// It has no window, and needs the window system only to export a PDF.
#[cfg(all(target_os = "macos", feature = "gui"))]
#[test]
fn a_server_that_exports_nothing_is_no_app() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut server = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"));
    server.args(["--server", "--port", "0"]);
    ledgeline_shell::locked_books::testing::assert_not_an_app(
        server,
        "LEDGELINE_REPORTER_TOKEN",
        &FakeWorld::new(scratch.path()),
    );
}

/// A test's server must not forget which of the user's own books are to be locked.
#[test]
fn a_server_with_made_up_books_leaves_the_data_folder_alone() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut server = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"));
    server.args(["--server", "--port", "0"]);
    ledgeline_shell::locked_books::testing::assert_leaves_the_data_folder_alone(
        server,
        "LEDGELINE_REPORTER_TOKEN",
        &FakeWorld::new(scratch.path()),
    );
}
