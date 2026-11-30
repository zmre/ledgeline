//! `ledgeline-invoicer`'s binary: the command line and the app live in the
//! library (`lib.rs`), which the iOS crate (`invoicer-ffi`) links too.

fn main() -> std::process::ExitCode {
    ledgeline_invoicer::run_cli()
}
