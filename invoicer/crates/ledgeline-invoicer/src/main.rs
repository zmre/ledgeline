//! `ledgeline-invoicer`'s binary: the command line and the app live in the
//! library (`lib.rs`), which the iOS crate (`invoicer-ffi`) links too.

// Windows: a GUI program, so launching it (Start menu, Explorer, a file
// association) opens no console window. Its output still reaches a pipe or
// file it is redirected to (scripts, tests), but typed at a prompt it prints
// nothing and the prompt doesn't wait: Windows gets the app, not the CLI.
// Headless builds (no `gui`) stay console programs.
#![cfg_attr(all(windows, feature = "gui"), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    ledgeline_invoicer::run_cli()
}
