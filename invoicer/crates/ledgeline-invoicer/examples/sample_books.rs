//! `just sample-books`: regenerate the sample books both apps open, the
//! folder `ledgeline_core` embeds. Runs the generator as of
//! `REFERENCE_DATE` into a temp folder, then replaces
//! `crates/ledgeline-core/src/sample_books/` with what it wrote and rewrites
//! the list of files beside it (`sample_books_manifest.rs`).
//!
//! `cargo run -p ledgeline-invoicer --example sample_books -- <ledgeline-core src dir>`

use std::path::PathBuf;
use std::process::ExitCode;

use ledgeline_invoicer::sample::{REFERENCE_DATE, embeddable, generate_sample_books, manifest};

fn main() -> ExitCode {
    let Some(src) = std::env::args().nth(1).map(PathBuf::from) else {
        eprintln!("usage: sample_books <crates/ledgeline-core/src>");
        return ExitCode::FAILURE;
    };
    match run(&src) {
        Ok(count) => {
            println!(
                "{count} files as of {REFERENCE_DATE} in {}",
                src.join("sample_books").display()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run(src: &std::path::Path) -> Result<usize, Box<dyn std::error::Error>> {
    if !src.join("lib.rs").is_file() {
        return Err(format!("{} isn't ledgeline-core's src folder", src.display()).into());
    }
    let scratch = tempfile::tempdir()?;
    generate_sample_books(scratch.path(), REFERENCE_DATE)?;
    let files = embeddable(scratch.path())?;
    let target = src.join("sample_books");
    if target.exists() {
        std::fs::remove_dir_all(&target)?;
    }
    for (path, text) in &files {
        let file = path
            .split('/')
            .fold(target.clone(), |dir, part| dir.join(part));
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(file, text)?;
    }
    let paths: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
    std::fs::write(src.join("sample_books_manifest.rs"), manifest(&paths))?;
    Ok(files.len())
}
