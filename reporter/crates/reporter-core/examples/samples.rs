//! Writes the sample folders' generated journals (plan 57 §12):
//!
//! ```text
//! cargo run -p ledgeline-reporter-core --example samples -- reporter/crates/reporter-core/samples [--today YYYY-MM-DD]
//! ```
//!
//! As of `reporter_core::samples::REFERENCE_DATE` unless `--today` says
//! otherwise; that default is what is checked in (`just reporter-samples`),
//! and a test fails when the checked-in files drift from it. The reports
//! and settings files are hand-written and are not touched.

use std::path::PathBuf;
use std::process::ExitCode;

use reporter_core::samples::{FOLDERS, REFERENCE_DATE};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let mut out: Option<PathBuf> = None;
    let mut today = REFERENCE_DATE.to_string();
    while let Some(arg) = args.next() {
        if arg == "--today" {
            match args.next() {
                Some(day) => today = day,
                None => return usage(),
            }
        } else if out.is_none() {
            out = Some(PathBuf::from(arg));
        } else {
            return usage();
        }
    }
    let Some(out) = out else { return usage() };
    for folder in FOLDERS {
        if folder.files(&today).is_none() {
            eprintln!("--today {today}: not a YYYY-MM-DD day");
            return ExitCode::from(2);
        }
        for (path, text) in folder.generated(&today) {
            let file = out.join(folder.id).join(path);
            if let Some(parent) = file.parent()
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                eprintln!("{}: {e}", parent.display());
                return ExitCode::FAILURE;
            }
            if let Err(e) = std::fs::write(&file, text) {
                eprintln!("{}: {e}", file.display());
                return ExitCode::FAILURE;
            }
            println!("wrote {}", file.display());
        }
    }
    ExitCode::SUCCESS
}

fn usage() -> ExitCode {
    eprintln!("usage: samples OUT_DIR [--today YYYY-MM-DD]");
    ExitCode::from(2)
}
