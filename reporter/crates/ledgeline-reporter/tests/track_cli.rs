//! `log` and `trackers` end to end, on a scratch copy of reporter-core's
//! invented Track books (`reporter-core/tests/fixtures/track/`). The
//! entries' hledger reading is checked when `LEDGELINE_HLEDGER` is set.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn books() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../reporter-core/tests/fixtures/track")
}

fn copy_books() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("scratch folder");
    for entry in std::fs::read_dir(books()).expect("fixtures") {
        let entry = entry.expect("entry");
        std::fs::copy(entry.path(), dir.path().join(entry.file_name())).expect("copied");
    }
    dir
}

/// Settings folders that aren't there, so no test reads this machine's
/// `ui-prefs.toml`.
const NO_SETTINGS: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/no-settings");

fn reporter(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"));
    command
        .current_dir(dir)
        .env_remove("LEDGELINE_HLEDGER")
        .env("LEDGELINE_CONFIG_DIR", NO_SETTINGS);
    command
}

fn run(command: &mut Command) -> (i32, String, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = command.output().expect("the binary runs");
    (
        status.code().expect("an exit code"),
        String::from_utf8_lossy(&stdout).into_owned(),
        String::from_utf8_lossy(&stderr).into_owned(),
    )
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).expect("read")
}

#[test]
fn trackers_lists_kind_unit_and_source() {
    let dir = copy_books();
    let (code, stdout, stderr) = run(reporter(dir.path()).arg("trackers"));
    assert_eq!(code, 0, "{stderr}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 10, "{stdout}");
    assert!(lines[0].starts_with("TRACKER"), "{stdout}");
    assert!(
        stdout.contains("fitness:run       sum       mi    declared"),
        "{stdout}"
    );
    assert!(
        stdout.contains("habits:stretch    check     -     inferred from a time file"),
        "{stdout}"
    );
    assert!(
        stdout.contains("projects:code     duration  h     inferred from a time file"),
        "{stdout}"
    );
}

#[test]
fn log_takes_the_decimal_mark_the_books_write() {
    let dir = tempfile::tempdir().expect("scratch folder");
    let main = dir.path().join("main.journal");
    let books = "commodity 1.000,00 €\n\naccount bike  ; track: sum, unit: km\n";
    std::fs::write(&main, books).expect("written");
    let log = |value: &str| {
        run(reporter(dir.path()).args([
            "log",
            "bike",
            value,
            "--declare-commodity",
            "--today",
            "2026-12-07",
        ]))
    };
    for value in ["3,1", "3.1", "1.250,5 km"] {
        let (code, _, stderr) = log(value);
        assert_eq!(code, 0, "{value}: {stderr}");
    }
    let after = read(dir.path(), "main.journal");
    assert_eq!(
        after,
        books.replace("€\n", "€\ncommodity 1,0 km\n")
            + "\n2026-12-07\n    (bike)  3,1 km\n\n2026-12-07\n    (bike)  3,1 km\n\n\
               2026-12-07\n    (bike)  1250,5 km\n"
    );
    let (code, _, stderr) = log("1,2,3");
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains("write it like 1234,50"), "{stderr}");
    assert_eq!(read(dir.path(), "main.journal"), after);

    if let Ok(hledger) = std::env::var("LEDGELINE_HLEDGER")
        && !hledger.is_empty()
    {
        let output = Command::new(hledger)
            .current_dir(dir.path())
            .args(["--no-conf", "-f", "main.journal", "bal", "-N", "bike"])
            .env_remove("LEDGER_FILE")
            // The books hold a `€`, and CI's sandbox has no locale of its own.
            .env("LC_ALL", "C.UTF-8")
            .output()
            .expect("hledger runs");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stdout.contains("1256,7 km"), "{stdout}{stderr}");
    }
}

#[test]
fn log_writes_each_kind_where_it_belongs() {
    let dir = copy_books();
    let log = |args: &[&str]| {
        let (code, stdout, stderr) = run(reporter(dir.path())
            .arg("log")
            .args(args)
            .args(["--today", "2026-12-07"]));
        assert_eq!(code, 0, "{args:?}: {stderr}");
        stdout
    };
    assert_eq!(
        log(&[
            "run",
            "3.1",
            "--tag",
            "type:trail",
            "--date",
            "yesterday",
            "--note",
            "hill loop"
        ]),
        "fitness:run → log.journal (its latest entry)\n2026-12-06 hill loop\n    (fitness:run)  3.1 mi  ; type:trail\n"
    );
    log(&["weight", "179.5 lb"]);
    log(&["floss", "done", "--date", "sat"]);
    log(&["mood", "4"]);
    log(&["coffee", "4.50", "--note", "Corner cafe"]);
    assert_eq!(
        log(&["writing", "45m"]),
        format!(
            "projects:writing → time.timedot (its file: tag)\n2026-12-07\n    projects:writing{}45m\n",
            " ".repeat(17)
        )
    );
    log(&["code", "9:00-10:30"]);

    let log_file = read(dir.path(), "log.journal");
    assert!(log_file.contains("\n2026-12-06 hill loop\n    (fitness:run)  3.1 mi  ; type:trail\n"));
    assert!(
        log_file.contains("\n2026-12-05\n    (habits:floss)  1\n"),
        "{log_file}"
    );
    assert!(
        log_file.ends_with("\n2026-12-07\n    (body:weight)  = 179.5 lb\n"),
        "{log_file}"
    );
    let main = read(dir.path(), "main.journal");
    assert!(
        main.ends_with(
            "\n2026-12-07\n    (mood)  4 pts\n\n2026-12-07 Corner cafe\n    expenses:coffee  $4.50\n    assets:cash\n"
        ),
        "{main}"
    );
    assert!(
        read(dir.path(), "clock.timeclock").ends_with(
            "i 2026-12-07 09:00:00 projects:code\no 2026-12-07 10:30:00 projects:code\n"
        )
    );

    if let Ok(hledger) = std::env::var("LEDGELINE_HLEDGER")
        && !hledger.is_empty()
    {
        let output = Command::new(hledger)
            .current_dir(dir.path())
            .args(["--no-conf", "-f", "main.journal", "bal", "-N", "-O", "csv"])
            .env_remove("LEDGER_FILE")
            .output()
            .expect("hledger runs");
        let csv = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{csv}");
        for row in [
            "\"fitness:run\",\"8.2 mi\"",
            "\"body:weight\",\"179.5 lb\"",
            "\"habits:floss\",\"2.00\"",
            "\"mood\",\"4 pts\"",
            "\"expenses:coffee\",\"$4.50\"",
            "\"projects:writing\",\"1.50\"",
            "\"projects:code\",\"3.00h\"",
        ] {
            assert!(csv.contains(row), "{row} in\n{csv}");
        }
    }
}

#[test]
fn log_refuses_what_it_cannot_write_and_writes_nothing() {
    let dir = copy_books();
    let before: Vec<String> = ["main.journal", "log.journal", "time.timedot"]
        .iter()
        .map(|f| read(dir.path(), f))
        .collect();
    for (args, message) in [
        (&["run", "3", "--tag", "type:a,b"][..], "can't hold `,`"),
        (&["un", "3"][..], "no tracker is called `un`"),
        (&["mood", "9"][..], "mood scores from 1 to 5"),
        (
            &["run", "3 km"][..],
            "`km` is not fitness:run's unit; it is counted in mi",
        ),
        (&["floss", "2"][..], "logged as done"),
    ] {
        let (code, _, stderr) = run(reporter(dir.path()).arg("log").args(args));
        assert_eq!(code, 1, "{args:?}: {stderr}");
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
    let (code, _, stderr) =
        run(reporter(dir.path()).args(["log", "run", "3", "--date", "someday"]));
    assert_eq!(code, 2, "{stderr}");
    let after: Vec<String> = ["main.journal", "log.journal", "time.timedot"]
        .iter()
        .map(|f| read(dir.path(), f))
        .collect();
    assert_eq!(before, after);
}

#[test]
fn journal_and_sort_options() {
    let dir = tempfile::tempdir().expect("scratch");
    std::fs::write(
        dir.path().join("a.journal"),
        "2026-01-05\n    (x)  1\n\n2026-01-01\n    (x)  1\n",
    )
    .expect("written");
    std::fs::write(dir.path().join("b.journal"), "2026-01-01\n    (y)  1\n").expect("written");
    // Two standalone journals: which one is the caller's to say.
    let (code, _, stderr) = run(reporter(dir.path()).args(["log", "x", "1"]));
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("pass --journal"), "{stderr}");
    let (code, stdout, stderr) = run(reporter(dir.path()).args([
        "log",
        "x",
        "1",
        "--journal",
        "a.journal",
        "--date",
        "2026-01-03",
        "--sort",
    ]));
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("sorted"), "{stdout}");
    assert_eq!(
        read(dir.path(), "a.journal"),
        "2026-01-01\n    (x)  1\n\n2026-01-03\n    (x)  1\n\n2026-01-05\n    (x)  1\n"
    );
}

#[test]
fn log_hints_at_an_undeclared_unit_and_declares_it_on_request() {
    let dir = copy_books();
    let (code, _, stderr) = run(reporter(dir.path()).args(["log", "mood", "4"]));
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("hint: no `commodity` directive declares `pts`"),
        "{stderr}"
    );
    let (code, stdout, stderr) =
        run(reporter(dir.path()).args(["log", "mood", "3", "--declare-commodity"]));
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.ends_with("commodity 1.0 pts → main.journal\n"),
        "{stdout}"
    );
    assert!(
        read(dir.path(), "main.journal")
            .starts_with("commodity 1.0 mi\ncommodity 1.0 lb\ncommodity 1.0 pts\n")
    );
    // Declared now: no hint.
    let (_, _, stderr) = run(reporter(dir.path()).args(["log", "mood", "5"]));
    assert!(!stderr.contains("hint"), "{stderr}");
}

#[test]
fn trackers_warns_when_goals_stack() {
    let dir = copy_books();
    let goals = dir.path().join("goals.journal");
    let text = read(dir.path(), "goals.journal");
    std::fs::write(
        &goals,
        format!("{text}\n~ monthly\n    (fitness:run)  90 mi\n"),
    )
    .expect("written");
    let (code, _, stderr) = run(reporter(dir.path()).arg("trackers"));
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains(
            "warning: fitness:run has goals weekly 20 mi + monthly 90 mi; hledger adds them"
        ),
        "{stderr}"
    );
}

/// Decisions 2026-12-09 (item 4): a write through to a file outside the
/// folder still happens, and stderr names that file; one inside says nothing.
#[test]
fn log_names_a_file_outside_the_folder_it_wrote_to() {
    let scratch = tempfile::tempdir().expect("scratch");
    let books_dir = scratch.path().join("books");
    std::fs::create_dir(&books_dir).expect("mkdir");
    for entry in std::fs::read_dir(books()).expect("fixtures") {
        let entry = entry.expect("entry");
        if entry.file_type().expect("type").is_file() {
            std::fs::copy(entry.path(), books_dir.join(entry.file_name())).expect("copied");
        }
    }
    // Inside: no note.
    let (code, _, stderr) = run(reporter(&books_dir)
        .args(["log", "mood", "4"])
        .args(["--today", "2026-12-07"]));
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("outside"), "{stderr}");

    // log.journal moves out of the folder; the main journal includes it by `../`.
    std::fs::rename(
        books_dir.join("log.journal"),
        scratch.path().join("log.journal"),
    )
    .expect("moved");
    let main =
        read(&books_dir, "main.journal").replace("include log.journal", "include ../log.journal");
    std::fs::write(books_dir.join("main.journal"), main).expect("main");
    let (code, stdout, stderr) = run(reporter(&books_dir)
        .args(["log", "run", "3.1"])
        .args(["--today", "2026-12-07"]));
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("../log.journal"), "{stdout}");
    let real = std::fs::canonicalize(scratch.path().join("log.journal")).expect("real");
    assert!(
        stderr.contains(&format!("note: wrote to {}, outside", real.display())),
        "{stderr}"
    );
    assert!(read(scratch.path(), "log.journal").contains("(fitness:run)  3.1 mi"));
}

/// The same through a link in the folder that points out of it.
#[cfg(unix)]
#[test]
fn log_names_the_real_file_behind_a_link_out() {
    let scratch = tempfile::tempdir().expect("scratch");
    let books_dir = scratch.path().join("books");
    std::fs::create_dir(&books_dir).expect("mkdir");
    for entry in std::fs::read_dir(books()).expect("fixtures") {
        let entry = entry.expect("entry");
        if entry.file_type().expect("type").is_file() {
            std::fs::copy(entry.path(), books_dir.join(entry.file_name())).expect("copied");
        }
    }
    std::fs::rename(
        books_dir.join("log.journal"),
        scratch.path().join("log.journal"),
    )
    .expect("moved");
    std::os::unix::fs::symlink(
        scratch.path().join("log.journal"),
        books_dir.join("log.journal"),
    )
    .expect("link");
    let (code, _, stderr) = run(reporter(&books_dir)
        .args(["log", "run", "3.1"])
        .args(["--today", "2026-12-07"]));
    assert_eq!(code, 0, "{stderr}");
    let real = std::fs::canonicalize(scratch.path().join("log.journal")).expect("real");
    assert!(
        stderr.contains(&format!("note: wrote to {}, outside", real.display())),
        "{stderr}"
    );
    assert!(read(scratch.path(), "log.journal").contains("(fitness:run)  3.1 mi"));
}
