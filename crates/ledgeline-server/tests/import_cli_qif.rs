//! `ledgeline import` against a QIF file: the same CLI
//! branch the QuickBooks Journal import takes (`cli_import_qb_journal`),
//! chosen by the file's name and content. Spawns the real binary, as
//! `import_cli_qb_journal.rs` does; nothing here shells out to hledger.

mod common;

use common::fixtures_dir;
use std::path::PathBuf;
use std::process::{Command, Output};
use tempfile::TempDir;

const OPENING: &str = "2026-01-01 opening balances\n\
                       \x20   assets:bank:checking   $1000.00\n\
                       \x20   equity:opening\n";

/// Plain aliases for every source name `transfers.qif` uses.
const ALIASES: &str = "alias Checking = assets:bank:checking\n\
                       alias Savings = assets:bank:savings\n\
                       alias Visa = liabilities:visa\n\
                       alias Equity:Opening Balances = equity:opening\n\
                       alias Bank Charges = expenses:bank\n";

struct Tree {
    dir: TempDir,
    config: TempDir,
}

impl Tree {
    fn write(journal: &str) -> Self {
        let dir = TempDir::new().expect("temp dir");
        std::fs::write(dir.path().join("main.journal"), journal).expect("write journal");
        Self {
            dir,
            config: TempDir::new().expect("config dir"),
        }
    }

    fn journal_text(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("main.journal")).expect("journal readable")
    }

    fn import(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ledgeline"))
            .arg("import")
            .args(args)
            .current_dir(self.dir.path())
            .env("LEDGELINE_CONFIG_DIR", self.config.path())
            .env("LEDGELINE_IGNORE_USER_HLEDGER_CONF", "1")
            .output()
            .expect("the ledgeline binary runs")
    }
}

fn fixture(name: &str) -> PathBuf {
    fixtures_dir().join("import/qif").join(name)
}

fn transcript(output: &Output) -> String {
    format!(
        "exit {:?}\n--- stdout ---\n{}\n--- stderr ---\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

fn input() -> String {
    fixture("transfers.qif")
        .to_str()
        .expect("utf-8 path")
        .to_string()
}

#[test]
fn a_qif_file_is_imported_and_a_second_run_writes_nothing() {
    let tree = Tree::write(&format!("{ALIASES}\n{OPENING}"));
    let output = tree.import(&["-i", &input(), "-j", "main.journal"]);
    assert!(output.status.success(), "{}", transcript(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("4 transactions"), "{stdout}");
    assert!(stdout.contains("appended 4 transactions"), "{stdout}");

    let text = tree.journal_text();
    assert!(text.contains("id: qif-"), "{text}");
    assert!(text.contains("assets:bank:savings"), "{text}");
    assert!(text.contains("* Monthly savings"), "{text}");

    let again = tree.import(&["-i", &input(), "-j", "main.journal"]);
    assert!(again.status.success(), "{}", transcript(&again));
    let stdout = String::from_utf8_lossy(&again.stdout);
    assert!(stdout.contains("0 new, 4 already imported"), "{stdout}");
    assert_eq!(tree.journal_text(), text, "the re-run wrote nothing");
}

#[test]
fn unmapped_qif_accounts_are_named_and_nothing_is_written() {
    let tree = Tree::write(OPENING);
    let output = tree.import(&["-i", &input(), "-j", "main.journal"]);
    assert!(!output.status.success(), "{}", transcript(&output));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("these QIF accounts have no matching alias"),
        "{stderr}"
    );
    assert!(stderr.contains("Checking"), "{stderr}");
    assert_eq!(tree.journal_text(), OPENING);
}

#[test]
fn csv_flags_are_refused_for_a_qif_export() {
    let tree = Tree::write(&format!("{ALIASES}\n{OPENING}"));
    let output = tree.import(&[
        "-i",
        &input(),
        "-j",
        "main.journal",
        "-o",
        "bank.csv",
        "-r",
        "bank.csv.rules",
    ]);
    assert!(!output.status.success(), "{}", transcript(&output));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("not used for a QIF export"), "{stderr}");
}

#[test]
fn a_dry_run_reports_and_writes_nothing() {
    let tree = Tree::write(&format!("{ALIASES}\n{OPENING}"));
    let before = tree.journal_text();
    let output = tree.import(&["-i", &input(), "-j", "main.journal", "--dry-run"]);
    assert!(output.status.success(), "{}", transcript(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("4 new"), "{stdout}");
    assert!(stdout.contains("Nothing was written"), "{stdout}");
    assert_eq!(tree.journal_text(), before);
}

const TWO_BAD: &str = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
    D1/13/26\nT-5\nPHarbor Cafe\nLBank Charges\n^\n\
    T-41.10\nPHardware\u{1b}[31m\nLHome\n^\n\
    D1/14/26\nT1O.00\nPKiosk\nLBank Charges\n^\n";

/// `line` of the run's output for the two records of [`TWO_BAD`].
const LISTED: &str = "  line 11, Checking: no date\n\
    \x20     T-41.10\n\
    \x20     PHardware [31m\n\
    \x20     LHome\n\
    \x20 line 16, Checking: \"1O.00\" isn't an amount\n\
    \x20     D1/14/26\n\
    \x20     T1O.00\n";

#[test]
fn a_file_with_bad_records_is_refused_with_all_of_them() {
    let tree = Tree::write(&format!("{ALIASES}\n{OPENING}"));
    std::fs::write(tree.dir.path().join("books.qif"), TWO_BAD).expect("write qif");
    let before = tree.journal_text();
    for extra in [&[][..], &["--dry-run"]] {
        let args = [&["-i", "books.qif", "-j", "main.journal"], extra].concat();
        let output = tree.import(&args);
        assert!(!output.status.success(), "{}", transcript(&output));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("2 records in this file can't be read, so nothing was written:"),
            "{stderr}"
        );
        assert!(stderr.contains(LISTED), "{stderr}");
        assert!(stderr.contains("--skip-problems"), "{stderr}");
        assert_eq!(tree.journal_text(), before);
    }
}

#[test]
fn skip_problems_imports_the_rest_and_says_what_it_left_out() {
    let tree = Tree::write(&format!("{ALIASES}\n{OPENING}"));
    std::fs::write(tree.dir.path().join("books.qif"), TWO_BAD).expect("write qif");
    let output = tree.import(&["-i", "books.qif", "-j", "main.journal", "--skip-problems"]);
    assert!(output.status.success(), "{}", transcript(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("left out 2 records that can't be read:\n{LISTED}")),
        "{stdout}"
    );
    assert!(stdout.contains("appended 1 transaction "), "{stdout}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(" --skip-problems"), "echoed: {stderr}");
    assert!(tree.journal_text().contains("Harbor Cafe"));
}

#[test]
fn what_the_file_says_is_reconciled_is_told_before_and_after() {
    let journal = format!("commodity $1000.00\n{ALIASES}");
    let tree = Tree::write(&journal);
    let books = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
        D1/12/26\nT800\nCX\nPDeposit\nLBank Charges\n^\n\
        D1/13/26\nT-5\nPHarbor Cafe\nLBank Charges\n^\n";
    std::fs::write(tree.dir.path().join("books.qif"), books).expect("write qif");
    let line = "Checking: reconciled in the QIF file through Jan 12, 2026, balance $800.00. \
                Does that match your last statement?\n";
    let args = ["-i", "books.qif", "-j", "main.journal"];
    let dry = tree.import(&[&args[..], &["--dry-run"]].concat());
    let stdout = String::from_utf8_lossy(&dry.stdout);
    assert!(stdout.contains(line), "{}", transcript(&dry));
    assert_eq!(tree.journal_text(), journal);

    let done = tree.import(&args);
    let stdout = String::from_utf8_lossy(&done.stdout);
    assert!(stdout.contains(line), "{}", transcript(&done));
    let text = tree.journal_text();
    assert!(text.contains("statement:800.00, from-import:\n"), "{text}");

    let again = tree.import(&args);
    let stdout = String::from_utf8_lossy(&again.stdout);
    assert!(!stdout.contains("reconciled"), "{}", transcript(&again));
    assert_eq!(tree.journal_text(), text);
}

/// Run the import of `books` twice, first with `--dry-run`: both fail, and the
/// first with what the second says.
fn both_refuse(tree: &Tree, books: &str, more: &[&str]) -> String {
    std::fs::write(tree.dir.path().join("books.qif"), books).expect("write qif");
    let before = tree.journal_text();
    let args = [&["-i", "books.qif", "-j", "main.journal"], more].concat();
    let dry = tree.import(&[&args[..], &["--dry-run"]].concat());
    assert!(!dry.status.success(), "{}", transcript(&dry));
    let real = tree.import(&args);
    assert!(!real.status.success(), "{}", transcript(&real));
    // Without log lines: each starts with the time. CI's Linux sandbox has no
    // CA certificates, and a warning says so at every run.
    let said = |output: &Output| -> String {
        String::from_utf8_lossy(&output.stderr)
            .lines()
            .filter(|line| !line.contains("Z  WARN "))
            .map(|line| format!("{line}\n"))
            .collect()
    };
    assert_eq!(said(&dry), said(&real));
    assert_eq!(tree.journal_text(), before);
    said(&dry)
}

#[test]
fn a_dry_run_fails_where_the_import_would_be_refused() {
    let books =
        "!Account\nNChecking\nTBank\n^\n!Type:Bank\nD1/5/26\nT-12.50\nPLate\nLBank Charges\n^\n";
    for typed in [
        "assets:bank:checking  $0.00 = $1000.00",
        "assets:bank:checking   = $1000.00",
    ] {
        let tree = Tree::write(&format!(
            "{ALIASES}\n{OPENING}\n2026-03-31 Quarter end\n    {typed}\n"
        ));
        let said = both_refuse(&tree, books, &[]);
        assert!(
            said.contains(
                "Your journal says assets:bank:checking holds $1000.00 on Mar 31, 2026, and with \
                 these entries it would hold $987.50, so nothing was imported."
            ),
            "{said}"
        );
    }
}

#[test]
fn a_dry_run_fails_where_the_import_would_ask() {
    let books = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
        D1/12/26\nT800\nCX\nPDeposit\nLBank Charges\n^\n";
    let tree = Tree::write(&format!("commodity $1000.00\n{ALIASES}"));
    std::fs::write(tree.dir.path().join("books.qif"), books).expect("write qif");
    let first = tree.import(&["-i", "books.qif", "-j", "main.journal"]);
    assert!(first.status.success(), "{}", transcript(&first));
    // A statement a person reconciled, with another amount on it.
    let theirs = tree
        .journal_text()
        .replace(", from-import:", "")
        .replace("800", "790");
    let tree = Tree::write(&theirs);
    let said = both_refuse(&tree, books, &["--update-changed"]);
    assert!(
        said.contains(
            "it won't match its statement until you have put it right. Nothing was written. Give \
             --into-reconciled to import anyway."
        ),
        "{said}"
    );
    let dry = [
        "-i",
        "books.qif",
        "-j",
        "main.journal",
        "--update-changed",
        "--into-reconciled",
        "--dry-run",
    ];
    let dry = tree.import(&dry);
    assert!(dry.status.success(), "{}", transcript(&dry));
    assert_eq!(tree.journal_text(), theirs);
}

/// Books an earlier import of `transfers.qif` left without one of its notes.
fn imported() -> Tree {
    let tree = Tree::write(&format!("{ALIASES}\n{OPENING}"));
    let output = tree.import(&["-i", &input(), "-j", "main.journal", "--strict"]);
    assert!(output.status.success(), "{}", transcript(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("in the file, counted from its own lines:"),
        "{stdout}"
    );
    assert!(
        stdout.contains("4 transactions: all in the books"),
        "{stdout}"
    );
    assert!(!stdout.contains("missing"), "{stdout}");
    tree
}

/// Every record is in the books, and two accounts have another balance than they do
/// in the app the file is from.
#[test]
fn a_balance_that_differs_is_named_and_strict_refuses_it() {
    let register = |name: &str, date: &str, amount: &str, other: &str| {
        format!(
            "!Account\nN{name}\nTBank\n^\n!Type:Bank\nD{date}\nT{amount}\nPMoved\nL[{other}]\n^\n"
        )
    };
    let file = [
        register("Checking", "1/5/26", "-200.00", "Savings"),
        register("Savings", "3/9/26", "200.00", "Checking"),
    ];
    let journal = "commodity $1000.00\nalias Checking = assets:checking\n\
                   alias Savings = assets:savings\n";
    let tree = Tree::write(journal);
    std::fs::write(tree.dir.path().join("moved.qif"), file.concat()).expect("write");
    let args = ["-i", "moved.qif", "-j", "main.journal"];
    let output = tree.import(&[&args[..], &["--strict"]].concat());
    assert!(!output.status.success(), "{}", transcript(&output));
    assert_eq!(tree.journal_text(), journal);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let said = "$200.00 less than in the app it came from. 1 transfer is in it twice";
    assert!(
        stderr.contains(&format!("Checking will show {said}")),
        "{stderr}"
    );
    assert!(
        stderr.contains("line 16 (3/9/26, Moved): $-200.00"),
        "{stderr}"
    );

    let output = tree.import(&args);
    assert!(output.status.success(), "{}", transcript(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("Checking shows {said}")),
        "{stdout}"
    );
}

#[test]
fn what_is_missing_is_named_and_strict_refuses_it() {
    let file = "!Account\nNChecking\nTBank\n^\n!Type:Bank\n\
                D1/5/26\nT-3\nPHarbor Cafe\nMtwo coffees\nN7\nLBank Charges\n^\n";
    let tree = imported();
    std::fs::write(tree.dir.path().join("cafe.qif"), file).expect("write");
    let run = |more: &[&str]| {
        let args = [&["-i", "cafe.qif", "-j", "main.journal"], more].concat();
        tree.import(&args)
    };
    assert!(run(&["--strict"]).status.success());
    let without = tree.journal_text().replace("two coffees", "");
    std::fs::write(tree.dir.path().join("main.journal"), &without).expect("write");

    let output = run(&[]);
    assert!(output.status.success(), "{}", transcript(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let named = "line 9 (1/5/26, Harbor Cafe): note \"two coffees\"";
    assert!(stdout.contains(named), "{stdout}");
    assert!(stdout.contains("imported before"), "{stdout}");

    for more in [&["--strict"][..], &["--strict", "--dry-run"]] {
        let output = run(more);
        assert!(!output.status.success(), "{}", transcript(&output));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("nothing was written"), "{stderr}");
        assert!(stderr.contains(named), "{stderr}");
    }
    assert_eq!(tree.journal_text(), without);

    // Asked to, it adds the note to the entry it has, and is then complete.
    let output = run(&["--fill-details", "--dry-run", "--strict"]);
    assert!(output.status.success(), "{}", transcript(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("1 note would be added to 1 entry"),
        "{stdout}"
    );
    assert_eq!(tree.journal_text(), without);
    let output = run(&["--fill-details", "--strict"]);
    assert!(output.status.success(), "{}", transcript(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("1 note added to 1 entry"), "{stdout}");
    let filled = tree.journal_text();
    assert!(filled.contains("two coffees"), "{filled}");
    let output = run(&["--fill-details"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("nothing is missing"), "{stdout}");
    assert_eq!(tree.journal_text(), filled);
}
