//! The flags oracle: every report case (`fixtures/oracle/reports/cases.toml`
//! and the hand-made precedence cases in `fixtures/oracle/flags/cases.toml`)
//! resolved by core's report-options interpreter, against what hledger's
//! committed `-O json` shows:
//!
//! - **columns**: the interpreter's [`report_span`] over the journals' date
//!   range must give hledger's `prDates` (or a compound report's
//!   `cbrDates`), including the one dateless column hledger shows for an
//!   empty report;
//! - **depth**: no row hledger shows may be deeper than the resolved depth
//!   allows for it.
//!
//! A report case the interpreter refuses ([`OptionsError::Unsupported`]) is
//! **pending**: the report corpus holds hledger's own functional tests, some
//! of them on query terms the native engine doesn't read yet, and the summary
//! line counts them. A hand-made flags case must be read exactly: a refusal
//! there fails, unless the case says `refused = true` (and then reading it
//! fails). An [`OptionsError::Invalid`] fails in either corpus, since hledger
//! read every case. A golden without dates (a `balance` with no interval, a
//! register, `print`) is checked for depth only.
//!
//! `LEDGELINE_HLEDGER_ORACLE_CHECK=1` also re-runs hledger on every flags
//! case and compares its dates with the golden's, as the report suite does
//! for its own. See docs/development/oracle.md.

use std::path::{Path, PathBuf};
use std::process::Command;

use ledgeline_core::report_options::flags::Command as HledgerCommand;
use ledgeline_core::report_options::{
    Calculation, JournalDates, OptionsError, ReportOptions, ReportSpan,
};
use ledgeline_core::vault::VaultPath;
use reporter_core::{BlockBody, DataSpec, HledgerSpec, ReportRoot};
use serde_json::Value;

/// The engine's today for these cases. Cases with relative dates carry
/// `--today`, so any fixed day works.
const TODAY: &str = "2026-12-15";

const OPT_IN: &str = "LEDGELINE_HLEDGER_ORACLE_CHECK";

struct Case {
    corpus: &'static str,
    name: String,
    source: String,
    journals: Vec<PathBuf>,
    /// `refused = true`: the interpreter is expected to refuse this case.
    refused: bool,
}

impl Case {
    fn label(&self) -> String {
        format!("{}/{} ({})", self.corpus, self.name, self.source)
    }

    fn spec(&self) -> HledgerSpec {
        let spec = BlockBody::parse(&self.source)
            .data_spec(&reporter_core::NoArgsFiles)
            .unwrap_or_else(|e| panic!("{}: {e}", self.label()));
        match spec {
            DataSpec::Hledger(hledger) => hledger,
            DataSpec::Native(_) => panic!("{}: not an hledger command", self.label()),
        }
    }

    fn golden(&self) -> Value {
        let path = repo()
            .join("fixtures/oracle")
            .join(self.corpus)
            .join("golden")
            .join(format!("{}.json", self.name));
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// The journals' dates, read natively as the report reads them.
    fn dates(&self, date2: bool, today: &str) -> JournalDates {
        let Some(root_dir) = self.journals.first().and_then(|j| j.parent()) else {
            return JournalDates::default();
        };
        let paths: Vec<VaultPath> = self
            .journals
            .iter()
            .map(|j| {
                let relative = j.strip_prefix(root_dir).expect("journals share a folder");
                VaultPath::new(&relative.to_string_lossy()).expect("a vault path")
            })
            .collect();
        let inputs = ReportRoot::local(root_dir)
            .preflight(&paths)
            .unwrap_or_else(|e| panic!("{}: {e}", self.label()));
        inputs
            .parsed()
            .iter()
            .map(|parsed| JournalDates::of_journal(&parsed.journal, date2, today))
            .fold(JournalDates::default(), JournalDates::merge)
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .expect("repository root")
}

fn cases_in(corpus: &'static str) -> Vec<Case> {
    let path = repo()
        .join("fixtures/oracle")
        .join(corpus)
        .join("cases.toml");
    let doc: toml_edit::DocumentMut = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .parse()
        .expect("cases.toml is TOML");
    doc.get("case")
        .and_then(toml_edit::Item::as_array_of_tables)
        .expect("[[case]] entries")
        .iter()
        .map(|t| {
            let text = |key: &str| {
                t.get(key)
                    .and_then(|v| v.as_str())
                    .unwrap_or_else(|| panic!("a case has no {key}: {t}"))
                    .to_string()
            };
            Case {
                corpus,
                name: text("name"),
                source: text("source"),
                journals: t
                    .get("journals")
                    .and_then(toml_edit::Item::as_array)
                    .expect("journals")
                    .iter()
                    .map(|j| repo().join(j.as_str().expect("a journal path")))
                    .collect(),
                refused: t
                    .get("refused")
                    .and_then(toml_edit::Item::as_bool)
                    .unwrap_or(false),
            }
        })
        .collect()
}

fn all_cases() -> Vec<Case> {
    let mut cases = cases_in("reports");
    cases.extend(cases_in("flags"));
    cases
}

/// hledger's column dates, `None` when the JSON has none (a balance with no
/// interval, a register, print). A dateless column (`[null, null]`) is an
/// empty report.
fn golden_columns(json: &Value) -> Option<Vec<Option<(String, String)>>> {
    let dates = json
        .get("prDates")
        .or_else(|| json.get("cbrDates"))?
        .as_array()?;
    Some(
        dates
            .iter()
            .map(|pair| {
                let date = |i: usize| {
                    pair.get(i)
                        .and_then(|d| d.get("contents"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                };
                date(0).zip(date(1))
            })
            .collect(),
    )
}

fn our_columns(span: &ReportSpan) -> Vec<Option<(String, String)>> {
    match span {
        ReportSpan::Empty => vec![None],
        ReportSpan::Columns(columns) => columns
            .iter()
            .map(|c| Some((c.start.clone(), c.end.clone())))
            .collect(),
    }
}

/// Every account name a report shows: periodic and compound rows
/// (`prrName`), and a plain balance report's `[[full, display, …], …]`.
fn row_names(json: &Value, out: &mut Vec<String>) {
    match json {
        Value::Object(map) => {
            if let Some(Value::String(name)) = map.get("prrName") {
                out.push(name.clone());
            }
            for value in map.values() {
                row_names(value, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                row_names(item, out);
            }
        }
        _ => {}
    }
}

fn plain_balance_names(json: &Value) -> Vec<String> {
    json.get(0)
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.get(0).and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Rows deeper than `options` allow, as messages.
fn too_deep(options: &ReportOptions, json: &Value) -> Vec<String> {
    if options.depth.is_unlimited() || options.pivot.is_some() || options.drop > 0 {
        return Vec::new();
    }
    let mut names = Vec::new();
    row_names(json, &mut names);
    // Only a plain balance report is `[[full, display, …], …]`; a register's
    // rows hold other things in that place.
    if options.command == HledgerCommand::Balance {
        names.extend(plain_balance_names(json));
    }
    names
        .into_iter()
        .filter(|name| name != "..." && !name.is_empty())
        .filter_map(|name| {
            let levels = name.split(':').count();
            let allowed = options.depth.depth_for(&name)?;
            (levels > allowed).then(|| format!("row `{name}` is deeper than {allowed}"))
        })
        .collect()
}

#[test]
fn every_case_resolves_to_hledgers_columns_and_depth() {
    let cases = all_cases();
    assert!(cases.len() >= 80, "the corpora shrank to {}", cases.len());
    let (mut with_dates, mut pending, mut agree, mut failures) = (0, 0, 0, Vec::new());
    for case in &cases {
        let spec = case.spec();
        let options = match (spec.report_options(TODAY), case.refused) {
            (Ok(_), true) => {
                failures.push(format!("{}: read, but marked refused", case.label()));
                continue;
            }
            (Ok(options), false) => options,
            (Err(OptionsError::Unsupported(_)), true) => {
                agree += 1;
                continue;
            }
            (Err(OptionsError::Unsupported(_)), false) if case.corpus == "reports" => {
                pending += 1;
                continue;
            }
            (Err(error), _) => {
                failures.push(format!("{}: refused: {error}", case.label()));
                continue;
            }
        };
        let golden = case.golden();
        let mut problems = too_deep(&options, &golden);
        // A budget report's columns also cover its goals' own span (goals
        // can start earlier, as from the 1st of the month for `~ monthly`
        // in `every 15th day` columns), so the actual side's columns need
        // only appear among them; the report oracle checks the rest.
        let budget = matches!(options.calculation, Calculation::Budget(_));
        if let Some(want) = golden_columns(&golden) {
            with_dates += 1;
            match options.span(&case.dates(options.date2, &options.today)) {
                Ok(span) => {
                    let ours = our_columns(&span);
                    let among =
                        budget && want.windows(ours.len()).any(|run| run == ours.as_slice());
                    if ours != want && !among {
                        problems.push(format!("columns: hledger {want:?}\n      ours {ours:?}"));
                    }
                }
                Err(error) => problems.push(format!("span refused: {error}")),
            }
        }
        if problems.is_empty() {
            agree += 1;
        } else {
            failures.push(format!(
                "{}:\n    {}",
                case.label(),
                problems.join("\n    ")
            ));
        }
    }
    eprintln!(
        "flags oracle: {} cases, {with_dates} with column dates: {pending} pending (refused), \
         {agree} agree, {} failing",
        cases.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn hledger_still_gives_the_committed_flags_answers() {
    if std::env::var_os(OPT_IN).is_none() {
        eprintln!("skipped: set {OPT_IN}=1 to re-run hledger on the flags cases");
        return;
    }
    let hledger = std::env::var_os("LEDGELINE_HLEDGER").unwrap_or_else(|| "hledger".into());
    let mut stale = Vec::new();
    for case in cases_in("flags") {
        // A scrubbed environment (no GIT_*, no LEDGER_FILE), a UTF-8 locale.
        let mut command = Command::new(&hledger);
        command
            .args(case.spec().hledger_argv(&case.journals))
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
            .unwrap_or_else(|e| panic!("{}: {e}", case.label()));
        assert!(
            output.status.success(),
            "{}: {}",
            case.label(),
            String::from_utf8_lossy(&output.stderr)
        );
        let live: Value = serde_json::from_slice(&output.stdout).expect("hledger's JSON");
        if golden_columns(&live) != golden_columns(&case.golden()) {
            stale.push(case.label());
        }
    }
    assert!(
        stale.is_empty(),
        "stale goldens (run scripts/gen-report-corpus.sh fixtures/oracle/flags): {stale:?}"
    );
}
