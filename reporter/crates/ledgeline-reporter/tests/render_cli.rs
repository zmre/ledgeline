//! `ledgeline-reporter render` end to end on the invented books in
//! `tests/fixtures/books`. Gated on `LEDGELINE_HLEDGER` like the CLI tests.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn health() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/books/reports/health.md")
}

/// Settings folders that aren't there, so no test reads this machine's
/// `ui-prefs.toml`.
const NO_SETTINGS: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/no-settings");

fn run(args: &[&str], hledger: &str) -> (i32, String, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"))
        .arg("render")
        .arg(health())
        .args(args)
        .env("LEDGELINE_HLEDGER", hledger)
        .env("LEDGELINE_CONFIG_DIR", NO_SETTINGS)
        .output()
        .expect("the binary runs");
    (
        status.code().expect("an exit code"),
        String::from_utf8_lossy(&stdout).into_owned(),
        String::from_utf8_lossy(&stderr).into_owned(),
    )
}

fn hledger() -> Option<String> {
    let path = std::env::var("LEDGELINE_HLEDGER")
        .ok()
        .filter(|p| !p.is_empty());
    if path.is_none() {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger binary to run it");
    }
    path
}

#[test]
fn render_writes_one_svg_per_chart_block() {
    let Some(hledger) = hledger() else { return };
    let dir = tempfile::tempdir().expect("a scratch folder");
    let out = dir.path().join("charts");
    let out_arg = out.to_string_lossy().into_owned();
    let (code, _, stderr) = run(&["--dir", &out_arg, "--today", "2026-12-07"], &hledger);
    assert_eq!(code, 0, "{stderr}");
    let mut files: Vec<String> = std::fs::read_dir(&out)
        .expect("the folder")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    files.sort();
    // Five blocks; the last (print) is a table.
    assert_eq!(files.len(), 4, "{files:?}");
    assert!(
        files
            .iter()
            .all(|f| f.starts_with("lr-") && f.ends_with(".svg"))
    );
    assert!(stderr.contains("a table, no SVG"), "{stderr}");
    for file in &files {
        let svg = std::fs::read_to_string(out.join(file)).expect("read");
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\" class=\"lr lr-snap\""));
        assert!(svg.contains("@media (prefers-color-scheme:dark)"));
        assert!(!svg.contains("<script") && !svg.contains("url("));
    }
}

#[test]
fn render_one_block_to_a_file_or_stdout() {
    let Some(hledger) = hledger() else { return };
    let (code, _, stderr) = run(&["-o", "/dev/null"], &hledger);
    assert_eq!(code, 2, "several charts need --block");
    assert!(stderr.contains("--block"), "{stderr}");
    // The shape is wrong, or there is no such day.
    for day in ["12/07/2026", "2026-13-45", "2026-02-30"] {
        let (code, _, stderr) = run(&["--today", day], &hledger);
        assert_eq!(code, 2, "{day}");
        assert!(stderr.contains("YYYY-MM-DD"), "{day}: {stderr}");
    }

    // A folder under a plain file can't be made, on any system (`/dev/null/x`
    // is an ordinary path on Windows).
    let blocker = tempfile::NamedTempFile::new().expect("a scratch file");
    let unwritable = blocker.path().join("x");
    let unwritable = unwritable.to_str().expect("utf-8 path");
    let (code, _, stderr) = run(&["--today", "2026-12-07", "--dir", unwritable], &hledger);
    assert_eq!(code, 2, "an unwritable folder is an I/O error: {stderr}");

    // The streak block, found by its chart, to stdout and to a file.

    let dir = tempfile::tempdir().expect("a scratch folder");
    let listing = dir.path().join("all");
    let listing_arg = listing.to_string_lossy().into_owned();
    let (code, _, _) = run(&["--dir", &listing_arg, "--today", "2026-12-07"], &hledger);
    assert_eq!(code, 0);
    let id = std::fs::read_dir(&listing)
        .expect("the folder")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .find(|name| {
            std::fs::read_to_string(listing.join(name))
                .is_ok_and(|svg| svg.contains(r#"data-kind="Streak""#))
        })
        .expect("the streak chart")
        .trim_end_matches(".svg")
        .to_string();
    let (code, stdout, stderr) = run(
        &["--block", &id, "--today", "2026-12-07", "--live"],
        &hledger,
    );
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.starts_with("<svg"), "{stdout}");
    assert!(
        stdout.contains("var(--chart-"),
        "--live uses the theme's variables"
    );
    let file = dir.path().join("streak.svg");
    let file_arg = file.to_string_lossy().into_owned();
    let (code, _, stderr) = run(
        &["--block", &id, "-o", &file_arg, "--width", "320"],
        &hledger,
    );
    assert_eq!(code, 0, "{stderr}");
    let svg = std::fs::read_to_string(&file).expect("written");
    assert!(svg.contains(r#"width="320""#), "laid out at --width");
}
