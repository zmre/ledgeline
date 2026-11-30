//! Writes the iOS app's sample books (plan 51 V14) into a folder, for poking
//! at them on the desktop: `cargo run -p ledgeline-invoicer --example
//! write_sample_books -- <empty folder> [YYYY-MM-DD]`, then
//! `just invoicer-server <folder>/books.journal`. The date defaults to today.

use std::path::PathBuf;
use std::process::ExitCode;

use ledgeline_invoicer::sample::write_sample_books;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(folder) = args.next().map(PathBuf::from) else {
        eprintln!("usage: write_sample_books <folder> [YYYY-MM-DD]");
        return ExitCode::FAILURE;
    };
    let today = args
        .next()
        .unwrap_or_else(|| chrono::Local::now().date_naive().to_string());
    if let Err(e) = std::fs::create_dir_all(&folder) {
        eprintln!("{}: {e}", folder.display());
        return ExitCode::FAILURE;
    }
    match write_sample_books(&folder, &today) {
        Ok(main) => {
            println!("{}", folder.join(main).display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
