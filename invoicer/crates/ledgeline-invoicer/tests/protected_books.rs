//! Books in a file with a password: the server's log never holds it.

use std::process::Command;

use ledgeline_shell::locked_books::testing::{FakeWorld, assert_no_password, log_of_an_unlock};

/// Not in a request line, a body, an error or a trace, however talkative the
/// log.
#[test]
fn no_log_holds_the_password() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let mut server = Command::new(env!("CARGO_BIN_EXE_ledgeline-invoicer"));
    server.args(["--server", "--port", "0"]);
    let log = log_of_an_unlock(
        server,
        "LEDGELINE_INVOICER_TOKEN",
        &FakeWorld::new(scratch.path()),
    );
    assert!(log.contains(" TRACE "), "it says a lot:\n{log}");
    assert_no_password(&log);
}
