//! Every sample report (`reporter/crates/reporter-core/samples/`) passes `check
//! --run`, renders without a block error or warning and exports to Excel, both
//! as checked in and as "Open sample…" writes it today. Gated on `LEDGELINE_HLEDGER` like
//! the other CLI tests.

use std::path::{Path, PathBuf};
use std::process::Command;

use reporter_core::samples::{FOLDERS, REFERENCE_DATE};

fn hledger() -> Option<String> {
    let path = std::env::var("LEDGELINE_HLEDGER")
        .ok()
        .filter(|p| !p.is_empty());
    if path.is_none() {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger binary to run it");
    }
    path
}

/// Settings folders that aren't there, so no test reads this machine's
/// `ui-prefs.toml`.
const NO_SETTINGS: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/no-settings");

fn reporter(hledger: &str, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"))
        .args(args)
        .env("LEDGELINE_HLEDGER", hledger)
        .env("LEDGELINE_CONFIG_DIR", NO_SETTINGS)
        .output()
        .expect("the binary runs");
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().expect("an exit code"), text)
}

/// `check --run` finds nothing, and `render` of every report writes its
/// charts with no error or warning line.
fn check_and_render(hledger: &str, root: &Path, today: &str) {
    for folder in FOLDERS {
        let dir = root.join(folder.id);
        let dir_arg = dir.to_string_lossy().into_owned();
        let (code, text) = reporter(hledger, &["check", &dir_arg, "--run"]);
        assert_eq!(code, 0, "{}: {text}", folder.id);
        assert!(text.contains(": 0 problems, 0 warnings"), "{text}");

        let charts = tempfile::tempdir().expect("a scratch folder");
        let charts_arg = charts.path().to_string_lossy().into_owned();
        let reports = std::fs::read_dir(dir.join("reports")).expect("reports");
        for report in reports {
            let report = report.expect("an entry").path();
            let report_arg = report.to_string_lossy().into_owned();
            let (code, text) = reporter(
                hledger,
                &[
                    "render",
                    &report_arg,
                    "--dir",
                    &charts_arg,
                    "--today",
                    today,
                ],
            );
            assert_eq!(code, 0, "{report_arg}: {text}");
            for line in text.lines() {
                assert!(
                    !line.starts_with("error") && !line.starts_with("warning"),
                    "{report_arg}: {line}"
                );
            }

            let book = charts.path().join("report.xlsx");
            let book_arg = book.to_string_lossy().into_owned();
            let (code, text) = reporter(
                hledger,
                &["export", &report_arg, "--xlsx", &book_arg, "--today", today],
            );
            assert_eq!(code, 0, "{report_arg}: {text}");
            assert!(
                std::fs::read(&book).expect("written").starts_with(b"PK"),
                "{report_arg}: a workbook is a zip"
            );
        }
    }
}

#[test]
fn the_checked_in_samples_check_and_render() {
    let Some(hledger) = hledger() else { return };
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../reporter-core/samples");
    check_and_render(&hledger, &root, REFERENCE_DATE);
}

#[test]
fn the_samples_as_written_today_check_and_render() {
    let Some(hledger) = hledger() else { return };
    let today = chrono::Local::now().date_naive().to_string();
    let root = tempfile::tempdir().expect("a scratch folder");
    for folder in FOLDERS {
        for (path, text) in folder.files(&today).expect("today is a day") {
            let file = root.path().join(folder.id).join(path);
            std::fs::create_dir_all(file.parent().expect("a parent")).expect("mkdir");
            std::fs::write(&file, text).expect("write");
        }
    }
    check_and_render(&hledger, root.path(), &today);
}
