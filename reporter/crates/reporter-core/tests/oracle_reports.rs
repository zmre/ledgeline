//! The report oracle: every case in `fixtures/oracle/reports/cases.toml`
//! against hledger's committed answer, as [`DataTable`]s.
//!
//! # Always on (no hledger needed)
//!
//! Each source line must validate as an hledger spec, its golden must decode
//! into a table that equals itself, and the table is then compared with the
//! native engine's answer through [`native_report`]. While the native engine
//! answers an hledger command with `NeedsHledger`, the case is **pending**;
//! only a failing case fails the test. The run prints the pending cases
//! grouped by the reason the engine gave, most first: the work still to do.
//!
//! # Live (opt-in)
//!
//! `LEDGELINE_HLEDGER_ORACLE_CHECK=1` runs every spec's canonical argv on
//! hledger (`$LEDGELINE_HLEDGER`, else `hledger` on PATH) and compares the
//! table with the golden's, with quantities exactly equal
//! ([`Tolerance::Exact`]), which catches stale goldens after an hledger
//! bump. Regenerate with `scripts/gen-report-corpus.sh` and review the diff.
//!
//! See docs/development/oracle.md.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use ledgeline_core::vault::VaultPath;
use reporter_core::engine::{Engine, EngineError};
use reporter_core::table::compare::{
    TableDifference, Tolerance, compare_tables, compare_tables_with,
};
use reporter_core::{BlockBody, DataSpec, DataTable, HledgerSpec, NativeEngine, ReportRoot};

/// The environment variable that opts in to the live hledger comparison.
const OPT_IN: &str = "LEDGELINE_HLEDGER_ORACLE_CHECK";

/// Whether a difference that is only about order (rows) fails a case.
/// It does: order is part of hledger's answer. The comparator reports it
/// as its own "order only" kind, so such failures are easy to triage.
const ORDER_ONLY_FAILS: bool = true;

/// The native engine's today. No case uses a relative period, so any fixed
/// day works; fixed so the run never depends on the clock.
const TODAY: &str = "2026-12-15";

// ---------------------------------------------------------------------------
// The engine hook: the one place a native engine plugs in
// ---------------------------------------------------------------------------

/// What the native engine answered for one case.
enum Native {
    /// A table.
    Table(Box<DataTable>),
    /// An error that isn't "needs hledger": the case fails.
    Failed(String),
    /// It can't compute this yet, and why: the case is pending.
    Pending(String),
}

/// The native engine's answer for `spec` over `journals` (the first one's
/// folder is the books root).
///
/// This is Reporter's `NativeEngine`. As it computes more of hledger's
/// commands, cases move from pending to passing or failing here with no
/// change to this suite.
fn native_report(spec: &DataSpec, journals: &[PathBuf]) -> Native {
    let Some(root_dir) = journals.first().and_then(|j| j.parent()) else {
        return Native::Failed("no journal".to_string());
    };
    let paths: Vec<VaultPath> = journals
        .iter()
        .map(|j| {
            let relative = j.strip_prefix(root_dir).expect("journals share a folder");
            VaultPath::new(&relative.to_string_lossy()).expect("a vault path")
        })
        .collect();
    let inputs = match ReportRoot::local(root_dir).preflight(&paths) {
        Ok(inputs) => inputs,
        Err(error) => return Native::Failed(error.to_string()),
    };
    match NativeEngine::fixed(TODAY).run(spec, &inputs) {
        Err(EngineError::NeedsHledger { reason, .. }) => Native::Pending(reason),
        Err(error) => Native::Failed(error.to_string()),
        Ok(table) => Native::Table(Box::new(table)),
    }
}

// ---------------------------------------------------------------------------
// The manifest
// ---------------------------------------------------------------------------

struct Case {
    name: String,
    source: String,
    journals: Vec<PathBuf>,
    /// The hledger test file it was taken from, if any.
    upstream: Option<String>,
    /// Why Ledgeline's answer is meant to differ from hledger's, for a
    /// known difference: the case must differ, and fails once it agrees.
    differs: Option<String>,
}

impl Case {
    fn spec(&self) -> (DataSpec, HledgerSpec) {
        let spec = BlockBody::parse(&self.source)
            .data_spec(&reporter_core::NoArgsFiles)
            .unwrap_or_else(|e| panic!("{}: {}: {e}", self.name, self.source));
        match &spec {
            DataSpec::Hledger(hledger) => {
                let hledger = hledger.clone();
                (spec, hledger)
            }
            DataSpec::Native(_) => panic!("{}: not an hledger command", self.name),
        }
    }

    fn golden(&self) -> DataTable {
        let path = oracle_dir()
            .join("golden")
            .join(format!("{}.json", self.name));
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        DataTable::from_hledger_json(&self.spec().1, &bytes)
            .unwrap_or_else(|e| panic!("{}: {e}", self.name))
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repository root")
}

fn oracle_dir() -> PathBuf {
    repo().join("fixtures/oracle/reports")
}

fn cases() -> Vec<Case> {
    let path = oracle_dir().join("cases.toml");
    let doc: toml_edit::DocumentMut = std::fs::read_to_string(&path)
        .expect("cases.toml readable")
        .parse()
        .expect("cases.toml is TOML");
    let tables = doc
        .get("case")
        .and_then(toml_edit::Item::as_array_of_tables)
        .expect("[[case]] entries");
    tables
        .iter()
        .map(|t| {
            let text = |key: &str| {
                t.get(key)
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| panic!("a case has no {key}: {t}"))
                    .to_string()
            };
            let journals = t
                .get("journals")
                .and_then(toml_edit::Item::as_array)
                .unwrap_or_else(|| panic!("a case has no journals: {t}"))
                .iter()
                .map(|j| repo().join(j.as_str().expect("a journal path")))
                .collect();
            Case {
                name: text("name"),
                source: text("source"),
                journals,
                upstream: t.get("upstream").and_then(|v| v.as_str()).map(String::from),
                differs: t.get("differs").and_then(|v| v.as_str()).map(String::from),
            }
        })
        .collect()
}

fn failing(diffs: &[TableDifference]) -> bool {
    diffs
        .iter()
        .any(|d| ORDER_ONLY_FAILS || !d.field.is_order_only())
}

fn report(case: &Case, diffs: &[TableDifference]) -> String {
    let lines: Vec<String> = diffs.iter().map(|d| format!("    {d}")).collect();
    format!(
        "case {} ({}): {} difference(s)\n{}",
        case.name,
        case.source,
        diffs.len(),
        lines.join("\n")
    )
}

// ---------------------------------------------------------------------------
// Always-on tests
// ---------------------------------------------------------------------------

#[test]
fn every_case_validates_and_its_golden_decodes() {
    let cases = cases();
    let upstream = cases.iter().filter(|c| c.upstream.is_some()).count();
    assert!(
        cases.len() - upstream >= 25,
        "the corpus shrank to {}",
        cases.len() - upstream
    );
    assert!(
        upstream >= 300,
        "the cases from hledger's tests shrank to {upstream}"
    );
    let mut empty = 0;
    for case in &cases {
        for journal in &case.journals {
            assert!(journal.is_file(), "{}: no {}", case.name, journal.display());
        }
        let table = case.golden();
        // Some of hledger's tests check that a report comes out empty; a case
        // written here should show something.
        if table.rows.is_empty() && table.totals.is_none() {
            assert!(case.upstream.is_some(), "{}: an empty table", case.name);
            empty += 1;
        }
        assert_eq!(
            compare_tables_with(&table, &table, Tolerance::Exact),
            Vec::new(),
            "{}: a golden must equal itself",
            case.name
        );
    }
    eprintln!(
        "report oracle corpus: {} cases ({upstream} from hledger's tests, {empty} of them empty reports)",
        cases.len()
    );
}

#[test]
fn the_native_report_engine_matches_hledger() {
    let mut passing = 0;
    let mut differing = 0;
    let mut pending: BTreeMap<String, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    // `LEDGELINE_ORACLE_PENDING=costs` lists the pending cases whose reason
    // says so, to work through one reason at a time.
    let listing = std::env::var("LEDGELINE_ORACLE_PENDING").ok();
    for case in cases() {
        match native_report(&case.spec().0, &case.journals) {
            Native::Pending(reason) => {
                if listing.as_deref().is_some_and(|word| reason.contains(word)) {
                    eprintln!("  {}: {} ({reason})", case.name, case.source);
                }
                *pending.entry(reason).or_default() += 1;
            }
            Native::Failed(message) => failures.push(format!(
                "case {} ({}): the native engine failed: {message}",
                case.name, case.source
            )),
            Native::Table(ours) => {
                let diffs = compare_tables(&case.golden(), ours.as_ref());
                match (&case.differs, failing(&diffs)) {
                    (None, true) => failures.push(report(&case, &diffs)),
                    (None, false) => passing += 1,
                    (Some(_), true) => differing += 1,
                    (Some(why), false) => failures.push(format!(
                        "case {} ({}): agrees with hledger now, but is a known difference \
                         ({why}); remove its `differs`",
                        case.name, case.source
                    )),
                }
            }
        }
    }
    let mut reasons: Vec<(&String, &usize)> = pending.iter().collect();
    reasons.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    for (reason, count) in reasons {
        eprintln!("  pending {count:>4}  {reason}");
    }
    eprintln!(
        "report oracle: {} pending, {passing} passing, {differing} known differences, {} failing",
        pending.values().sum::<usize>(),
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

// ---------------------------------------------------------------------------
// The live check
// ---------------------------------------------------------------------------

/// Re-run hledger on every spec's canonical argv and require the committed
/// goldens to still be what it says, under the oracle's rule.
#[test]
fn hledger_still_gives_the_committed_answers() {
    if std::env::var_os(OPT_IN).is_none_or(|value| value.is_empty()) {
        eprintln!("skipping: set {OPT_IN}=1 to compare the report goldens with a live hledger");
        return;
    }
    let binary = std::env::var_os("LEDGELINE_HLEDGER")
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from("hledger"), PathBuf::from);
    let mut problems = Vec::new();
    for case in cases() {
        let (_, spec) = case.spec();
        // A scrubbed environment (no GIT_*, no LEDGER_FILE), a UTF-8 locale.
        let mut command = Command::new(&binary);
        command
            .args(spec.hledger_argv(&case.journals))
            .current_dir(repo())
            .env_clear()
            .env("LC_ALL", "C.UTF-8")
            .env("LANG", "C.UTF-8")
            .stdin(std::process::Stdio::null());
        for var in ["PATH", "HOME", "TMPDIR", "SYSTEMROOT"] {
            if let Some(value) = std::env::var_os(var) {
                command.env(var, value);
            }
        }
        let output = command
            .output()
            .unwrap_or_else(|e| panic!("{}: hledger: {e}", case.name));
        if !output.status.success() {
            problems.push(format!(
                "case {} ({}): hledger now refuses it: {}",
                case.name,
                case.source,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
            continue;
        }
        let live = DataTable::from_hledger_json(&spec, &output.stdout)
            .unwrap_or_else(|e| panic!("{}: {e}", case.name));
        // Exact: hledger against its own answer has no reason to round.
        let diffs = compare_tables_with(&case.golden(), &live, Tolerance::Exact);
        if !diffs.is_empty() {
            problems.push(report(&case, &diffs));
        }
    }
    assert!(
        problems.is_empty(),
        "the report goldens are stale (rerun scripts/gen-report-corpus.sh and review the diff; \"hledger\" is the golden, \"ours\" the live hledger):\n{}",
        problems.join("\n\n")
    );
}
