//! `ledgeline-reporter`'s binary: the command line and the app live in the
//! library (`lib.rs`), which the iOS crate links too.

// MERGE SEAM (packaging): Windows: a GUI program, as Ledgeline and the
// invoicer are, so launching it (Start menu, Explorer) opens no console
// window beside the app. Its output still reaches a pipe or file it is
// redirected to (scripts, tests), but typed at a prompt it prints nothing
// and the prompt doesn't wait: Windows gets the app, not the CLI. Headless
// builds (no `gui`) stay console programs.
#![cfg_attr(all(windows, feature = "gui"), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    ledgeline_reporter::run_cli()
}
