//! Where the native import writes each amount's commodity symbol, and in
//! which number style: as `hledger import` writes the same statement into
//! the same journal ([`engine::WriteStyle`]).
//!
//! Each directory in `fixtures/import/written-style/` holds a target journal,
//! a statement with its rules, and `hledger-import.txt`: what
//! `hledger import --dry-run` wrote for them (`capture.sh` recaptures it).
//!
//! Most statements here exchange one commodity for another. hledger main
//! (2.0.99, at 3d2cce8e5) infers such a conversion's cost but writes the two
//! amounts alone, so core's text is compared in that form
//! ([`ImpliedCosts::Implicit`]). The cost core writes by default is held to
//! hledger's read in `tests/import_written_costs.rs`.
//!
//! Always on: core's text for each case, line by line, against hledger's
//! (alignment aside), and core's read of the journal with that text appended
//! against core's read of the statement.
//! `LEDGELINE_HLEDGER_ORACLE_CHECK=1` also runs hledger (`$LEDGELINE_HLEDGER`,
//! else `hledger` on `PATH`): its import of each case against the captured
//! text, and its read of the journal with core's text appended against its
//! read of the statement, exactly.
//!
//! A case with `ledgeline-import.txt` is one where core departs from
//! hledger's text on purpose; core's text must match that file and differ
//! from hledger's:
//!
//! - `decimal-mark-directive`, `default-commodity`: hledger writes `$` with
//!   a decimal point into a journal it then reads `$` amounts with a decimal
//!   comma (a `decimal-mark ,` directive; a `D` directive styled `1.000,00`),
//!   so its own import reads back 100 times too big. Core writes the mark
//!   the journal is read with ([`engine::WriteStyle`]).
//! - `statement-groups`: digit groups written in the statement itself
//!   (`EUR2,300.00`) for a commodity the journal doesn't use. hledger keeps
//!   them; core's rules engine reads statement amounts without their groups,
//!   so core writes `2300.00 EUR`, the same number.

mod common;

use ledgeline_core::import::engine::{self, ImpliedCosts, WriteStyle};
use ledgeline_core::oracle::{
    self, CanonTransaction, Difference, Tolerance, compare, compare_with,
};
use ledgeline_core::parse::parse_journal;
use ledgeline_core::rules::exec;
use ledgeline_core::{implied_costs, pipeline};
use std::path::{Path, PathBuf};
use std::process::Command;

const OPT_IN: &str = "LEDGELINE_HLEDGER_ORACLE_CHECK";

/// One case: its directory and its target journal's text.
struct Case {
    name: String,
    dir: PathBuf,
    target: String,
}

impl Case {
    fn csv(&self) -> PathBuf {
        self.dir.join("statement.csv")
    }

    fn rules(&self) -> PathBuf {
        self.dir.join("statement.csv.rules")
    }

    /// The statement as core's import engine writes it for the target, with
    /// conversions left implicit as `hledger import` writes them.
    fn written(&self) -> String {
        let conversion = exec::convert_file(&self.csv(), &self.rules()).expect("converts");
        let target = parse_journal(&self.target, "target.journal").expect("the target parses");
        engine::render_entries(
            &conversion.journal.transactions,
            &WriteStyle::of(&target),
            ImpliedCosts::Implicit,
        )
    }

    /// The target journal with `text` appended, as an import appends it.
    fn appended(&self, text: &str) -> String {
        format!("{}\n{text}", self.target)
    }

    /// How many entries the target holds before the import.
    fn existing(&self) -> usize {
        parse_journal(&self.target, "target.journal")
            .expect("the target parses")
            .transactions
            .len()
    }
}

fn cases() -> Vec<Case> {
    let root = common::fixtures_dir().join("import/written-style");
    let mut cases: Vec<Case> = std::fs::read_dir(&root)
        .expect("the cases directory exists")
        .map(|entry| entry.expect("reads the directory").path())
        .filter(|path| path.is_dir())
        .map(|dir| Case {
            name: dir
                .file_name()
                .expect("named")
                .to_string_lossy()
                .into_owned(),
            target: std::fs::read_to_string(dir.join("target.journal")).expect("reads the target"),
            dir,
        })
        .collect();
    cases.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(cases.len() >= 15, "found only {} cases", cases.len());
    cases
}

/// Journal text line by line with hledger's alignment taken out: each
/// posting as its account, two spaces, and its amount with single spaces.
/// The amount's own spacing (`EUR 925,50`, `"AB C"`) is kept.
fn normalized(text: &str) -> Vec<String> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            if !line.starts_with(' ') {
                return line.trim_end().to_string();
            }
            let line = line.trim();
            match line.split_once("  ") {
                Some((account, amount)) => format!(
                    "    {account}  {}",
                    amount.split_whitespace().collect::<Vec<_>>().join(" ")
                ),
                None => format!("    {line}"),
            }
        })
        .collect()
}

fn report(what: &str, diffs: &[Difference]) {
    assert!(
        diffs.is_empty(),
        "{what}: {} difference(s)\n{}",
        diffs.len(),
        diffs
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// Core's read of the entries `text` appends to the case's target.
fn core_read_appended(case: &Case, text: &str) -> Vec<CanonTransaction> {
    let raw =
        parse_journal(&case.appended(text), "written.journal").expect("the written journal parses");
    let mut read = oracle::from_journal(&pipeline::processed_journal(&raw, false));
    read.drain(..case.existing());
    read
}

#[test]
fn the_symbol_and_number_are_written_as_hledger_imports_them() {
    for case in cases() {
        let golden = std::fs::read_to_string(case.dir.join("hledger-import.txt"))
            .expect("the captured import exists");
        let written = case.written();
        let departure = std::fs::read_to_string(case.dir.join("ledgeline-import.txt")).ok();
        if let Some(departure) = &departure {
            assert_ne!(
                normalized(departure),
                normalized(&golden),
                "{}: hledger now writes what core does; delete ledgeline-import.txt",
                case.name
            );
        }
        let expected = departure.as_ref().unwrap_or(&golden);
        assert_eq!(
            normalized(&written),
            normalized(expected),
            "{}: core wrote\n{written}\nexpected\n{expected}",
            case.name
        );
    }
}

#[test]
fn the_written_entries_read_back_as_the_statement() {
    for case in cases() {
        let statement = oracle::from_journal(&implied_costs::apply_journal(
            &exec::convert_file(&case.csv(), &case.rules())
                .expect("converts")
                .journal,
        ));
        report(
            &format!("{}: core", case.name),
            &compare(&statement, &core_read_appended(&case, &case.written())),
        );
    }
}

fn hledger_binary() -> PathBuf {
    std::env::var_os("LEDGELINE_HLEDGER")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("hledger"), PathBuf::from)
}

/// hledger with a scrubbed environment, `--no-conf`, reading `file`.
fn hledger(file: &Path) -> Command {
    let mut command = Command::new(hledger_binary());
    command.env_clear().arg("--no-conf");
    for var in ["PATH", "HOME", "TMPDIR", "SYSTEMROOT"] {
        if let Some(value) = std::env::var_os(var) {
            command.env(var, value);
        }
    }
    command.env("LC_ALL", "C.UTF-8").env("LANG", "C.UTF-8");
    command.arg("-f").arg(file);
    command
}

fn run(mut command: Command, what: &str) -> String {
    let output = command.output().expect("hledger runs");
    assert!(
        output.status.success(),
        "hledger refused {what}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn live_hledger_imports_as_captured_and_reads_the_written_entries() {
    if std::env::var_os(OPT_IN).is_none() {
        eprintln!("skipped: set {OPT_IN}=1 to run hledger");
        return;
    }
    for case in cases() {
        let scratch = tempfile::tempdir().expect("tempdir");
        let target = scratch.path().join("target.journal");
        let csv = scratch.path().join("statement.csv");
        let rules = scratch.path().join("statement.csv.rules");
        std::fs::write(&target, &case.target).expect("writes the target");
        std::fs::copy(case.csv(), &csv).expect("copies the statement");
        std::fs::copy(case.rules(), &rules).expect("copies the rules");

        // hledger's import today, against the captured one.
        let mut import = hledger(&target);
        import.args(["import", "--dry-run"]).arg(&csv);
        let imported = run(import, &case.name);
        let golden = std::fs::read_to_string(case.dir.join("hledger-import.txt"))
            .expect("the captured import exists");
        assert_eq!(
            normalized(&imported),
            normalized(&golden),
            "{}: hledger's import changed; rerun capture.sh",
            case.name
        );

        // hledger's read of core's text, against its read of the statement.
        let mut statement = hledger(&csv);
        statement
            .arg("--rules")
            .arg(&rules)
            .args(["print", "-O", "json"]);
        let statement = oracle::from_hledger_print(&run(statement, &case.name)).expect("decodes");
        let written = scratch.path().join("written.journal");
        std::fs::write(&written, case.appended(&case.written())).expect("writes");
        let mut read = hledger(&written);
        read.args(["print", "-O", "json"]);
        let mut read = oracle::from_hledger_print(&run(read, &format!("{} written", case.name)))
            .expect("decodes");
        read.drain(..case.existing());
        report(
            &format!("{}: hledger", case.name),
            &compare_with(&statement, &read, Tolerance::Exact),
        );
    }
}
