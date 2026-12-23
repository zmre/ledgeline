//! The native `hledger check` ([`ledgeline_core::hledger_check`]) against
//! hledger's own verdicts on the invented fixtures in
//! `fixtures/native-check/`, each of which probes one fact about `check`,
//! `check accounts` or `check commodities` (its first comment says which).
//!
//! # Always on (no hledger needed)
//!
//! `fixtures/native-check/expected.tsv` holds hledger's verdict on every
//! fixture for each command, captured by `scripts/gen-native-check-golden.sh`:
//! pass, or fail and the file and line its error names. The native checks must
//! give the same verdict and name the same file and line, except where
//! [`LOCATION_DIFFERS`] says why not, and must refuse ([`Outcome::Unchecked`])
//! exactly the fixtures [`REFUSED`] lists.
//!
//! # Live (opt-in)
//!
//! `LEDGELINE_HLEDGER_ORACLE_CHECK=1` reruns hledger (`$LEDGELINE_HLEDGER`,
//! else `hledger` on `PATH`) on every fixture and command and requires the
//! committed verdicts: after an hledger bump this is what says they are stale.
//! Regenerate them with the script and review the diff.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::Arc;

use ledgeline_core::JournalEditor;
use ledgeline_core::export::load_journal;
use ledgeline_core::hledger_check::{Command, Outcome, Sources, check_journal};

/// The environment variable that opts in to the live hledger comparison.
const OPT_IN: &str = "LEDGELINE_HLEDGER_ORACLE_CHECK";

/// No fixture's `assert` directive uses a relative date, so any day works.
const TODAY: &str = "2026-12-19";

/// Fixtures whose first problem the native checks name at another line than
/// hledger's, and why. The verdict and the file still match.
const LOCATION_DIFFERS: &[(&str, &str)] = &[
    (
        "acct-timedot.journal",
        "a timedot entry's own line isn't kept; the date line above it is named",
    ),
    (
        "acct-timedot-include-order.journal",
        "a timedot entry's own line isn't kept; the date line above it is named",
    ),
    (
        "comm-timedot.journal",
        "a timedot entry's own line isn't kept; the date line above it is named",
    ),
    (
        "check-lots.journal",
        "a lot error names its entry's first line; hledger names the posting",
    ),
    (
        "check-lots-before-assertion.journal",
        "a lot error names its entry's first line; hledger names the posting",
    ),
];

/// Fixtures the native checks refuse for every command, and why.
const REFUSED: &[(&str, &str)] = &[(
    "check-csv-include.journal",
    "hledger reads the included CSV data; Ledgeline doesn't",
)];

fn dir() -> PathBuf {
    common::fixtures_dir().join("native-check")
}

/// hledger's verdict: `None` for a pass, else the `FILE:LINE` it names
/// (relative to the fixtures' directory).
type Verdict = Option<String>;

fn command_name(command: Command) -> &'static str {
    match command {
        Command::Check => "check",
        Command::Accounts => "accounts",
        Command::Commodities => "commodities",
    }
}

/// `expected.tsv`: (fixture, command) → verdict.
fn expected() -> BTreeMap<(String, &'static str), Verdict> {
    let text = std::fs::read_to_string(dir().join("expected.tsv")).expect("expected.tsv exists");
    text.lines()
        .filter(|line| !line.starts_with('#') && !line.trim().is_empty())
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let command = Command::ALL
                .into_iter()
                .map(command_name)
                .find(|name| fields.get(1) == Some(name))
                .unwrap_or_else(|| panic!("unknown command in {line:?}"));
            let verdict = match fields.get(2..) {
                Some(["pass"]) => None,
                Some(["fail", location]) => Some((*location).to_string()),
                _ => panic!("unreadable verdict {line:?}"),
            };
            ((fields[0].to_string(), command), verdict)
        })
        .collect()
}

/// The fixture files themselves.
fn fixtures() -> BTreeSet<String> {
    std::fs::read_dir(dir())
        .expect("the fixtures directory reads")
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            name.ends_with(".journal").then_some(name)
        })
        .collect()
}

/// The fixtures' text, from disk.
struct Files;

impl Sources for Files {
    fn text(&self, file: &Path) -> Option<String> {
        std::fs::read_to_string(file).ok()
    }
}

/// `path` relative to the fixtures' directory, as the goldens write it:
/// `/`-separated on every platform.
fn relative(path: &Path) -> String {
    match path.strip_prefix(dir()) {
        Ok(rest) => rest
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => path.display().to_string(),
    }
}

fn listed<'a>(table: &'a [(&str, &str)], fixture: &str) -> Option<&'a str> {
    table
        .iter()
        .find(|(name, _)| *name == fixture)
        .map(|(_, why)| *why)
}

/// What the native checks make of one fixture's command, against hledger's
/// verdict: `None` when they agree.
fn disagreement(fixture: &str, outcome: &Outcome, hledger: &Verdict) -> Option<String> {
    let refused = listed(REFUSED, fixture).is_some();
    match (outcome, hledger) {
        (Outcome::Unchecked(_), _) if refused => None,
        (other, _) if refused => Some(format!("should be refused, got {other:?}")),
        (Outcome::Unchecked(why), _) => Some(format!("refused: {why}")),
        (Outcome::Pass, None) => None,
        (Outcome::Pass, Some(location)) => Some(format!("passes; hledger fails at {location}")),
        (Outcome::Fail(problem), None) => Some(format!("fails ({problem}); hledger passes")),
        (Outcome::Fail(problem), Some(location)) => {
            let (file, line) = location
                .rsplit_once(':')
                .unwrap_or_else(|| panic!("no line in {location}"));
            let native_line = problem.line.map(|line| line.to_string());
            let same_line = native_line.as_deref() == Some(line);
            let moved = listed(LOCATION_DIFFERS, fixture).is_some();
            if relative(&problem.file) != file {
                Some(format!("names {problem}; hledger names {location}"))
            } else if same_line == moved {
                Some(if moved {
                    format!("now names hledger's line {location}: take it off LOCATION_DIFFERS")
                } else {
                    format!("names {problem}; hledger names {location}")
                })
            } else {
                None
            }
        }
    }
}

#[test]
fn every_fixture_has_hledger_s_verdict_for_each_command() {
    let expected = expected();
    let fixtures = fixtures();
    let golden: BTreeSet<String> = expected.keys().map(|(name, _)| name.clone()).collect();
    assert_eq!(fixtures, golden, "rerun scripts/gen-native-check-golden.sh");
    for fixture in &fixtures {
        for command in Command::ALL {
            assert!(
                expected.contains_key(&(fixture.clone(), command_name(command))),
                "{fixture} {command:?}"
            );
        }
    }
    for (name, _) in LOCATION_DIFFERS.iter().chain(REFUSED) {
        assert!(
            fixtures.contains(*name),
            "{name} is listed but not a fixture"
        );
    }
}

#[test]
fn the_native_checks_give_hledger_s_verdicts() {
    let expected = expected();
    let mut disagreements = Vec::new();
    for fixture in fixtures() {
        let raw = match load_journal(&dir().join(&fixture)) {
            Ok(journal) => Arc::new(journal),
            Err(error) => {
                disagreements.push(format!("{fixture}: Ledgeline can't read it: {error}"));
                continue;
            }
        };
        let verdicts = check_journal(&raw, TODAY, &Files);
        for command in Command::ALL {
            let hledger = &expected[&(fixture.clone(), command_name(command))];
            if let Some(why) = disagreement(&fixture, verdicts.get(command), hledger) {
                disagreements.push(format!("{fixture} {}: {why}", command_name(command)));
            }
        }
    }
    assert!(
        disagreements.is_empty(),
        "{} disagreement(s) with hledger:\n{}",
        disagreements.len(),
        disagreements.join("\n")
    );
}

/// Every refusal names its reason, and a refused fixture's reason is the one
/// the table expects (so a fixture isn't refused for something else).
#[test]
fn refusals_say_why() {
    for (fixture, why) in REFUSED {
        let raw = Arc::new(load_journal(&dir().join(fixture)).expect("parses"));
        let verdicts = check_journal(&raw, TODAY, &Files);
        let Outcome::Unchecked(reason) = &verdicts.check else {
            panic!("{fixture} isn't refused: {:?}", verdicts.check);
        };
        assert!(why.contains("CSV"), "{fixture}: a new kind of refusal");
        assert!(reason.contains("CSV"), "{fixture}: {reason}");
    }
}

/// The journal editor, as the assistant's proposal checks use it, gives each
/// file's text as the disk does, whether it buffered the file or not (one
/// holding only directives, such as `include/prices.journal`, isn't
/// buffered), so its verdicts name the same lines.
#[test]
fn the_editor_names_the_same_lines_as_the_files() {
    let all = fixtures();
    let opened: Vec<String> = all
        .iter()
        .filter_map(|fixture| {
            let editor = JournalEditor::open(dir().join(fixture)).ok()?;
            let from_files = check_journal(editor.journal(), TODAY, &Files);
            let from_editor = check_journal(editor.journal(), TODAY, &editor);
            assert_eq!(from_editor, from_files, "{fixture}");
            Some(fixture.clone())
        })
        .collect();
    assert!(
        opened.len() * 10 >= all.len() * 9,
        "the editor opened only {} of {} fixtures",
        opened.len(),
        all.len()
    );
    let editor = JournalEditor::open(dir().join("comm-price-include.journal")).expect("opens");
    let prices = editor
        .source_fingerprints()
        .map(|(path, _)| path.clone())
        .find(|path| path.as_str().ends_with("prices.journal"))
        .expect("the prices file is a source");
    assert!(
        editor.file_text(&prices).is_none(),
        "the prices file is read from the vault, not a buffer"
    );
    assert!(
        opened
            .iter()
            .any(|name| name == "comm-price-include.journal")
    );
}

// ---------------------------------------------------------------------------
// The live check
// ---------------------------------------------------------------------------

fn hledger_binary() -> PathBuf {
    std::env::var_os("LEDGELINE_HLEDGER")
        .filter(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from("hledger"), PathBuf::from)
}

/// hledger's verdict on `fixture` for `command`, run as Ledgeline runs it:
/// `--no-conf`, a scrubbed environment.
fn live_verdict(fixture: &str, command: Command) -> Verdict {
    let mut process = Process::new(hledger_binary());
    process.env_clear();
    for var in ["PATH", "HOME", "TMPDIR", "SYSTEMROOT"] {
        if let Some(value) = std::env::var_os(var) {
            process.env(var, value);
        }
    }
    let output = process
        .env("LC_ALL", "C.UTF-8")
        .arg("--no-conf")
        .args(command.args())
        .arg("-f")
        .arg(dir().join(fixture))
        .output()
        .expect("hledger runs");
    if output.status.success() {
        return None;
    }
    // `hledger: Error: /abs/FILE:LINE[-LINE][:COL]:` on the first line.
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first = stderr.lines().next().unwrap_or_default();
    let located = first
        .strip_prefix("hledger: Error: ")
        .and_then(|rest| rest.strip_suffix(':'))
        .unwrap_or_else(|| panic!("{fixture}: unexpected error line {first:?}"));
    let root = dir();
    let (file, rest) = located
        .strip_prefix(&*root.to_string_lossy())
        .map(|rest| rest.trim_start_matches('/'))
        .unwrap_or(located)
        .split_once(':')
        .unwrap_or_else(|| panic!("{fixture}: no location in {first:?}"));
    let line: String = rest.chars().take_while(char::is_ascii_digit).collect();
    Some(format!("{file}:{line}"))
}

#[test]
fn live_hledger_still_gives_the_committed_verdicts() {
    if std::env::var_os(OPT_IN).is_none() {
        eprintln!("skipped: set {OPT_IN}=1 to run hledger");
        return;
    }
    let stale: Vec<String> = expected()
        .into_iter()
        .filter_map(|((fixture, name), committed)| {
            let command = Command::ALL
                .into_iter()
                .find(|command| command_name(*command) == name)
                .expect("a known command");
            let live = live_verdict(&fixture, command);
            (live != committed).then(|| format!("{fixture} {name}: {committed:?} → {live:?}"))
        })
        .collect();
    assert!(
        stale.is_empty(),
        "hledger's verdicts changed; rerun scripts/gen-native-check-golden.sh and review:\n{}",
        stale.join("\n")
    );
}
