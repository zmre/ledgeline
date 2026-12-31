//! `ledgeline` started as the helper that locks protected books.

use std::path::Path;
use std::process::Command;

/// The program is started again as the helper that locks protected books after
/// the app has gone. It must do that and nothing else: not refuse the hidden
/// argument, and not open a window.
#[test]
fn the_locking_helper_runs_before_anything_else() {
    let output = Command::new(env!("CARGO_BIN_EXE_ledgeline"))
        .arg(ledgeline_shell::locked_books::HELPER_ARG)
        .arg(Path::new(env!("CARGO_TARGET_TMPDIR")).join("no-such-books/x.lease"))
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.success(), cfg!(target_os = "macos"));
    let said = [output.stdout, output.stderr].concat();
    assert_eq!(String::from_utf8_lossy(&said), "");
}
