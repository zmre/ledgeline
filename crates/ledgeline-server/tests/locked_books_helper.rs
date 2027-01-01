//! `ledgeline` started as the helper that locks protected books.

use std::path::Path;
use std::process::Command;

/// The program is started again as the helper that locks protected books after the
/// app has gone.
#[test]
fn the_locking_helper_runs_before_anything_else() {
    ledgeline_shell::locked_books::testing::assert_helper_runs_first(
        Command::new(env!("CARGO_BIN_EXE_ledgeline")),
        Path::new(env!("CARGO_TARGET_TMPDIR")),
    );
}
