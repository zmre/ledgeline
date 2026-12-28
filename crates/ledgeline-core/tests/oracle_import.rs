//! The CSV-import oracle: every case in `fixtures/oracle/import/cases.toml`
//! against hledger's committed answer.
//!
//! # Always on (no hledger needed)
//!
//! Each golden is decoded and canonicalised, must compare equal to itself,
//! and is then put to the native import engine through [`native_import`] (and
//! [`native_dedup`] for the overlap cases). A hook that answers `None` has no
//! engine yet, and its cases count as **pending**: the summary says how many,
//! and only a failing case fails the test. A dedup case also checks that core
//! reads hledger's dry-run text as the same transactions hledger's JSON has.
//!
//! # Live (opt-in)
//!
//! `LEDGELINE_HLEDGER_ORACLE_CHECK=1` re-runs hledger (`$LEDGELINE_HLEDGER`,
//! else `hledger` on PATH) on every case and compares its answer with the
//! committed golden under the same rule, except that quantities must be
//! exactly equal ([`Tolerance::Exact`]): after an hledger bump this is what
//! says the goldens are stale. Regenerate them with
//! `scripts/gen-import-corpus.sh` and review the diff.
//!
//! A case with `branch = "..."` uses rules only an unreleased hledger branch
//! reads. The live check runs those on `$LEDGELINE_HLEDGER_BRANCH`, an
//! hledger built from that branch, and skips them when it isn't set.
//!
//! Warnings hledger printed for a case it accepted (`hledger.warnings`) are
//! compared too: the engine must give the same ones, as text, in any order.
//!
//! See docs/development/oracle.md.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use ledgeline_core::oracle::{
    self, CanonTransaction, Difference, Tolerance, compare_with, from_hledger_print,
};
use ledgeline_core::rules::exec;

/// The environment variable that opts in to the live hledger comparison.
const OPT_IN: &str = "LEDGELINE_HLEDGER_ORACLE_CHECK";

/// Whether a difference that is only about order (transactions or
/// postings) fails a case. It does: order is part of hledger's answer. The
/// comparator reports it as its own "order only" kind, so such failures are
/// easy to triage.
const ORDER_ONLY_FAILS: bool = true;

// ---------------------------------------------------------------------------
// The engine hooks: the one place a native engine plugs in
// ---------------------------------------------------------------------------

/// The native CSV rules engine: the transactions `rules` makes of `csv`, or
/// its refusal. `None` while there is no engine, which makes every case
/// pending.
///
/// The engine is [`ledgeline_core::rules::exec`].
#[allow(clippy::unnecessary_wraps)]
fn native_import(csv: &Path, rules: &Path) -> Option<Result<Imported, String>> {
    Some(
        exec::convert_file(csv, rules)
            // hledger's JSON shows the entries as it reads them, with the
            // conversion costs it infers.
            .map(|conversion| Imported {
                transactions: oracle::from_journal(&ledgeline_core::implied_costs::apply_journal(
                    &conversion.journal,
                )),
                warnings: conversion.warnings,
            })
            .map_err(|e| e.to_string()),
    )
}

/// What a native engine made of one case.
struct Imported {
    transactions: Vec<CanonTransaction>,
    /// Its warnings, without hledger's `Warning: FILE:` prefix.
    warnings: Vec<String>,
}

/// Cases where the native engine and hledger knowingly differ, each with
/// its root cause. They are reported, and don't fail the run; one that
/// starts passing is reported too, so the list can shrink.
const KNOWN_DIFFERENCES: &[(&str, &str)] = &[];

/// Refusals where the native engine names a different rules line than
/// hledger does, on purpose, each with why. See [`refused_at`].
const ERROR_LINE_DIFFERENCES: &[(&str, &str)] = &[(
    "feature-inline-regex-flag",
    "hledger reports a regular expression it can't use at the line after its matcher, where \
     its parser noticed; ours names the matcher's own line",
)];

/// What a native engine's overlap detection did over two downloads of one
/// account (`bank.csv`): the state after catching up on `old`, the
/// transactions an import of `new` proposes, and the state after it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
struct DedupOutcome {
    catchup: State,
    proposed: Vec<CanonTransaction>,
    import: State,
}

/// hledger's import state files for `bank.csv`, as text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct State {
    /// `.latest.bank.csv`.
    latest: Option<String>,
    /// `.seen.bank.csv` (`dedup uid`).
    seen: Option<String>,
}

/// The native overlap detection: `hledger import --catchup old.csv`, then
/// `hledger import new.csv`, done with [`exec::dedup`]'s functions.
#[allow(clippy::unnecessary_wraps)]
fn native_dedup(dedup: &Dedup) -> Option<Result<DedupOutcome, String>> {
    Some(dedup_run(dedup).map_err(|e| e.to_string()))
}

fn dedup_run(case: &Dedup) -> Result<DedupOutcome, exec::ExecError> {
    use exec::dedup;
    let state = |s: dedup::State| State {
        latest: s.latest,
        seen: s.seen,
    };
    // Catching up reads every transaction and saves the state.
    let first = exec::convert_file(&case.old, &case.old_rules)?;
    let catchup = dedup::after(&first, &dedup::State::default());
    let second = exec::convert_file(&case.new, &case.rules)?;
    let fresh = dedup::fresh(&second, &catchup);
    let import = dedup::after(&second, &catchup);
    let proposed = oracle::from_journal(&second.journal)
        .into_iter()
        .zip(&fresh)
        .filter(|(_, fresh)| **fresh)
        .map(|(t, _)| t)
        .collect();
    Ok(DedupOutcome {
        catchup: state(catchup),
        proposed,
        import: state(import),
    })
}

// ---------------------------------------------------------------------------
// The manifest
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Case {
    name: String,
    csv: PathBuf,
    rules: PathBuf,
    error: bool,
    /// The unreleased hledger branch whose rules the case uses.
    branch: Option<String>,
}

#[derive(Debug, Clone)]
struct Dedup {
    name: String,
    old: PathBuf,
    new: PathBuf,
    /// The rules the old CSV is caught up with; `rules` unless the case
    /// changes how overlap is found.
    old_rules: PathBuf,
    rules: PathBuf,
}

fn repo() -> PathBuf {
    common::fixtures_dir()
        .parent()
        .expect("fixtures has a parent")
        .to_path_buf()
}

fn oracle_dir() -> PathBuf {
    common::fixtures_dir().join("oracle/import")
}

fn golden_dir(name: &str) -> PathBuf {
    oracle_dir().join("golden").join(name)
}

fn manifest() -> toml_edit::DocumentMut {
    let path = oracle_dir().join("cases.toml");
    std::fs::read_to_string(&path)
        .expect("cases.toml readable")
        .parse()
        .expect("cases.toml is TOML")
}

fn entries<'a>(doc: &'a toml_edit::DocumentMut, table: &str) -> Vec<&'a toml_edit::Table> {
    doc.get(table)
        .and_then(toml_edit::Item::as_array_of_tables)
        .map(|tables| tables.iter().collect())
        .unwrap_or_default()
}

fn text(table: &toml_edit::Table, key: &str) -> Option<String> {
    table.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

fn required(table: &toml_edit::Table, key: &str) -> String {
    text(table, key).unwrap_or_else(|| panic!("a manifest entry has no {key}: {table}"))
}

fn cases() -> Vec<Case> {
    let doc = manifest();
    entries(&doc, "case")
        .into_iter()
        .map(|t| Case {
            name: required(t, "name"),
            csv: repo().join(required(t, "csv")),
            rules: repo().join(required(t, "rules")),
            error: text(t, "expect").is_some_and(|e| e == "error"),
            branch: text(t, "branch"),
        })
        .collect()
}

fn dedups() -> Vec<Dedup> {
    let doc = manifest();
    entries(&doc, "dedup")
        .into_iter()
        .map(|t| Dedup {
            name: required(t, "name"),
            old: repo().join(required(t, "old")),
            new: repo().join(required(t, "new")),
            old_rules: repo().join(text(t, "old_rules").unwrap_or_else(|| required(t, "rules"))),
            rules: repo().join(required(t, "rules")),
        })
        .collect()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn golden(name: &str) -> Vec<CanonTransaction> {
    let path = golden_dir(name).join("hledger.json");
    from_hledger_print(&read(&path)).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// For a case hledger refuses at a line of the rules file, whether the
/// native engine's refusal names that line too: `Some` problem when not.
fn refused_at(case: &Case, ours: &str) -> Option<String> {
    if ERROR_LINE_DIFFERENCES
        .iter()
        .any(|(name, _)| *name == case.name)
    {
        return None;
    }
    let stderr = read(&golden_dir(&case.name).join("hledger.stderr"));
    let rules = case.rules.file_name()?.to_str()?;
    let line = |text: &str| -> Option<u32> {
        let at = text.find(&format!("{rules}:"))? + rules.len() + 1;
        let digits: String = text[at..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        digits.parse().ok()
    };
    let expected = line(stderr.lines().next()?)?;
    match line(ours) {
        Some(found) if found == expected => None,
        _ => Some(format!(
            "case {}: hledger refuses it at line {expected} of the rules; ours: {ours}",
            case.name
        )),
    }
}

/// The warnings hledger printed for a case it accepted, without their
/// `Warning: FILE: ` prefix, sorted. A line not starting `Warning: ` goes on
/// with the warning before it.
fn golden_warnings(name: &str) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(golden_dir(name).join("hledger.warnings")) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        match (line.strip_prefix("Warning: "), out.last_mut()) {
            // The file name is the first `: `-separated piece.
            (Some(line), _) => out.push(
                line.split_once(": ")
                    .map_or(line, |(_, message)| message)
                    .to_string(),
            ),
            (None, Some(last)) => {
                last.push('\n');
                last.push_str(line);
            }
            (None, None) => {}
        }
    }
    out.sort();
    out
}

fn golden_state(name: &str, step: &str) -> State {
    let file =
        |kind: &str| std::fs::read_to_string(golden_dir(name).join(format!("{step}.{kind}"))).ok();
    State {
        latest: file("latest"),
        seen: file("seen"),
    }
}

fn golden_dedup(name: &str) -> DedupOutcome {
    let path = golden_dir(name).join("proposed.json");
    DedupOutcome {
        catchup: golden_state(name, "catchup"),
        proposed: from_hledger_print(&read(&path))
            .unwrap_or_else(|e| panic!("{}: {e}", path.display())),
        import: golden_state(name, "import"),
    }
}

// ---------------------------------------------------------------------------
// Verdicts
// ---------------------------------------------------------------------------

/// What one case came to.
enum Verdict {
    Pass,
    Pending,
    Fail(String),
}

fn failing(diffs: &[Difference]) -> bool {
    diffs
        .iter()
        .any(|d| ORDER_ONLY_FAILS || !d.field.is_order_only())
}

fn report(case: &str, diffs: &[Difference]) -> String {
    let lines: Vec<String> = diffs.iter().map(|d| format!("    {d}")).collect();
    format!(
        "case {case}: {} difference(s)\n{}",
        diffs.len(),
        lines.join("\n")
    )
}

fn state_diffs(case: &str, step: &str, expected: &State, actual: &State) -> Vec<String> {
    let mut out = Vec::new();
    if expected.latest != actual.latest {
        out.push(format!(
            "case {case}: .latest after {step}: hledger {:?} | ours {:?}",
            expected.latest, actual.latest
        ));
    }
    if expected.seen != actual.seen {
        out.push(format!(
            "case {case}: .seen after {step}: hledger {:?} | ours {:?}",
            expected.seen, actual.seen
        ));
    }
    out
}

fn dedup_problems(
    case: &str,
    expected: &DedupOutcome,
    actual: &DedupOutcome,
    tolerance: Tolerance,
) -> Vec<String> {
    let mut problems = state_diffs(case, "catchup", &expected.catchup, &actual.catchup);
    let diffs = compare_with(&expected.proposed, &actual.proposed, tolerance);
    if failing(&diffs) {
        problems.push(report(&format!("{case} (proposed)"), &diffs));
    }
    problems.extend(state_diffs(
        case,
        "import",
        &expected.import,
        &actual.import,
    ));
    problems
}

fn summarize(what: &str, verdicts: &[(String, Verdict)]) {
    let count = |f: fn(&Verdict) -> bool| verdicts.iter().filter(|(_, v)| f(v)).count();
    let pending = count(|v| matches!(v, Verdict::Pending));
    let passing = count(|v| matches!(v, Verdict::Pass));
    let failures: Vec<&str> = verdicts
        .iter()
        .filter_map(|(_, v)| match v {
            Verdict::Fail(message) => Some(message.as_str()),
            _ => None,
        })
        .collect();
    eprintln!(
        "{what}: {pending} pending, {passing} passing, {} failing",
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

// ---------------------------------------------------------------------------
// Always-on tests
// ---------------------------------------------------------------------------

#[test]
fn every_case_has_its_golden_and_canonicalises() {
    let cases = cases();
    assert!(cases.len() >= 150, "the corpus shrank to {}", cases.len());
    for case in &cases {
        assert!(
            case.csv.is_file(),
            "{}: no {}",
            case.name,
            case.csv.display()
        );
        assert!(
            case.rules.is_file(),
            "{}: no {}",
            case.name,
            case.rules.display()
        );
        if case.error {
            let stderr = read(&golden_dir(&case.name).join("hledger.stderr"));
            assert!(
                !stderr.trim().is_empty(),
                "{}: empty stderr golden",
                case.name
            );
            continue;
        }
        // No transactions is a real answer (a rules file that skips every
        // record), so only decoding and self-equality are required.
        let transactions = golden(&case.name);
        assert_eq!(
            compare_with(&transactions, &transactions, Tolerance::Exact),
            Vec::new(),
            "{}: a golden must equal itself",
            case.name
        );
    }
    let dedups = dedups();
    assert!(!dedups.is_empty(), "no dedup cases");
    for dedup in &dedups {
        let outcome = golden_dedup(&dedup.name);
        // Nothing new is an answer worth checking only for what it leaves
        // alone: the state files.
        assert!(
            !outcome.proposed.is_empty() || outcome.import == outcome.catchup,
            "{}: proposes nothing",
            dedup.name
        );
        assert!(
            outcome.catchup.latest.is_some() || outcome.catchup.seen.is_some(),
            "{}: catching up left no state",
            dedup.name
        );
    }
}

/// Core reads the dry run's journal text as the transactions the import
/// wrote: hledger's text and hledger's JSON agree through our parser.
#[test]
fn dry_run_text_parses_to_what_was_imported() {
    for dedup in dedups() {
        let text = read(&golden_dir(&dedup.name).join("dry-run.journal"));
        let parsed = ledgeline_core::parse_journal(&text, "dry-run.journal")
            .unwrap_or_else(|e| panic!("{}: {e}", dedup.name));
        let ours = ledgeline_core::oracle::from_journal(&parsed);
        let diffs = compare_with(
            &golden_dedup(&dedup.name).proposed,
            &ours,
            Tolerance::HalfDisplayUnit,
        );
        assert!(diffs.is_empty(), "{}", report(&dedup.name, &diffs));
    }
}

#[test]
fn the_native_import_engine_matches_hledger() {
    let verdicts: Vec<(String, Verdict)> = cases()
        .into_iter()
        .map(|case| {
            let verdict = match (native_import(&case.csv, &case.rules), case.error) {
                (None, _) => Verdict::Pending,
                (Some(Err(message)), true) => match refused_at(&case, &message) {
                    None => Verdict::Pass,
                    Some(problem) => Verdict::Fail(problem),
                },
                (Some(Ok(_)), true) => Verdict::Fail(format!(
                    "case {}: hledger refuses this pair and the native engine accepted it",
                    case.name
                )),
                (Some(Err(message)), false) => Verdict::Fail(format!(
                    "case {}: the native engine refused it: {message}",
                    case.name
                )),
                (Some(Ok(ours)), false) => {
                    let diffs = compare_with(
                        &golden(&case.name),
                        &ours.transactions,
                        Tolerance::HalfDisplayUnit,
                    );
                    let mut warnings = ours.warnings;
                    warnings.sort();
                    let expected = golden_warnings(&case.name);
                    if failing(&diffs) {
                        Verdict::Fail(report(&case.name, &diffs))
                    } else if warnings != expected {
                        Verdict::Fail(format!(
                            "case {}: warnings differ:\n    hledger {expected:?}\n    ours    {warnings:?}",
                            case.name
                        ))
                    } else {
                        Verdict::Pass
                    }
                }
            };
            let known = KNOWN_DIFFERENCES
                .iter()
                .find(|(name, _)| *name == case.name);
            let verdict = match (verdict, known) {
                (Verdict::Fail(message), Some((_, cause))) => {
                    eprintln!("known difference: {message}\n    root cause: {cause}\n");
                    Verdict::Pending
                }
                (Verdict::Pass, Some(_)) => {
                    eprintln!(
                        "case {} now passes: drop it from KNOWN_DIFFERENCES",
                        case.name
                    );
                    Verdict::Pass
                }
                (verdict, _) => verdict,
            };
            (case.name, verdict)
        })
        .collect();
    summarize("import oracle", &verdicts);
}

#[test]
fn native_overlap_detection_matches_hledger() {
    let verdicts: Vec<(String, Verdict)> = dedups()
        .into_iter()
        .map(|dedup| {
            let verdict = match native_dedup(&dedup) {
                None => Verdict::Pending,
                Some(Err(message)) => Verdict::Fail(format!(
                    "case {}: the native engine refused it: {message}",
                    dedup.name
                )),
                Some(Ok(ours)) => {
                    let problems = dedup_problems(
                        &dedup.name,
                        &golden_dedup(&dedup.name),
                        &ours,
                        Tolerance::HalfDisplayUnit,
                    );
                    if problems.is_empty() {
                        Verdict::Pass
                    } else {
                        Verdict::Fail(problems.join("\n"))
                    }
                }
            };
            (dedup.name, verdict)
        })
        .collect();
    summarize("dedup oracle", &verdicts);
}

// ---------------------------------------------------------------------------
// The live check
// ---------------------------------------------------------------------------

fn hledger_binary() -> PathBuf {
    std::env::var_os("LEDGELINE_HLEDGER")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("hledger"), PathBuf::from)
}

/// The hledger built from an unreleased branch, for the cases that need
/// one, if it was given.
fn branch_binary() -> Option<PathBuf> {
    std::env::var_os("LEDGELINE_HLEDGER_BRANCH")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// hledger with a scrubbed environment (no `GIT_*`, no `LEDGER_FILE`), a
/// UTF-8 locale and `--no-conf`, run from `dir`.
fn hledger(dir: &Path) -> Command {
    hledger_at(&hledger_binary(), dir)
}

/// [`hledger`], running `binary`.
fn hledger_at(binary: &Path, dir: &Path) -> Command {
    let mut command = Command::new(binary);
    command.env_clear().current_dir(dir).arg("--no-conf");
    for var in ["PATH", "HOME", "TMPDIR", "SYSTEMROOT"] {
        if let Some(value) = std::env::var_os(var) {
            command.env(var, value);
        }
    }
    command.env("LC_ALL", "C.UTF-8").env("LANG", "C.UTF-8");
    command.stdin(std::process::Stdio::null());
    command
}

fn live_version() -> String {
    let output = hledger(&repo())
        .arg("--version")
        .output()
        .expect("hledger runs");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn run_ok(command: &mut Command, what: &str) -> Result<String, String> {
    let output = command
        .output()
        .unwrap_or_else(|e| panic!("{what}: hledger: {e}"));
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "case {what}: hledger exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// The state hledger left for `bank.csv` in `dir`.
fn state_in(dir: &Path) -> State {
    State {
        latest: std::fs::read_to_string(dir.join(".latest.bank.csv")).ok(),
        seen: std::fs::read_to_string(dir.join(".seen.bank.csv")).ok(),
    }
}

fn live_dedup(dedup: &Dedup) -> Result<DedupOutcome, String> {
    let work = tempfile::tempdir().expect("tempdir");
    let dir = work.path();
    std::fs::write(dir.join("main.journal"), "").expect("journal");
    let import = |data: &Path, rules: &Path, flag: Option<&str>| {
        std::fs::copy(rules, dir.join("bank.rules")).expect("copy rules");
        std::fs::copy(data, dir.join("bank.csv")).expect("copy csv");
        let mut command = hledger(dir);
        command.args(["-I", "-f", "main.journal", "import"]);
        command.args(flag);
        command.args(["--rules", "bank.rules", "bank.csv"]);
        run_ok(&mut command, &dedup.name)
    };
    import(&dedup.old, &dedup.old_rules, Some("--catchup"))?;
    let catchup = state_in(dir);
    import(&dedup.new, &dedup.rules, None)?;
    let json = run_ok(
        hledger(dir).args(["-I", "-f", "main.journal", "print", "-O", "json"]),
        &dedup.name,
    )?;
    Ok(DedupOutcome {
        catchup,
        proposed: from_hledger_print(&json).expect("print JSON"),
        import: state_in(dir),
    })
}

/// Re-run hledger on every case and require the committed goldens to still
/// be what it says, under the oracle's own rule.
#[test]
fn hledger_still_gives_the_committed_answers() {
    if std::env::var_os(OPT_IN).is_none_or(|value| value.is_empty()) {
        eprintln!("skipping: set {OPT_IN}=1 to compare the oracle goldens with a live hledger");
        return;
    }
    let version = live_version();
    let recorded = read(&oracle_dir().join("HLEDGER_VERSION"));
    if recorded.trim() != version {
        eprintln!(
            "note: goldens are from {}, checking with {version}",
            recorded.trim()
        );
    }
    let as_written: &[&str] = if version.starts_with("hledger 1.") {
        &[]
    } else {
        &["--ignore-lots"]
    };
    let mut problems = Vec::new();
    let branch = branch_binary();
    let mut skipped = Vec::new();
    for case in cases() {
        let binary = match (&case.branch, &branch) {
            (None, _) => hledger_binary(),
            (Some(_), Some(binary)) => binary.clone(),
            (Some(name), None) => {
                skipped.push(format!("{} ({name})", case.name));
                continue;
            }
        };
        let output = hledger_at(&binary, &repo())
            .args(as_written)
            .arg("print")
            .arg("-f")
            .arg(&case.csv)
            .arg("--rules")
            .arg(&case.rules)
            .args(["-O", "json"])
            .output()
            .unwrap_or_else(|e| panic!("{}: hledger: {e}", case.name));
        match (output.status.success(), case.error) {
            (false, true) => {}
            (true, true) => problems.push(format!("case {}: hledger now accepts it", case.name)),
            (false, false) => problems.push(format!(
                "case {}: hledger now refuses it: {}",
                case.name,
                String::from_utf8_lossy(&output.stderr)
            )),
            (true, false) => {
                let live = from_hledger_print(&String::from_utf8_lossy(&output.stdout))
                    .unwrap_or_else(|e| panic!("{}: {e}", case.name));
                // Exact: hledger against its own answer has no reason to round.
                let diffs = compare_with(&golden(&case.name), &live, Tolerance::Exact);
                if !diffs.is_empty() {
                    problems.push(report(&case.name, &diffs));
                }
            }
        }
    }
    for dedup in dedups() {
        match live_dedup(&dedup) {
            Ok(live) => {
                problems.extend(dedup_problems(
                    &dedup.name,
                    &golden_dedup(&dedup.name),
                    &live,
                    Tolerance::Exact,
                ));
            }
            Err(message) => problems.push(message),
        }
    }
    if !skipped.is_empty() {
        eprintln!(
            "skipped {} case(s) that need an unreleased hledger branch (set \
             LEDGELINE_HLEDGER_BRANCH to check them): {}",
            skipped.len(),
            skipped.join(", ")
        );
    }
    assert!(
        problems.is_empty(),
        "the import goldens are stale (rerun scripts/gen-import-corpus.sh and review the diff; \"hledger\" is the golden, \"ours\" the live hledger):\n{}",
        problems.join("\n\n")
    );
    match &branch {
        Some(binary) => {
            let branch_version = String::from_utf8_lossy(
                &hledger_at(binary, &repo())
                    .arg("--version")
                    .output()
                    .expect("hledger runs")
                    .stdout,
            )
            .trim()
            .to_string();
            eprintln!(
                "import oracle goldens confirmed against {version}, and {branch_version} for the \
                 branch cases"
            );
        }
        None => eprintln!("import oracle goldens confirmed against {version}"),
    }
}
