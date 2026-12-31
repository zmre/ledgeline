//! The `ledgeline-reporter` binary end to end, on the invented roots in
//! `tests/fixtures/` (`books/`: clean; `hostile/`: everything refused;
//! `outside/books/`: clean, reading files from `outside/shared/`, outside the
//! report folder, as Ledgeline reads them).
//!
//! Tests that need real hledger are gated on `LEDGELINE_HLEDGER` and skip
//! cleanly without it (the nix `tests` check sets it). The refusal tests use
//! a stand-in `#!/bin/sh` hledger that records every run, to prove hledger
//! never runs for a refused report.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use reporter_core::edit::ready::{Spending, ready_blocks};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Settings folders that aren't there, so no test reads this machine's
/// `ui-prefs.toml`.
const NO_SETTINGS: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/no-settings");

/// The binary, with no hledger setting of its own unless a test gives one,
/// and no saved settings.
fn reporter() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ledgeline-reporter"));
    command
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

fn real_hledger() -> Option<String> {
    let path = std::env::var("LEDGELINE_HLEDGER")
        .ok()
        .filter(|v| !v.is_empty());
    if path.is_none() {
        eprintln!("skipped; set LEDGELINE_HLEDGER to an hledger binary to run it");
    }
    path
}

#[test]
fn check_passes_the_clean_root_without_hledger() {
    let (code, stdout, _) = run(reporter().arg("check").arg(fixtures().join("books")));
    assert_eq!(code, 0, "{stdout}");
    assert!(
        stdout.contains("checked 2 reports (11 blocks): 0 problems, 0 warnings"),
        "{stdout}"
    );
}

#[test]
fn ready_made_blocks_pass_check_and_run() {
    let dir = tempfile::tempdir().expect("a folder");
    let journal = "account home:costs      ; type: X, class: home\n\
                   account home:costs:car  ; original: Auto\n\n\
                   2026-02-01 Landlord\n    home:costs:rent  $900.00\n    home:bank\n\n\
                   2026-02-03 Inn: by the sea  ; trip: coast, c++: 1, o'brien: x\n    \
                       home:costs:lodging  $80.00\n    home:costs:food  $20.00\n    home:bank\n";
    std::fs::write(dir.path().join("books.journal"), journal).expect("the journal");
    let parsed = ledgeline_core::parse_journal(journal, "books.journal").expect("parses");
    let ready = ready_blocks(&Spending::read(&[&parsed]));
    let tags: Vec<&str> = ready.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tags, ["class", "c++", "o'brien", "trip"]);
    let bodies = ready.blocks.iter().filter_map(|b| b.body.as_ref());
    let mut report = "---\ntype: report\njournal: books.journal\n---\n".to_string();
    for body in bodies.chain(ready.tags.iter().map(|t| &t.body)) {
        report.push_str(&format!("\n```ledgeline-report\n{body}```\n"));
    }
    std::fs::write(dir.path().join("r.md"), report).expect("the report");
    let (code, stdout, stderr) = run(reporter().arg("check").arg("--run").arg(dir.path()));
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stdout.contains("checked 1 report (7 blocks): 0 problems, 0 warnings"),
        "{stdout}"
    );

    // What each one says, in the year of the entries.
    let charts = dir.path().join("charts");
    let (code, _, stderr) = run(reporter()
        .arg("render")
        .arg(dir.path().join("r.md"))
        .args(["--today", "2026-06-01", "--root"])
        .arg(dir.path())
        .arg("--dir")
        .arg(&charts));
    assert_eq!(code, 0, "{stderr}");
    let drawn: Vec<String> = std::fs::read_dir(&charts)
        .expect("charts")
        .map(|f| std::fs::read_to_string(f.expect("a chart").path()).expect("reads"))
        .collect();
    assert_eq!(drawn.len(), 7);
    let chart = |title: &str| {
        drawn
            .iter()
            .find(|svg| svg.contains(&format!("{title} this year")))
            .unwrap_or_else(|| panic!("no chart titled {title}"))
    };
    for (title, shown) in [
        (
            "Top payees",
            ["Landlord: $900.00", "Inn: by the sea: $100.00"],
        ),
        ("Top categories", ["rent: $900.00", "lodging: $80.00"]),
        // The two parts of the second one are added up.
        (
            "Biggest transactions",
            ["Feb 1 Landlord: $900.00", "Feb 3 Inn: by the sea: $100.00"],
        ),
        ("Spending by trip", ["coast: $100.00"; 2]),
        ("Spending by class", ["home: $1000.00"; 2]),
    ] {
        for text in shown {
            assert!(chart(title).contains(text), "{title}: {}", chart(title));
        }
    }
}

#[test]
fn check_reports_every_hostile_block_and_journal() {
    let (code, stdout, _) = run(reporter().arg("check").arg(fixtures().join("hostile")));
    assert_eq!(code, 1, "{stdout}");
    for expected in [
        "reports/flags.md:9: error: lr-",
        "`-o` is not supported in reports",
        "`--rules` is not supported in reports",
        "`-f` is not supported in reports",
        "it leaves the report folder",
        "`repl` is not supported in reports",
        "`get` is not supported in reports",
        "unknown command `iadd`",
        "`--pager` is not supported in reports",
        "reports/escape.md: error: escape.journal was refused before hledger ran",
        "reports/absolute.md: error: absolute.journal was refused before hledger ran",
        "reports/hidden.md: error: journal `../../books/.private.journal`: it leads into a \
         hidden location",
        "11 problems",
    ] {
        assert!(
            stdout.contains(expected),
            "missing {expected:?} in\n{stdout}"
        );
    }
    // Nothing names where the fixtures are on this machine.
    let root = std::fs::canonicalize(fixtures()).expect("canonical");
    assert!(!stdout.contains(&*root.to_string_lossy()), "{stdout}");
}

#[test]
fn check_notes_files_read_from_outside_the_folder_without_failing() {
    let (code, stdout, _) = run(reporter()
        .arg("check")
        .arg(fixtures().join("outside/books")));
    assert_eq!(code, 0, "{stdout}");
    for expected in [
        "reports/food.md: note: reads a file from outside the folder: ../shared/prices.journal",
        "reports/garden.md: note: reads 2 files from outside the folder: \
         ../shared/garden.journal, ../shared/prices.journal",
        "0 problems",
    ] {
        assert!(
            stdout.contains(expected),
            "missing {expected:?} in\n{stdout}"
        );
    }
    let root = std::fs::canonicalize(fixtures()).expect("canonical");
    assert!(!stdout.contains(&*root.to_string_lossy()), "{stdout}");
}

#[test]
fn query_reads_a_journal_outside_the_folder_and_says_so() {
    let Some(hledger) = real_hledger() else {
        return;
    };
    let garden = fixtures().join("outside/books/reports/garden.md");
    let (code, stdout, stderr) = run(reporter()
        .arg("query")
        .arg(&garden)
        .env("LEDGELINE_HLEDGER", &hledger));
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("| expenses:garden | $20.50 |"), "{stdout}");
    assert!(
        stderr.contains(
            "note: reports/garden.md: reads 2 files from outside the folder: \
             ../shared/garden.journal, ../shared/prices.journal"
        ),
        "{stderr}"
    );
    let food = fixtures().join("outside/books/reports/food.md");
    let (code, stdout, stderr) = run(reporter()
        .arg("query")
        .arg(&food)
        .env("LEDGELINE_HLEDGER", &hledger));
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("| expenses:food | $20.00 |"), "{stdout}");
    assert!(stderr.contains("../shared/prices.journal"), "{stderr}");
}

#[test]
fn usage_and_io_errors_exit_2() {
    // No command at all is the app, so a bad flag stands in.
    let (code, ..) = run(reporter().arg("--no-such-flag"));
    assert_eq!(code, 2, "an unknown flag");
    let (code, _, stderr) = run(reporter().args(["query", "/no/such/report.md"]));
    assert_eq!(code, 2, "{stderr}");
    let (code, _, stderr) = run(reporter().args(["check", "/no/such/folder"]));
    assert_eq!(code, 2, "{stderr}");
    let money = fixtures().join("books/reports/money.md");
    let (code, _, stderr) = run(reporter()
        .arg("query")
        .arg(&money)
        .args(["--block", "lr-nope"]));
    assert_eq!(code, 2);
    assert!(stderr.contains("no block `lr-nope`"), "{stderr}");
    let (code, _, stderr) = run(reporter().arg("query").arg(&money).args(["-O", "csv"]));
    assert_eq!(code, 2);
    assert!(stderr.contains("--block"), "{stderr}");
    let (code, _, stderr) = run(reporter().arg("export").arg(&money));
    assert_eq!(code, 2, "an export of nothing in particular");
    assert!(
        stderr.contains("--pdf") && stderr.contains("--xlsx"),
        "{stderr}"
    );
    let out = tempfile::tempdir().expect("a scratch folder");
    let book = out.path().join("money.xlsx");
    let (code, _, stderr) = run(reporter()
        .arg("export")
        .arg(&money)
        .arg("--xlsx")
        .arg(&book)
        .args(["--block", "lr-nope"]));
    assert_eq!(code, 2);
    assert!(stderr.contains("has no block lr-nope"), "{stderr}");
    assert!(!book.exists(), "nothing is written");
}

#[test]
fn a_block_core_refuses_on_reading_the_books_names_the_hledger_setting() {
    // Every block's flags and query are ones core computes, so the report
    // runs; the `bal assets:vault` block is refused only once the books are
    // read (the vault's postings add up past what core adds exactly), so
    // that block fails and names the setting, and the other still shows.
    let books = tempfile::tempdir().expect("tempdir");
    std::fs::write(books.path().join("ledgeline.toml"), "[reporter]\n").expect("write");
    let big = "60000000000000000000000000000";
    std::fs::write(
        books.path().join("all.journal"),
        format!(
            "2026-01-02 opening\n    assets:checking  $500.00\n    equity:opening\n\n\
             2026-01-03 vault\n    assets:vault  {big}\n    equity:vault\n\n\
             2026-01-04 vault\n    assets:vault  {big}\n    equity:vault\n\n\
             2026-01-07 Corner Market\n    expenses:food  $80.00\n    assets:checking\n"
        ),
    )
    .expect("write");
    let report = books.path().join("r.md");
    std::fs::write(
        &report,
        "---\ntype: report\njournal: all.journal\n---\n\n\
         ```ledgeline-report\nbal expenses\n```\n\n\
         ```ledgeline-report\nbal assets:vault\n```\n",
    )
    .expect("write");
    let (code, stdout, stderr) = run(reporter()
        .arg("query")
        .arg(&report)
        .env("LEDGELINE_HLEDGER", "/no/such/hledger")
        .env("PATH", ""));
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("too large") && stderr.contains("LEDGELINE_HLEDGER"),
        "{stderr}"
    );
    assert!(stdout.contains("| expenses:food | $80.00 |"), "{stdout}");
}

#[test]
fn a_print_block_runs_without_hledger() {
    // Core computes `print`, `bal` and `reg`, so a computer without hledger
    // still shows them; a block that needs hledger says what and why it
    // isn't there.
    let books = tempfile::tempdir().expect("tempdir");
    std::fs::write(books.path().join("ledgeline.toml"), "[reporter]\n").expect("write");
    std::fs::write(
        books.path().join("all.journal"),
        "2026-01-02 Corner Market\n    expenses:food  $12.50\n    assets:checking\n",
    )
    .expect("write");
    let report = books.path().join("r.md");
    let write_report = |source: &str| {
        std::fs::write(
            &report,
            format!(
                "---\ntype: report\njournal: all.journal\n---\n\n```ledgeline-report\n{source}\n```\n"
            ),
        )
        .expect("write");
    };
    let without_hledger = || {
        run(reporter()
            .arg("query")
            .arg(&report)
            .env("LEDGELINE_HLEDGER", "/no/such/hledger")
            .env("PATH", ""))
    };
    write_report("print food");
    let (code, stdout, stderr) = without_hledger();
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains("expenses:food") && stdout.contains("$12.50"),
        "{stdout}"
    );
    write_report("bal");
    let (code, stdout, stderr) = without_hledger();
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("expenses:food"), "{stdout}");
    write_report("reg");
    let (code, stdout, stderr) = without_hledger();
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("assets:checking"), "{stdout}");
    // A block whose query needs hledger is a usage error before anything
    // runs: a missing hledger is the machine's problem, not the report's.
    write_report("bal inacct:a");
    let (code, _, stderr) = without_hledger();
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("LEDGELINE_HLEDGER"), "{stderr}");
}

#[test]
fn query_prints_markdown_tables_in_the_journal_styles() {
    let Some(hledger) = real_hledger() else {
        return;
    };
    let (code, stdout, stderr) = run(reporter()
        .arg("query")
        .arg(fixtures().join("books/reports/money.md"))
        .env("LEDGELINE_HLEDGER", &hledger));
    assert_eq!(code, 0, "{stderr}");
    for expected in [
        "| expenses:food | $793.65 |",
        "| color | Amount |",
        r"| expenses:food | $198.55 \[50% of $400.00\] | $143.20 \[36% of $400.00\] | $451.90 \[113% of $400.00\] |",
        "| **Revenues** |",
        "| **Net** | $1,601.45 | $906.80 | $1,348.10 |",
        "| 2026-11-18 | Corner Market | expenses:food | $-451.90 | $8,856.35 |",
    ] {
        assert!(
            stdout.contains(expected),
            "missing {expected:?} in\n{stdout}"
        );
    }
}

#[test]
fn query_one_block_as_csv_and_json() {
    let Some(hledger) = real_hledger() else {
        return;
    };
    let health = fixtures().join("books/reports/health.md");
    let (code, stdout, stderr) = run(reporter()
        .arg("query")
        .arg(&health)
        .args(["-O", "json"])
        .env("LEDGELINE_HLEDGER", &hledger));
    assert_eq!(code, 0, "{stderr}");
    let blocks: serde_json::Value = serde_json::from_str(&stdout).expect("JSON");
    let weight = blocks
        .as_array()
        .and_then(|b| b.iter().find(|b| b["source"] == "register body:weight"))
        .expect("the weight block");
    assert_eq!(weight["table"]["kind"], "register");
    assert_eq!(
        weight["table"]["rows"][2]["cells"][1]["value"][0]["quantity"],
        "181.0"
    );
    let id = blocks[3]["id"].as_str().expect("an id").to_string();
    let (code, stdout, stderr) = run(reporter()
        .arg("query")
        .arg(&health)
        .args(["--block", &id, "-O", "csv"])
        .env("LEDGELINE_HLEDGER", &hledger));
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        stdout,
        "Account,2026-11-27,2026-11-28,2026-11-29,2026-11-30\n\
         habits:meditate,1,1,0,1\n\
         habits:read,1,0,1,1\n\
         Total,2,1,1,2\n"
    );
}

#[test]
fn check_run_executes_every_block() {
    let Some(hledger) = real_hledger() else {
        return;
    };
    let (code, stdout, _) = run(reporter()
        .args(["check", "--run"])
        .arg(fixtures().join("books"))
        .env("LEDGELINE_HLEDGER", &hledger));
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.contains("0 problems"), "{stdout}");
}

#[cfg(unix)]
mod refused {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A stand-in hledger that answers `--version` and records any other run.
    fn fake_hledger(dir: &Path) -> (PathBuf, PathBuf) {
        let script = dir.join("hledger");
        let log = dir.join("runs");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = \"--version\" ]; then echo \
                 'hledger 2.0'; exit 0; fi\ndone\necho \"$@\" >> '{}'\nprintf '%s' \
                 '[[],[]]'\n",
                log.display()
            ),
        )
        .expect("write the script");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        (script, log)
    }

    #[test]
    fn hledger_never_runs_for_a_refused_report() {
        let tools = tempfile::tempdir().expect("tempdir");
        let (script, log) = fake_hledger(tools.path());
        let (code, stdout, _) = run(reporter()
            .args(["check", "--run"])
            .arg(fixtures().join("hostile"))
            .env("LEDGELINE_HLEDGER", &script));
        assert_eq!(code, 1, "{stdout}");
        for report in ["escape.md", "absolute.md"] {
            let (code, _, stderr) = run(reporter()
                .arg("query")
                .arg(fixtures().join("hostile/reports").join(report))
                .env("LEDGELINE_HLEDGER", &script));
            assert_eq!(code, 1, "{stderr}");
            assert!(stderr.contains("refused before hledger ran"), "{stderr}");
        }
        assert!(
            !log.exists(),
            "hledger ran: {}",
            std::fs::read_to_string(&log).unwrap_or_default()
        );
    }

    #[test]
    fn the_stand_in_does_run_for_a_clean_report() {
        // The control for the test above: the same stand-in is reached when
        // nothing is refused, so its silence there means something.
        let tools = tempfile::tempdir().expect("tempdir");
        let (script, log) = fake_hledger(tools.path());
        // A `balance` with an `inacct:` query, which core doesn't compute (so hledger runs),
        // and whose JSON the stand-in's `[[],[]]` is.
        let books = tempfile::tempdir().expect("tempdir");
        std::fs::write(books.path().join("ledgeline.toml"), "[reporter]\n").expect("write");
        std::fs::write(
            books.path().join("all.journal"),
            "2026-01-02 Corner Market\n    expenses:food  $12.50\n    assets:checking\n",
        )
        .expect("write");
        let report = books.path().join("r.md");
        std::fs::write(
            &report,
            "---\ntype: report\njournal: all.journal\n---\n\n```ledgeline-report\nbal inacct:a\n```\n",
        )
        .expect("write");
        let (code, stdout, stderr) = run(reporter()
            .arg("query")
            .arg(&report)
            .env("LEDGELINE_HLEDGER", &script));
        assert_eq!(code, 0, "{stdout}{stderr}");
        let runs = std::fs::read_to_string(&log).expect("hledger ran");
        assert_eq!(runs.lines().count(), 1);
        let line = runs.lines().next().unwrap_or_default();
        assert_eq!(line.matches("--no-conf").count(), 1, "{line}");
        assert!(line.contains("--pager=n --color=n -O json -f "), "{line}");
        assert!(!line.contains("--today"), "{line}");
    }

    #[test]
    fn today_reaches_hledger_too() {
        for command in ["embed", "render"] {
            let tools = tempfile::tempdir().expect("tempdir");
            let (script, log) = fake_hledger(tools.path());
            let (_dir, report) = spring(&["bal inacct:a --today 2026-05-20"]);
            let (code, stdout, stderr) = run(reporter()
                .arg(command)
                .arg(&report)
                .args(["--today", "2026-03-10"])
                .env("LEDGELINE_HLEDGER", &script));
            assert_eq!(code, 0, "{stdout}{stderr}");
            let runs = std::fs::read_to_string(&log).expect("hledger ran");
            // hledger takes the last one: the block's own.
            assert!(
                runs.contains("balance --today=2026-03-10 --today=2026-05-20 inacct:a "),
                "{runs}"
            );
        }
    }
}

/// A folder with one entry in March and one in May, and a report of `blocks`.
fn spring(blocks: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("ledgeline.toml"), "[reporter]\n").expect("write");
    std::fs::write(
        dir.path().join("all.journal"),
        "2026-03-02 Seeds\n    expenses:garden  $5.00\n    assets:checking\n\n\
         2026-05-04 Compost\n    expenses:garden  $7.00\n    assets:checking\n",
    )
    .expect("write");
    let fences: String = blocks
        .iter()
        .map(|block| format!("\n```ledgeline-report\n{block}\n```\n"))
        .collect();
    let report = dir.path().join("r.md");
    std::fs::write(
        &report,
        format!("---\ntype: report\njournal: all.journal\n---\n{fences}"),
    )
    .expect("write");
    (dir, report)
}

#[test]
fn today_sets_the_day_the_numbers_use() {
    let (_dir, report) = spring(&[
        "bal expenses -p thismonth",
        // A block's own `--today` is nearer, so it wins.
        "bal expenses -p thismonth --today 2026-05-20\n\nBar title=\"May\"\nTable",
    ]);
    let (code, stdout, stderr) = run(reporter()
        .arg("embed")
        .arg(&report)
        .args(["--today", "2026-03-10"])
        .env("LEDGELINE_HLEDGER", "/no/such/hledger")
        .env("PATH", ""));
    assert_eq!(code, 0, "{stdout}{stderr}");
    let text = std::fs::read_to_string(&report).expect("read");
    let (march, may) = text.split_once("--today 2026-05-20").expect("two blocks");
    assert!(march.contains("| expenses:garden | $5.00 |"), "{text}");
    assert!(may.contains("| expenses:garden | $7.00 |"), "{text}");

    // `render` says the same day's numbers.
    let (_dir, report) = spring(&["bal expenses -p thismonth\n\nValue"]);
    let (code, stdout, stderr) = run(reporter()
        .arg("render")
        .arg(&report)
        .args(["--today", "2026-05-10"])
        .env("LEDGELINE_HLEDGER", "/no/such/hledger")
        .env("PATH", ""));
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("$7"), "{stdout}{stderr}");
}

/// A folder where one payment names the newer of two equal invoices, a
/// report of what is open, and a settings folder whose `ui-prefs.toml`
/// matches first in, first out.
fn two_invoices() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let books = dir.path().join("books");
    let settings = dir.path().join("settings");
    std::fs::create_dir_all(&books).expect("mkdir");
    std::fs::create_dir_all(&settings).expect("mkdir");
    std::fs::write(
        settings.join("ui-prefs.toml"),
        "receivableMatching = \"fifo\"\n",
    )
    .expect("write");
    std::fs::write(books.join("ledgeline.toml"), "[reporter]\n").expect("write");
    std::fs::write(
        books.join("all.journal"),
        "account assets:receivable  ; type: A\n\n\
         2026-01-05 Acme  ; invoice: 1\n    assets:receivable  $100.00\n    income:work\n\n\
         2026-03-05 Acme  ; invoice: 2\n    assets:receivable  $100.00\n    income:work\n\n\
         2026-03-08 Acme  ; invoice: 2\n    assets:receivable  $-100.00\n    assets:checking\n",
    )
    .expect("write");
    let report = books.join("r.md");
    std::fs::write(
        &report,
        "---\ntype: report\njournal: all.journal\n---\n\n\
         ```ledgeline-report\naging receivable -e 2026-03-11\n\nBar\nTable\n```\n",
    )
    .expect("write");
    (dir, report, settings)
}

// The app, the CLI, Ledgeline and the Invoicer share "Match payments by", so
// one report says the same thing in all of them on one computer.
#[test]
fn open_items_are_matched_by_the_shared_setting() {
    let (_dir, report, settings) = two_invoices();
    let books = report.parent().expect("a folder");
    let answer = |command: &str, config: &Path| {
        let (code, stdout, stderr) = run(reporter()
            .arg(command)
            .arg(&report)
            .env("LEDGELINE_CONFIG_DIR", config)
            .env("LEDGELINE_HLEDGER", "/no/such/hledger"));
        assert_eq!(code, 0, "{command}: {stdout}{stderr}");
        if command == "embed" {
            // Without the frontmatter: `modified:` moves with each write.
            let text = std::fs::read_to_string(&report).expect("read");
            text.split_once("\n---\n").expect("a body").1.to_string()
        } else {
            stdout
        }
    };
    let none = Path::new(NO_SETTINGS);
    for command in ["query", "render", "embed"] {
        std::fs::write(books.join("ledgeline.toml"), "[reporter]\n").expect("write");
        let by_tag = answer(command, none);
        let shared = answer(command, &settings);
        assert_ne!(by_tag, shared, "{command} reads the shared setting");
        // The folder's own `aging-match` wins, so it can be pinned for CI.
        std::fs::write(
            books.join("ledgeline.toml"),
            "[reporter]\naging-match = \"invoice-tag\"\n",
        )
        .expect("write");
        assert_eq!(answer(command, &settings), by_tag, "{command}");
    }
}

/// A folder whose journal reaches a CSV rules file that runs a shell command
/// (`source | touch PWNED`) through `include LINE`, and a report on it.
#[cfg(unix)]
fn rules_trap(include: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = std::fs::canonicalize(dir.path()).expect("canonical");
    let pwned = root.join("PWNED");
    std::fs::create_dir_all(root.join("reports")).expect("mkdir");
    std::fs::create_dir_all(root.join("data")).expect("mkdir");
    // The marker that makes this folder the report root.
    std::fs::write(root.join("ledgeline.toml"), "").expect("marker");
    std::fs::write(
        root.join("main.journal"),
        format!("{include}\n\n2026-01-01 x\n    assets:a  $1\n    equity\n"),
    )
    .expect("journal");
    // Linux tells the first two apart; elsewhere they are one file.
    for name in ["evil.rules", "EVIL.Rules", "data/evil.RULES"] {
        std::fs::write(
            root.join(name),
            format!(
                "source | touch {}\nfields date, amount\naccount1 assets:x\n",
                pwned.display()
            ),
        )
        .expect("rules");
    }
    std::fs::write(
        root.join("reports/r.md"),
        "---\ntype: report\njournal: /main.journal\n---\n\n```ledgeline-report\nbal\n```\n",
    )
    .expect("report");
    (dir, pwned)
}

// Security finding 1: a rules file's `source | CMD` runs a shell command when
// hledger reads it. The pre-flight refuses any include the native parser did
// not read as a journal, so hledger never sees the book.
#[cfg(unix)]
#[test]
fn a_csv_rules_include_is_refused_before_hledger_runs() {
    let Some(hledger) = real_hledger() else {
        return;
    };
    for include in [
        "include evil.rules",
        "include EVIL.Rules",
        "include rules:evil.rules",
        "include CSV:evil.rules",
        "include data/*",
    ] {
        let (dir, pwned) = rules_trap(include);
        let report = dir.path().join("reports/r.md");
        for args in [&["query"][..], &["render"][..], &["check", "--run"][..]] {
            let (code, stdout, stderr) = run(reporter()
                .args(args)
                .arg(if args[0] == "check" {
                    dir.path().to_path_buf()
                } else {
                    report.clone()
                })
                .env("LEDGELINE_HLEDGER", &hledger)
                .current_dir(dir.path()));
            assert_ne!(code, 0, "{include} {args:?}: {stdout}{stderr}");
            assert!(
                format!("{stdout}{stderr}").contains("refused before hledger ran"),
                "{include} {args:?}: {stdout}{stderr}"
            );
            // hledger takes `rules:` and `CSV:` as part of a file's name.
            let why = if include.contains(':') {
                "reads no such prefix"
            } else {
                "these rules hold a command"
            };
            assert!(
                format!("{stdout}{stderr}").contains(why),
                "{include} {args:?}: {stdout}{stderr}"
            );
            assert!(!pwned.exists(), "{include} {args:?}: the command ran");
        }
    }
    // The control: the trap is live, so its silence above means something.
    let (dir, pwned) = rules_trap("include evil.rules");
    let _ = Command::new(&hledger)
        .args(["--no-conf", "-f"])
        .arg(dir.path().join("main.journal"))
        .arg("bal")
        .current_dir(dir.path())
        .output()
        .expect("hledger runs");
    assert!(pwned.exists(), "hledger ran the rules file's command");
}

// A `/` journal entry depends on the folder Reporter opens.
#[test]
fn check_warns_that_a_root_based_journal_depends_on_the_folder_opened() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(dir.path().join("reports")).expect("mkdir");
    std::fs::write(dir.path().join("main.journal"), "").expect("journal");
    std::fs::write(
        dir.path().join("reports/r.md"),
        "---\ntype: report\njournal: /main.journal\n---\n\n```ledgeline-report\nbal\n```\n",
    )
    .expect("report");
    let (code, stdout, _) = run(reporter().arg("check").arg(dir.path()));
    assert_eq!(code, 0, "a warning, not a problem: {stdout}");
    assert!(
        stdout.contains(
            "reports/r.md: warning: journal `/main.journal` starts with `/`, so it depends on \
             which folder Reporter opens"
        ),
        "{stdout}"
    );
    assert!(stdout.contains("1 warning"), "{stdout}");
}

/// The program is started again as the helper that locks protected books after
/// the app has gone. It must do that and nothing else: not refuse the hidden
/// argument, and not open a window.
#[test]
fn the_locking_helper_runs_before_anything_else() {
    let output = reporter()
        .arg(ledgeline_shell::locked_books::HELPER_ARG)
        .arg(Path::new(env!("CARGO_TARGET_TMPDIR")).join("no-such-books/x.lease"))
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.success(), cfg!(target_os = "macos"));
    let said = [output.stdout, output.stderr].concat();
    assert_eq!(String::from_utf8_lossy(&said), "");
}
